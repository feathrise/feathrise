//! 全局预设目录的基线保护与原子发布。目录格式、引用来源和派生文件由具体领域提供。

use std::path::{Path, PathBuf};

use feathrise_editor_core::preset_catalog::{CatalogMutation, CatalogWriteResult};
use serde::{Serialize, de::DeserializeOwned};

use crate::{commit_owned_files, files::safe_asset_path};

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
    ) -> Result<(), String> {
        let kind = self.kind;
        let _author_lock = feathrise_scene_content::ContentAuthorLock::acquire(root)?;
        let path = safe_asset_path(root, self.path)?;
        let bytes = std::fs::read(&path)
            .map_err(|error| format!("读取{kind}目录{}失败：{error}", path.display()))?;
        let mut disk: C = serde_json::from_slice(&bytes)
            .map_err(|error| format!("解析{kind}目录{}失败：{error}", path.display()))?;
        (self.validate)(&disk)?;
        if !(self.same)(&disk, baseline) {
            return Err(format!("{kind}目录已被外部修改；已拒绝覆盖，请等待热加载后重试"));
        }
        if let CatalogMutation::Delete { id } = mutation {
            let preset = (self.entries)(&mut disk).iter().find(|item| (self.id)(item) == id)
                .ok_or_else(|| format!("待删除{kind}{id}已不存在"))?;
            let references = (self.references)(root, preset)?;
            if !references.is_empty() {
                return Err(format!("不能删除{kind}{}：仍被{}引用", (self.label)(preset), references.join("、")));
            }
        }
        let mut updated = self.mutate(disk, mutation)?;
        let mut files = prepare(&mut updated)?;
        let mut bytes = serde_json::to_vec_pretty(&updated)
            .map_err(|error| format!("序列化{kind}目录失败：{error}"))?;
        bytes.push(b'\n');
        files.push((path, bytes));
        commit_owned_files(files)
    }

    /// 单文件目录共用的发布回执。热采用、标签身份复核由各自的主线程会话处理。
    pub fn write(
        &self,
        root: PathBuf,
        baseline: C,
        mutation: CatalogMutation<D>,
        baseline_revision: u64,
        tab_id: Option<u64>,
    ) -> Result<CatalogWriteResult, String> {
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
