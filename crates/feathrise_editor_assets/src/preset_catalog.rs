//! 全局预设目录的基线保护与原子发布。目录格式、引用来源和派生文件由具体领域提供。

use std::path::{Path, PathBuf};

use feathrise_editor_core::{
    preset_catalog::{CatalogFailure, CatalogMutation, CatalogWriteResult},
    save_report::SaveState,
};
use feathrise_scene_save::authoring_transaction::{
    PreparedWrite, TransactionFailure, commit_prepared_writes_checked,
};
use serde::{Serialize, de::DeserializeOwned};

use crate::{files::safe_asset_path, save_report::FailureReport};

/// 同一适配同时供显式预检和文件任务使用，避免两个阶段采用不同的身份或校验规则。
pub struct PresetCatalog<C, D> {
    pub kind: &'static str,
    pub path: &'static str,
    pub entries: fn(&mut C) -> &mut Vec<D>,
    pub id: fn(&D) -> &str,
    pub label: fn(&D) -> &str,
    pub validate: fn(&C) -> Result<(), String>,
    pub same: fn(&C, &C) -> bool,
    pub validate_edit: Option<fn(&D, &D) -> Result<(), String>>,
    pub references: fn(&Path, &D) -> Result<Vec<String>, String>,
}

impl<C: Serialize + DeserializeOwned, D: Clone> PresetCatalog<C, D> {
    /// 预检只改拥有型目录。无论新建、编辑或删除，总在完成后校验整份目录。
    pub fn mutate(&self, mut catalog: C, mutation: &CatalogMutation<D>) -> Result<C, String> {
        let kind = self.kind;
        let entries = (self.entries)(&mut catalog);
        match mutation {
            CatalogMutation::Upsert { original_id: None, descriptor } => entries.push(descriptor.clone()),
            CatalogMutation::Upsert { original_id: Some(original), descriptor } => {
                let old = entries.iter_mut().find(|item| (self.id)(item) == original)
                    .ok_or_else(|| format!("待编辑{kind}{original}已不存在"))?;
                if (self.id)(descriptor) != original {
                    return Err("编辑不能修改稳定 ID；场景始终按该身份引用预设".to_owned());
                }
                if let Some(check) = self.validate_edit {
                    check(old, descriptor)?;
                }
                old.clone_from(descriptor);
            }
            CatalogMutation::Delete { id } => {
                let index = entries.iter().position(|item| (self.id)(item) == id)
                    .ok_or_else(|| format!("待删除{kind}{id}已不存在"))?;
                entries.remove(index);
            }
        }
        (self.validate)(&catalog)?;
        Ok(catalog)
    }

    /// 在原 IO 任务内持有作者锁。比较基线、引用扫描、派生文件和目录最后发布都在同一事务内。
    pub fn publish(
        &self,
        root: &Path,
        baseline: &C,
        mutation: &CatalogMutation<D>,
        prepare: impl FnOnce(&mut C) -> Result<Vec<(PathBuf, Vec<u8>)>, String>,
    ) -> Result<Vec<PathBuf>, CatalogFailure> {
        let kind = self.kind;
        let _author_lock = feathrise_scene_content::ContentAuthorLock::acquire(root)?;
        let path = safe_asset_path(root, self.path)?;
        let bytes = std::fs::read(&path)
            .map_err(|error| format!("读取{kind}目录{}失败：{error}", path.display()))?;
        let mut disk: C = feathrise_scene_content::authoring_io::parse_json_bytes(&bytes)
            .map_err(|error| format!("解析{kind}目录{}失败：{error}", path.display()))?;
        (self.validate)(&disk)?;
        if !(self.same)(&disk, baseline) {
            return Err(CatalogFailure {
                state: SaveState::Conflict, derived: Vec::new(),
                detail: format!("{kind}目录已被外部修改；已拒绝覆盖，请等待热加载后重试"),
            });
        }
        if let CatalogMutation::Delete { id } = mutation {
            let preset = (self.entries)(&mut disk).iter().find(|item| (self.id)(item) == id)
                .ok_or_else(|| format!("待删除{kind}{id}已不存在"))?;
            let references = (self.references)(root, preset)?;
            if !references.is_empty() {
                return Err(format!("不能删除{kind}{}：仍被{}引用", (self.label)(preset), references.join("、")).into());
            }
        }
        let mut updated = self.mutate(disk, mutation)?;
        let mut files = prepare(&mut updated)?;
        use feathrise_scene_content::authoring_io::{bytes_hash, edit_json_bytes};
        let expected = bytes_hash(&bytes);
        let bytes = edit_json_bytes(&path, &bytes, &updated)?;
        let derived = files.iter().map(|(path, _)| path.clone()).collect();
        files.push((path.clone(), bytes));
        // 同一 SDK 提交，保留其结构化回滚结果，不从错误文字推测哪些文件曾被替换。
        let writes = files.into_iter().map(|(path, bytes)| PreparedWrite::new(path, bytes)).collect();
        if let Err(failure) = commit_prepared_writes_checked(writes, |_, target| {
            if target == path {
                crate::files::check_confirmed_target(target, &expected, || Ok(()))?;
            }
            Ok(())
        }) {
            return Err(transaction_failure(&path, derived, failure));
        }
        Ok(derived)
    }

    /// 单文件目录共用的发布回执。热采用、标签身份复核由各自的主线程会话处理。
    pub fn write(
        &self,
        root: PathBuf,
        baseline: C,
        mutation: CatalogMutation<D>,
        baseline_revision: u64,
        tab_id: Option<u64>,
    ) -> Result<CatalogWriteResult, CatalogFailure> {
        self.publish(&root, &baseline, &mutation, |_| Ok(Vec::new()))?;
        let kind = self.kind;
        let (preset_id, deleted, message) = match mutation {
            CatalogMutation::Upsert { original_id, descriptor } => {
                let action = if original_id.is_some() { "更新" } else { "新建" };
                let label = (self.label)(&descriptor);
                ((self.id)(&descriptor).to_owned(), false, format!("已{action}{kind}“{label}”"))
            }
            CatalogMutation::Delete { id } => (id, true, format!("已安全删除{kind}")),
        };
        Ok(CatalogWriteResult { baseline_revision, preset_id, deleted, tab_id, message })
    }
}

/// 目录最后发布。目录和派生项按正式目标读取同一份事务证据，不能将整个批次失败归到目录。
fn transaction_failure(catalog: &Path, derived: Vec<PathBuf>, failure: TransactionFailure) -> CatalogFailure {
    let report = FailureReport::new(Some(&failure), None, None, derived.is_empty());
    CatalogFailure {
        state: report.state(catalog),
        detail: report.describe(failure.message()),
        derived: derived.into_iter().map(|path| {
            let state = report.state(&path);
            (path, state)
        }).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use feathrise_editor_core::preset_catalog::CatalogSave;
    use feathrise_scene_save::authoring_transaction::{FailurePhase, commit_prepared_writes_checked};
    use std::fs;

    #[test]
    fn catalog_report_follows_stage_replace_and_partial_rollback_evidence() {
        use SaveState::{Failed, RolledBack, Skipped, Uncertain};
        // 正式提交顺序为三张数组、回执、目录。清单则一律目录在首行。
        for (failed, expected) in [
            (1, [Skipped, Skipped, Failed, Skipped, Skipped]),
            (3, [Skipped, RolledBack, Uncertain, RolledBack, Failed]),
            (4, [Failed, RolledBack, RolledBack, RolledBack, RolledBack]),
        ] {
            let root = std::env::temp_dir().join(format!("feathrise-catalog-{}-{failed}", std::process::id()));
            fs::create_dir(&root).unwrap();
            let paths = ["base.ktx2", "normal.ktx2", "arm.ktx2", "receipt.json", "catalog.json"]
                .map(|name| root.join(name));
            let mut save = CatalogSave::default();
            save.begin("surface", 8, 13, paths[4].clone());
            let request = save.files().unwrap()[0].document.clone();
            let writes = paths.iter().enumerate().map(|(index, path)| {
                fs::write(path, b"old").unwrap();
                PreparedWrite::deferred(path.clone(), move || {
                    if failed == 1 && index == failed { Err("中断测试".into()) } else { Ok(b"new".to_vec()) }
                })
            }).collect();
            let failure = commit_prepared_writes_checked(writes, |_, path| {
                if path != paths[failed] { return Ok(()); }
                if failed == 3 {
                    // 回执替换前法线路径被外部目录占用。只有这一项不能原子恢复旧文件。
                    fs::remove_file(&paths[1]).unwrap();
                    fs::create_dir(&paths[1]).unwrap();
                }
                Err("中断测试".into())
            }).unwrap_err();
            let stage = failed == 1;
            assert_eq!(failure.phase(), Some(if stage { FailurePhase::Stage } else { FailurePhase::Replace }));
            assert_eq!(failure.failed_target(), Some(paths[failed].as_path()));
            assert_eq!(failure.rollback_targets(), &paths[..if stage { 0 } else { failed }]);
            assert_eq!(failure.unrestored_targets(), if failed == 3 { &paths[1..2] } else { &[] });
            let detail = save.failed(transaction_failure(&paths[4], paths[..4].to_vec(), failure));
            assert!(detail.starts_with(if stage { "暂存失败" } else { "替换失败" }));
            let rows = save.files().unwrap();
            assert_eq!(rows.len(), expected.len());
            for ((row, state), index) in rows.iter().zip(expected).zip([4, 0, 1, 2, 3]) {
                assert_eq!(row.document, request);
                assert_eq!((&row.path, row.state), (&paths[index], state));
                assert_eq!(row.detail.as_ref(), matches!(state, Failed | Uncertain).then_some(&detail));
                if state == Uncertain {
                    assert!(row.path.is_dir());
                } else {
                    assert_eq!(fs::read(&row.path).unwrap(), b"old");
                }
            }
            // 仅清理上面 create_dir 独占成功的测试目录，含故意阻止恢复所保留的备份。
            fs::remove_dir_all(root).unwrap();
        }
    }
}
