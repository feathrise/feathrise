//! 模式与选项随各自视图保存，工作台只共享一次性的菜单交互。
use super::types::{ShadingAction, ViewportShading};
use crate::viewport::components::ViewportHost;
use bevy::prelude::*;

#[derive(Resource, Default)]
pub(crate) struct ShadingMenuState {
    pub(super) owner: Option<ViewportHost>,
}

/// 地形面板的平面着色与三角线只叠到目标表面。
#[derive(Resource, Default)]
pub(crate) struct ModelSurfaceDisplay {
    pub(crate) flat: bool,
    pub(crate) triangles: bool,
}

impl ShadingMenuState {
    pub(super) fn apply(&mut self, owner: ViewportHost, state: &mut ViewportShading, action: ShadingAction) {
        match action {
            ShadingAction::Mode(mode) => {
                state.mode = mode;
                self.owner = None;
            }
            ShadingAction::Menu => self.owner = (self.owner != Some(owner)).then_some(owner),
            ShadingAction::Xray => state.xray = !state.xray,
            ShadingAction::Cavity => state.cavity = !state.cavity,
            ShadingAction::Normals => state.normals = !state.normals,
            ShadingAction::Studio => state.studio = !state.studio,
            ShadingAction::Background => state.background = !state.background,
        }
    }

    pub(crate) fn open_for(&self, host: ViewportHost) -> bool {
        self.owner == Some(host)
    }
}
