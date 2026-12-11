//! 分片写入与重开共用的原拓扑映射核验；只在后台处理冻结结构。

#[cfg(test)]
#[path = "skin_partition_topology_tests.rs"]
mod tests;

use super::{AttributeData, GlbStructure, active, index_value};
use serde_json::Value;
use std::sync::atomic::AtomicBool;

/// 保留源索引访问器，按基本元随机读取，避免为条带或扇额外展开整份三角数组。
pub(super) struct SourceTopology {
    index: Option<AttributeData>,
    vertices: usize,
    count: usize,
    mode: usize,
    elements: usize,
}

impl SourceTopology {
    pub(super) fn read(source: &GlbStructure, primitive: &Value, vertices: usize,
        cancel: &AtomicBool) -> Result<Self, String> {
        active(cancel)?;
        let index = primitive.get("indices").map(|index|
            source.read_vertex_accessor_cancellable(index_value(index)?, cancel)).transpose()?;
        active(cancel)?;
        if index.as_ref().is_some_and(|index| index.dimensions != 1 || index.normalized
            || !matches!(index.component_type, 5121 | 5123 | 5125)) {
            return Err("分片源拓扑索引类型无效".into());
        }
        let count = index.as_ref().map_or(vertices, |index| index.count);
        let mode = primitive.get("mode").map(index_value).transpose()?.unwrap_or(4);
        let elements = match mode {
            0 if count > 0 => count,
            1 if count > 0 && count % 2 == 0 => count / 2,
            2 if count >= 2 => count,
            3 if count >= 2 => count - 1,
            4 if count > 0 && count % 3 == 0 => count / 3,
            5 | 6 if count >= 3 => count - 2,
            _ => return Err("分片源拓扑或索引数量无效".into()),
        };
        Ok(Self { index, vertices, count, mode, elements })
    }

    pub(super) fn elements(&self) -> usize { self.elements }

    pub(super) fn index_count(&self) -> usize { self.count }

    pub(super) fn is_normalized_as(&self, source: &Self) -> bool {
        self.mode == source.output_mode()
    }

    pub(super) fn output_mode(&self) -> usize {
        match self.mode { 0 => 0, 1..=3 => 1, _ => 4 }
    }

    fn width(&self) -> usize {
        match self.output_mode() { 0 => 1, 1 => 2, _ => 3 }
    }

    pub(super) fn index(&self, position: usize) -> Result<u32, String> {
        if position >= self.count { return Err("分片引用不存在的源拓扑索引".into()); }
        let value = if let Some(index) = &self.index {
            let value = index.component(index.element(position)?, 0)? as u32;
            // glTF 保留每种显式索引分量的最大值供 primitive restart，不能作为顶点。
            let reserved = match index.component_type {
                5121 => u8::MAX as u32,
                5123 => u16::MAX as u32,
                5125 => u32::MAX,
                _ => unreachable!("构造时已校验索引分量类型"),
            };
            if value == reserved { return Err("源拓扑使用了保留的重启索引".into()); }
            value
        } else {
            u32::try_from(position).map_err(|_| "源顶点索引超出 GLB 可表示范围")?
        };
        if value as usize >= self.vertices { return Err("源拓扑索引引用不存在的顶点".into()); }
        Ok(value)
    }

    fn corner(&self, element: usize, corner: usize) -> Result<u32, String> {
        if element >= self.elements || corner >= self.width() { return Err("源基本图元索引越界".into()); }
        let position = match self.mode {
            0 => element,
            1 => element * 2 + corner,
            2 => if corner == 0 { element } else { (element + 1) % self.count },
            3 => element + corner,
            4 => element * 3 + corner,
            5 if element % 2 == 1 && corner < 2 => element + 1 - corner,
            5 => element + corner,
            6 => if corner == 0 { 0 } else { element + corner },
            _ => unreachable!("构造时已校验源拓扑"),
        };
        self.index(position)
    }

    /// 按原基本元序号检查每个实际绘制角。映射读取器由写入和重开两侧各自提供。
    pub(super) fn verify_piece(
        &self, first: usize, elements: usize, local_vertices: usize, local_indices: usize,
        mut vertex_map: impl FnMut(usize) -> Result<u32, String>,
        mut index: impl FnMut(usize) -> Result<u32, String>,
        cancel: &AtomicBool,
    ) -> Result<(), String> {
        if first.checked_add(elements).is_none_or(|end| end > self.elements)
            || elements.checked_mul(self.width()) != Some(local_indices) {
            return Err("分片基本元数量与源拓扑不一致".into());
        }
        for element in 0..elements {
            if element % 4096 == 0 { active(cancel)?; }
            let mut expected = [0_u32; 3];
            let mut actual = [0_u32; 3];
            for corner in 0..self.width() {
                let local = index(element * self.width() + corner)?;
                if local == u32::MAX { return Err("分片使用了保留的重启索引".into()); }
                let local = local as usize;
                if local >= local_vertices { return Err("分片索引引用不存在的局部顶点".into()); }
                actual[corner] = vertex_map(local)?;
                expected[corner] = self.corner(first + element, corner)?;
            }
            // 同方向循环排列表示同一个有向三角；反向会改变背面剔除与表面方向。
            let same = if self.width() == 3 {
                (0..3).any(|shift| (0..3).all(|corner| actual[corner] == expected[(corner + shift) % 3]))
            } else {
                actual[..self.width()] == expected[..self.width()]
            };
            if !same {
                return Err("分片绘制角与原基本图元的顶点映射不一致".into());
            }
        }
        Ok(())
    }
}
