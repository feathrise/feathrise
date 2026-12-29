//! 冻结图元的位置形态目标，供建模和权重工具共用同一份解码与坐标计算。

use super::{GlbStructure, accessor::check_cancel, index_field, list, object_at};
use crate::data::morph::{morph_target_count, read_weights};
use bevy::prelude::{Mat4, Vec3};
use serde_json::Value;
use std::sync::atomic::AtomicBool;

impl GlbStructure {
    /// 按冻结权重将局部 POSITION 与目标位移相加，再应用调用方指定的实例矩阵。
    /// 此方法只供后台使用：按顶点和目标分块检查取消，不在帧内复制或展开整个模型。
    pub fn transform_position_morphs(
        points: impl ExactSizeIterator<Item = Vec3>,
        targets: &[Option<Vec<[f32; 3]>>],
        weights: Option<&[f32]>,
        world: Mat4,
        cancel: &AtomicBool,
    ) -> Result<Vec<Vec3>, String> {
        check_cancel(Some(cancel))?;
        let vertices = points.len();
        if !world.is_finite() || weights.is_some_and(|weights| weights.len() != targets.len())
        { return Err("形态顶点、权重或实例变换无效".into()); }
        let mut active = Vec::new();
        if let Some(weights) = weights {
            active.try_reserve(targets.len()).map_err(|_| "无法准备形态权重")?;
            for (index, (target, &weight)) in targets.iter().zip(weights).enumerate() {
                if index % 256 == 0 { check_cancel(Some(cancel))?; }
                if !weight.is_finite() { return Err("形态权重包含非有限值".into()); }
                if let Some(target) = target.as_deref().filter(|_| weight != 0.0) {
                    if target.len() != vertices { return Err("形态目标顶点数量不匹配".into()); }
                    active.push((target, weight));
                }
            }
        }
        let mut output = Vec::new();
        output.try_reserve_exact(vertices).map_err(|_| "无法分配形态顶点")?;
        for (index, mut point) in points.enumerate() {
            if index % 2048 == 0 { check_cancel(Some(cancel))?; }
            for (slot, &(target, weight)) in active.iter().enumerate() {
                if slot != 0 && slot % 256 == 0 { check_cancel(Some(cancel))?; }
                point += Vec3::from_array(target[index]) * weight;
            }
            let point = world.transform_point3(point);
            if !point.is_finite() { return Err("形态顶点包含非有限值".into()); }
            output.push(point);
        }
        check_cancel(Some(cancel))?;
        Ok(output)
    }

    /// 节点权重覆盖网格权重；都缺失时按 glTF 规则提供等长零权重。
    pub fn default_morph_weights(&self, node: usize, mesh: usize) -> Result<Vec<f32>, String> {
        let node = object_at(&self.json, "nodes", node)?;
        let mesh = object_at(&self.json, "meshes", mesh)?;
        let count = morph_target_count(mesh).ok_or("网格图元的形态目标数量不一致")?;
        match node.get("weights").or_else(|| mesh.get("weights")) {
            Some(weights) => read_weights(weights, count).map(|weights| weights.to_vec())
                .ok_or_else(|| "节点默认形态权重的数量或数值无效".into()),
            None => {
                let mut weights = Vec::new();
                weights.try_reserve_exact(count).map_err(|_| "无法分配默认形态权重")?;
                weights.resize(count, 0.0);
                Ok(weights)
            }
        }
    }

    /// 复用顶点访问器的稀疏、交错和冻结外链读取，不能按外部当前文件重新解析。
    pub fn primitive_position_morphs(
        &self, mesh: usize, primitive: usize, cancel: &AtomicBool,
    ) -> Result<Vec<Option<Vec<[f32; 3]>>>, String> {
        check_cancel(Some(cancel))?;
        let mesh = object_at(&self.json, "meshes", mesh)?;
        let primitive = object_at(mesh, "primitives", primitive)?;
        let vertices = self.morph_vertex_count(primitive)?;
        let inputs = list(primitive, "targets")?;
        let mut targets = Vec::new();
        targets.try_reserve_exact(inputs.len()).map_err(|_| "无法准备形态目标")?;
        for (index, target) in inputs.iter().enumerate() {
            if index % 256 == 0 { check_cancel(Some(cancel))?; }
            targets.push(self.read_position_morph(target, vertices, cancel)?);
        }
        Ok(targets)
    }

    /// 建模只需要静置权重的合并位移，逐目标读取后立即释放，不同时展开全部形态。
    pub fn primitive_default_morph_offsets(
        &self, node: usize, mesh: usize, primitive: usize, cancel: &AtomicBool,
    ) -> Result<Option<Vec<Vec3>>, String> {
        let weights = self.default_morph_weights(node, mesh)?;
        self.primitive_morph_offsets(mesh, primitive, &weights, cancel)
    }

    /// 调用方可在多个图元间复用已经冻结的节点默认权重。
    pub fn primitive_morph_offsets(
        &self, mesh: usize, primitive: usize, weights: &[f32], cancel: &AtomicBool,
    ) -> Result<Option<Vec<Vec3>>, String> {
        check_cancel(Some(cancel))?;
        let primitive = object_at(object_at(&self.json, "meshes", mesh)?, "primitives", primitive)?;
        let targets = list(primitive, "targets")?;
        if weights.len() != targets.len() || weights.iter().any(|weight| !weight.is_finite())
            || targets.iter().any(|target| !target.is_object()) {
            return Err("形态目标与默认权重不匹配".into());
        }
        if !targets.iter().zip(weights).any(|(target, &weight)| weight != 0.0 && target.get("POSITION").is_some()) {
            return Ok(None);
        }
        let vertices = self.morph_vertex_count(primitive)?;
        let mut offsets = Vec::new();
        offsets.try_reserve_exact(vertices).map_err(|_| "无法分配静置形态位移")?;
        while offsets.len() < vertices {
            check_cancel(Some(cancel))?;
            offsets.resize(offsets.len().saturating_add(2048).min(vertices), Vec3::ZERO);
        }
        for (index, (target, &weight)) in targets.iter().zip(weights).enumerate() {
            if index % 256 == 0 { check_cancel(Some(cancel))?; }
            if weight == 0.0 { continue; }
            let Some(values) = self.read_position_morph(target, vertices, cancel)? else { continue; };
            for (index, (offset, value)) in offsets.iter_mut().zip(values).enumerate() {
                if index % 2048 == 0 { check_cancel(Some(cancel))?; }
                *offset += Vec3::from_array(value) * weight;
                if !offset.is_finite() { return Err("静置形态位移包含非有限值".into()); }
            }
        }
        Ok(offsets.iter().any(|offset| *offset != Vec3::ZERO).then_some(offsets))
    }

    fn morph_vertex_count(&self, primitive: &Value) -> Result<usize, String> {
        let position = index_field(&primitive["attributes"], "POSITION")?;
        index_field(object_at(&self.json, "accessors", position)?, "count")
    }

    fn read_position_morph(&self, target: &Value, vertices: usize, cancel: &AtomicBool)
        -> Result<Option<Vec<[f32; 3]>>, String> {
        if !target.is_object() { return Err("形态目标不是对象".into()); }
        let Some(_) = target.get("POSITION") else { return Ok(None); };
        let source = self.read_vertex_accessor_cancellable(index_field(target, "POSITION")?, cancel)?;
        if source.component_type != 5126 || source.dimensions != 3 || source.count != vertices {
            return Err("形态位置的格式或顶点数量无效".into());
        }
        let mut values = Vec::new();
        values.try_reserve_exact(vertices).map_err(|_| "无法读取形态顶点")?;
        for index in 0..vertices {
            if index % 2048 == 0 { check_cancel(Some(cancel))?; }
            let element = source.element(index)?;
            values.push([
                source.component(element, 0)? as f32,
                source.component(element, 1)? as f32,
                source.component(element, 2)? as f32,
            ]);
        }
        Ok(Some(values))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering;

    #[test]
    fn frozen_defaults_and_position_targets_share_one_accessor_path() {
        let mut glb = super::super::position::tests::fixture();
        glb.json["nodes"][1]["weights"] = serde_json::json!([0.5]);
        let cancel = AtomicBool::new(false);
        let morphs = glb.primitive_position_morphs(0, 0, &cancel).unwrap();
        let (points, _) = glb.primitive_geometry(0, 0).unwrap();
        let mesh_default = glb.default_morph_weights(0, 0).unwrap();
        let node_default = glb.default_morph_weights(1, 0).unwrap();
        assert_eq!(mesh_default, [0.25]);
        assert_eq!(node_default, [0.5]);
        let zero = GlbStructure::transform_position_morphs(points.iter().copied(), &morphs, Some(&[0.0]), Mat4::IDENTITY, &cancel).unwrap();
        assert_eq!(zero, points);
        let result = GlbStructure::transform_position_morphs(points.iter().copied(), &morphs, Some(&node_default), Mat4::IDENTITY, &cancel).unwrap();
        let offsets = glb.primitive_default_morph_offsets(1, 0, 0, &cancel).unwrap().unwrap();
        for (after, before) in result.iter().zip(&points) {
            assert!(after.abs_diff_eq(*before + Vec3::new(0.05, 0.0, 0.0), 1e-6));
        }
        for offset in offsets { assert!(offset.abs_diff_eq(Vec3::X * 0.05, 1e-6)); }
        assert!(GlbStructure::transform_position_morphs(points.iter().copied(), &morphs, Some(&[]), Mat4::IDENTITY, &cancel).is_err());
        cancel.store(true, Ordering::Release);
        assert!(glb.primitive_position_morphs(0, 0, &cancel).is_err());
        assert!(GlbStructure::transform_position_morphs(points.iter().copied(), &morphs, Some(&node_default), Mat4::IDENTITY, &cancel).is_err());
    }

    #[test]
    fn non_position_target_keeps_slot_without_moving_geometry() {
        let mut glb = super::super::position::tests::fixture();
        glb.json["meshes"][0]["primitives"][0]["targets"][0] = serde_json::json!({"NORMAL": 1});
        let cancel = AtomicBool::new(false);
        let morphs = glb.primitive_position_morphs(0, 0, &cancel).unwrap();
        assert!(!morphs.iter().any(Option::is_some));
        assert!(glb.primitive_default_morph_offsets(0, 0, 0, &cancel).unwrap().is_none());
        let result = GlbStructure::transform_position_morphs(std::iter::repeat_n(Vec3::ZERO, 4), &morphs,
            Some(&[0.5]), Mat4::IDENTITY, &cancel).unwrap();
        assert_eq!(result, vec![Vec3::ZERO; 4]);
    }

    #[test]
    fn sparse_position_target_uses_zeroes_for_unlisted_vertices() {
        use serde_json::json;

        let mut glb = super::super::position::tests::fixture();
        let mut binary = glb.binary.to_vec();
        let index_offset = binary.len();
        binary.push(2);
        binary.resize(binary.len().next_multiple_of(4), 0);
        let value_offset = binary.len();
        for value in [2.0_f32, -1.0, 0.5] { binary.extend(value.to_le_bytes()); }
        let views = glb.json["bufferViews"].as_array_mut().unwrap();
        let index_view = views.len();
        views.push(json!({"buffer": 0, "byteOffset": index_offset, "byteLength": 1}));
        let value_view = views.len();
        views.push(json!({"buffer": 0, "byteOffset": value_offset, "byteLength": 12}));
        glb.json["accessors"][7] = json!({"componentType": 5126, "count": 4, "type": "VEC3",
            "sparse": {"count": 1, "indices": {"bufferView": index_view, "componentType": 5121},
                "values": {"bufferView": value_view}}});
        glb.json["buffers"][0]["byteLength"] = json!(binary.len());
        glb.binary = binary.into();
        let glb = GlbStructure::from_bytes(&glb.encode().unwrap()).unwrap();
        let cancel = AtomicBool::new(false);
        let targets = glb.primitive_position_morphs(0, 0, &cancel).unwrap();
        let offsets = GlbStructure::transform_position_morphs(std::iter::repeat_n(Vec3::ZERO, 4), &targets,
            Some(&[0.5]), Mat4::IDENTITY, &cancel).unwrap();
        assert_eq!(offsets, [Vec3::ZERO, Vec3::ZERO, Vec3::new(1.0, -0.5, 0.25), Vec3::ZERO]);
    }

    #[test]
    fn saved_position_and_morph_follow_the_same_affine_transform() {
        use super::super::position::{PrimitivePositionEdit, PrimitivePositionTransform};
        use bevy::prelude::{Mat3, Quat};

        let cancel = AtomicBool::new(false);
        let origin = Vec3::new(0.3, -0.7, 0.5);
        let translation = Vec3::new(0.2, 0.4, -0.1);
        for linear in [Mat3::IDENTITY, Mat3::from_quat(Quat::from_rotation_z(0.6)),
            Mat3::from_diagonal(Vec3::new(1.4, 0.7, 1.2))] {
            let mut glb = super::super::position::tests::fixture();
            let (before, indices) = glb.primitive_geometry(0, 0).unwrap();
            let weights = glb.default_morph_weights(0, 0).unwrap();
            let morphs = glb.primitive_position_morphs(0, 0, &cancel).unwrap();
            let displayed = GlbStructure::transform_position_morphs(before.iter().copied(), &morphs,
                Some(&weights), Mat4::IDENTITY, &cancel).unwrap();
            let mut after = before.clone();
            after[0] = origin + linear * (before[0] - origin) + translation;
            let edit = PrimitivePositionEdit { primitive: 0, expected_positions: &before,
                expected_indices: &indices, positions: &after };
            let transform = PrimitivePositionTransform { primitive: 0, local_linear: linear, affected: &[0], mirrored: &[], weighted: &[] };
            assert!(glb.replace_mesh_positions_transformed(0, 0, &[edit], &[transform]).unwrap());
            let saved = GlbStructure::from_bytes(&glb.encode().unwrap()).unwrap();
            let mesh = saved.node(0).unwrap().mesh.unwrap();
            let (positions, _) = saved.primitive_geometry(0, 0).unwrap();
            let next_targets = saved.primitive_position_morphs(mesh, 0, &cancel).unwrap();
            let actual = GlbStructure::transform_position_morphs(positions.iter().copied(), &next_targets,
                Some(&saved.default_morph_weights(0, mesh).unwrap()), Mat4::IDENTITY, &cancel).unwrap();
            assert!(actual[0].abs_diff_eq(origin + linear * (displayed[0] - origin) + translation, 1e-5));
            assert_eq!(&actual[1..], &displayed[1..]);
            assert_eq!(saved.node(1).unwrap().mesh, Some(0), "另一节点继续引用原网格");
        }
    }
}
