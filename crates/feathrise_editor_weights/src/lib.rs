//! 蒙皮权重工作区、姿态采样与预览，由编辑器宿主和场景插件并列安装。

use bevy::prelude::*;
use feathrise_editor_weights_model::WeightPanelScenes;

mod scene;

pub struct WeightPanelPlugin;

impl Plugin for WeightPanelPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(scenes());
    }
}

/// 正式插件和布局夹具使用同一套实体构造和字体依赖。
pub fn scenes() -> WeightPanelScenes {
    WeightPanelScenes {
        panel: || Box::new(scene::sidebar_page()),
        entry: |action| Box::new(scene::entry(action)),
    }
}

use feathrise_editor_core::SceneEditorSystemSet;
use feathrise_editor_weights_model::{
    host::{RequestWeightCommand, WeightHandoff, WeightStage, WeightToolBinding, WeightHost},
    session as resources, TreePick, WeightEditor,
};

mod animation {
    pub(super) use feathrise_editor_animation_model::{
        resources::{AnimationEditorState, BindingState as WeightBinding},
        preview::PreviewRuntime as AnimationPreviewRuntime,
    };
}
mod commands;
mod fields;
mod garment;
mod handoff;
mod input;
mod morph;
mod panel;
mod posed;
mod preview;
mod restore;
mod skeleton;
mod systems;

/// 静态栏位也能用于独立检查器，只有编辑器装配有状态的编辑流程。
pub struct WeightEditorPlugin;
impl Plugin for WeightEditorPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<WeightHost>()
            .insert_resource(WeightHandoff { commit: handoff::commit_for_blender, discard: handoff::discard_for_blender })
            .init_resource::<WeightEditor>()
            .init_resource::<preview::WeightPreview>()
            .add_message::<TreePick>()
            .add_message::<RequestWeightCommand>()
            .add_message::<AssetEvent<bevy::gltf::Gltf>>()
            .add_observer(preview::ready)
            .add_systems(Update,
                (systems::actions, input::input).chain()
                    .in_set(WeightStage::Input)
                    .in_set(SceneEditorSystemSet::Input))
            .add_systems(Update,
                commands::receive
                    .in_set(WeightStage::Commands)
                    .after(input::input)
                    .in_set(SceneEditorSystemSet::Input))
            .add_systems(Update,
                fields::input.in_set(WeightStage::Fields)
                    .run_if(resource_exists::<Messages<feathrise_editor_ui::NumericInputCommitted>>)
                    .in_set(SceneEditorSystemSet::Input))
            .add_systems(Update,
                (fields::setup, input::setup_overlay)
                    .in_set(SceneEditorSystemSet::Tasks))
            // 权重回执必须等本帧姿态与显隐传播结束后再复核，随后同帧刷新预览。
            .add_systems(PostUpdate, systems::poll.in_set(WeightStage::Poll)
                .after(bevy::transform::TransformSystems::Propagate)
                .after(bevy::camera::visibility::VisibilitySystems::VisibilityPropagate)
                .before(preview::update))
            .add_systems(Update,
                systems::sync_sidebar.in_set(WeightStage::Sidebar)
                    .in_set(SceneEditorSystemSet::Presentation))
            .add_systems(Update,
                (panel::present.in_set(WeightToolBinding).after(systems::sync_sidebar)
                    .after(feathrise_editor_animation_model::assembly::AnimationSystems::Presentation), input::present_overlay,
                    garment::sync.after(systems::sync_sidebar),
                    fields::sync.run_if(resource_exists::<Messages<feathrise_editor_ui::NumericInputSetValue>>))
                    .in_set(WeightStage::Present).in_set(SceneEditorSystemSet::Presentation))
            .add_systems(PostUpdate, preview::update)
            .add_systems(PostUpdate, posed::capture.after(preview::update)
                .after(bevy::transform::TransformSystems::Propagate)
                .after(bevy::camera::visibility::VisibilitySystems::VisibilityPropagate));
        skeleton::install(app);
        morph::install(app);
    }
}

#[cfg(feature = "validation")]
pub mod validation {
    pub mod preview {
        pub use crate::preview::{WeightPreview, draw_diagnostic, heat_covers_skin, drawn, settled};
    }
    pub mod skeleton {
        pub use crate::skeleton::{joint_markers, lock_markers, draw_diagnostic, submitted, joint_point, bone_point};
    }
}

#[cfg(feature = "test-support")]
pub mod test_support {
    use super::*;
    pub use crate::{commands::weight_history, panel::ViewportTools, morph::{offset,check_rendered},
        systems::queue, skeleton::BoneTargets};

    pub fn install_poll(app: &mut App) {
        app.add_systems(PostUpdate, systems::poll.in_set(WeightStage::Poll));
    }

    pub fn install_commands(app: &mut App) {
        app.add_systems(Update, commands::receive.in_set(WeightStage::Commands));
    }

    pub fn install_input(app: &mut App) {
        app.add_systems(Update, input::input.in_set(WeightStage::Input));
    }

    pub fn run_input(world: &mut World) {
        use bevy::ecs::system::RunSystemOnce;
        world.run_system_once(input::input).unwrap();
    }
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
        IntoSystem::into_system(garment::sync).initialize(&mut world);
        IntoSystem::into_system(commands::receive).initialize(&mut world);
    }
}
