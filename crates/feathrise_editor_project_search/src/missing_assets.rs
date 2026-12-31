//! 缺失诊断覆盖 JSON 字段和主 GLB 中的外部摆放。解析在计算池，文件系统检查沿用搜索 IO 槽。

use super::{constants::{MAX_HITS, MAX_PATH_BYTES}, references, types::{ContentIdentity, Hit, SearchResult}, worker};
use bevy::tasks::AsyncComputeTaskPool;
use feathrise_editor_assets::json_fields::{AuthoredJsonDocument, asset_path_label};
use feathrise_editor_documents_model::project_search::{MissingAssetIssue, MissingSourceVersion};
use std::{
    path::{Component, Path},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

#[cfg(test)]
mod tests;

const MAX_PATHS_PER_FILE: usize = 4096;
const MAX_PATH_CHECKS: usize = 16_384;
const MAX_METADATA_CHECKS: usize = 65_536;

enum Stop {
    Cancelled,
    Budget,
}

/// 原 IO 槽内累计全部检查预算和完整问题，发布时只交接不可变列表。
#[derive(Default)]
pub(super) struct Check<'a> {
    // 只借用上轮问题涉及的来源，数量不超过原命中预算。完整复查一份来源便撤销它的旧行。
    previous: &'a [MissingAssetIssue],
    unverified: std::collections::HashSet<&'a str>,
    checked_paths: usize,
    metadata_checks: usize,
    issues: Vec<MissingAssetIssue>,
}

impl<'a> Check<'a> {
    pub(super) fn new(previous: &'a [MissingAssetIssue]) -> Self {
        Self { previous, unverified: previous.iter().map(|row| row.source.as_str()).collect(), ..Default::default() }
    }

    pub(super) fn finish(mut self, result: &mut SearchResult) {
        fn key(row: &MissingAssetIssue) -> (&str, Option<usize>, &str, &str) {
            (&row.source, row.scene.as_ref().map(|s| s.node), &row.field, &row.path)
        }
        self.issues.sort_by(|a, b| key(a).cmp(&key(b)));
        if !self.unverified.is_empty() && (result.skipped != 0 || result.limited) {
            // 先为本轮每个真实命中留位。旧报告即使已满，也只能用余量保存未覆盖的原版本。
            let mut available = MAX_HITS.saturating_sub(self.issues.len());
            let mut current = self.issues.into_iter().peekable();
            let mut merged = Vec::new();
            for old in self.previous {
                if !self.unverified.contains(old.source.as_str()) { continue; }
                while let Some(earlier) = current.next_if(|item| key(item) < key(old)) {
                    merged.push(earlier);
                }
                if let Some(row) = current.next_if(|item| key(item) == key(old)) {
                    merged.push(row);
                } else {
                    if available == 0 { result.limited = true; break; }
                    merged.push(MissingAssetIssue { stale: true, ..old.clone() });
                    available -= 1;
                }
            }
            merged.extend(current);
            self.issues = merged;
        }
        // 只给这次有界诊断建索引，不重复扫描工程，也不在面板翻页时遍历所有使用者。
        let mut causes = std::collections::HashMap::new();
        let mut groups = Vec::<Vec<usize>>::new();
        for (index, row) in self.issues.iter().enumerate() {
            let group = causes.entry((row.physical_path(), row.reason)).or_insert_with(|| {
                groups.push(Vec::new());
                groups.len() - 1
            });
            groups[*group].push(index);
        }
        // 保留源文件排序以便下一轮合并，仅将组内未核实的行移到末尾，组头无需遍历使用者。
        if result.skipped != 0 || result.limited {
            for group in &mut groups {
                group.sort_by_key(|&index| self.issues[index].stale);
            }
        }
        result.checked_paths = self.checked_paths;
        result.issues = self.issues.into();
        result.groups = groups.into();
    }
}

fn inspect(
    root: &Path,
    value: &str,
    cancel: &AtomicBool,
    metadata_checks: &mut usize,
) -> Result<Option<&'static str>, Stop> {
    let physical = asset_path_label(value).0;
    if value.len() > MAX_PATH_BYTES || !references::valid_target(physical) {
        return Ok(Some("路径无效")); // 不猜绝对路径、反斜杠或父目录的另一个写法。
    }
    let mut path = root.to_path_buf();
    let mut parts = Path::new(physical).components().peekable();
    while let Some(Component::Normal(part)) = parts.next() {
        if cancel.load(Ordering::Relaxed) {
            return Err(Stop::Cancelled);
        }
        if *metadata_checks == MAX_METADATA_CHECKS {
            return Err(Stop::Budget);
        }
        path.push(part);
        *metadata_checks += 1;
        match std::fs::symlink_metadata(&path) {
            Ok(metadata) if worker::linked(&metadata) => return Ok(Some("链接路径无法检查")),
            Ok(metadata) if parts.peek().is_some() && !metadata.is_dir() => {
                return Ok(Some("父路径不是目录"));
            }
            Ok(metadata) if parts.peek().is_none() && !metadata.is_file() => {
                return Ok(Some("目标不是文件"));
            }
            Ok(_) => (),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Some("文件缺失"));
            }
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
                return Ok(Some("无权访问，无法检查"));
            }
            Err(_) => return Ok(Some("无法检查")),
        }
    }
    Ok(None)
}

pub(super) async fn check_file(
    text: Arc<str>,
    root: &Path,
    source: &str,
    identity: &ContentIdentity,
    maximum: usize,
    check: &mut Check<'_>,
    cancel: Arc<AtomicBool>,
) -> Result<(Vec<Hit>, bool), String> {
    let parsing_cancel = cancel.clone();
    let identity = identity.clone();
    let document = AuthoredJsonDocument::from_path(Path::new(source));
    let (paths, mut limited, version) = AsyncComputeTaskPool::get()
        .spawn(async move {
            if parsing_cancel.load(Ordering::Relaxed) { return Err("缺失检查已取消".to_owned()); }
            let version = match identity {
                ContentIdentity::SceneGlb => MissingSourceVersion::scene_json(text.as_bytes()),
                ContentIdentity::Disk(digest) => MissingSourceVersion::Disk(digest),
                ContentIdentity::Draft(draft) => MissingSourceVersion::Draft {
                    generation: draft.key.generation, revision: draft.revision,
                },
                ContentIdentity::ProjectSource(_) => return Err("缺失检查不读取工程源码".to_owned()),
            };
            let (paths, limited) = if matches!(version, MissingSourceVersion::SceneGlb(_)) {
                references::scan_scene(&text, None, MAX_PATHS_PER_FILE, &parsing_cancel)?
            } else { references::collect_json(&text, document, MAX_PATHS_PER_FILE, &parsing_cancel)? };
            Ok((paths, limited, version))
        })
        .await?; // 完整语法通过后才做元数据检查，坏JSON不产生半份诊断。
    let mut hits = Vec::new();
    for reference in paths {
        if cancel.load(Ordering::Relaxed) {
            return Err("缺失检查已取消".into());
        }
        if check.checked_paths == MAX_PATH_CHECKS {
            limited = true;
            break;
        }
        let reason = match inspect(root, &reference.path, &cancel, &mut check.metadata_checks) {
            Ok(reason) => reason,
            Err(Stop::Budget) => {
                limited = true;
                break;
            }
            Err(Stop::Cancelled) => return Err("缺失检查已取消".into()),
        };
        check.checked_paths += 1;
        if let Some(reason) = reason {
            let mut hit = reference.hit;
            // 行池仍有固定片段预算；完整引用由中央选区显示，不保留每份JSON全文。
            let snippet = format!("{reason} · {} · {}", reference.path, hit.snippet);
            hit.snippet = snippet.chars().take(201).collect();
            if snippet.chars().nth(201).is_some() {
                hit.snippet.push('…');
            }
            let issue = MissingAssetIssue {
                source: source.to_owned(), version, reason, path: reference.path, field: reference.field,
                line: hit.line, column: hit.column, scene: reference.scene, stale: false,
            };
            if reference.authored && reason == "文件缺失" {
                hit.missing_path = Some(issue.physical_path().to_owned());
            }
            check.issues.push(issue);
            hits.push(hit);
            if hits.len() == maximum {
                limited = true;
                break;
            }
        }
    }
    // 零命中也是有效复查。坏 JSON、取消和预算截断都不能证明该来源已清空。
    if !limited { check.unverified.remove(source); }
    Ok((hits, limited))
}
