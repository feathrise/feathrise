//! 工程动作请求、源身份与作者会话待选片段。

use bevy::prelude::*;
use feathrise_editor_assets::files::safe_asset_path;
use feathrise_editor_core::PresetWorkspaceTab;
use std::path::{Path, PathBuf};

use super::{media::{AssetPreviewState, AssetPreviewWorkspace, AssetPreviewModelTarget}, resources::AnimationEditorState};

#[path = "tree_selection.rs"]
mod tree_selection;
pub use tree_selection::{GlbNodeTransform, GlbTreeAction, GlbTreeProperties, GlbTreeRow, GlbTreeSelection, OpenTreeClip};

/// 右键菜单只交接按下行和面板身份。实际冻结、粘贴、版本复核共用面板命令。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GlbObjectContext {
    pub tab: u64,
    pub path: PathBuf,
    pub project: super::host::AnimationProjectIdentity,
    pub version: super::resources::AnimationDocumentVersion,
    pub selection: u64,
    pub clipboard: Option<super::resources::AnimationDocumentVersion>,
}

#[derive(Resource, Default)]
pub struct GlbObjectMenu(pub Option<GlbObjectContext>);

/// Some(row) 复制实际命中的节点，None 粘贴到独立标签的文件根。
#[derive(Message, Clone)]
pub struct GlbObjectCommand(pub GlbObjectContext, pub Option<GlbTreeRow>);

/// 路径随文件改名同步，标签 ID 用于拒绝关页后同名重开的迟到拖入。
#[derive(Component)]
pub struct GlbContentDropTarget(pub String, pub u64);

/// 依赖与体检只提交来源身份。场景树使用同一份已发布目录查找、展开和选中，不按显示名猜测。
#[derive(Event, Clone)]
pub struct RevealGlbResource {
    pub owner: crate::data::GlbResourceId,
    pub version: crate::resources::AnimationDocumentVersion,
    pub tab: Option<u64>,
    pub target: Option<u64>,
    pub generation: Option<u64>,
    pub revision: u64,
    pub cancel: std::sync::Weak<std::sync::atomic::AtomicBool>,
}

/// GLB 对象属性复制单个网格节点，目标修权页只读该版本，绝不移动或保存服装源。
#[derive(Resource, Default)]
pub struct GarmentClipboard(pub Option<GarmentCopy>);

#[derive(Clone)]
pub struct GarmentCopy {
    pub document: std::sync::Arc<super::data::AnimationDocument>,
    pub node: usize,
    pub root: PathBuf,
}

#[derive(Message, Clone)]
pub struct PreviewRigAnimation {
    pub model_path: String,
    pub animation_path: String,
    pub clip_index: usize,
    pub host_path: String,
    pub host_generation: u64,
    pub host_tab: u64,
    pub asset_root: PathBuf,
    pub recheck_source: bool,
}

impl PreviewRigAnimation {
    pub fn matches(
        &self,
        preview: &AssetPreviewState,
        media: &AssetPreviewWorkspace,
        tab: PresetWorkspaceTab,
        asset_root: &Path,
    ) -> bool {
        self.asset_root == asset_root
            && media.active(tab)
            && media.expanded.as_ref().is_some_and(|entry| {
                entry.id == self.host_tab && entry.path == self.host_path
            })
            && preview.selected_path.as_deref() == Some(self.host_path.as_str())
            && preview.external_preview.is_none()
            && preview.model.as_ref().is_some_and(|model| {
                model.generation == self.host_generation && model.target == AssetPreviewModelTarget::Scene0
            })
    }

    pub fn same_assets(&self, other: &Self) -> bool {
        self.host_tab == other.host_tab
            && self.host_path == other.host_path
            && self.host_generation == other.host_generation
            && self.asset_root == other.asset_root
            && self.model_path == other.model_path
            && self.animation_path == other.animation_path
    }
}

pub struct RigPreviewRequest {
    pub ticket: u64,
    pub source: PathBuf,
    pub request: PreviewRigAnimation,
    pub ready: bool,
    pub failed: bool,
}

pub fn checked_clip_path(root: &Path, path: &str) -> Result<PathBuf, String> {
    let path = safe_asset_path(root, path)?;
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("glb"))
    {
        return Err("动作预览需要工程资产中的 GLB 文件".into());
    }
    Ok(path)
}

pub struct DirectoryPick {
    pub root: PathBuf,
    pub source: PathBuf,
    pub tab: u64,
    pub action: DirectoryAnimationAction,
    pub recheck_source: bool,
}

/// 场景树明确点到的 GLB 节点。载入原文件后仍要核对节点所在路径和网格。
pub struct SourceAnimationNode {
    pub index: usize,
    pub path: Vec<String>,
    pub mesh_index: Option<u32>,
}

/// 磁盘数组压缩后，同一数字可能指向另一个片段。冻结树行使用的编号方式及名称再开时间轴。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceAnimationClip {
    Disk(usize),
    Draft(usize),
}

impl SourceAnimationClip {
    pub fn position(self, session: &super::resources::Session, name: &str) -> Option<usize> {
        match self {
            Self::Disk(index) => session.clip_from_source(index)
                .filter(|_| session.document.disk_clip_name_matches(index, name)),
            Self::Draft(id) => session.document.clip_position(id)
                .filter(|&position| session.document.clips[position].name == name),
        }
    }
}

pub enum DirectoryAnimationAction {
    Preview(usize),
    /// 场景树中的引用片段必须复验来源编号和名称，不能直接把行号当作磁盘动画序号。
    OpenTimeline(SourceAnimationClip, String),
    Edit { clip: Option<(SourceAnimationClip, String)>, node: Option<SourceAnimationNode> },
    Create { node: Option<SourceAnimationNode> },
    EnterCreated { clip_index: usize, node: Option<SourceAnimationNode> },
}

impl DirectoryAnimationAction {
    pub fn is_preview(&self) -> bool {
        matches!(self, Self::Preview(_) | Self::OpenTimeline(..))
    }
}

impl AnimationEditorState {
    pub fn queue_directory_pick(
        &mut self, root: PathBuf, source: PathBuf, tab: u64, clip_index: usize,
    ) {
        self.queue_directory_animation(root, source, tab, DirectoryAnimationAction::Preview(clip_index));
    }

    pub fn queue_directory_animation(
        &mut self, root: PathBuf, source: PathBuf, tab: u64, action: DirectoryAnimationAction,
    ) {
        self.stop_rig_preview();
        let recheck_source = self.sessions.contains_key(&source)
            || self.work.as_ref().is_some_and(|work| work.path == source);
        if self.failed.as_ref() == Some(&source) {
            self.failed = None;
        }
        self.directory_pick = Some(DirectoryPick {
            root, source, tab, action, recheck_source,
        });
    }

    pub fn cancel_directory_pick(&mut self) {
        self.directory_pick = None;
    }
}
