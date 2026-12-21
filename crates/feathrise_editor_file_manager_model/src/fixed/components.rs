//! 工程目录的内部内容容器、固定可见文件行和轻量筛选字段。

use super::types::{ProjectBrowserView, ProjectFileAction};
use bevy::prelude::Component;

#[derive(Component, Clone, Copy, Default)]
pub struct ProjectBrowserContent(pub ProjectBrowserView);

#[derive(Component, Clone, Copy, Default)]
pub struct ProjectFileActionButton(pub ProjectFileAction);

#[derive(Component, Clone, Copy, Default)]
pub struct DirectoryActionButton(pub ProjectFileAction);

#[derive(Component, Clone, Copy, Default)]
pub struct DirectoryPath(pub ProjectBrowserView);

#[derive(Component, Clone, Copy, Default)]
pub struct ProjectFileList {
    pub spawned_rows: usize,
}

#[derive(Component, Clone, Copy, Default)]
pub struct ProjectFileRow {
    pub slot: usize,
    pub entry_index: Option<usize>,
    pub revision: u64,
    pub viewport_revision: u64,
}

#[derive(Component, Clone, Copy, Default)]
pub struct ProjectFileRowText;

#[derive(Component, Clone, Copy, Default)]
pub struct ProjectFileRowIcon;

#[derive(Component, Clone, Copy, Default)]
pub struct ProjectFileFolderText;

#[derive(Component, Clone, Copy, Default)]
pub struct ProjectFileSummaryText;

#[derive(Component, Clone, Copy, Default)]
pub struct ProjectFileStatusText;

#[derive(Component, Clone, Copy, Default)]
pub struct ProjectFileSelectionText;

#[derive(Component, Clone, Copy, Default)]
pub struct ProjectFileFilter;

#[derive(Component, Clone, Default)]
pub struct FilenameHint;

/// 右侧当前资产目录文本。
#[derive(Component, Clone, Copy, Default)]
pub struct SceneEditorAssetFolderText;
