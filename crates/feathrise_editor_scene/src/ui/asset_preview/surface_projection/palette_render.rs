//! uniform 蒙皮绘制数据只从同代源图元派生，作者顶点、关节和动作身份不变。

use bevy::{
    mesh::{Indices, MeshVertexBufferLayouts, PrimitiveTopology, VertexAttributeValues, morph::MorphAttributes},
    prelude::{Entity, Mat4, Mesh},
};
use feathrise_editor_glb_model::{joint_palette::{self, PrimitiveInput, Topology}, weights::VertexWeights};
use std::sync::atomic::{AtomicBool, Ordering};
use super::mesh_snapshot;

pub(super) struct Draw {
    pub mesh: Mesh,
    pub joints: Vec<Entity>,
    pub inverse_bindposes: Vec<Mat4>,
    pub source_joints: Vec<usize>,
    pub source_vertices: Vec<u32>,
    pub source_primitives: Vec<usize>,
}

/// 后台执行。`mesh` 必须是已经解码压缩属性的同代完整快照。
pub(super) fn project(
    mesh: Mesh,
    joints: &[Entity],
    inverse_bindposes: &[Mat4],
    draft: Option<&[VertexWeights]>,
    cancel: &AtomicBool,
) -> Result<Vec<Draw>, String> {
    active(cancel)?;
    if joints.len() != inverse_bindposes.len() { return Err("骨骼和逆绑定数量不一致".into()); }
    let mut layouts = MeshVertexBufferLayouts::default();
    if !mesh.get_mesh_vertex_buffer_layout(&mut layouts).0.get_attribute_compression().is_empty() {
        return Err("局部绘制必须使用已解码的网格快照".into());
    }
    let vertex_count = mesh.count_vertices();
    if draft.is_some_and(|draft| draft.len() != vertex_count) { return Err("作者权重与源顶点数量不一致".into()); }
    let indices = mesh.try_attribute(Mesh::ATTRIBUTE_JOINT_INDEX).map_err(|error| error.to_string())?;
    let weights = mesh.try_attribute(Mesh::ATTRIBUTE_JOINT_WEIGHT).map_err(|error| error.to_string())?;
    if indices.len() != vertex_count || weights.len() != vertex_count {
        return Err("蒙皮属性与源顶点数量不一致".into());
    }
    if !matches!(indices, VertexAttributeValues::Uint8x4(_) | VertexAttributeValues::Uint16x4(_))
        || !matches!(weights, VertexAttributeValues::Float32x4(_) | VertexAttributeValues::Unorm8x4(_)
            | VertexAttributeValues::Unorm16x4(_))
    { return Err("蒙皮属性格式无法映射到实际着色器输入".into()); }
    let influence = |index: usize| -> ([usize; 4], [f32; 4]) {
        if let Some(draft) = draft { return (draft[index].joints, draft[index].weights); }
        let indices = match indices {
            VertexAttributeValues::Uint8x4(values) => values[index].map(usize::from),
            VertexAttributeValues::Uint16x4(values) => values[index].map(usize::from),
            _ => unreachable!(),
        };
        let weights = match weights {
            VertexAttributeValues::Float32x4(values) => values[index],
            VertexAttributeValues::Unorm8x4(values) => values[index].map(|value| value as f32 / u8::MAX as f32),
            VertexAttributeValues::Unorm16x4(values) => values[index].map(|value| value as f32 / u16::MAX as f32),
            _ => unreachable!(),
        };
        (indices, weights)
    };
    let topology = match mesh.primitive_topology() {
        PrimitiveTopology::PointList => Topology::Points,
        PrimitiveTopology::LineList => Topology::Lines,
        PrimitiveTopology::LineStrip => Topology::LineStrip,
        PrimitiveTopology::TriangleList => Topology::Triangles,
        PrimitiveTopology::TriangleStrip => Topology::TriangleStrip,
    };
    let source_indices = mesh.try_indices_option().map_err(|error| error.to_string())?;
    let restart = if matches!(topology, Topology::LineStrip | Topology::TriangleStrip) {
        source_indices.map(|indices| match indices { Indices::U16(_) => u16::MAX.into(), Indices::U32(_) => u32::MAX })
    } else { None };
    let input = PrimitiveInput { source: 0, topology, vertex_count, indices: source_indices, restart, slots_per_vertex: 4 };
    let projection = joint_palette::partition(&[input], joints.len(), bevy::pbr::MAX_JOINTS, cancel, |_, index, slot| {
        let (joints, weights) = influence(index);
        Some((joints[slot], weights[slot]))
    })?;
    let morph = match mesh.try_morph_targets() {
        Ok(values) => Some(values.as_slice()),
        Err(bevy::mesh::MeshAccessError::NotFound) => None,
        Err(error) => return Err(error.to_string()),
    };
    if morph.is_some_and(|values| vertex_count == 0 || values.len() % vertex_count != 0) {
        return Err("形态目标与源顶点数量不一致".into());
    }
    let names = mesh.try_morph_target_names().map_err(|error| error.to_string())?;
    let mut result = Vec::new();
    result.try_reserve_exact(projection.draws.len()).map_err(|error| error.to_string())?;
    for draw in projection.draws {
        active(cancel)?;
        let topology = match draw.topology {
            Topology::Points => PrimitiveTopology::PointList,
            Topology::Lines => PrimitiveTopology::LineList,
            Topology::Triangles => PrimitiveTopology::TriangleList,
            _ => return Err("关节分组没有规范化基本元拓扑".into()),
        };
        let mut projected = Mesh::new(topology, mesh.asset_usage);
        projected.enable_raytracing = mesh.enable_raytracing;
        for (descriptor, values) in mesh.try_attributes().map_err(|error| error.to_string())? {
            if values.len() != vertex_count { return Err("源顶点属性长度不一致".into()); }
            if descriptor.id == Mesh::ATTRIBUTE_JOINT_INDEX.id { continue; }
            if descriptor.id == Mesh::ATTRIBUTE_JOINT_WEIGHT.id && draft.is_some() {
                let values = source_vertices_weights(&draw, draft.unwrap(), cancel)?;
                projected.insert_attribute(Mesh::ATTRIBUTE_JOINT_WEIGHT, values);
            } else {
                projected.insert_attribute(*descriptor, mesh_snapshot::gather(values, &draw.vertices, cancel)?);
            }
        }
        if draw.vertices.len().checked_mul(4) != Some(draw.local_joints.len()) {
            return Err("局部关节槽与源顶点数量不一致".into());
        }
        let mut local_joints = Vec::new();
        local_joints.try_reserve_exact(draw.vertices.len()).map_err(|error| error.to_string())?;
        for (index, slots) in draw.local_joints.chunks_exact(4).enumerate() {
            if index % 4096 == 0 { active(cancel)?; }
            local_joints.push([slots[0], slots[1], slots[2], slots[3]]);
        }
        projected.insert_attribute(Mesh::ATTRIBUTE_JOINT_INDEX, VertexAttributeValues::Uint16x4(local_joints));
        projected.insert_indices(Indices::U32(draw.indices));
        if let Some(source) = morph {
            let mut values: Vec<MorphAttributes> = Vec::new();
            let count = source.len() / vertex_count;
            values.try_reserve_exact(count.checked_mul(draw.vertices.len()).ok_or("形态目标长度溢出")?)
                .map_err(|error| error.to_string())?;
            for target in source.chunks_exact(vertex_count) {
                for (index, &vertex) in draw.vertices.iter().enumerate() {
                    if index % 4096 == 0 { active(cancel)?; }
                    values.push(*target.get(vertex as usize).ok_or("形态目标引用了不存在的源顶点")?);
                }
            }
            projected.set_morph_targets(values);
        }
        if let Some(names) = names { projected.set_morph_target_names(names.to_vec()); }
        let mut projected_joints = Vec::new();
        let mut projected_bindposes = Vec::new();
        projected_joints.try_reserve_exact(draw.joints.len()).map_err(|error| error.to_string())?;
        projected_bindposes.try_reserve_exact(draw.joints.len()).map_err(|error| error.to_string())?;
        for (position, &index) in draw.joints.iter().enumerate() {
            if position % 4096 == 0 { active(cancel)?; }
            projected_joints.push(*joints.get(index).ok_or("绘制组引用了不存在的源关节")?);
            projected_bindposes.push(*inverse_bindposes.get(index).ok_or("绘制组缺少对应逆绑定")?);
        }
        // 分组的骨骼序号与源不同；不能沿用源 SkinnedMeshBounds，调用方须使用无裁剪或重算的局部边界。
        result.push(Draw { mesh: projected, joints: projected_joints, inverse_bindposes: projected_bindposes,
            source_joints: draw.joints, source_vertices: draw.vertices, source_primitives: draw.primitives });
    }
    Ok(result)
}

fn active(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Acquire) { Err("关节绘制分组已取消".into()) } else { Ok(()) }
}

fn source_vertices_weights(draw: &joint_palette::PaletteDraw, draft: &[VertexWeights], cancel: &AtomicBool)
    -> Result<VertexAttributeValues, String> {
    let mut weights = Vec::new();
    weights.try_reserve_exact(draw.vertices.len()).map_err(|error| error.to_string())?;
    for (position, &index) in draw.vertices.iter().enumerate() {
        if position % 4096 == 0 { active(cancel)?; }
        weights.push(draft.get(index as usize).ok_or("草稿缺少源顶点权重")?.weights);
    }
    Ok(VertexAttributeValues::Float32x4(weights))
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::{asset::RenderAssetUsages, mesh::PrimitiveTopology, prelude::{Vec3, World}};

    #[test]
    fn copies_all_vertex_and_morph_data_with_source_identity_across_groups() {
        let count = 258;
        let positions = (0..count).map(|i| [i as f32, 0., 0.]).collect::<Vec<_>>();
        let colors = (0..count).map(|i| [i as f32 / count as f32, 0., 0., 1.]).collect::<Vec<_>>();
        let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default());
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions.clone());
        mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, colors.clone());
        mesh.insert_attribute(Mesh::ATTRIBUTE_JOINT_INDEX,
            VertexAttributeValues::Uint16x4((0..count).map(|i| [i as u16, 0, 0, 0]).collect()));
        mesh.insert_attribute(Mesh::ATTRIBUTE_JOINT_WEIGHT, vec![[1., 0., 0., 0.]; count]);
        mesh.insert_indices(Indices::U32((0..count as u32).collect()));
        let morph = (0..count * 2).map(|i| MorphAttributes {
            position: Vec3::new(i as f32, 0., 0.), ..Default::default()
        }).collect::<Vec<_>>();
        mesh.set_morph_targets(morph.clone());
        mesh.set_morph_target_names(vec!["张口".into(), "微笑".into()]);
        let mut world = World::new();
        let joints = (0..count).map(|_| world.spawn_empty().id()).collect::<Vec<_>>();
        let bindposes = (0..count).map(|i| Mat4::from_translation(Vec3::X * i as f32)).collect::<Vec<_>>();
        let draws = project(mesh, &joints, &bindposes, None, &AtomicBool::new(false)).unwrap();
        assert_eq!(draws.len(), 2);
        assert_eq!(draws.iter().map(|draw| draw.source_primitives.len()).sum::<usize>(), count / 3);
        for draw in draws {
            assert!(draw.source_joints.len() <= bevy::pbr::MAX_JOINTS);
            let VertexAttributeValues::Float32x3(actual_positions) = draw.mesh.attribute(Mesh::ATTRIBUTE_POSITION).unwrap() else { panic!() };
            let VertexAttributeValues::Float32x4(actual_colors) = draw.mesh.attribute(Mesh::ATTRIBUTE_COLOR).unwrap() else { panic!() };
            let VertexAttributeValues::Uint16x4(local) = draw.mesh.attribute(Mesh::ATTRIBUTE_JOINT_INDEX).unwrap() else { panic!() };
            let actual_morph = draw.mesh.try_morph_targets().unwrap();
            assert_eq!(draw.mesh.morph_target_names().unwrap(), ["张口", "微笑"]);
            for (slot, &source) in draw.source_vertices.iter().enumerate() {
                let source = source as usize;
                assert_eq!(actual_positions[slot], positions[source]);
                assert_eq!(actual_colors[slot], colors[source]);
                assert_eq!(draw.source_joints[local[slot][0] as usize], source);
                assert_eq!(draw.joints[local[slot][0] as usize], joints[source]);
                assert_eq!(draw.inverse_bindposes[local[slot][0] as usize], bindposes[source]);
                assert_eq!(actual_morph[slot], morph[source]);
                assert_eq!(actual_morph[draw.source_vertices.len() + slot], morph[count + source]);
            }
        }
    }

    #[test]
    fn wide_author_joint_is_mapped_to_a_valid_uniform_slot() {
        let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default());
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]]);
        mesh.insert_attribute(Mesh::ATTRIBUTE_JOINT_INDEX, VertexAttributeValues::Uint16x4(vec![[0; 4]; 3]));
        mesh.insert_attribute(Mesh::ATTRIBUTE_JOINT_WEIGHT, vec![[1., 0., 0., 0.]; 3]);
        let count = 70_001;
        let joints = vec![Entity::PLACEHOLDER; count];
        let mut bindposes = vec![Mat4::IDENTITY; count];
        bindposes[70_000] = Mat4::from_translation(Vec3::X);
        let draft = vec![VertexWeights { joints: [70_000, 0, 0, 0], weights: [1., 0., 0., 0.] }; 3];
        let draws = project(mesh, &joints, &bindposes, Some(&draft), &AtomicBool::new(false)).unwrap();
        assert_eq!(draws.len(), 1);
        assert_eq!(draws[0].source_joints, [70_000]);
        assert_eq!(draws[0].inverse_bindposes, [bindposes[70_000]]);
        let VertexAttributeValues::Uint16x4(local) = draws[0].mesh.attribute(Mesh::ATTRIBUTE_JOINT_INDEX).unwrap() else { panic!() };
        assert_eq!(local, &vec![[0; 4]; 3]);
    }

    #[test]
    fn cancelled_projection_does_not_publish_draws() {
        let mesh = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default());
        let cancel = AtomicBool::new(true);
        assert!(project(mesh, &[], &[], None, &cancel).err().unwrap().contains("取消"));
    }
}
