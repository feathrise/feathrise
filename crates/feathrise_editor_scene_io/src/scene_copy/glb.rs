//! 主场景 GLB 只重绑标识和引用，动作、网格及未知二进制块沿用原始字节。

use super::{
    check_cancelled,
    content::{CopyPaths, Documents},
    filesystem::{self, CopyEntry},
};
use feathrise_editor_assets::{
    files::gltf_uri::GltfUri, glb_metadata, json_fields::AuthoredJsonDocument,
};
use feathrise_scene_content::authoring_io::{edit_json_bytes, parse_json_bytes};
use serde_json::Value;
use std::{
    fs::File,
    io::Seek,
    sync::atomic::AtomicBool,
};

const GEOMETRY_HASH: &str = "feathrise_geometry_hash";

pub(super) fn copy(
    documents: &Documents,
    entry: &CopyEntry,
    output: &mut File,
    scene: bool,
    cancelled: &AtomicBool,
) -> Result<(), String> {
    let path = documents.paths.assets.join(&entry.source);
    let (json, mut input, tail) = match glb_metadata::json_prefix(&path, u64::from(u32::MAX), None)
    {
        Ok(chunks) => chunks,
        // 普通私有资源可以是尚未完成的素材；只有场景权威 GLB 必须能解析后才登记。
        Err(_) if !scene => {
            return filesystem::stream(
                File::open(path).map_err(|e| e.to_string())?,
                output,
                entry.length,
                cancelled,
            );
        }
        Err(error) => return Err(error),
    };
    // glTF 的 JSON 块没有文本文件的 BOM 兼容约定，保留原来的格式门。
    if json.starts_with(b"\xef\xbb\xbf") {
        if scene {
            return Err("场景 GLB 的 JSON 块不能含有字节序标记".into());
        }
        input.rewind().map_err(|error| error.to_string())?;
        return filesystem::stream(input, output, entry.length, cancelled);
    }
    let mut document: Value = match parse_json_bytes(&json) {
        Ok(document) => document,
        Err(_) if !scene => {
            input.rewind().map_err(|error| error.to_string())?;
            return filesystem::stream(input, output, entry.length, cancelled);
        }
        Err(error) => return Err(error.to_string()),
    };
    let marker = if scene {
        Some(rebind_scene_root(documents, &path, &mut document)?)
    } else {
        None
    };
    let changed_uri = rewrite_uris(documents.paths, entry, &mut document)?;
    if !scene && !changed_uri {
        input.rewind().map_err(|error| error.to_string())?;
        return filesystem::stream(input, output, entry.length, cancelled);
    }
    if let Some(index) = marker.filter(|_| changed_uri)
        && let Some(expected) = document["nodes"][index]["extras"][GEOMETRY_HASH].as_str()
    {
        // 新素材相对路径也参与参数化网格摘要。只有原本匹配的配方才随合法路径调整移动摘要。
        let previous = parse_json_bytes(&json).map_err(|error| error.to_string())?;
        if let Some(next) = feathrise_scene_glb::rebind_scene_uri_geometry_hash(
            &previous, &document, expected, &mut input, tail, || check_cancelled(cancelled),
        )? {
            document["nodes"][index]["extras"][GEOMETRY_HASH] = Value::String(next);
        }
    }
    let next = edit_json_bytes(&path, &json, &document)?;
    glb_metadata::write_json_prefix_bytes(output, &next, tail)?;
    filesystem::stream(input, output, tail, cancelled)
}

fn rebind_scene_root(
    documents: &Documents,
    path: &std::path::Path,
    document: &mut Value,
) -> Result<usize, String> {
    let scene = document.get("scene").and_then(Value::as_u64).unwrap_or(0) as usize;
    let roots = document["scenes"][scene]["nodes"]
        .as_array()
        .ok_or("场景 GLB 缺少默认根节点")?;
    let mut markers = roots
        .iter()
        .filter_map(|node| node.as_u64().map(|i| i as usize))
        .filter(|index| {
            document["nodes"][*index]["extras"]
                .get("feathrise_scene_id")
                .is_some()
        });
    let index = markers.next().ok_or("场景 GLB 缺少归属根节点")?;
    if markers.next().is_some() {
        return Err("场景 GLB 含有多个归属根节点".into());
    }
    let marker = &mut document["nodes"][index]["extras"];
    if marker["feathrise_scene_version"].as_u64()
        != Some(u64::from(feathrise_scene_content::SCENE_SCHEMA_VERSION))
    {
        return Err("场景 GLB 格式版本无效".into());
    }
    documents.set_owner(marker, "feathrise_scene_id")?;
    feathrise_scene_glb::set_scene_glb_name(
        document, documents.target.id.as_str(), &documents.target.display_name,
    )?;
    for node in document["nodes"]
        .as_array_mut()
        .ok_or("场景 GLB 缺少节点数组")?
    {
        let Some(value) = node
            .get_mut("extras")
            .and_then(|extras| extras.get_mut("feathrise_placement"))
        else {
            continue;
        };
        let Some(raw) = value.as_str() else {
            continue;
        };
        let mut placement = parse_json_bytes(raw.as_bytes())
            .map_err(|error| format!("场景 GLB 的摆放属性无效：{error}"))?;
        documents.rewrite_paths(&mut placement, AuthoredJsonDocument::PlacementExtra)?;
        let next = edit_json_bytes(path, raw.as_bytes(), &placement)?;
        if next != raw.as_bytes() {
            *value = Value::String(String::from_utf8(next).map_err(|error| error.to_string())?);
        }
    }
    Ok(index)
}

pub(super) fn rewrite_uris(paths: &CopyPaths, entry: &CopyEntry, document: &mut Value) -> Result<bool, String> {
    let mut changed = false;
    for key in ["buffers", "images"] {
        let Some(items) = document.get_mut(key).and_then(Value::as_array_mut) else {
            continue;
        };
        for item in items {
            let Some(uri) = item.get_mut("uri") else {
                continue;
            };
            let Some(link) = GltfUri::parse(&entry.source, uri.as_str().ok_or("模型外链 URI 不是字符串")?)? else {
                continue;
            };
            let target = paths.rebase(&link.resource);
            if let Some(rebased) = link.checked_rebase(&entry.target, target.as_deref().unwrap_or(&link.resource))? {
                *uri = Value::String(rebased);
                changed = true;
            }
        }
    }
    Ok(changed)
}
