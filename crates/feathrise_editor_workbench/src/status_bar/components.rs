//! 底栏、非模态详情浮层与独立滚动区的固定组件。

use bevy::prelude::*;

use super::types::{StatusAction, StatusTextRole};

pub use feathrise_editor_ui::PanelStatusText; // 领域状态在分库中声明，底栏统一采用同一标记。

#[derive(Component, Clone, Default)]
pub struct StatusFooter;

/// 普通状态与切换场景进度共用底栏空间；详情入口独立于此容器，切换场景时仍可访问。
#[derive(Component, Clone, Default)]
pub struct StatusFooterContent;

pub use feathrise_editor_scene_model::workbench::StatusPopup;

#[derive(Component, Clone, Default)]
pub struct StatusPopupHeader;

#[derive(Component, Clone, Default)]
pub struct StatusPopupFooter;

#[derive(Component, Clone, Default)]
pub struct StatusDetailScroll;

#[derive(Component, Clone, Default)]
pub struct StatusReceiptNavigation;

#[derive(Component, Clone, Default)]
pub struct StatusText(pub StatusTextRole);

#[derive(Component, Clone, Default)]
pub struct StatusButton(pub StatusAction);
