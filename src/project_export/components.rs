//! 工程导出弹窗的固定控件标记；文件事务和构建状态由导出后台拥有。

use bevy::prelude::*;
use super::types::AssetMode;

#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ExportAction {
    Close,
    Browse,
    Start,
    Cancel,
    OpenDirectory,
    Assets(AssetMode),
    Profile(feathrise_editor_core::ProjectBuildProfile),
    Backend(crate::native_play::ProjectBuildBackend),
}

#[derive(Component)]
pub(super) struct ExportOverlay;
#[derive(Component)]
pub(super) struct ExportDestination;
#[derive(Component)]
pub(crate) struct ExportBody;
#[derive(Component)]
pub(super) struct ExportAssetHelp;
#[derive(Component)]
pub(super) struct ExportSaveStatus;
#[derive(Component)]
pub(super) struct ExportOutcome;
#[derive(Component)]
pub(super) struct ExportOutcomeDirectory;
#[derive(Component)]
pub(crate) struct ExportFeatureHost;
#[derive(Component)]
pub(crate) struct ExportLogHost;
#[derive(Component)]
pub(super) struct ExportActionLabel(pub ExportAction);
