//! 着色控件和唯一作者相机的提取参数；不向世界Mesh挂临时材质。
use super::types::ShadingAction;
use bevy::prelude::*;
pub use feathrise_scene_core::author_view::ShadingView;

pub use super::super::ViewShadingRoot;

#[derive(Component)]
pub struct ShadingToolbarRoot;

#[derive(Component)]
pub struct ShadingMenu;
#[derive(Component)]
pub struct ShadingButton(pub ShadingAction);
#[derive(Component)]
pub struct ShadingOptionText(pub ShadingAction);
