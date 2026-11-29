//! 场景宿主的交互夹具借用原动画系统与控件身份。

use bevy::{ecs::system::IntoSystem, prelude::*, ui::RelativeCursorPosition};
use feathrise_editor_ui::{UiInteraction, animation_timeline::{TimelineLane, TimelineViewInput, TimelineViewRoot}};
use std::any::TypeId;

pub use crate::{
    components::{
        AnimationAction, AnimationButton, AnimationChannelButton, AnimationKeyButton,
        AnimationNumericField, AnimationNumericInput, AnimationPanel, AnimationPoseToolbar,
        AnimationTrack,
    },
    editing::copy,
    scene::{panel, pose_toolbar},
};

pub fn install_controls(app: &mut App) {
    crate::install_controls(app);
}

pub fn timeline_input_type() -> TypeId {
    crate::timeline::input.system_type_id()
}

/// 公共视区按实际时间轴根和可见轨道分派，轻量夹具也需要这层身份。
pub fn spawn_timeline_track(world: &mut World, row: Option<usize>, cursor: Vec2) -> Entity {
    let binding = world.resource::<crate::resources::AnimationEditorState>().revision;
    let root = world.spawn(TimelineViewRoot).id();
    world.spawn((
        crate::components::AnimationChannels, TimelineViewInput::default(),
        ChildOf(root), InheritedVisibility::VISIBLE,
        ComputedNode { size: Vec2::new(400.0, 48.0), inverse_scale_factor: 1.0, ..default() },
        RelativeCursorPosition { cursor_over: false, normalized: Some(Vec2::ZERO) },
    ));
    world.spawn((
        AnimationTrack { row, binding }, TimelineLane, ChildOf(root), InheritedVisibility::VISIBLE,
        ComputedNode { size: Vec2::new(400.0, 24.0), inverse_scale_factor: 1.0, ..default() },
        RelativeCursorPosition { cursor_over: true, normalized: Some(cursor) },
        UiInteraction::Hovered,
    )).id()
}

pub fn install_ui(app: &mut App) {
    app.add_systems(
        Update,
        (
            crate::scene::setup_numeric_inputs,
            crate::presentation::sync,
        )
            .chain(),
    );
}
