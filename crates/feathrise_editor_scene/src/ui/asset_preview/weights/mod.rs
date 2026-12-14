//! 蒙皮权重工作区。绑定原模型资产身份，复用中央视口和动作容器。

mod commands;
mod fields;
mod input;
mod morph;
pub(crate) mod panel;
mod posed;
mod preview;
#[cfg(test)]
mod render_pose_probe;
#[cfg(test)]
mod render_morph_probe;
#[cfg(feature = "validation")]
mod problem_validation;
pub(crate) mod project_close;
mod resources;
mod restore;
mod skeleton;
mod systems;
#[cfg(feature = "validation")]
mod validation;

pub(crate) use fields::parameter_toolbar;
pub(in crate::ui) use commands::{RequestWeightCommand, WeightCommandStatus, WeightCommands};
pub(crate) use resources::TreePick;
pub(crate) use resources::WeightEditor;
#[cfg(feature = "validation")]
pub(super) use validation::install as install_validation;
#[cfg(feature = "validation")]
pub(crate) use validation::{PoseTarget, validation_weights};
#[cfg(feature = "validation")]
pub(crate) use preview::{draw_diagnostic, heat_covers_skin};

use crate::SceneEditorSystemSet;
use bevy::prelude::*;

pub(super) fn install(app: &mut App) {
    app.init_resource::<WeightEditor>()
        .init_resource::<preview::WeightPreview>()
        .add_message::<TreePick>()
        .add_message::<RequestWeightCommand>()
        .add_message::<AssetEvent<bevy::gltf::Gltf>>()
        .add_observer(preview::ready)
        .add_systems(Update,
            (systems::actions, input::input).chain()
                .after(super::workspace::actions)
                .after(super::interaction::handle_asset_preview_actions)
                .after(crate::ui::file_manager::FileManagerInput)
                .after(super::gltf_tree::weight_row_input)
                .before(super::animation::AnimationInputHost) // 权重接管后再发布同帧的动画输入资格。
                .before(super::opening::open)
                .before(super::navigation::control_asset_preview)
                .before(crate::ui::numeric_scrub_mouse_guard::update_scene_editor_numeric_scrub_mouse_guard)
                .in_set(SceneEditorSystemSet::Input))
        .add_systems(Update,
            commands::receive
                .after(crate::ui::actions::handle_editor_action_buttons)
                .after(crate::ui::actions::handle_editor_shortcuts)
                .after(input::input)
                .in_set(SceneEditorSystemSet::Input))
        .add_systems(Update,
            fields::input
                .run_if(resource_exists::<Messages<feathrise_editor_ui::NumericInputCommitted>>)
                .in_set(SceneEditorSystemSet::Input))
        .add_systems(Update,
            (fields::setup, input::setup_overlay)
                .in_set(SceneEditorSystemSet::Tasks))
        // 权重回执必须等本帧姿态与显隐传播结束后再复核，随后同帧刷新预览。
        .add_systems(PostUpdate, systems::poll
            .after(bevy::transform::TransformSystems::Propagate)
            .after(bevy::camera::visibility::VisibilitySystems::VisibilityPropagate)
            .before(preview::update))
        .add_systems(Update,
            systems::sync_sidebar.before(crate::ui::sidebars::sync_editor_sidebar_presentation)
                .in_set(SceneEditorSystemSet::Presentation))
        .add_systems(Update,
            (panel::present.in_set(panel::WeightToolBinding).after(systems::sync_sidebar)
                .after(feathrise_editor_animation_model::assembly::AnimationSystems::Presentation), input::present_overlay,
                fields::sync.run_if(resource_exists::<Messages<feathrise_editor_ui::NumericInputSetValue>>))
                .in_set(SceneEditorSystemSet::Presentation))
        .add_systems(PostUpdate, preview::update)
        .add_systems(PostUpdate, posed::capture.after(preview::update)
            .after(bevy::transform::TransformSystems::Propagate)
            .after(bevy::camera::visibility::VisibilitySystems::VisibilityPropagate));
    skeleton::install(app);
    morph::install(app);
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::system::{IntoSystem, System};

    #[test]
    fn weight_systems_initialize_with_shared_workbench_context() {
        let mut world = World::new();
        // 使用实际系统签名，覆盖公共视口与源模型文档的查询和资源借用。
        IntoSystem::into_system(systems::actions).initialize(&mut world);
        IntoSystem::into_system(systems::poll).initialize(&mut world);
        IntoSystem::into_system(input::input).initialize(&mut world);
        IntoSystem::into_system(input::present_overlay).initialize(&mut world);
        IntoSystem::into_system(preview::update).initialize(&mut world);
        IntoSystem::into_system(posed::capture).initialize(&mut world);
        IntoSystem::into_system(panel::present).initialize(&mut world);
        IntoSystem::into_system(fields::sync).initialize(&mut world);
        IntoSystem::into_system(commands::receive).initialize(&mut world);
    }
}
