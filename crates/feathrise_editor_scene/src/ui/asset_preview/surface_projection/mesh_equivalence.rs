//! 有界比较当前显示图元与同一加载器生成的冻结来源；不复制顶点或索引。

use bevy::{mesh::{Indices, MeshAccessError, MeshVertexBufferLayouts, morph::MorphAttributes,
    skinning::JointAabb}, prelude::*};

pub(crate) use feathrise_scene_core::mesh_asset_versions::MeshVersions;

pub(crate) const DYNAMIC_MESH_GUIDANCE: &str =
    "场景内暂不支持编辑蒙皮或形态网格。请在模型工作台打开源 GLB。";

/// 比较期间只要任一 Mesh 资产可能变化，整份证明就必须重新开始。
pub(crate) struct MeshEquivalence {
    versions: MeshVersions,
    attribute: usize,
    offset: usize,
    attributes: usize,
    phase: Phase,
}

#[derive(Clone, Copy)]
enum Phase { Attributes, Indices, Morph, Names(usize), SkinBounds, SkinJoints, Done }

impl MeshEquivalence {
    /// 静态场景实例还需要排除当前未验证的动态绑定。
    pub(crate) fn begin(a: &Mesh, b: &Mesh, versions: MeshVersions, max_vertex_attributes: usize) -> Result<Self, String> {
        // 场景实例的画面证明还要求关节、逆绑定与当前姿态；完整内容比较不代替该门禁。
        for mesh in [a, b] {
            if mesh.contains_attribute(Mesh::ATTRIBUTE_JOINT_INDEX)
                || mesh.contains_attribute(Mesh::ATTRIBUTE_JOINT_WEIGHT)
                || mesh.skinned_mesh_bounds().is_some() {
                return Err(DYNAMIC_MESH_GUIDANCE.into());
            }
            match mesh.try_morph_targets() {
                Err(MeshAccessError::NotFound) => {},
                Ok(_) => return Err(DYNAMIC_MESH_GUIDANCE.into()),
                Err(_) => return Err("网格形态数据无法读取".into()),
            }
        }
        Self::begin_content(a, b, versions, max_vertex_attributes)
    }

    /// 完整网格内容同版不等于实例姿态同版；调用方仍须核对实际骨架及可见表面归属。
    pub(crate) fn begin_content(a: &Mesh, b: &Mesh, versions: MeshVersions, max_vertex_attributes: usize) -> Result<Self, String> {
        let left = a.try_attributes().map_err(|_| "显示网格无法读取顶点属性")?;
        let right = b.try_attributes().map_err(|_| "来源网格无法读取顶点属性")?;
        let (attributes, upper) = left.size_hint();
        let (other, other_upper) = right.size_hint();
        if upper != Some(attributes) || other_upper != Some(other) || attributes != other {
            return Err("显示网格的属性数量与来源不同".into());
        }
        // PBR 位置输入需要一个可用槽。其余存储属性是否进入 shader 由渲染管线选择，
        // 不能用输入槽数截断或拒绝来源比较，未绑定的自定义属性仍须逐字节核对。
        if max_vertex_attributes == 0 && a.contains_attribute(Mesh::ATTRIBUTE_POSITION) {
            return Err("当前图形设备没有可用的顶点位置输入槽".into());
        }
        // 布局包含属性 ID、类型和压缩标记；同字节但压缩方式不同仍会产生不同画面。
        let mut layouts = MeshVertexBufferLayouts::default();
        if a.get_mesh_vertex_buffer_layout(&mut layouts) != b.get_mesh_vertex_buffer_layout(&mut layouts)
            || a.primitive_topology() != b.primitive_topology()
            || a.asset_usage != b.asset_usage || a.enable_raytracing != b.enable_raytracing
            || a.final_aabb != b.final_aabb || a.final_uv_ranges != b.final_uv_ranges {
            return Err("显示网格的布局或渲染参数与来源不同".into());
        }
        Ok(Self { versions, attribute: 0, offset: 0, attributes, phase: Phase::Attributes })
    }

    /// 每次最多比较 budget 字节；持有资产借用仅限当前帧，版本变化会失败关闭。
    pub(crate) fn advance(&mut self, a: &Mesh, b: &Mesh, versions: MeshVersions, budget: usize) -> Result<bool, String> {
        let mut remaining = budget.max(4);
        self.advance_budgeted(a, b, versions, &mut remaining)
    }

    /// 多图元共享同一帧的比较预算，不能为每个图元各发放一份完整字节预算。
    pub(crate) fn advance_budgeted(&mut self, a: &Mesh, b: &Mesh, versions: MeshVersions, remaining: &mut usize) -> Result<bool, String> {
        if self.versions != versions { return Err("网格资产在比较期间发生变化".into()); }
        while *remaining > 0 {
            match self.phase {
                Phase::Attributes => {
                    if self.attribute == self.attributes { self.phase = Phase::Indices; continue; }
                    let (a_meta, a_values) = a.try_attributes().map_err(|_| "显示网格属性已失效")?
                        .nth(self.attribute).ok_or("显示网格属性已变化")?;
                    let (b_meta, b_values) = b.try_attributes().map_err(|_| "来源网格属性已失效")?
                        .nth(self.attribute).ok_or("来源网格属性已变化")?;
                    let (left, right) = (a_values.get_bytes(), b_values.get_bytes());
                    if a_meta != b_meta || left.len() != right.len() { return Err("网格属性与来源不同".into()); }
                    let end = self.offset.saturating_add(*remaining).min(left.len());
                    if left[self.offset..end] != right[self.offset..end] { return Err("网格顶点与来源不同".into()); }
                    *remaining -= (end - self.offset).max(1); // 空属性也消耗本帧预算。
                    self.offset = end;
                    if self.offset == left.len() { self.attribute += 1; self.offset = 0; }
                }
                Phase::Indices => {
                    let (left, right) = (a.try_indices_option().map_err(|_| "显示网格索引无法读取")?,
                        b.try_indices_option().map_err(|_| "来源网格索引无法读取")?);
                    macro_rules! indices {
                        ($left:expr, $right:expr, $size:expr) => {{
                            let (left, right) = ($left, $right);
                            if left.len() != right.len() { return Err("网格索引数量与来源不同".into()); }
                            let end = self.offset.saturating_add(*remaining / $size).min(left.len());
                            if left[self.offset..end] != right[self.offset..end] { return Err("网格索引与来源不同".into()); }
                            *remaining -= (end - self.offset) * $size;
                            self.offset = end;
                            end == left.len()
                        }};
                    }
                    let done = match (left, right) {
                        (None, None) => true,
                        (Some(Indices::U16(left)), Some(Indices::U16(right))) => indices!(left, right, 2),
                        (Some(Indices::U32(left)), Some(Indices::U32(right))) => indices!(left, right, 4),
                        _ => return Err("网格索引格式与来源不同".into()),
                    };
                    if !done { return Ok(false); }
                    self.offset = 0;
                    self.phase = Phase::Morph;
                }
                Phase::Morph => {
                    let (left, right) = (morph(a)?, morph(b)?);
                    let (left, right) = match (left, right) {
                        (None, None) => { self.phase = Phase::Names(0); continue; }
                        (Some(left), Some(right)) if left.len() == right.len() => (left, right),
                        _ => return Err("网格形态目标与来源不同".into()),
                    };
                    let length = left.len().checked_mul(12).ok_or("网格形态数据过大")?;
                    let end = self.offset.saturating_add(*remaining / 4).min(length);
                    for index in self.offset..end {
                        if morph_float(&left[index / 12], index % 12).to_bits()
                            != morph_float(&right[index / 12], index % 12).to_bits() {
                            return Err("网格形态增量与来源不同".into());
                        }
                    }
                    *remaining -= (end - self.offset) * 4;
                    self.offset = end;
                    if end != length { return Ok(false); }
                    self.offset = 0;
                    self.phase = Phase::Names(0);
                }
                Phase::Names(index) => {
                    let (left, right) = (a.try_morph_target_names().map_err(|_| "显示形态名称无法读取")?,
                        b.try_morph_target_names().map_err(|_| "来源形态名称无法读取")?);
                    let (left, right) = match (left, right) {
                        (None, None) => { self.phase = Phase::SkinBounds; continue; }
                        (Some(left), Some(right)) if left.len() == right.len() => (left, right),
                        _ => return Err("网格形态名称与来源不同".into()),
                    };
                    if index == left.len() { self.phase = Phase::SkinBounds; continue; }
                    let (left, right) = (left[index].as_bytes(), right[index].as_bytes());
                    if left.len() != right.len() { return Err("网格形态名称与来源不同".into()); }
                    let end = self.offset.saturating_add(*remaining).min(left.len());
                    if left[self.offset..end] != right[self.offset..end] { return Err("网格形态名称与来源不同".into()); }
                    let compared = end - self.offset;
                    *remaining -= compared;
                    self.offset = end;
                    if end == left.len() {
                        // 空名称也消耗预算，不能在一帧遍历任意多项。
                        if compared == 0 { *remaining -= 1; }
                        self.offset = 0;
                        self.phase = Phase::Names(index + 1);
                    }
                }
                Phase::SkinBounds => {
                    let (left, right) = match (a.skinned_mesh_bounds(), b.skinned_mesh_bounds()) {
                        (None, None) => { self.phase = Phase::Done; continue; }
                        (Some(left), Some(right)) if left.aabbs.len() == right.aabbs.len()
                            && left.aabb_index_to_joint_index.len() == right.aabb_index_to_joint_index.len() => (left, right),
                        _ => return Err("网格蒙皮包围盒与来源不同".into()),
                    };
                    let length = left.aabbs.len().checked_mul(6).ok_or("网格蒙皮包围盒过大")?;
                    let end = self.offset.saturating_add(*remaining / 4).min(length);
                    for index in self.offset..end {
                        if bounds_float(&left.aabbs[index / 6], index % 6).to_bits()
                            != bounds_float(&right.aabbs[index / 6], index % 6).to_bits() {
                            return Err("网格蒙皮包围盒与来源不同".into());
                        }
                    }
                    *remaining -= (end - self.offset) * 4;
                    self.offset = end;
                    if end != length { return Ok(false); }
                    self.offset = 0;
                    self.phase = Phase::SkinJoints;
                }
                Phase::SkinJoints => {
                    let left = &a.skinned_mesh_bounds().ok_or("显示蒙皮包围盒已失效")?.aabb_index_to_joint_index;
                    let right = &b.skinned_mesh_bounds().ok_or("来源蒙皮包围盒已失效")?.aabb_index_to_joint_index;
                    if left.len() != right.len() { return Err("网格蒙皮包围盒索引与来源不同".into()); }
                    let size = std::mem::size_of::<bevy::mesh::skinning::JointIndex>();
                    let end = self.offset.saturating_add(*remaining / size).min(left.len());
                    if left[self.offset..end] != right[self.offset..end] { return Err("网格蒙皮包围盒索引与来源不同".into()); }
                    *remaining -= (end - self.offset) * size;
                    self.offset = end;
                    if end != left.len() { return Ok(false); }
                    self.offset = 0;
                    self.phase = Phase::Done;
                }
                Phase::Done => return Ok(true),
            }
        }
        Ok(matches!(self.phase, Phase::Done))
    }
}

fn morph(mesh: &Mesh) -> Result<Option<&[MorphAttributes]>, String> {
    match mesh.try_morph_targets() {
        Ok(values) => Ok(Some(values)),
        Err(MeshAccessError::NotFound) => Ok(None),
        Err(_) => Err("网格形态数据无法读取".into()),
    }
}

fn morph_float(value: &MorphAttributes, index: usize) -> f32 {
    match index {
        0..=2 => value.position[index], 3 => value.pad_a,
        4..=6 => value.normal[index - 4], 7 => value.pad_b,
        8..=10 => value.tangent[index - 8], 11 => value.pad_c,
        _ => unreachable!("形态记录只有十二个浮点数"),
    }
}

fn bounds_float(value: &JointAabb, index: usize) -> f32 {
    if index < 3 { value.center[index] } else { value.half_size[index - 3] }
}

#[cfg(test)]
#[path = "mesh_attribute_count_tests.rs"]
mod attribute_count_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::{asset::RenderAssetUsages, mesh::PrimitiveTopology};

    fn mesh(vertices: usize) -> Mesh {
        let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD);
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, vec![[1.0, 2.0, 3.0]; vertices]);
        mesh.insert_indices(Indices::U32((0..vertices as u32).collect()));
        mesh
    }

    #[test]
    fn compares_vertices_and_indices_across_bounded_steps() {
        let a = mesh(1000);
        let b = mesh(1000);
        let version = MeshVersions { original: 7, candidate: 2, barrier: 0 };
        let mut proof = MeshEquivalence::begin(&a, &b, version, 16).unwrap();
        let mut steps = 0;
        while !proof.advance(&a, &b, version, 96).unwrap() { steps += 1; }
        assert!(steps > 100); // 千顶点不得在一次比较中同步遍历。
    }

    #[test]
    fn changed_assets_or_different_late_data_cancel_proof() {
        let a = mesh(100);
        let mut b = mesh(100);
        let version = MeshVersions { original: 2, candidate: 3, barrier: 0 };
        let mut proof = MeshEquivalence::begin(&a, &b, version, 16).unwrap();
        assert!(!proof.advance(&a, &b, version, 16).unwrap());
        assert!(proof.advance(&a, &b, MeshVersions { candidate: 4, ..version }, 16).is_err());
        b.insert_indices(Indices::U32((0..100).map(|i| if i == 99 { 0 } else { i }).collect()));
        let mut proof = MeshEquivalence::begin(&a, &b, version, 16).unwrap();
        loop { match proof.advance(&a, &b, version, 16) { Ok(false) => {}, Ok(true) => panic!("不同索引不能认领"), Err(_) => break } }
    }

    #[test]
    fn complete_content_compares_skin_morph_names_and_bounds_in_bounded_steps() {
        use bevy::mesh::{VertexAttributeValues, skinning::{JointIndex, SkinnedMeshBounds}};

        let version = MeshVersions { original: 2, candidate: 3, barrier: 0 };
        let mut source = mesh(4);
        source.insert_attribute(Mesh::ATTRIBUTE_JOINT_INDEX, VertexAttributeValues::Uint16x4(vec![[0, 1, 0, 0]; 4]));
        source.insert_attribute(Mesh::ATTRIBUTE_JOINT_WEIGHT, vec![[0.75, 0.25, 0.0, 0.0]; 4]);
        source.set_morph_targets(vec![MorphAttributes::new(Vec3::X, Vec3::Y, Vec3::Z); 600]);
        source.set_morph_target_names(vec!["形态".repeat(1000), String::new()]);
        source.set_skinned_mesh_bounds(Some(SkinnedMeshBounds {
            aabbs: vec![JointAabb { center: Vec3::ZERO, half_size: Vec3::ONE }; 300],
            aabb_index_to_joint_index: (0..300).map(JointIndex).collect(),
        }));
        let equal = source.clone();
        let mut proof = MeshEquivalence::begin_content(&source, &equal, version, 16).unwrap();
        let mut steps = 0;
        while !proof.advance(&source, &equal, version, 32).unwrap() { steps += 1; }
        assert!(steps > 900, "形态、名称和蒙皮边界不得在一帧整体遍历");

        for field in 0..4 {
            let mut changed = source.clone();
            match field {
                0 => {
                    let mut morph = changed.try_morph_targets().unwrap().clone();
                    morph.last_mut().unwrap().position.x += 1.0;
                    changed.set_morph_targets(morph);
                }
                1 => changed.set_morph_target_names(vec![format!("{}错", "形态".repeat(1000)), String::new()]),
                2 => {
                    let mut bounds = changed.skinned_mesh_bounds().unwrap().clone();
                    bounds.aabbs.last_mut().unwrap().center.x = 4.0;
                    changed.set_skinned_mesh_bounds(Some(bounds));
                }
                _ => {
                    let mut bounds = changed.skinned_mesh_bounds().unwrap().clone();
                    bounds.aabb_index_to_joint_index.last_mut().unwrap().0 = 0;
                    changed.set_skinned_mesh_bounds(Some(bounds));
                }
            }
            let mut proof = MeshEquivalence::begin_content(&source, &changed, version, 16).unwrap();
            loop { match proof.advance(&source, &changed, version, 128) {
                Ok(false) => {}, Ok(true) => panic!("完整来源比较漏掉变化 {field}"), Err(_) => break,
            }}
        }
        // 完整内容证明不能自动放开场景蒙皮实例的姿态门禁。
        assert!(MeshEquivalence::begin(&source, &equal, version, 16).is_err());
    }

    #[test]
    fn bone_attributes_and_device_layout_limit_are_not_silently_accepted() {
        let a = mesh(3);
        let version = MeshVersions { original: 1, candidate: 1, barrier: 0 };
        assert!(MeshEquivalence::begin(&a, &a, version, 0).is_err());
        let mut b = mesh(3);
        b.insert_attribute(Mesh::ATTRIBUTE_JOINT_INDEX, bevy::mesh::VertexAttributeValues::Uint16x4(vec![[0u16; 4]; 3]));
        assert!(MeshEquivalence::begin(&b, &b, version, 16).is_err());
    }
}
