//! 人形绑骨、骨架校正及绑定预览。文件选择和场景结构写权限由宿主负责。
use bevy::prelude::*;
use feathrise_editor_core::SceneEditorSystemSet;
use feathrise_editor_glb_model::rigging::{resources, types};
use feathrise_editor_scene_model::rigging::{self as context, RigScenes, RigStage, RigHost, RigPublished, RigWorkspaceAction};
mod scene;
mod landmarks;
mod manual;
mod collections;
mod humanoid;
mod systems;

pub struct RigPanelPlugin;
impl Plugin for RigPanelPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(scenes());
    }
}

pub fn scenes() -> RigScenes {
    RigScenes {
        sidebar_page: || Box::new(scene::sidebar_page()),
        launch: || Box::new(scene::launch()),
        manual_entry: || Box::new(scene::manual_entry()),
        motion_properties_host: || Box::new(scene::motion_properties_host()),
    }
}

pub struct RiggingPlugin;
impl Plugin for RiggingPlugin {
    fn build(&self, app: &mut App) {
        use SceneEditorSystemSet::{Input, Tasks, Presentation};
        app.init_resource::<resources::RiggingState>()
            .init_resource::<RigHost>()
            .add_message::<RigWorkspaceAction>()
            .add_message::<RigPublished>()
            .init_resource::<context::HumanoidHost>()
            .add_message::<context::HumanoidSubmit>()
            .add_message::<context::ManualSubmit>()
            .add_systems(Update, humanoid::input.in_set(RigStage::Humanoid).in_set(Input))
            .add_systems(Update, manual::input.after(RigStage::Landmarks).in_set(RigStage::Manual).in_set(Input))
            .add_systems(Update, systems::actions.in_set(RigStage::Actions).in_set(Input))
            .add_systems(Update, landmarks::input.in_set(RigStage::Landmarks).in_set(Input))
            .add_systems(Update, systems::poll.in_set(RigStage::Poll).in_set(Tasks))
            .add_systems(Update, systems::sync_sidebar.before(systems::present).in_set(RigStage::Sidebar).in_set(Presentation))
            .add_systems(Update, (systems::present, landmarks::present, manual::mount, manual::pages, collections::present)
                .in_set(RigStage::Present).in_set(Presentation));
    }
}

#[cfg(feature = "validation")]
pub mod validation {
    pub use crate::humanoid::{Action, Field};
}

#[cfg(feature = "test-support")]
pub mod test_support {
    pub use crate::landmarks::input as landmark_input;
}
