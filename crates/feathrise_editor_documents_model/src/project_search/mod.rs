//! 搜索插件向工作台提供可见状态、只读问题和当帧意图。任务与可编辑会话留在搜索插件。
mod messages;
mod resources;
mod types;
pub use messages::{CheckMissingAssets, LocateMissingAsset, OpenAssetReferences, SceneGlbWritten};
pub use resources::*;
pub use types::*;
use bevy::prelude::*;
use feathrise_editor_core::PresetWorkspaceTab;

pub const REFERENCES_TAB: PresetWorkspaceTab = PresetWorkspaceTab::Domain("feathrise.asset-references", 0);

#[derive(Component, Copy, Clone, PartialEq, Eq)]
pub enum ReferenceTabAction {
    Activate,
    Close,
}

/// 场景先核验输入与返回目标，再转交文件激活。挂载阶段需先归还浮窗借用的唯一表单。
#[derive(SystemSet, Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum SearchStage {
    Input,
    Open,
    Replace,
    Mount,
}
