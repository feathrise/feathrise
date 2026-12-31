//! 遍历文档实际使用的 glTF 扩展，不能仅信任 extensionsUsed 声明。

use serde_json::Value;

pub(super) use feathrise_scene_glb::known_glb_extension as known_extension;
use feathrise_scene_glb::check_glb_cleanup_extension as cleanup_extension;

/// 全文件依赖检查还会核对每条实际引用，避免重复扫描整个 JSON。
pub(super) fn check_cleanup_declarations(json: &Value) -> Result<(), String> {
    for key in ["extensionsUsed", "extensionsRequired"] {
        for name in super::list(json, key)? {
            cleanup_extension(name.as_str().ok_or("GLB 扩展名无效")?)?;
        }
    }
    Ok(())
}

pub(super) fn check_cleanup_extensions(json: &Value) -> Result<(), String> {
    check_cleanup_fields(json, |_, _| Ok(()))
}

/// 仅材质整理不检查无关的几何和图片数据。检查实际扩展时一起核对私有字段，避免再次走完整份 JSON。
pub(super) fn check_cleanup_fields(
    json: &Value, inspect: impl Fn(Option<&str>, &Value) -> Result<(), String>,
) -> Result<(), String> {
    check_cleanup_declarations(json)?;
    visit_fields(json, cleanup_extension, inspect, || Ok(()))
}

pub(super) fn check_extensions(
    json: &Value, check: impl Fn(&str) -> Result<(), String>, poll: impl Fn() -> Result<(), String>,
) -> Result<(), String> {
    visit_fields(json, check, |_, _| Ok(()), poll)
}

fn visit_fields(
    json: &Value, check: impl Fn(&str) -> Result<(), String>,
    inspect: impl Fn(Option<&str>, &Value) -> Result<(), String>, poll: impl Fn() -> Result<(), String>,
) -> Result<(), String> {
    // None 为根对象，根表的条目携带表名，嵌套字段不继承上层表允许的专用属性。
    let mut stack = vec![(json, None)];
    let mut visited = 0usize;
    while let Some((value, kind)) = stack.pop() {
        visited = visited.wrapping_add(1);
        if visited % 256 == 0 { poll()?; }
        // 私有编号也可能直接写在条目上，不能等遇到 extras 才核对。
        if value.is_object() { inspect(kind, value)?; }
        match value {
            Value::Object(fields) => for (key, child) in fields {
                if key == "extras" { continue; }
                if key == "extensions" {
                    let extensions = child.as_object().ok_or("GLB 扩展表无效")?;
                    for (name, extension) in extensions {
                        check(name)?;
                        if name != "FEATHRISE_skin_partitions" {
                            stack.try_reserve(1).map_err(|_| "无法分配扩展引用检查空间")?;
                            stack.push((extension, Some(name.as_str())));
                        }
                    }
                } else if matches!(child, Value::Object(_) | Value::Array(_)) {
                    stack.try_reserve(1).map_err(|_| "无法分配扩展引用检查空间")?;
                    let field = match (kind, key.as_str()) {
                        (None, key) => key,
                        (Some("cameras"), key @ ("perspective" | "orthographic"))
                        | (Some("accessors"), key @ "sparse")
                        | (Some("sparse"), key @ ("indices" | "values"))
                        | (Some("KHR_materials_variants"), key @ "mappings")
                        | (Some("meshes"), key @ "primitives") => key,
                        (Some("materials"), "pbrMetallicRoughness") => "pbrMetallicRoughness",
                        (Some("animations"), "channels") => "channels",
                        (Some("animations"), "samplers") => "animationSamplers",
                        (Some("channels"), "target") => "target",
                        (_, name) if name.ends_with("Texture") => "textureInfo",
                        _ => "",
                    };
                    stack.push((child, Some(field)));
                }
            },
            Value::Array(items) => for child in items {
                if matches!(child, Value::Object(_) | Value::Array(_)) {
                    stack.try_reserve(1).map_err(|_| "无法分配扩展引用检查空间")?;
                    stack.push((child, kind));
                }
            },
            _ => {}
        }
    }
    poll()
}
