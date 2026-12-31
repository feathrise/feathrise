//! 动画作者插件，负责 GLB 动作、时间轴、姿势编辑与有界双容器预览。

use bevy::prelude::*;
use feathrise_editor_animation_model::{
    assembly::{AnimationOperations, AnimationScenes, AnimationSystems},
    host::AnimationHost,
    resources::AnimationEditorState,
};
use feathrise_editor_animation_model::{data, resources, types};
use feathrise_editor_core::SceneEditorSystemSet;

mod binding;
mod clip_management;
#[cfg(feature = "validation")]
pub use clip_management::{event_buttons, event_fields};
mod composition;
pub use composition::{GlbHealth, GlbHealthAction};
mod components;
mod context;
mod curve_editor;
mod control;
mod docking;
mod drive;
mod editing;
mod mix;
mod motion;
mod mounted;
#[cfg(feature = "validation")]
pub use motion::generate as generate_humanoid_motions;
mod kinematics; // 末端 IK、区间锁脚与姿势镜像共用现有姿势和动画历史。
#[cfg(test)]
mod kinematics_tests;
#[cfg(test)]
mod editor_tests;
#[cfg(test)]
mod publication_tests;
mod pose;
mod pose_library;
mod motion_path;
mod presentation;
mod preview;
mod quality;
mod request;
mod rig;
mod retarget;
mod root_motion;
mod rig_controls;
mod scene;
mod skeleton;
mod timeline;
mod timeline_dock;

#[cfg(any(test, feature = "runtime_test_support"))]
pub mod test_support;
#[cfg(any(feature = "runtime_test_support", feature = "validation"))]
pub mod workflow_validation;

#[cfg(feature = "validation")]
pub use components::{AnimationButton, AnimationAction, AnimationNumericInput, AnimationNumericField, RigAction, RigField};
#[cfg(feature = "validation")]
pub use {clip_management::{mix_menu_button, quality_menu_button}, components::{MixAction, MixField, QualityAction}};
#[cfg(feature = "validation")]
pub use docking::{ProjectClipProperties, project_clip_properties, properties_panel_visible};
#[cfg(feature = "validation")]
pub use preview::{RigAnimationProbe, rig_animation_diagnostic, rig_animation_probe};
#[cfg(feature = "validation")]
pub use pose::{animation_handles_submitted, animation_overlay_submitted};
#[cfg(feature = "validation")]
pub use request::{active_project_clip, rig_animation_identity};
#[cfg(feature = "validation")]
pub use timeline_dock::{AnimationTimelineDockProbe, timeline_dock_probe};

pub struct AnimationEditorPlugin;

fn operations() -> AnimationOperations {
    AnimationOperations {
        mount: mounted::mount,
        release: mounted::release,
        rebind: mounted::rebind,
        select: request::select,
        save: drive::launch_save,
    }
}

impl Plugin for AnimationEditorPlugin {
    fn build(&self, app: &mut App) {
        install_controls(app);
        curve_editor::install(app);
        composition::install(app);
        app.init_resource::<AnimationEditorState>()
            .insert_resource(scenes())
            .insert_resource(operations())
            .add_systems(
                Update,
                drive::drive
                    .in_set(AnimationSystems::Drive)
                    .in_set(SceneEditorSystemSet::Tasks),
            )
            .add_systems(
                Update,
                (
                    scene::setup_numeric_inputs,
                    docking::sync,
                    timeline_dock::sync,
                    presentation::sync,
                    clip_management::sync,
                )
                    .chain()
                    .in_set(AnimationSystems::Presentation)
                    .in_set(SceneEditorSystemSet::Presentation),
            );
        preview::install(app);
        binding::install(app);
        pose::install(app);
    }
}

fn install_controls(app: &mut App) {
    if !app.is_plugin_added::<feathrise_editor_ui::animation_timeline::TimelineDockInputPlugin>() {
        app.add_plugins(feathrise_editor_ui::animation_timeline::TimelineDockInputPlugin);
    }
    app.init_resource::<AnimationHost>()
        .init_resource::<timeline_dock::Layout>()
        .init_resource::<timeline::InputBinding>()
        .init_resource::<clip_management::ClipManagement>()
        .init_resource::<pose_library::PoseLibrary>()
        .add_systems(Update, pose_library::poll.in_set(SceneEditorSystemSet::Tasks))
        .configure_sets(Update, feathrise_editor_ui::animation_timeline::TimelineViewInputSet::Prepare
            .before(AnimationSystems::Input))
        .configure_sets(Update, feathrise_editor_ui::animation_timeline::TimelineViewInputSet::Input
            .after(control::input).after(clip_management::input))
        .add_systems(Update, timeline::prepare
            .in_set(AnimationSystems::ProjectTimeline)
            .in_set(feathrise_editor_ui::animation_timeline::TimelineViewInputSet::Prepare)
            .in_set(SceneEditorSystemSet::Input))
        .add_systems(
            Update,
            (control::input, clip_management::input,
                timeline::apply.in_set(feathrise_editor_ui::animation_timeline::TimelineViewInputSet::Apply))
                .chain()
                .in_set(AnimationSystems::Input)
                .in_set(SceneEditorSystemSet::Input),
        )
        .add_systems(PostUpdate, timeline_dock::publish_target.after(bevy::ui::UiSystems::PostLayout));
}

/// 兼容测试与实际窗口采用同一组原位挂载布局。
pub fn scenes() -> AnimationScenes {
    AnimationScenes {
        inline_panel: || {
            Box::new(bsn! {
                docking::InlineAnimationHost
                Node { width: percent(100), min_width: px(0), flex_shrink: 0.0, flex_direction: FlexDirection::Column }
                Children [@scene::panel()]
            })
        },
        timeline_dock: || Box::new(timeline_dock::scene()),
        properties_host: || Box::new(docking::properties_host()),
        binding_properties_host: || Box::new(docking::binding_properties_host()),
        material_slots: || Box::new(composition::material_slots()),
    }
}
