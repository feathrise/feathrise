//! 把交错、稀疏和量化的顶点访问器展开为独立的原始分量，供几何事务复用。

use super::super::{GlbStructure, index_field, index_value, object_at};
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};

pub(super) fn check_cancel(cancel: Option<&AtomicBool>) -> Result<(), String> {
    if cancel.is_some_and(|cancel| cancel.load(Ordering::Acquire)) {
        Err("网格读取已取消".into())
    } else {
        Ok(())
    }
}

pub(super) struct AttributeData {
    pub component_type: usize,
    pub normalized: bool,
    pub dimensions: usize,
    pub count: usize,
    pub bytes: Vec<u8>,
}

impl AttributeData {
    pub fn component_size(&self) -> usize {
        match self.component_type {
            5120 | 5121 => 1,
            5122 | 5123 => 2,
            _ => 4,
        }
    }

    pub fn element(&self, index: usize) -> Result<&[u8], String> {
        let width = self.dimensions * self.component_size();
        let offset = index.checked_mul(width).ok_or("顶点索引溢出")?;
        let end = offset.checked_add(width).ok_or("顶点索引溢出")?;
        self.bytes
            .get(offset..end)
            .ok_or_else(|| "顶点索引越界".into())
    }

    pub fn component(&self, element: &[u8], index: usize) -> Result<f64, String> {
        let size = self.component_size();
        let bytes = element
            .get(index * size..(index + 1) * size)
            .ok_or("顶点分量越界")?;
        let value = match self.component_type {
            5120 => {
                let value = bytes[0] as i8 as f64;
                if self.normalized {
                    (value / 127.0).max(-1.0)
                } else {
                    value
                }
            }
            5121 => {
                let value = bytes[0] as f64;
                if self.normalized {
                    value / 255.0
                } else {
                    value
                }
            }
            5122 => {
                let value = i16::from_le_bytes([bytes[0], bytes[1]]) as f64;
                if self.normalized {
                    (value / 32767.0).max(-1.0)
                } else {
                    value
                }
            }
            5123 => {
                let value = u16::from_le_bytes([bytes[0], bytes[1]]) as f64;
                if self.normalized {
                    value / 65535.0
                } else {
                    value
                }
            }
            5125 => u32::from_le_bytes(bytes.try_into().expect("已检查分量长度")) as f64,
            5126 => f32::from_le_bytes(bytes.try_into().expect("已检查分量长度")) as f64,
            _ => unreachable!(),
        };
        if !value.is_finite() {
            return Err("顶点属性包含非有限数字".into());
        }
        Ok(value)
    }
}

impl GlbStructure {
    /// 保留原始整型字节，只有使用者需要插值时才按 glTF 归一化规则转为浮点。
    pub(super) fn read_vertex_accessor(&self, index: usize) -> Result<AttributeData, String> {
        self.read_accessor(index, false, None)
    }

    /// 作者分片在后台核验时保留取消语义，不能让已经过期的读盘结果继续采用。
    pub(super) fn read_vertex_accessor_cancellable(&self, index: usize, cancel: &AtomicBool) -> Result<AttributeData, String> {
        self.read_accessor(index, false, Some(cancel))
    }

    /// 逆绑定矩阵与顶点属性共用交错、稀疏和外链检查，不维护第二套访问器解析。
    pub(super) fn read_matrix_accessor_cancellable(&self, index: usize, cancel: &AtomicBool) -> Result<AttributeData, String> {
        self.read_accessor(index, true, Some(cancel))
    }

    /// 显示图元通过 gltf reader 借用冻结缓冲。读取前沿用作者事务的布局、压缩回退和稀疏索引检查，
    /// 不再额外分配一份完整顶点数组。
    pub fn validate_vertex_accessor_cancellable(&self, index: usize, cancel: &AtomicBool) -> Result<(), String> {
        self.read_accessor_into(index, false, Some(cancel), None).map(drop)
    }

    /// 资源检查和复制只核对字节范围、步长和稀疏索引，沿用编辑网格的解析器，不展开整张顶点表。
    pub(in crate::data::structure) fn validate_transfer_accessor(&self, index: usize, cancel: &AtomicBool) -> Result<(), String> {
        let matrix = object_at(&self.json, "accessors", index)?["type"] == "MAT4";
        self.read_accessor_into(index, matrix, Some(cancel), None).map(drop)
    }

    fn read_accessor(&self, index: usize, matrix: bool, cancel: Option<&AtomicBool>) -> Result<AttributeData, String> {
        let mut bytes = Vec::new();
        let (component_type, normalized, dimensions, count) =
            self.read_accessor_into(index, matrix, cancel, Some(&mut bytes))?;
        Ok(AttributeData { component_type, normalized, dimensions, count, bytes })
    }

    fn read_accessor_into(&self, index: usize, matrix: bool, cancel: Option<&AtomicBool>,
        mut output: Option<&mut Vec<u8>>) -> Result<(usize, bool, usize, usize), String> {
        check_cancel(cancel)?;
        let accessor = object_at(&self.json, "accessors", index)?;
        let component_type = index_field(accessor, "componentType")?;
        let component_size = match component_type {
            5120 | 5121 => 1,
            5122 | 5123 => 2,
            5125 | 5126 => 4,
            _ => return Err("顶点属性的分量类型无效".into()),
        };
        let normalized = accessor
            .get("normalized")
            .map(|v| v.as_bool().ok_or("normalized 无效"))
            .transpose()?
            .unwrap_or(false);
        if normalized && matches!(component_type, 5125 | 5126) {
            return Err("顶点属性的归一化类型无效".into());
        }
        if matrix && (accessor["type"].as_str() != Some("MAT4") || component_type != 5126 || normalized) {
            return Err("逆绑定矩阵必须是未归一化的 MAT4 浮点访问器".into());
        }
        let dimensions = match accessor["type"].as_str() {
            Some("MAT4") if matrix => 16,
            Some("SCALAR") => 1,
            Some("VEC2") => 2,
            Some("VEC3") => 3,
            Some("VEC4") => 4,
            _ => return Err("顶点属性的维度无效".into()),
        };
        let count = index_field(accessor, "count")?;
        if count == 0 {
            return Err("顶点属性没有数据".into());
        }
        let width = dimensions * component_size;
        let length = count.checked_mul(width).ok_or("顶点属性数量溢出")?;
        let base = accessor.get("bufferView").map(|view|
            self.accessor_view(index_value(view)?, accessor, count, width, component_size, true, cancel)).transpose()?;
        if base.is_none() && accessor.get("byteOffset").is_some() {
            return Err("无缓冲的访问器不能指定偏移".into());
        }
        if let Some(bytes) = output.as_mut() {
            bytes
                .try_reserve_exact(length)
                .map_err(|_| "无法为顶点属性分配缓冲")?;
            if let Some((source, stride)) = base {
                for (element, data) in source.chunks(stride).enumerate() {
                    if element % 4096 == 0 { check_cancel(cancel)?; }
                    bytes.extend_from_slice(&data[..width]);
                }
            } else if cancel.is_some() {
                // 没有基础缓冲的稀疏访问器需要先补零；分块填充使取消可及时生效。
                while bytes.len() < length {
                    check_cancel(cancel)?;
                    bytes.resize(bytes.len().saturating_add(1024 * 1024).min(length), 0);
                }
            } else {
                bytes.resize(length, 0);
            }
        }
        if let Some(sparse) = accessor.get("sparse") {
            let sparse_count = index_field(sparse, "count")?;
            if sparse_count == 0 || sparse_count > count {
                return Err("稀疏顶点数量无效".into());
            }
            let indices = sparse.get("indices").ok_or("稀疏顶点缺少索引")?;
            let index_size = match index_field(indices, "componentType")? {
                5121 => 1,
                5123 => 2,
                5125 => 4,
                _ => return Err("稀疏顶点索引类型无效".into()),
            };
            let (sparse_indices, _) = self.accessor_view(
                index_field(indices, "bufferView")?,
                indices,
                sparse_count,
                index_size,
                index_size,
                false,
                cancel,
            )?;
            let values = sparse.get("values").ok_or("稀疏顶点缺少值")?;
            let (sparse_values, _) = self.accessor_view(
                index_field(values, "bufferView")?,
                values,
                sparse_count,
                width,
                component_size,
                false,
                cancel,
            )?;
            let mut previous = None;
            for (slot, index_bytes) in sparse_indices.chunks_exact(index_size).enumerate() {
                if slot % 4096 == 0 { check_cancel(cancel)?; }
                let mut raw = [0_u8; 4];
                raw[..index_size].copy_from_slice(index_bytes);
                let vertex = u32::from_le_bytes(raw) as usize;
                if vertex >= count || previous.is_some_and(|old| vertex <= old) {
                    return Err("稀疏顶点索引越界或未严格递增".into());
                }
                if let Some(bytes) = output.as_mut() {
                    bytes[vertex * width..(vertex + 1) * width]
                        .copy_from_slice(&sparse_values[slot * width..(slot + 1) * width]);
                }
                previous = Some(vertex);
            }
        }
        check_cancel(cancel)?;
        Ok((component_type, normalized, dimensions, count))
    }

    /// 共享原始切片只覆盖首元素到末元素。稀疏索引和值禁止交错，可在原缓冲上直接分块。
    fn accessor_view(
        &self,
        index: usize,
        owner: &Value,
        count: usize,
        width: usize,
        alignment: usize,
        strided: bool,
        cancel: Option<&AtomicBool>,
    ) -> Result<(&[u8], usize), String> {
        let view = object_at(&self.json, "bufferViews", index)?;
        let buffer_index = index_field(view, "buffer")?;
        let base = view
            .get("byteOffset")
            .map(index_value)
            .transpose()?
            .unwrap_or(0);
        let offset = owner
            .get("byteOffset")
            .map(index_value)
            .transpose()?
            .unwrap_or(0);
        let view_len = index_field(view, "byteLength")?;
        let stride = view
            .get("byteStride")
            .map(index_value)
            .transpose()?
            .unwrap_or(width);
        let first = base.checked_add(offset).ok_or("顶点属性偏移溢出")?;
        if (!strided && view.get("byteStride").is_some())
            || stride < width
            || stride % alignment != 0
            || first % alignment != 0
        {
            return Err("顶点属性的缓冲对齐或步长无效".into());
        }
        let span = count
            .checked_sub(1)
            .and_then(|n| n.checked_mul(stride))
            .and_then(|n| n.checked_add(width))
            .ok_or("顶点属性跨度溢出")?;
        let end = offset.checked_add(span).ok_or("顶点属性偏移溢出")?;
        let view_end = base.checked_add(view_len).ok_or("顶点属性缓冲偏移溢出")?;
        let declared = index_field(object_at(&self.json, "buffers", buffer_index)?, "byteLength")?;
        let buffer = self.buffer_range(buffer_index, base..view_end)?;
        if end > view_len || view_end > declared {
            return Err("顶点属性超出缓冲边界".into());
        }
        // meshopt 的原生解码是单次 FFI，无法中途取消；前后都检查以拒收过期结果。
        check_cancel(cancel)?;
        super::meshopt::verify_fallback(self, view, buffer)?;
        check_cancel(cancel)?;
        Ok((&buffer[offset..end], stride))
    }
}
