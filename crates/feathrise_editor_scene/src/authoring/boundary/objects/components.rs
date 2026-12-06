//! 空气墙属性及显式工具操作的控件标记。
use bevy::prelude::*;
use feathrise_editor_ui::InteractionButton;

#[derive(Component, Clone, Default)]
pub(super) struct WallPanelSlot;

#[derive(Component)]
pub(super) struct WallName;

#[derive(Component, Clone, Copy)]
pub(crate) enum WallControls {
    Create,
    Finish,
    PlaceExisting,
    ToggleClosed,
}

#[derive(Component, Clone, Copy)]
#[require(InteractionButton)]
pub(super) enum Action {
    PlaceExisting,
    Create,
    Finish,
    Copy,
    Delete,
    Enabled,
    Visible,
    Rename,
    ToggleClosed,
}

impl Action {
    pub(super) fn is_tool(self) -> bool {
        matches!(self, Self::PlaceExisting | Self::Create | Self::Finish)
    }
}
