//! 外部作者与工程保存调度共用的参与者和回执。
use bevy::prelude::*;

pub mod resources;
pub mod types;
mod report;
pub use report::{ProjectSaveReport, SaveFilesObserved, SavePlan, SavePlanRequest, SaveScope, SaveTargets, SaveWatch};
pub use feathrise_editor_core::save_report::{SaveDocument, SaveFile, SaveKind, SaveOperation, SaveOwner, SaveState};
pub use resources::{ProjectCloseSaveAdapters, ProjectSaveSources, ProjectSaveStep};
pub use types::{ProjectCloseSnapshot, ProjectSaveProgress, ProjectUnsavedDocuments};

/// 外部作者只发布轻量文档身份，不把领域模型、草稿正文或历史带入场景库。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectAuthorDocument {
    pub id: u64,
    pub label: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProjectAuthorSnapshot {
    pub pending: Option<String>,
    pub blocked: Option<String>,
    pub unsaved: Vec<ProjectAuthorDocument>,
}

/// 只有知道实际路径和写入结果的领域才提供文件投影。无文件协议的插件仍只报告文档状态。
#[derive(Clone, Copy)]
pub struct ProjectAuthorFiles {
    pub planned: fn(&World, u64) -> Vec<SaveFile>,
    pub latest: fn(&World) -> Option<&std::sync::Arc<[SaveFile]>>,
}

/// 仅装配时登记已有作者事务入口；不负责插件发现、加载或领域文件格式。
#[derive(Clone, Copy)]
pub struct ProjectAuthorAdapter {
    pub domain: &'static str,
    pub files: Option<ProjectAuthorFiles>,
    pub order: u8,
    pub collect: fn(&World) -> ProjectAuthorSnapshot,
    pub saved_play_blocker: fn(&World) -> Option<String>,
    pub request: fn(&mut World, u64) -> Result<(), String>,
    pub poll: fn(&World, u64) -> Result<bool, String>,
    pub catalog_hash: fn(&World, u64) -> Option<String>,
    pub rebase_own_write: fn(&mut World, u64, Option<&str>),
}

/// 当前应用装配的外部作者事务；同一领域只允许登记一次，保存顺序与注册先后无关。
#[derive(Resource, Default)]
pub struct ProjectAuthorAdapters {
    entries: Vec<ProjectAuthorAdapter>,
}

pub fn author(world: &World, domain: &str) -> Result<ProjectAuthorAdapter, String> {
    world
        .get_resource::<ProjectAuthorAdapters>()
        .and_then(|adapters| {
            adapters
                .entries()
                .iter()
                .find(|adapter| adapter.domain == domain)
        })
        .copied()
        .ok_or_else(|| format!("作者保存域未安装或已变化：{domain}；草稿和失败回执保留"))
}

impl ProjectAuthorAdapters {
    pub fn entries(&self) -> &[ProjectAuthorAdapter] {
        &self.entries
    }

    pub fn register(&mut self, adapter: ProjectAuthorAdapter) -> Result<(), String> {
        if adapter.domain.is_empty()
            || self
                .entries
                .iter()
                .any(|item| item.domain == adapter.domain)
        {
            return Err(format!("作者保存域为空或重复：{}", adapter.domain));
        }
        self.entries.push(adapter);
        self.entries.sort_by_key(|item| (item.order, item.domain));
        Ok(())
    }
}
