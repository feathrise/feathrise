//! 核对图元、资产版本和骨骼绑定，逐帧构造完整的隐藏候选组。

use bevy::{mesh::morph::{MeshMorphWeights, MorphWeights}, prelude::*};
use crate::primitive_copy::Assembler;
use feathrise_editor_mesh_projection_model::{CandidateSurface, NodeSurfaces, PrimitiveAssembler,
    candidate_asset::MeshCandidateAsset, default_morph_matches, mesh_asset_versions};

/// 图元及骨骼绑定按预算准备，直接图元也使用来源真实索引而非假定从零开始。
pub(super) fn prepare(surface: &mut CandidateSurface, world: &mut World, base: &NodeSurfaces,
    asset: &MeshCandidateAsset, node: usize, entity: Entity, expected_morph: Option<&[f32]>,
    budget: usize) -> Result<(), String> {
    if surface.node != entity || !surface.owns_hidden_group(world) || !base.owns_group(world) {
        return Err("候选或原表面组已被其他操作接管".into());
    }
    if surface.cursor == 0 && surface.primitive.is_none() {
        surface.display_visibility = base.display_visibility();
    } else if surface.display_visibility != base.display_visibility() {
        return Err("候选来源的显示权已变化".into());
    }
    let count = world.get::<Children>(surface.group).map_or(0, |children| children.len())
        + surface.forced_group.and_then(|group| world.get::<Children>(group)).map_or(0, |children| children.len());
    if count != surface.cursor {
        return Err("候选表面组包含外部实体或已有图元被移走".into());
    }
    if surface.prepared { return Ok(()); }
    let Some((count, _)) = asset.primitive(world, node, base.primitive_index(0).ok_or("原节点没有图元")?)? else { return Ok(()); };
    if !base.accepts_primitive_count(count) || count != surface.bounds.len() {
        return Err("候选图元数量与原节点不一致".into());
    }
    let mut remaining = budget;
    while remaining > 0 {
        if surface.cursor == base.originals.len() { surface.prepared = true; return Ok(()); }
        let weights = world.get::<MorphWeights>(entity);
        let matches = match expected_morph {
            Some(expected) => default_morph_matches(Some(expected), weights),
            None => weights.is_none_or(|weights| weights.weights().iter().all(|weight| *weight == 0.0)),
        };
        if !matches {
            return Err("形态姿态与文件静置权重不一致，请重新进入编辑".into());
        }
        if surface.primitive.is_none() {
            let index = base.primitive_index(surface.cursor).ok_or("原图元索引不连续")?;
            let Some((_, mesh)) = asset.primitive(world, node, index)? else { return Ok(()); };
            let source = *base.originals.get(&index).ok_or("候选图元没有对应原实体")?;
            if let Some(MeshMorphWeights::Reference(parent)) = world.get::<MeshMorphWeights>(source)
                && *parent != entity { return Err("图元的形态绑定不是当前节点，请先恢复基础形态".into()); }
            let bounds = *surface.bounds.get(index).ok_or("候选图元缺少范围")?;
            if base.primitive_group(world, source).is_none() {
                return Err("候选来源图元已被其他操作接管".into());
            }
            let copy = Assembler.begin(world, source, mesh.clone(), bounds, false)?;
            let source_mesh = world.get::<Mesh3d>(source).ok_or("原图元网格已失效")?.0.clone();
            if !surface.proof.record(world, base, index, source_mesh, mesh, bounds)? { return Ok(()); }
            surface.primitive = Some(copy);
            remaining -= 1;
        }
        let index = base.primitive_index(surface.cursor).ok_or("候选图元索引不连续")?;
        if let Some(single) = surface.proof.items.get(&index) {
            let Some((_, current)) = asset.primitive(world, node, single.index)? else { return Ok(()); };
            if current.id() != single.mesh.id() { return Err("等待中的候选网格已变化".into()); }
            if world.get::<Mesh3d>(single.source).is_none_or(|mesh| mesh.0.id() != single.source_mesh.id()) {
                return Err("等待中的原图元网格句柄已变化".into());
            }
            let Some(meshes) = world.get_resource_ref::<Assets<Mesh>>() else { return Ok(()); };
            let versions = world.resource::<mesh_asset_versions::MeshAssetVersions>();
            if !versions.caught_up(meshes.last_changed()) { return Ok(()); }
            let current = versions.pair(single.source_mesh.id(), single.mesh.id()).ok_or("原图元或候选网格监听已失效")?;
            if current != single.versions {
                return Err("原图元或候选网格在准备期间发生变化".into());
            }
        }
        let source = *base.originals.get(&index).ok_or("候选来源图元已失效")?;
        let Some(child) = Assembler.step(world, &mut surface.primitive, base, surface.group,
            &mut surface.forced_group, &mut remaining)? else { return Ok(()); };
        surface.proof.items.get_mut(&index).unwrap().child = Some(child);
        // 创建回调也可能重挂组或图元；失败时交给有界退休流程保留外部对象。
        if !surface.owns_hidden_group(world) || !base.owns_group(world)
            || base.primitive_group(world, source).is_none()
        { return Err("候选图元在创建期间被其他操作接管".into()); }
        surface.cursor += 1;
    }
    Ok(())
}
