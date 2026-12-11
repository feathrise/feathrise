//! 按属性 ID 和字节预算续读两份网格；调用方必须在各批之间校验资产版本。

use bevy::mesh::{Mesh, MeshVertexAttributeId};

/// 只保存游标，避免复制顶点数据或每帧从属性表头部重扫。
pub(super) struct MeshAttributeCursor {
    after: Option<MeshVertexAttributeId>,
    current: Option<MeshVertexAttributeId>,
    offset: usize,
}

impl MeshAttributeCursor {
    pub(super) fn begin(a: &Mesh, b: &Mesh) -> Result<Self, String> {
        let _ = a.try_attributes_after(None).map_err(|_| "显示网格无法读取顶点属性")?;
        let _ = b.try_attributes_after(None).map_err(|_| "来源网格无法读取顶点属性")?;
        // 同样的属性字节若采用不同压缩解释，实际画面仍可能不同。
        if a.get_attribute_compression() != b.get_attribute_compression() {
            return Err("网格顶点属性压缩方式与来源不同".into());
        }
        Ok(Self { after: None, current: None, offset: 0 })
    }

    pub(super) fn advance(&mut self, a: &Mesh, b: &Mesh, remaining: &mut usize) -> Result<bool, String> {
        while *remaining > 0 {
            let left = a.try_attributes_after(self.after).map_err(|_| "显示网格属性已失效")?.next();
            let right = b.try_attributes_after(self.after).map_err(|_| "来源网格属性已失效")?.next();
            let ((a_meta, a_values), (b_meta, b_values)) = match (left, right) {
                (None, None) if self.current.is_none() => return Ok(true),
                (Some(left), Some(right)) => (left, right),
                _ => return Err("网格属性数量与来源不同".into()),
            };
            if a_meta != b_meta || self.current.is_some_and(|id| id != a_meta.id) {
                return Err("网格属性与来源不同".into());
            }
            let (left, right) = (a_values.get_bytes(), b_values.get_bytes());
            if left.len() != right.len() || self.offset > left.len() {
                return Err("网格属性与来源不同".into());
            }
            self.current = Some(a_meta.id);
            let end = self.offset.saturating_add(*remaining).min(left.len());
            if left[self.offset..end] != right[self.offset..end] {
                return Err("网格顶点与来源不同".into());
            }
            let compared = end - self.offset;
            *remaining -= compared;
            self.offset = end;
            if end == left.len() {
                // 空属性也消耗预算，防止任意多项在同一帧被同步遍历。
                if compared == 0 { *remaining -= 1; }
                self.after = self.current.take();
                self.offset = 0;
            }
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::{asset::RenderAssetUsages, mesh::{MeshVertexAttribute, PrimitiveTopology, VertexFormat}};

    fn attributes(count: u64, vertices: usize) -> Mesh {
        let mut mesh = Mesh::new(PrimitiveTopology::PointList, RenderAssetUsages::default());
        for index in 0..count {
            mesh.insert_attribute(MeshVertexAttribute::new("额外属性", 10_000 + index, VertexFormat::Float32),
                vec![index as f32; vertices]);
        }
        mesh
    }

    #[test]
    fn compares_many_attributes_incrementally_and_detects_a_late_change() {
        let source = attributes(30, 3);
        let mut current = source.clone();
        let mut cursor = MeshAttributeCursor::begin(&source, &current).unwrap();
        let mut steps = 0;
        while !cursor.advance(&source, &current, &mut 16).unwrap() { steps += 1; }
        assert!(steps > 20);

        current.insert_attribute(MeshVertexAttribute::new("额外属性", 10_029, VertexFormat::Float32), vec![0.0_f32; 3]);
        let mut cursor = MeshAttributeCursor::begin(&source, &current).unwrap();
        loop { match cursor.advance(&source, &current, &mut 16) {
            Ok(false) => {}, Ok(true) => panic!("最后一个属性的变化不能被忽略"), Err(_) => break,
        }}
    }

    #[test]
    fn empty_attributes_consume_budget_and_missing_attributes_fail() {
        let source = attributes(100, 0);
        let mut current = source.clone();
        let mut cursor = MeshAttributeCursor::begin(&source, &current).unwrap();
        let mut steps = 0;
        while !cursor.advance(&source, &current, &mut 10).unwrap() { steps += 1; }
        assert!(steps >= 10);
        current.remove_attribute(MeshVertexAttribute::new("额外属性", 10_099, VertexFormat::Float32));
        let mut cursor = MeshAttributeCursor::begin(&source, &current).unwrap();
        loop { match cursor.advance(&source, &current, &mut 10) {
            Ok(false) => {}, Ok(true) => panic!("缺少属性不能被忽略"), Err(_) => break,
        }}
    }

    #[test]
    fn identical_attribute_bytes_with_different_compression_are_rejected() {
        let mut compressed = Mesh::new(PrimitiveTopology::PointList, RenderAssetUsages::default());
        compressed.insert_attribute(Mesh::ATTRIBUTE_POSITION, vec![[0.0, 0.0, 0.0], [1.0, 1.0, 1.0]]);
        compressed.compress_positions().unwrap();
        let (metadata, values) = compressed.try_attributes_after(None).unwrap().next().unwrap();
        let mut ordinary = Mesh::new(PrimitiveTopology::PointList, RenderAssetUsages::default());
        ordinary.insert_attribute(*metadata, values.clone());
        assert_eq!(compressed.try_attributes_after(None).unwrap().next().unwrap().1.get_bytes(),
            ordinary.try_attributes_after(None).unwrap().next().unwrap().1.get_bytes());
        assert!(MeshAttributeCursor::begin(&compressed, &ordinary).is_err(),
            "相同属性字节但压缩解释不同，不能视为同一画面");
    }
}
