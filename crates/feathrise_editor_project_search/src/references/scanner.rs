//! 引用查询沿用公共 JSON 字符串定位器，并保留搜索界面的数量、字节和位置约定。

use super::super::{constants::MAX_PATH_BYTES, types::Hit};
use super::types::PathReference;
use feathrise_editor_assets::json_fields::{AuthoredJsonDocument, asset_path_field, asset_path_label, placement_asset_field, placement_node, visit_strings};
use feathrise_editor_documents_model::project_search::SceneReference;
use std::sync::atomic::{AtomicBool, Ordering};

pub(in super::super) fn match_json(
    source: &str,
    target: &str,
    document: AuthoredJsonDocument,
    maximum: usize,
    cancel: &AtomicBool,
) -> Result<Vec<Hit>, String> {
    parse_json(source, Some(target), document, maximum, cancel).map(|(hits, _, _)| hits)
}

pub(in super::super) fn collect_json(
    source: &str,
    document: AuthoredJsonDocument,
    maximum: usize,
    cancel: &AtomicBool,
) -> Result<(Vec<PathReference>, bool), String> {
    let (hits, paths, limited) = parse_json(source, None, document, maximum, cancel)?;
    Ok((hits.into_iter().zip(paths).map(|(hit, (path, authored, field))|
        PathReference { hit, path, authored, field, scene: None }).collect(), limited))
}

/// 摆放记录是节点 extras 中的 JSON 字符串。身份和字段在同一次遍历中提取，不从行文案猜测。
pub(in super::super) fn scan_scene(
    text: &str, target: Option<&str>, maximum: usize, cancel: &AtomicBool,
) -> Result<(Vec<PathReference>, bool), String> {
    let mut paths: Vec<PathReference> = Vec::new();
    let mut marker = None;
    let mut placement_id: Option<(usize, String)> = None;
    let mut placement_node_seen = None;
    let mut limited = false;
    let stopped = || cancel.load(Ordering::Relaxed);
    visit_strings(text, None, &stopped, |pointer, _, placement, outer| {
        if let Some((node, key)) = pointer.strip_prefix("/nodes/").and_then(|p| p.split_once("/extras/"))
            && let Ok(node) = node.parse::<usize>()
        {
            match key {
                "feathrise_scene_id" => {
                    marker = Some(if marker.is_none() { SceneReference::scene_marker(placement) } else { None });
                }
                "feathrise_id" => {
                    if placement_id.as_ref().is_some_and(|(previous, _)| *previous == node) {
                        return Err("场景节点的摆放标识重复".into());
                    }
                    // JSON 键可任意排列。身份晚于记录时只回填本节点连续命中的字段。
                    for item in paths.iter_mut().rev() {
                        let Some(scene) = item.scene.as_mut().filter(|s| s.node == node) else { break; };
                        scene.placement_id = Some(placement.to_owned());
                    }
                    placement_id = Some((node, placement.to_owned()));
                }
                _ => {}
            }
        }
        let Some(node) = placement_node(pointer) else { return Ok(()); };
        if placement_node_seen.replace(node) == Some(node) {
            return Err("场景节点的摆放记录重复".into());
        }
        // 同一个正式字段只能有一份值。重复键会让定位产生歧义，也会把长摆放标识复制到每一条伪命中。
        let (mut asset, mut controller) = (false, false);
        visit_strings(placement, None, &stopped, |field, _, path, _| {
            use feathrise_editor_assets::json_fields::AuthoredAssetReference;
            let seen = match placement_asset_field(field) {
                Some(AuthoredAssetReference::Asset) => &mut asset,
                Some(AuthoredAssetReference::AnimationController) => &mut controller,
                _ => return Ok(()),
            };
            if std::mem::replace(seen, true) { return Err(format!("场景摆放字段重复：{field}")); }
            if path.is_empty()
                || target.is_some_and(|target| asset_path_label(path).0 != target) {
                return Ok(());
            }
            if paths.len() == maximum { limited = true; return Ok(()); }
            paths.push(PathReference {
                path: path.to_owned(), authored: true, field: field.to_owned(),
                scene: Some(SceneReference { scene_id: None, node,
                    placement_id: placement_id.as_ref().filter(|(n, _)| *n == node).map(|(_, id)| id.clone()) }),
                hit: Hit { missing_path: None, line: 0, column: 0, range: outer.clone(), snippet: String::new() },
            });
            Ok(())
        })
    })?;
    let scene_id = marker.flatten();
    for item in &mut paths {
        if let Some(scene) = item.scene.as_mut() {
            scene.scene_id = scene_id.clone();
            let id = scene.placement_id.as_deref().unwrap_or("");
            let separator = if id.is_empty() { "" } else { " · " };
            item.hit.snippet = [format!("节点 {}", scene.node).as_str(), separator, id, " · ", item.field.trim_start_matches('/')]
                .into_iter().flat_map(str::chars).take(201).collect();
        }
    }
    Ok((paths, limited))
}

fn parse_json(
    source: &str,
    target: Option<&str>,
    document: AuthoredJsonDocument,
    maximum: usize,
    cancel: &AtomicBool,
) -> Result<(Vec<Hit>, Vec<(String, bool, String)>, bool), String> {
    if source.len() > feathrise_editor_documents_model::constants::MAX_FILE_BYTES {
        return Err("JSON超过256 KiB引用解析预算".into()); // 草稿虽可输入更多字符，引用解析仍遵守文件字节预算。
    }
    let mut hits = Vec::new();
    let mut paths = Vec::new();
    let mut limited = false;
    visit_strings(source, Some(MAX_PATH_BYTES), &|| cancel.load(Ordering::Relaxed), |pointer, key, value, range| {
        let authored = document.asset_field(key, pointer).is_some();
        if !(asset_path_field(key) || authored) || value.is_empty() || target.is_some_and(|target| asset_path_label(value).0 != target) {
            return Ok(());
        }
        if hits.len() >= maximum { limited = true; return Ok(()); }
        if target.is_none() && value.len() > MAX_PATH_BYTES { return Err("资产路径超过1024字节检查预算".into()); }
        let mut snippet: String = pointer.chars().take(201).collect();
        if snippet.len() < pointer.len() { snippet.push('…'); }
        hits.push(Hit { missing_path: None, range, line: 0, column: 0, snippet });
        if target.is_none() { paths.push((value.to_owned(), authored, pointer.to_owned())); }
        Ok(())
    })?;
    let (mut byte, mut line, mut column) = (0, 1, 1);
    for hit in &mut hits {
        for ch in source[byte..hit.range.start].chars() {
            if ch == '\n' {
                line += 1;
                column = 1;
            } else {
                column += 1;
            }
        }
        byte = hit.range.start;
        hit.line = line;
        hit.column = column;
    }
    Ok((hits, paths, limited))
}
