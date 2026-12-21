//! 手势和历史共用节点解码、分帧登记与真实来源图元匹配。完整场景和已冻结节点复用同一套检查。

use bevy::{gltf::{Gltf, GltfMesh, GltfNode}, prelude::*};
use feathrise_editor_animation_model::data::GlbStructure;
use feathrise_editor_glb_model::geometry::{GeometryOperations, NodeGeometry};
use feathrise_editor_mesh_projection_model::{BUDGET, candidate_asset::{
    CandidateAssets, MeshCandidateAsset, NodeAsset, PreparedMeshAsset,
}};
use std::sync::{Arc, atomic::AtomicBool};

pub(super) struct Loader;

impl CandidateAssets for Loader {
    fn prepare(&self, geometry: Option<GeometryOperations>, structure: &GlbStructure, node: usize, unskinned: bool,
        cancel: &AtomicBool) -> Result<PreparedMeshAsset, String> {
        let decode = geometry.ok_or("GLB 图元解码未安装")?.decode;
        let NodeGeometry { meshes, bounds } = decode(structure, node, unskinned, cancel)?;
        let handles = Vec::with_capacity(meshes.len());
        let asset = MeshCandidateAsset::Node(Arc::new(NodeAsset { node, pending: meshes.into_iter(), handles }));
        Ok(PreparedMeshAsset { asset, bounds })
    }

    /// 后台已完成属性构建与容量分配。登记期间不共享半成品，整组就绪后才能交给实例。
    fn upload_step(&self, asset: &mut MeshCandidateAsset, world: &mut World) -> Result<bool, String> {
        let MeshCandidateAsset::Node(node) = asset else { return Ok(true); };
        if node.pending.len() == 0 { return Ok(true); }
        let node = Arc::get_mut(node).ok_or("未完成的网格候选已被共享")?;
        let mut assets = world.resource_mut::<Assets<Mesh>>();
        for mesh in node.pending.by_ref().take(BUDGET) {
            node.handles.push(assets.add(mesh));
        }
        Ok(node.pending.len() == 0)
    }

    /// 根资源就绪前返回 None；不存在的节点或图元返回明确错误。
    fn primitive(&self, asset: &MeshCandidateAsset, world: &World, node: usize, primitive: usize)
        -> Result<Option<(usize, Handle<Mesh>)>, String> {
        let gltf = match asset {
            MeshCandidateAsset::Node(asset) => {
                if node != asset.node { return Err("候选不属于当前节点".into()); }
                if asset.pending.len() != 0 { return Ok(None); }
                let handle = asset.handles.get(primitive).ok_or("候选缺少原图元")?;
                if !world.resource::<Assets<Mesh>>().contains(handle) { return Err("候选网格已移除".into()); }
                return Ok(Some((asset.handles.len(), handle.clone())));
            }
            MeshCandidateAsset::File { gltf, .. } => gltf,
        };
        if !asset.file_ready(world.resource::<AssetServer>())? {
            return Ok(None);
        }
        let node_handle = world.resource::<Assets<Gltf>>().get(gltf)
            .and_then(|gltf| gltf.nodes.get(node)).cloned().ok_or("候选缺少原节点")?;
        let mesh_handle = world.resource::<Assets<GltfNode>>().get(&node_handle)
            .and_then(|node| node.mesh.clone()).ok_or("候选节点缺少网格")?;
        let meshes = world.resource::<Assets<GltfMesh>>();
        let mesh = meshes.get(&mesh_handle).ok_or("候选网格尚未就绪")?;
        let item = mesh.primitives.get(primitive).ok_or("候选缺少原图元")?;
        if item.index != primitive { return Err("候选图元身份不一致".into()); }
        Ok(Some((mesh.primitives.len(), item.mesh.clone())))
    }
}
