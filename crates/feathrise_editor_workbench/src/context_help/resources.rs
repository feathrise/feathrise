//! 帮助只记本次查看来源及鼠标归属，不写设置、场景或撤销历史。

use super::types::{HelpPage, HelpTarget};
use bevy::prelude::*;

#[derive(Resource, Default)]
pub struct EditorContextHelpState {
    pub active: Option<HelpTarget>,
    pub page: Option<HelpPage>,
    pub hovered: bool,
    pub captured_this_frame: bool,
    pub generation: u64,
    pub from_settings: bool,
    /// 记录打开时的物理鼠标位置；阅读和滚动期间不追随鼠标，避免浮层逃离指针。
    pub pointer: Option<Vec2>,
    pub numeric_mouse: feathrise_editor_core::SceneEditorNumericScrubMouseGuard,
}

impl EditorContextHelpState {
    pub fn overlays_viewport(&self) -> bool { self.active.is_some() }
    pub fn owns_mouse(&self) -> bool {
        (self.active.is_some() && self.hovered) || self.captured_this_frame
    }

    pub fn blocks_modal_input(&self) -> bool {
        (self.active.is_some() && self.from_settings) || self.captured_this_frame
    }
}
