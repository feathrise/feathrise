//! 同拓扑的作者几何与实际蒙皮分片必须在一个候选中一起换代。

use super::{GlbStructure, active, index_field, json, list, metadata, object_at, push};
use super::super::{PrimitivePositionEdit, PrimitivePositionTransform, publish_node_mesh};
use std::{collections::{BTreeMap, HashSet}, sync::atomic::AtomicBool};

impl GlbStructure {
    /// 修改完整作者网格，并按已核验的原顶点映射重建全部物理片的普通属性和形态目标。
    /// 源文件、原骨架与旧节点始终保留到整组语义核验成功；调用方须提供当前后台任务的令牌。
    pub fn replace_partitioned_mesh_positions(
        &mut self, node: usize, expected_mesh: usize, edits: &[PrimitivePositionEdit<'_>],
        transforms: &[PrimitivePositionTransform<'_>], cancel: &AtomicBool,
    ) -> Result<bool, String> {
        active(cancel)?;
        let view = self.authoring_view(cancel)?;
        let author = view.parts().nodes.get(&node).ok_or("所选节点没有有效的作者分片")?;
        if author.mesh != expected_mesh { return Err("作者网格已换代，请重新开始编辑".into()); }
        Self::check_mesh_modifier_write(object_at(&self.json, "meshes", author.mesh)?)?;
        let entry_index = metadata::entries(&self.json)?.iter().position(|entry|
            index_field(entry, "node").ok() == Some(node)).ok_or("缺少作者分片来源")?;

        // 一次统计所有引用，不能对每个绘制片重新扫描整棵文件节点表。
        let mut references = BTreeMap::<usize, usize>::new();
        for (index, source) in list(&self.json, "nodes")?.iter().enumerate() {
            if index % 4096 == 0 { active(cancel)?; }
            if let Some(mesh) = source.get("mesh") {
                let mesh = super::index_value(mesh)?;
                *references.entry(mesh).or_default() += 1;
            }
        }
        let mut author_meshes = BTreeMap::<usize, usize>::new();
        for entry in metadata::entries(&self.json)? {
            active(cancel)?;
            *author_meshes.entry(index_field(entry, "mesh")?).or_default() += 1;
        }
        let mut output = None;
        let Some(mesh) = self.stage_mesh_positions(author.mesh, edits, Some(transforms), &mut output, Some(cancel))? else {
            return Ok(false);
        };
        let staged = output.as_mut().expect("作者几何变更已准备追加缓冲");
        // 一个作者组自身的引用不算共享；实际节点或其他作者组才要求 COW。
        let author_shared = references.contains_key(&author.mesh)
            || author_meshes.get(&author.mesh).copied().unwrap_or_default() > 1;
        let next_mesh = if author_shared {
            let index = list(&staged.draft, "meshes")?.len();
            push(&mut staged.draft, "meshes", mesh);
            index
        } else {
            staged.draft["meshes"][author.mesh] = mesh;
            author.mesh
        };
        staged.draft["extensions"][metadata::EXTENSION]["nodes"][entry_index]["mesh"] = json!(next_mesh);

        let mut changed_meshes = vec![next_mesh];
        let transforms = transforms.iter().map(|transform| (transform.primitive, transform)).collect::<BTreeMap<_, _>>();
        let mut inputs = BTreeMap::new();
        for edit in edits {
            active(cancel)?;
            let transform = transforms.get(&edit.primitive).ok_or("作者图元缺少手势变换")?;
            let mut affected = HashSet::new();
            affected.try_reserve(transform.affected.len()).map_err(|_| "无法分配作者手势索引")?;
            for (index, &vertex) in transform.affected.iter().enumerate() {
                if index % 4096 == 0 { active(cancel)?; }
                affected.insert(vertex);
            }
            let mirrored = transform.mirrored.iter().copied().collect::<HashSet<_>>();
            let weighted = transform.weighted.iter().copied().collect::<BTreeMap<_, _>>();
            inputs.insert(edit.primitive, (edit, *transform, affected, mirrored, weighted));
        }
        for (ordinal, part) in author.parts.iter().enumerate() {
            active(cancel)?;
            let Some((edit, transform, affected, mirrored, weighted)) = inputs.get(&part.primitive) else { continue; };
            let (before, indices) = self.primitive_geometry_for_mesh_inner(part.mesh, 0, Some(cancel))?;
            let mut positions = Vec::new();
            positions.try_reserve_exact(before.len()).map_err(|_| "无法分配分片位置")?;
            let mut local_affected = Vec::new();
            let mut local_mirrored = Vec::new();
            let mut local_weighted = Vec::new();
            local_affected.try_reserve(before.len().min(affected.len())).map_err(|_| "无法分配分片手势索引")?;
            for (local, original) in before.iter().enumerate() {
                if local % 4096 == 0 { active(cancel)?; }
                let vertex = part.author_vertex(local).ok_or("分片顶点映射已损坏")?;
                let vertex_index = vertex as usize;
                if edit.expected_positions.get(vertex_index).is_none_or(|expected|
                    expected.to_array().map(f32::to_bits) != original.to_array().map(f32::to_bits)) {
                    return Err("分片顶点与作者来源已不一致".into());
                }
                positions.push(*edit.positions.get(vertex_index).ok_or("作者顶点位置已变化")?);
                if affected.contains(&vertex) {
                    local_affected.push(u32::try_from(local).map_err(|_| "分片顶点索引溢出")?);
                } else if mirrored.contains(&vertex) {
                    local_mirrored.push(u32::try_from(local).map_err(|_| "分片顶点索引溢出")?);
                } else if let Some(&matrix) = weighted.get(&vertex) {
                    local_weighted.push((u32::try_from(local).map_err(|_| "分片顶点索引溢出")?, matrix));
                }
            }
            let local_edit = PrimitivePositionEdit { primitive: 0, expected_positions: &before,
                expected_indices: &indices, positions: &positions };
            let local_transform = PrimitivePositionTransform { primitive: 0,
                local_linear: transform.local_linear, affected: &local_affected, mirrored: &local_mirrored, weighted: &local_weighted };
            let Some(mesh) = self.stage_mesh_positions(part.mesh, &[local_edit], Some(&[local_transform]),
                &mut output, Some(cancel))? else { continue; };
            let shared = references.get(&part.mesh).copied().unwrap_or_default() > 1
                || author_meshes.contains_key(&part.mesh);
            let draft = &mut output.as_mut().expect("作者几何已准备追加缓冲").draft;
            publish_node_mesh(draft, part.node, part.mesh, mesh, shared)?;
            let physical = index_field(object_at(draft, "nodes", part.node)?, "mesh")?;
            changed_meshes.push(physical);
            draft["extensions"][metadata::EXTENSION]["nodes"][entry_index]["parts"][ordinal]["mesh"] = json!(physical);
        }
        active(cancel)?;
        let output = output.expect("作者几何已准备追加缓冲");
        let mut staged = self.clone();
        staged.adopt_positions(output.draft, output.output, node, &changed_meshes, Some(cancel))?;
        let entry = metadata::entries(&staged.json)?.get(entry_index).ok_or("作者分片来源已丢失")?.clone();
        let fingerprint = metadata::fingerprint(&staged, &entry, cancel)?;
        staged.json["extensions"][metadata::EXTENSION]["nodes"][entry_index]["fingerprint"] = json!(fingerprint);
        let verified = staged.authoring_view(cancel)?;
        for root in view.parts().nodes.keys() {
            active(cancel)?;
            if !verified.parts().nodes.contains_key(root) {
                return Err("更新后的作者分片无法保持完整来源；原草稿未改变".into());
            }
        }
        active(cancel)?;
        drop(verified);
        drop(view);
        // 所有物理片和作者映射已共同核验。只续接原来有效的场景摘要，避免旁边的内置网格丢失配方。
        if let Some((marker, hash)) = self.native_scene_hash(&staged, node)? {
            staged.set_node_extra(marker, "feathrise_geometry_hash", Some(hash))?;
        }
        *self = staged;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::{GlbSkinPart, GlbSkinPartition, GlbWideWeights, tests::skin_partition_fixture,
        writer::{append_accessor, cancel_on_geometry_write, take_source_copy_bytes}};
    use bevy::prelude::{Mat3, Vec3};
    use std::sync::atomic::AtomicBool;

    fn with_shared_author_mesh() -> GlbStructure {
        let mut structure = GlbStructure::from_bytes(&skin_partition_fixture::partitioned().unwrap()).unwrap();
        // 普通节点和作者分组共享原 mesh/skin；两者不能被同一笔编辑同时改写。
        let shared = list(&structure.json, "nodes").unwrap().len();
        structure.json["nodes"].as_array_mut().unwrap().push(json!({"name":"独立共享节点","mesh":0,"skin":0}));
        structure.json["scenes"][0]["nodes"].as_array_mut().unwrap().push(json!(shared));
        structure
    }

    fn translate_first(structure: &mut GlbStructure, cancel: &AtomicBool) -> Result<bool, String> {
        let view = structure.authoring_view(&AtomicBool::new(false))?;
        let mesh = view.node(0)?.and_then(|node| node.mesh).ok_or("缺少作者网格")?;
        let (old, indices) = view.primitive_geometry(0, 0)?;
        drop(view);
        let mut next = old.clone();
        next[0] += Vec3::Z * 0.25;
        let edit = PrimitivePositionEdit { primitive: 0, expected_positions: &old,
            expected_indices: &indices, positions: &next };
        let transform = PrimitivePositionTransform { primitive: 0, local_linear: Mat3::IDENTITY, affected: &[0], mirrored: &[], weighted: &[] };
        structure.replace_partitioned_mesh_positions(0, mesh, &[edit], &[transform], cancel)
    }

    fn direction_attribute(structure: &GlbStructure, mesh: usize, name: &str) -> Vec<Vec<f32>> {
        let primitive = &structure.json["meshes"][mesh]["primitives"][0];
        let accessor = index_field(&primitive["attributes"], name).unwrap();
        let source = structure.read_vertex_accessor(accessor).unwrap();
        (0..source.count).map(|vertex| {
            let element = source.element(vertex).unwrap();
            (0..source.dimensions).map(|component| source.component(element, component).unwrap() as f32).collect()
        }).collect()
    }

    #[test]
    fn shared_author_vertex_is_reprojected_to_every_piece_and_reopens() {
        let mut structure = with_shared_author_mesh();
        let cancel = AtomicBool::new(false);
        let shared = list(&structure.json, "nodes").unwrap().len() - 1;
        let shared_before = structure.primitive_geometry(shared, 0).unwrap();
        let original = structure.authoring_view(&cancel).unwrap();
        let weights = original.parts().nodes[&0].weights[&0].bytes.to_vec();
        let nodes = original.parts().nodes[&0].parts.iter().map(|part| part.node).collect::<Vec<_>>();
        let positions = original.primitive_geometry(0, 0).unwrap().0;
        drop(original);
        take_source_copy_bytes();
        assert!(translate_first(&mut structure, &cancel).unwrap());
        assert_eq!(take_source_copy_bytes(), 0, "作者和所有物理片必须共享未改动的源 BIN");
        let reopened = GlbStructure::from_bytes(&structure.encode().unwrap()).unwrap();
        assert_eq!(reopened.primitive_geometry(shared, 0).unwrap(), shared_before);
        let view = reopened.authoring_view(&cancel).unwrap();
        assert!(view.parts().fallback_reason.is_none());
        let (author_positions, _) = view.primitive_geometry(0, 0).unwrap();
        assert_eq!(author_positions[0], positions[0] + Vec3::Z * 0.25);
        assert_eq!(view.parts().nodes[&0].weights[&0].bytes, weights);
        assert_eq!(view.parts().nodes[&0].parts.iter().map(|part| part.node).collect::<Vec<_>>(), nodes);
        for part in &view.parts().nodes[&0].parts {
            let (physical, _) = reopened.primitive_geometry(part.node, 0).unwrap();
            for (local, position) in physical.iter().enumerate() {
                assert_eq!(*position, author_positions[part.author_vertex(local).unwrap() as usize]);
            }
        }
        assert_ne!(view.node(0).unwrap().unwrap().mesh, reopened.node(shared).unwrap().mesh,
            "共享作者 mesh 首次编辑必须写时复制");
    }

    #[test]
    fn repeated_author_edits_share_mesh_part_nodes_and_attribute_slots() {
        let mut structure = with_shared_author_mesh();
        let cancel = AtomicBool::new(false);
        let mut records = Vec::new();
        for _ in 0..3 {
            assert!(translate_first(&mut structure, &cancel).unwrap());
            let view = structure.authoring_view(&cancel).unwrap();
            let group = &view.parts().nodes[&0];
            records.push((group.mesh, group.parts.iter().map(|part| (part.node, part.mesh)).collect::<Vec<_>>(),
                structure.binary_len(), list(&structure.json, "accessors").unwrap().len()));
        }
        assert!(records.windows(2).all(|pair| pair[0].0 == pair[1].0 && pair[0].1 == pair[1].1),
            "已隔离的作者 mesh 和绘制片必须复用身份");
        assert!(records.windows(2).all(|pair| pair[0].2 == pair[1].2 && pair[0].3 == pair[1].3),
            "同一作者和分片的连续移动应复用草稿属性");
        let reopened = GlbStructure::from_bytes(&structure.encode().unwrap()).unwrap();
        assert_eq!(reopened.authoring_view(&cancel).unwrap().primitive_geometry(0, 0).unwrap().0[0].z, 0.75);
    }

    #[test]
    fn cancelled_position_transaction_does_not_change_source() {
        let mut structure = with_shared_author_mesh();
        let before = structure.encode().unwrap();
        let cancel = AtomicBool::new(true);
        assert!(translate_first(&mut structure, &cancel).is_err());
        assert_eq!(structure.encode().unwrap(), before);
    }

    #[test]
    fn cancelling_during_geometry_write_discards_the_entire_candidate() {
        let mut structure = with_shared_author_mesh();
        let before = structure.encode().unwrap();
        let cancel = std::sync::Arc::new(AtomicBool::new(false));
        cancel_on_geometry_write(cancel.clone());
        let error = translate_first(&mut structure, &cancel).unwrap_err();
        assert!(error.contains("取消"));
        assert!(cancel.load(std::sync::atomic::Ordering::Acquire));
        assert_eq!(structure.encode().unwrap(), before, "写入途中取消不能保留作者或任何物理片的半份结果");
    }

    #[test]
    fn rotation_reprojects_nonzero_default_morph_and_directions_to_each_piece() {
        let mut structure = GlbStructure::from_bytes(&skin_partition_fixture::original()).unwrap();
        let mut draft = structure.json.clone();
        let mut output = structure.append_output().unwrap();
        let normal = append_accessor(&mut draft, &mut output.bytes, &[1.0, 0.0, 0.0].repeat(4), 3, false).unwrap();
        let tangent = append_accessor(&mut draft, &mut output.bytes, &[0.0, 1.0, 0.0, 1.0].repeat(4), 4, false).unwrap();
        draft["meshes"][0]["primitives"][0]["attributes"]["NORMAL"] = json!(normal);
        draft["meshes"][0]["primitives"][0]["attributes"]["TANGENT"] = json!(tangent);
        structure.adopt_output(draft, output).unwrap();
        structure.append_position_morph(0, 0, &[0, 1, 2, 3], Vec3::Y * 0.25).unwrap();
        structure.json["meshes"][0]["weights"][0] = json!(0.5);
        let mut rows = Vec::new();
        for _ in 0..4 {
            for joint in [0_u32; 4] { rows.extend(joint.to_le_bytes()); }
            for weight in [1.0_f32, 0.0, 0.0, 0.0] { rows.extend(weight.to_le_bytes()); }
        }
        let weights = [GlbWideWeights { primitive: 0, count: 4, influence_sets: 1, bytes: &rows }];
        let local = [0_u16; 12];
        let parts = [
            GlbSkinPart { primitive: 0, mode: 4, vertices: &[0, 1, 2], indices: &[0, 1, 2],
                elements: &[0], joints: &[0, 1], local_joints: &local },
            GlbSkinPart { primitive: 0, mode: 4, vertices: &[0, 2, 3], indices: &[0, 1, 2],
                elements: &[1], joints: &[0, 1], local_joints: &local },
        ];
        let partition = GlbSkinPartition { node: 0, mesh: 0, skin: 0,
            inverse_bindposes: &[bevy::prelude::Mat4::IDENTITY; 2], weights: &weights, parts: &parts };
        let cancel = AtomicBool::new(false);
        structure.replace_partitioned_skin_weights(&[partition], &cancel).unwrap();
        let view = structure.authoring_view(&cancel).unwrap();
        let (before, indices) = view.primitive_geometry(0, 0).unwrap();
        let author_mesh = view.node(0).unwrap().unwrap().mesh.unwrap();
        drop(view);
        let edit = PrimitivePositionEdit { primitive: 0, expected_positions: &before,
            expected_indices: &indices, positions: &before };
        let transform = PrimitivePositionTransform { primitive: 0,
            local_linear: Mat3::from_rotation_z(std::f32::consts::FRAC_PI_2), affected: &[0], mirrored: &[], weighted: &[] };
        assert!(structure.replace_partitioned_mesh_positions(0, author_mesh, &[edit], &[transform], &cancel).unwrap());
        let reopened = GlbStructure::from_bytes(&structure.encode().unwrap()).unwrap();
        let view = reopened.authoring_view(&cancel).unwrap();
        let author = &view.parts().nodes[&0];
        let offsets = reopened.primitive_morph_offsets(author.mesh, 0, &[0.5], &cancel).unwrap().unwrap();
        assert!((offsets[0] - Vec3::NEG_X * 0.125).length() < 1e-6);
        let normals = direction_attribute(&reopened, author.mesh, "NORMAL");
        let tangents = direction_attribute(&reopened, author.mesh, "TANGENT");
        assert!((Vec3::from_slice(&normals[0]) - Vec3::Y).length() < 1e-6);
        assert!((Vec3::from_slice(&tangents[0]) - Vec3::NEG_X).length() < 1e-6);
        assert_eq!(tangents[0][3], 1.0);
        for vertex in 1..normals.len() {
            assert_eq!(normals[vertex], [1.0, 0.0, 0.0], "未选顶点法线不能改变");
            assert_eq!(tangents[vertex], [0.0, 1.0, 0.0, 1.0], "未选顶点切线不能改变");
        }
        for part in &author.parts {
            let actual = reopened.primitive_morph_offsets(part.mesh, 0, &[0.5], &cancel).unwrap().unwrap();
            let physical_normals = direction_attribute(&reopened, part.mesh, "NORMAL");
            let physical_tangents = direction_attribute(&reopened, part.mesh, "TANGENT");
            for (local, offset) in actual.iter().enumerate() {
                let vertex = part.author_vertex(local).unwrap() as usize;
                assert_eq!(*offset, offsets[vertex]);
                assert_eq!(physical_normals[local], normals[vertex]);
                assert_eq!(physical_tangents[local], tangents[vertex]);
            }
        }
        assert_eq!(reopened.default_morph_weights(0, author.mesh).unwrap(), [0.5]);
    }
}
