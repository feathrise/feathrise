//! 后台读取由会话和跨文件搜索共享，内存编辑沿用同一套分页与字节保真规则。
use std::sync::Arc;
use super::types::{DiskIdentity, SourceContents};
use crate::{document_format, constants::{MAX_FILE_BYTES, SOURCE_PAGE_CHARS}};
use std::{io::Read, path::{Component, Path, PathBuf}};
use sha2::{Digest, Sha256};

pub fn checked_path(root: &Path, relative: &str) -> Result<PathBuf, String> {
    if document_format(relative).is_none()
        || Path::new(relative)
            .components()
            .any(|part| !matches!(part, Component::Normal(_)))
    {
        return Err("只能读取文档根内受支持的文本文件相对路径".into());
    }
    let root = root
        .canonicalize()
        .map_err(|error| format!("无法打开文档根目录：{error}"))?;
    let path = root
        .join(relative)
        .canonicalize()
        .map_err(|error| format!("无法打开文档：{error}"))?;
    if !path.starts_with(&root) {
        return Err("文档路径超出所绑定目录".into());
    }
    Ok(path)
}

pub fn read_bytes(path: &Path) -> Result<Vec<u8>, String> {
    let file = std::fs::File::open(path).map_err(|error| format!("文档读取失败：{error}"))?;
    let metadata = file
        .metadata()
        .map_err(|error| format!("读取文档属性失败：{error}"))?;
    let limit=if feathrise_cinematic::is_cinematic_path(path){u64::MAX}else{MAX_FILE_BYTES as u64};
    if !metadata.is_file() || metadata.len() > limit {
        return Err("文档超过256 KiB，请在外部编辑器中打开".into());
    }
    let mut bytes = Vec::new();
    bytes.try_reserve(usize::try_from(metadata.len()).map_err(|_|"文档长度无法表示")?).map_err(|_|"内存不足，无法读取文档")?;
    file.take(limit.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|error| format!("文档读取失败：{error}"))?;
    if bytes.len() as u64 > limit {
        return Err("文档超过256 KiB，请在外部编辑器中打开".into());
    }
    Ok(bytes)
}

/// 后台按Unicode与行边界保存源分块；界面不分页，快照拼接精确还原原文件。
pub fn source_pages(text: &str) -> Vec<Arc<str>> {
    let mut pages = Vec::new();
    let mut start = 0;
    while start < text.len() {
        let mut end = text.len();
        let mut last_line = None;
        for (count, (offset, ch)) in text[start..].char_indices().enumerate() {
            if count == SOURCE_PAGE_CHARS {
                end = start + offset;
                break;
            }
            if ch == '\n' {
                last_line = Some(start + offset + 1);
            }
        }
        if end < text.len() {
            if let Some(line) = last_line.filter(|line| *line > start + (end - start) / 2) {
                end = line;
            } else if text[..end].ends_with('\r') && text[end..].starts_with('\n') {
                end -= 1;
            }
        }
        pages.push(Arc::from(&text[start..end]));
        start = end;
    }
    if pages.is_empty() {
        pages.push(Arc::from(""));
    }
    pages
}

/// 只替换已确认输入的最小Unicode区间；区间外的混合换行与原字节保持原样。
/// 文件/输入缓冲有固定上限，稳定帧和只移动光标时不会进入这条路径。
pub fn edited_source(
    pages: &[Arc<str>],
    before: &str,
    after: &str,
    crlf: bool,
) -> Arc<str> {
    let mut prefix = before
        .bytes()
        .zip(after.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    while !before.is_char_boundary(prefix) || !after.is_char_boundary(prefix) {
        prefix -= 1;
    }
    let mut suffix = before[prefix..]
        .bytes()
        .rev()
        .zip(after[prefix..].bytes().rev())
        .take_while(|(a, b)| a == b)
        .count();
    while !before.is_char_boundary(before.len() - suffix)
        || !after.is_char_boundary(after.len() - suffix)
    {
        suffix -= 1;
    }
    let raw: String = pages.iter().map(AsRef::as_ref).collect();
    let raw_offset = |normalized: usize| {
        let mut offset = normalized;
        for (carriage, _) in raw.match_indices("\r\n") {
            if carriage >= offset {
                break;
            }
            offset += 1;
        }
        offset
    };
    let start = raw_offset(prefix);
    let end = raw_offset(before.len() - suffix);
    let changed = &after[prefix..after.len() - suffix];
    let changed = if crlf {
        changed.replace('\n', "\r\n")
    } else {
        changed.into()
    };
    let mut output = String::with_capacity(start + changed.len() + raw.len() - end);
    output.push_str(&raw[..start]);
    output.push_str(&changed);
    output.push_str(&raw[end..]);
    Arc::from(output)
}

pub fn load(root: &Path, relative: &str) -> Result<(DiskIdentity, SourceContents), String> {
    load_document(root, relative, true)
}

fn load_document(root: &Path, relative: &str, asset: bool) -> Result<(DiskIdentity, SourceContents), String> {
    let path = checked_path(root, relative)?;
    let rule_name = crate::project_rules::PATH;
    // Windows 的大小写别名和区分大小写的目录都按实际磁盘文件识别。普通文件不增加 IO。
    let project_rules = asset && (relative == rule_name || relative.eq_ignore_ascii_case(rule_name)
        && root.join(rule_name).canonicalize().is_ok_and(|target| target == path));
    let bytes = read_bytes(&path)?;
    let bom = bytes.starts_with(b"\xef\xbb\xbf");
    let (source, crlf) = decode_body(if bom { &bytes[3..] } else { &bytes }, feathrise_cinematic::is_cinematic_path(&path))?;
    let disk = DiskIdentity {
        path,
        project_rules,
        digest: Sha256::digest(&bytes).into(),
        bom,
        crlf,
    };
    Ok((disk, source))
}

/// 正常载入与恢复都在后台把不含文件头的正文拆成原始页与 LF 输入。恢复仍用原件的 BOM 和换行偏好。
pub fn decode_body(bytes: &[u8], cinematic: bool) -> Result<(SourceContents, bool), String> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| "文档不是UTF-8编码，请先在外部编辑器转换编码".to_owned())?;
    if text.contains('\0') {
        return Err("文件包含二进制字符，不能作为文本编辑".into());
    }
    // 混合文件的新换行遵循主要格式，而非碰巧位于第一行的格式；平票时沿用首个换行。
    // 统计留在原受检读取的IO任务内，原始字节和正文LF坐标仍保持各自的来源。
    let (mut crlf_count, mut lf_count, mut first_crlf) = (0, 0, None);
    for (index, byte) in text.bytes().enumerate() {
        if byte != b'\n' { continue; }
        let crlf = index > 0 && text.as_bytes()[index - 1] == b'\r';
        first_crlf.get_or_insert(crlf);
        if crlf { crlf_count += 1; } else { lf_count += 1; }
    }
    let crlf = crlf_count > lf_count || crlf_count == lf_count && first_crlf.unwrap_or(false);
    let normalized: Arc<str> = if crlf_count == 0 {
        Arc::from(text)
    } else {
        text.replace("\r\n", "\n").into()
    };
    // 四轨通过后台一次产生完整不可变字节串。单块使大演出在主线程登记历史时只克隆一份 Arc。
    let pages = if cinematic {
        vec![if crlf_count == 0 { normalized.clone() } else { Arc::from(text) }]
    } else {
        source_pages(text)
    };
    Ok((SourceContents { pages, text: normalized }, crlf))
}

pub fn load_source(roots: &super::source::SourceRoots, key: &str) -> Result<(DiskIdentity, SourceContents), String> {
    let (root, relative) = roots.resolve(key)?;
    load_document(root, relative, !super::source::is_project(key))
}
