//! 有界比较当前显示图元与同一加载器生成的冻结来源；不复制顶点或索引。

use bevy::{mesh::{Indices, MeshAccessError, MeshVertexBufferLayouts}, prelude::*};

/// 两个具体句柄各自的代次，以及事件积压等情况下统一撤销信用的屏障代次。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MeshVersions {
    pub original: u64,
    pub candidate: u64,
    pub barrier: u64,
}

/// 比较期间只要任一 Mesh 资产可能变化，整份证明就必须重新开始。
pub(crate) struct MeshEquivalence {
    versions: MeshVersions,
    attribute: usize,
    offset: usize,
    attributes: usize,
}

impl MeshEquivalence {
    /// 属性数量的上限来自当前设备，而不是作者模型的自定义数量限制。
    pub(crate) fn begin(a: &Mesh, b: &Mesh, versions: MeshVersions, max_vertex_attributes: usize) -> Result<Self, String> {
        let left = a.try_attributes().map_err(|_| "显示网格无法读取顶点属性")?;
        let right = b.try_attributes().map_err(|_| "来源网格无法读取顶点属性")?;
        let (attributes, upper) = left.size_hint();
        let (other, other_upper) = right.size_hint();
        if upper != Some(attributes) || other_upper != Some(other) || attributes != other {
            return Err("显示网格的属性数量与来源不同".into());
        }
        if attributes > max_vertex_attributes {
            return Err("显示网格的属性数量超过当前图形设备的顶点属性上限".into());
        }
        // 蒙皮和形态的同版还需证明实际关节、逆绑定矩阵及当前姿态；不能仅靠网格字节认领。
        for mesh in [a, b] {
            if mesh.contains_attribute(Mesh::ATTRIBUTE_JOINT_INDEX)
                || mesh.contains_attribute(Mesh::ATTRIBUTE_JOINT_WEIGHT)
                || mesh.skinned_mesh_bounds().is_some() {
                return Err("蒙皮实例尚未完成骨架与当前姿态同版校验".into());
            }
            match mesh.try_morph_targets() {
                Err(MeshAccessError::NotFound) => {},
                Ok(_) => return Err("形态实例尚未完成当前形态同版校验".into()),
                Err(_) => return Err("网格形态数据无法读取".into()),
            }
        }
        // 布局包含属性 ID、类型和压缩标记；同字节但压缩方式不同仍会产生不同画面。
        let mut layouts = MeshVertexBufferLayouts::default();
        if a.get_mesh_vertex_buffer_layout(&mut layouts) != b.get_mesh_vertex_buffer_layout(&mut layouts)
            || a.primitive_topology() != b.primitive_topology()
            || a.asset_usage != b.asset_usage || a.enable_raytracing != b.enable_raytracing
            || a.final_aabb != b.final_aabb || a.final_uv_ranges != b.final_uv_ranges {
            return Err("显示网格的布局或渲染参数与来源不同".into());
        }
        Ok(Self { versions, attribute: 0, offset: 0, attributes })
    }

    /// 每次最多比较 budget 字节；持有资产借用仅限当前帧，版本变化会失败关闭。
    pub(crate) fn advance(&mut self, a: &Mesh, b: &Mesh, versions: MeshVersions, budget: usize) -> Result<bool, String> {
        if self.versions != versions { return Err("网格资产在比较期间发生变化".into()); }
        let mut remaining = budget.max(4);
        while self.attribute < self.attributes && remaining > 0 {
            let (a_meta, a_values) = a.try_attributes().map_err(|_| "显示网格属性已失效")?
                .nth(self.attribute).ok_or("显示网格属性已变化")?;
            let (b_meta, b_values) = b.try_attributes().map_err(|_| "来源网格属性已失效")?
                .nth(self.attribute).ok_or("来源网格属性已变化")?;
            let (left, right) = (a_values.get_bytes(), b_values.get_bytes());
            if a_meta != b_meta || left.len() != right.len() { return Err("网格属性与来源不同".into()); }
            let end = self.offset.saturating_add(remaining).min(left.len());
            if left[self.offset..end] != right[self.offset..end] { return Err("网格顶点与来源不同".into()); }
            remaining -= end - self.offset;
            self.offset = end;
            if self.offset == left.len() { self.attribute += 1; self.offset = 0; }
        }
        if self.attribute < self.attributes { return Ok(false); }
        let (a_indices, b_indices) = (
            a.try_indices_option().map_err(|_| "显示网格索引无法读取")?,
            b.try_indices_option().map_err(|_| "来源网格索引无法读取")?,
        );
        macro_rules! compare_indices {
            ($left:expr, $right:expr, $size:expr) => {{
                let (left, right) = ($left, $right);
                if left.len() != right.len() { return Err("网格索引数量与来源不同".into()); }
                let end = self.offset.saturating_add(remaining / $size).min(left.len());
                if left[self.offset..end] != right[self.offset..end] { return Err("网格索引与来源不同".into()); }
                self.offset = end;
                Ok(end == left.len())
            }};
        }
        match (a_indices, b_indices) {
            (None, None) => Ok(true),
            (Some(Indices::U16(left)), Some(Indices::U16(right))) => compare_indices!(left, right, 2),
            (Some(Indices::U32(left)), Some(Indices::U32(right))) => compare_indices!(left, right, 4),
            _ => Err("网格索引格式与来源不同".into()),
        }
    }
}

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
    fn bone_attributes_and_device_layout_limit_are_not_silently_accepted() {
        let a = mesh(3);
        let version = MeshVersions { original: 1, candidate: 1, barrier: 0 };
        assert!(MeshEquivalence::begin(&a, &a, version, 0).is_err());
        let mut b = mesh(3);
        b.insert_attribute(Mesh::ATTRIBUTE_JOINT_INDEX, bevy::mesh::VertexAttributeValues::Uint16x4(vec![[0u16; 4]; 3]));
        assert!(MeshEquivalence::begin(&b, &b, version, 16).is_err());
    }
}
