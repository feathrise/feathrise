//! 场景、预设及文件共用的中央页面与常驻标签行。
use bevy::prelude::*;

/// 场景、文件与预设共用的顶部固定标签行，不随活动正文显隐。
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct PresetWorkspaceTabBar;

/// 永久场景视口页；仅活动标签为场景时参与布局。
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct PresetWorkspaceScenePage;
