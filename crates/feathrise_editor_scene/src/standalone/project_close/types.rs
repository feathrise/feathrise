//! 工程关闭的轻量只读摘要和保存调度合同；不持有任何草稿正文。

use bevy::prelude::*;
use feathrise_scene_content::SceneId;
use std::{path::PathBuf, sync::Arc};

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct AnimationCloseDrafts {
    pub(crate) entries: Vec<(PathBuf, String)>,
    pub(crate) blocked: Option<String>,
    pub(crate) outline: String,
}

impl Drop for AnimationCloseDrafts {
    fn drop(&mut self) {
        if !self.entries.is_empty() && let Some(pool) = bevy::tasks::AsyncComputeTaskPool::try_get() {
            let rows = std::mem::take(&mut self.entries);
            pool.spawn(async move { drop(rows); }).detach();
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProjectUnsavedDocuments {
    other: Vec<String>,
    animation_at: usize,
    animation_count: usize,
    animation: Option<Arc<AnimationCloseDrafts>>,
}

impl ProjectUnsavedDocuments {
    pub(crate) fn push(&mut self, label: String) { self.other.push(label); }

    pub(crate) fn include_animation(&mut self, count: usize, draft: Option<Arc<AnimationCloseDrafts>>) {
        self.animation_at = self.other.len();
        self.animation_count = count;
        self.animation = draft;
    }

    fn animation_entries(&self) -> &[(PathBuf, String)] {
        self.animation.as_ref().map_or(&[], |animation| animation.entries.as_slice())
    }

    pub(super) fn animation(&self) -> Option<&Arc<AnimationCloseDrafts>> { self.animation.as_ref() }

    pub fn len(&self) -> usize { self.other.len() + self.animation_count }
    pub fn is_empty(&self) -> bool { self.len() == 0 }

    pub fn iter(&self) -> impl Iterator<Item = &String> {
        self.other[..self.animation_at].iter().chain(self.animation_entries().iter().map(|(_, label)| label))
            .chain(&self.other[self.animation_at..])
    }

    pub fn same_animation(&self, previous: &Self) -> bool {
        self.animation_count == previous.animation_count
            && match (&self.animation, &previous.animation) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            }
    }

    /// 确认层可在稳定帧比较同一份已发布盘点，无需逐行核对。
    pub fn same_presentation(&self, previous: &Self) -> bool {
        self.same_animation(previous) && self.animation_at == previous.animation_at && self.other == previous.other
    }

    pub fn outline(&self) -> String {
        // 动画正文在分帧采集时已拼接，确认层保留原列表顺序和名称。
        let mut outline = self.other[..self.animation_at].iter().map(|label| format!("• {label}"))
            .collect::<Vec<_>>().join("\n");
        if let Some(animation) = self.animation.as_ref() {
            if !outline.is_empty() { outline.push('\n'); }
            outline.push_str(&animation.outline);
        }
        for label in &self.other[self.animation_at..] {
            if !outline.is_empty() { outline.push('\n'); }
            outline.push_str("• ");
            outline.push_str(label);
        }
        outline
    }
}

impl std::ops::Index<usize> for ProjectUnsavedDocuments {
    type Output = String;

    fn index(&self, index: usize) -> &Self::Output {
        if index < self.animation_at { return &self.other[index]; }
        let index = index - self.animation_at;
        let animation = self.animation_entries();
        if let Some((_, label)) = animation.get(index) { return label; }
        &self.other[self.animation_at + index - animation.len()]
    }
}

impl serde::Serialize for ProjectUnsavedDocuments {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.iter())
    }
}



#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProjectCloseSnapshot {
    /// 后台事务仍有真实所有者，允许继续非阻塞等待。
    pub pending: Option<String>,
    /// 包含后台标签和已关闭标签仍保留的草稿。
    pub unsaved: ProjectUnsavedDocuments,
    pub(super) animation_queue_at: usize,
    pub(crate) animation_inventory_pending: bool,
    /// 需要返回原编辑器处理的输入/失败，不能用模态等待代替作者决定。
    pub blocked: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ProjectSaveProgress {
    #[default]
    Idle,
    Running {
        current: String,
    },
    Succeeded,
    Failed {
        detail: String,
    },
}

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

/// 仅装配时登记已有作者事务入口；不负责插件发现、加载或领域文件格式。
#[derive(Clone, Copy)]
pub struct ProjectAuthorAdapter {
    pub domain: &'static str,
    pub order: u8,
    pub collect: fn(&World) -> ProjectAuthorSnapshot,
    pub saved_play_blocker: fn(&World) -> Option<String>,
    pub request: fn(&mut World, u64) -> Result<(), String>,
    pub poll: fn(&World, u64) -> Result<bool, String>,
    pub catalog_hash: fn(&World, u64) -> Option<String>,
    pub rebase_own_write: fn(&mut World, u64, Option<&str>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SaveTarget {
    Documents,
    Animation(PathBuf),
    Domain(&'static str, u64),
    Surface(u64),
    Vegetation(u64),
    Water(u64),
    Building(u64),
    Scene(SceneId),
    GlobalEnvironment,
}

#[derive(Clone, Debug)]
pub(crate) struct SaveItem {
    pub target: SaveTarget,
    pub label: String,
}

impl ProjectCloseSnapshot {
    pub(crate) fn pending(&mut self, detail: impl Into<String>) {
        self.pending.get_or_insert_with(|| detail.into());
    }

    pub(crate) fn blocked(&mut self, detail: impl Into<String>) {
        self.blocked.get_or_insert_with(|| detail.into());
    }

    pub(crate) fn draft(
        &mut self,
        items: &mut Vec<SaveItem>,
        target: SaveTarget,
        label: impl Into<String>,
    ) {
        let label = label.into();
        self.unsaved.push(label.clone());
        items.push(SaveItem { target, label });
    }
}
