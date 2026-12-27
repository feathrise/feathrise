//! 编辑角色状态、切换和混合规则。沿用工作台的文件会话、GLB 预览和 SDK 播放器。

mod components;
mod edit;
mod graph;
mod preview;
mod resources;
mod systems;
mod types;
mod view;
#[cfg(test)]
mod tests;
#[cfg(any(test, feature = "test-support"))]
pub mod testing;
#[cfg(feature = "validation")]
pub mod validation;

use bevy::prelude::*;
use feathrise_editor_core::SceneEditorSystemSet;
use feathrise_editor_documents_model::session::{
    DocumentContext, DocumentStage, DocumentState,
    animation_controller::{ControllerActivity, ControllerPreviewRequest, is_path, owns_active_document},
};
use feathrise_editor_file_manager_model::messages::PickControllerClip;
use resources::{Playback, Studio};
use systems::{active, start, state_conditions};
use types::*;

pub struct AnimationControllerPlugin;

impl Plugin for AnimationControllerPlugin {
    fn build(&self, app: &mut App) {
        feathrise_character::character_animation::AnimationControllerPlugin::install(app);
        install_editing(app);
        app.add_systems(Update, (view::mount, view::present, view::present_preview_toolbar, preview::apply, view::feedback).chain()
            .after(DocumentStage::Present).in_set(SceneEditorSystemSet::Presentation));
    }
}

/// 真实工作台和无窗口回归都在文档动作前处理输入，在文档读写后采用同一后台任务。
fn install_editing(app: &mut App) {
    app.init_resource::<Studio>()
        .init_resource::<ControllerActivity>()
        .init_resource::<ControllerPreviewRequest>()
        .init_resource::<Playback>()
        .add_message::<PickControllerClip>()
        .add_systems(Update, (view::preview_controls, view::graph_pointer, view::input, view::picks, systems::publish).chain()
            .after(DocumentStage::Entry).before(DocumentStage::Actions).in_set(SceneEditorSystemSet::Input))
        .add_systems(Update, (systems::sync, systems::publish).chain()
            .after(DocumentStage::Drive).in_set(SceneEditorSystemSet::Tasks));
}
