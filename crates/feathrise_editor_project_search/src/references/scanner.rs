//! 引用查询沿用公共 JSON 字符串定位器，并保留搜索界面的数量、字节和位置约定。

use super::super::{constants::MAX_PATH_BYTES, types::Hit};
use super::types::PathReference;
use feathrise_editor_assets::json_fields::{AuthoredJsonDocument, asset_path_field, asset_path_label, placement_asset_field, placement_node, visit_strings};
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
    Ok((hits.into_iter().zip(paths).map(|(hit, (path, authored))| PathReference { hit, path, authored }).collect(), limited))
}

/// 场景主 GLB 把摆放记录序列化在节点 extras 中。反查只收位置，缺失检查才保留完整路径。
pub(in super::super) fn scan_scene<T>(
    text: &str, target: Option<&str>, maximum: usize, cancel: &AtomicBool,
    entry: impl Fn(&str, Hit) -> T,
) -> Result<(Vec<T>, bool), String> {
    let mut paths = Vec::new();
    let mut limited = false;
    let stopped = || cancel.load(Ordering::Relaxed);
    visit_strings(text, None, &stopped, |pointer, _, placement, outer| {
        let Some(node) = placement_node(pointer) else { return Ok(()); };
        visit_strings(placement, None, &stopped, |field, _, path, _| {
            if placement_asset_field(field).is_none() || path.is_empty()
                || target.is_some_and(|target| asset_path_label(path).0 != target) {
                return Ok(());
            }
            if paths.len() == maximum { limited = true; return Ok(()); }
            paths.push(entry(path, Hit { missing_path: None, line: 0, column: 0, range: outer.clone(),
                snippet: format!("节点 {node} · {}", field.trim_start_matches('/')) }));
            Ok(())
        })
    })?;
    Ok((paths, limited))
}

fn parse_json(
    source: &str,
    target: Option<&str>,
    document: AuthoredJsonDocument,
    maximum: usize,
    cancel: &AtomicBool,
) -> Result<(Vec<Hit>, Vec<(String, bool)>, bool), String> {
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
        if target.is_none() { paths.push((value.to_owned(), authored)); }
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
