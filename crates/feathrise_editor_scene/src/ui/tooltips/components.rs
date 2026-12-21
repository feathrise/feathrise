//! 顶栏及视口按钮的只读提示身份，与固定浮层节点分离。

use bevy::prelude::*;

pub(crate) use feathrise_editor_scene_model::workbench::{EditorTooltipTarget, SceneTreeName, TooltipHeader};

pub(super) use feathrise_editor_scene_model::workbench::{TooltipElement, TooltipPopup};

#[derive(Component, Clone, Copy, Default)]
#[require(TooltipElement)]
pub(super) enum TooltipText {
    #[default]
    Title,
    Description,
    Reason,
}
