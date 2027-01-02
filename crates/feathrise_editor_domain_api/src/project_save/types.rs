//! 工程关闭的轻量只读摘要和保存调度合同；不持有任何草稿正文。

use bevy::prelude::*;
use feathrise_editor_scene_model::io::save::SceneSaveWait;
use feathrise_scene_content::SceneId;
use std::{path::PathBuf, sync::Arc};

#[derive(Debug, Default, PartialEq, Eq)]
pub struct AnimationCloseDrafts {
    pub entries: Vec<(PathBuf, String)>,
    /// 与 entries 同步分帧冻结，工程保存、查看清单和取消共享同一批目标。
    pub files: Vec<super::SaveFile>,
    pub blocked: Option<String>,
    pub outline: String,
}

impl Drop for AnimationCloseDrafts {
    fn drop(&mut self) {
        if !self.entries.is_empty()
            && let Some(pool) = bevy::tasks::AsyncComputeTaskPool::try_get()
        {
            let rows = std::mem::take(&mut self.entries);
            let files = std::mem::take(&mut self.files);
            pool.spawn(async move {
                drop((rows, files));
            })
            .detach();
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
    pub fn push(&mut self, label: String) {
        self.other.push(label);
    }

    pub fn include_animation(&mut self, count: usize, draft: Option<Arc<AnimationCloseDrafts>>) {
        self.animation_at = self.other.len();
        self.animation_count = count;
        self.animation = draft;
    }

    fn animation_entries(&self) -> &[(PathBuf, String)] {
        self.animation
            .as_ref()
            .map_or(&[], |animation| animation.entries.as_slice())
    }

    pub fn animation(&self) -> Option<&Arc<AnimationCloseDrafts>> {
        self.animation.as_ref()
    }

    pub fn len(&self) -> usize {
        self.other.len() + self.animation_count
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn iter(&self) -> impl Iterator<Item = &String> {
        self.other[..self.animation_at]
            .iter()
            .chain(self.animation_entries().iter().map(|(_, label)| label))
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
        self.same_animation(previous)
            && self.animation_at == previous.animation_at
            && self.other == previous.other
    }

    pub fn outline(&self) -> String {
        self.outline_with(|label| label.into())
    }

    /// 仅调整普通条目的呈现。保存诊断仍用原标签，动画直接复用分帧拼好的正文。
    pub fn outline_with(&self, display: impl Fn(&str) -> std::borrow::Cow<'_, str>) -> String {
        let mut outline = self.other[..self.animation_at]
            .iter()
            .map(|label| format!("• {}", display(label)))
            .collect::<Vec<_>>()
            .join("\n");
        if let Some(animation) = self.animation.as_ref() {
            if !outline.is_empty() {
                outline.push('\n');
            }
            outline.push_str(&animation.outline);
        }
        for label in &self.other[self.animation_at..] {
            if !outline.is_empty() {
                outline.push('\n');
            }
            outline.push_str("• ");
            outline.push_str(&display(label));
        }
        outline
    }
}

impl std::ops::Index<usize> for ProjectUnsavedDocuments {
    type Output = String;

    fn index(&self, index: usize) -> &Self::Output {
        if index < self.animation_at {
            return &self.other[index];
        }
        let index = index - self.animation_at;
        let animation = self.animation_entries();
        if let Some((_, label)) = animation.get(index) {
            return label;
        }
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
    pub animation_queue_at: usize,
    pub animation_inventory_pending: bool,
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

pub use super::{ProjectAuthorAdapter, ProjectAuthorDocument, ProjectAuthorSnapshot};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SaveTarget {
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
pub struct SaveItem {
    pub target: SaveTarget,
    pub label: String,
}

impl ProjectCloseSnapshot {
    pub const ANIMATION_INVENTORY_PENDING: &str = "正在核对全部动画草稿";

    /// 关闭与试玩都要等盘点完成。保存队列则可保留意图并等待下一轮采集。
    pub fn wait_for_inventory(&mut self) {
        if self.animation_inventory_pending {
            self.pending(Self::ANIMATION_INVENTORY_PENDING);
        }
    }

    pub fn preview_blocker(mut self, items: &[SaveItem], external_dirty: bool) -> Option<String> {
        self.wait_for_inventory();
        if let Some(reason) = self.blocked.or(self.pending) {
            return Some(format!("工程预览暂不可用：{reason}"));
        }
        if external_dirty {
            return Some(
                "当前场景含尚未接入工程内存来源的外部领域草稿，请先在原作者工具保存后再预览".into(),
            );
        }
        // 已停放的场景与独立预设草稿不会改变玩法世界，应用作者需要明确的内存来源。
        items
            .iter()
            .find(|item| matches!(item.target, SaveTarget::Domain(..)))
            .map(|item| {
                format!(
                    "{} 尚未接入当前场景的内存快照，请先在原作者工具中保存后再预览",
                    item.label
                )
            })
    }

    pub fn pending(&mut self, detail: impl Into<String>) {
        self.pending.get_or_insert_with(|| detail.into());
    }

    pub fn blocked(&mut self, detail: impl Into<String>) {
        self.blocked.get_or_insert_with(|| detail.into());
    }

    pub fn draft(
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

#[derive(Clone)]
pub enum SaveStage {
    SelectingScene,
    Submitted { scene: Option<SceneSaveWait> },
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn close_outline_keeps_animation_snapshot_and_original_labels() {
        let mut drafts = ProjectUnsavedDocuments::default();
        drafts.push("甲".into());
        let mut animation = AnimationCloseDrafts::default();
        animation.outline = "• 动画".into();
        drafts.include_animation(1, Some(Arc::new(animation)));
        drafts.push("乙".into());
        assert_eq!(drafts.outline_with(|name| format!("Preset: {name}").into()), "• Preset: 甲\n• 动画\n• Preset: 乙");
        assert_eq!(drafts.outline(), "• 甲\n• 动画\n• 乙");
    }

    #[test]
    fn embedded_play_preserves_isolated_document_drafts_without_claiming_their_preview_is_gameplay()
    {
        let requires_external_projection = |target: &SaveTarget| {
            let item = SaveItem {
                target: target.clone(),
                label: "测试文档".into(),
            };
            ProjectCloseSnapshot::default()
                .preview_blocker(&[item], false)
                .is_some()
        };
        let map = feathrise_scene_content::SceneId::parse("MAP-current").unwrap();
        let other = feathrise_scene_content::SceneId::parse("MAP-parked").unwrap();
        assert!(!requires_external_projection(&SaveTarget::Scene(map)));
        assert!(!requires_external_projection(
            &SaveTarget::GlobalEnvironment
        ));
        for target in [
            SaveTarget::Scene(other),
            SaveTarget::Documents,
            SaveTarget::Animation("clip.glb".into()),
            SaveTarget::Surface(1),
            SaveTarget::Vegetation(1),
            SaveTarget::Water(1),
            SaveTarget::Building(1),
        ] {
            assert!(
                !requires_external_projection(&target),
                "原隔离文档及停放场景不应新增强制保存门"
            );
        }
        assert!(requires_external_projection(&SaveTarget::Domain(
            "unknown-gameplay",
            1
        )));
    }
}
