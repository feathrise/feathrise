//! 重开时核验分片属性确实来自对应作者顶点，而不仅是摘要与映射长度相符。

use super::{AttributeData, GlbStructure, SourceAttribute, SourcePrimitive, active, index_value, list, object_at};
use serde_json::Value;
use std::sync::atomic::AtomicBool;

/// 顶点映射是写入时的 u32 小端表；所有调用都复用同一个边界检查。
pub(super) fn mapped(bytes: &[u8], index: usize) -> Result<u32, String> {
    let start = index.checked_mul(4).ok_or("分片映射索引溢出")?;
    let end = start.checked_add(4).ok_or("分片映射索引溢出")?;
    let raw: [u8; 4] = bytes.get(start..end).ok_or("分片映射索引越界")?
        .try_into().expect("已检查映射宽度");
    Ok(u32::from_le_bytes(raw))
}

pub(super) fn same_properties(source: &Value, drawn: &Value, ignored: &[&str]) -> Result<(), String> {
    let source = source.as_object().ok_or("作者图元数据无效")?;
    let drawn = drawn.as_object().ok_or("分片图元数据无效")?;
    for (key, value) in source.iter().filter(|(key, _)| !ignored.contains(&key.as_str())) {
        if drawn.get(key) != Some(value) { return Err(format!("分片的 {key} 属性与作者来源不一致")); }
    }
    if drawn.keys().filter(|key| !ignored.contains(&key.as_str())).count()
        != source.keys().filter(|key| !ignored.contains(&key.as_str())).count() {
        return Err("分片增加了作者来源之外的属性".into());
    }
    Ok(())
}

pub(super) fn verify_mesh_properties(source: &Value, drawn: &Value) -> Result<(), String> {
    same_properties(source, drawn, &["primitives"])
}

fn verify_fields(source: &GlbStructure, expected: &[SourceAttribute], drawn: &Value,
    vertices: &[u8], skip_skin: bool, cancel: &AtomicBool) -> Result<(), String> {
    if vertices.len() % 4 != 0 { return Err("分片顶点映射长度无效".into()); }
    let fields = drawn.as_object().ok_or("分片顶点属性无效")?;
    let kept = |name: &str| !skip_skin || !(name.starts_with("JOINTS_") || name.starts_with("WEIGHTS_"));
    if fields.keys().filter(|name| kept(name)).count() != expected.len() {
        return Err("分片顶点属性集合与作者来源不一致".into());
    }
    let count = vertices.len() / 4;
    for field in expected {
        active(cancel)?;
        let index = index_value(fields.get(&field.name).ok_or("分片缺少作者顶点属性")?)?;
        let definition = object_at(&source.json, "accessors", index)?;
        let original_definition = object_at(&source.json, "accessors", field.accessor)?;
        // 容许稀疏与偏移等存储方式变化；下面会核验解码后的完整数据。
        let known = ["bufferView", "byteOffset", "sparse", "componentType", "count", "type",
            "normalized", "name", "extras", "min", "max"];
        if definition.as_object().ok_or("分片访问器无效")?.keys()
            .any(|key| !known.contains(&key.as_str()))
            || ["name", "extras"].iter().any(|key| definition.get(*key) != original_definition.get(*key)) {
            return Err(format!("分片顶点属性 {} 的独立元数据已变化", field.name));
        }
        let actual = source.read_vertex_accessor_cancellable(index, cancel)?;
        let original = &field.data;
        if actual.count != count || actual.component_type != original.component_type
            || actual.normalized != original.normalized || actual.dimensions != original.dimensions {
            return Err(format!("分片顶点属性 {} 的格式已变化", field.name));
        }
        // 写入端按未经 normalized 换算的原始分量重算 bounds；同样核验，
        // 避免把外部单独改变的裁剪范围或不一致的包围盒静默折回。
        let raw = AttributeData { component_type: actual.component_type, normalized: false,
            dimensions: actual.dimensions, count: actual.count, bytes: Vec::new() };
        let mut min = vec![f64::INFINITY; actual.dimensions];
        let mut max = vec![f64::NEG_INFINITY; actual.dimensions];
        for local in 0..count {
            if local % 4096 == 0 { active(cancel)?; }
            let author = usize::try_from(mapped(vertices, local)?).map_err(|_| "作者顶点索引过大")?;
            let element = actual.element(local)?;
            if element != original.element(author)? {
                return Err(format!("分片顶点属性 {} 与作者顶点不一致", field.name));
            }
            if field.bounds {
                for component in 0..actual.dimensions {
                    let value = raw.component(element, component)?;
                    min[component] = min[component].min(value);
                    max[component] = max[component].max(value);
                }
            }
        }
        for (name, expected) in [("min", &min), ("max", &max)] {
            let found = definition.get(name);
            if field.bounds {
                let found = found.and_then(Value::as_array).ok_or("分片顶点包围盒无效")?;
                if found.len() != expected.len()
                    || found.iter().zip(expected).any(|(value, expected)| value.as_f64() != Some(*expected)) {
                    return Err(format!("分片顶点属性 {} 的包围盒已变化", field.name));
                }
            } else if found.is_some() {
                return Err(format!("分片顶点属性 {} 增加了独立包围盒", field.name));
            }
        }
    }
    Ok(())
}

pub(super) fn verify_primitive_fields(source: &GlbStructure, expected: &SourcePrimitive<'_>,
    drawn: &Value, vertices: &[u8], cancel: &AtomicBool) -> Result<(), String> {
    same_properties(expected.original, drawn, &["attributes", "indices", "mode", "targets"])?;
    verify_fields(source, &expected.attributes, &drawn["attributes"], vertices, true, cancel)?;
    let targets = list(drawn, "targets")?;
    if targets.len() != expected.targets.len() { return Err("分片形态目标数量与作者来源不一致".into()); }
    for (original, drawn) in expected.targets.iter().zip(targets) {
        verify_fields(source, original, drawn, vertices, false, cancel)?;
    }
    Ok(())
}
