//! 共享文档会话插件。工作台只选择目标和挂载界面，输入、后台任务和采用回执各推进一次。
use bevy::prelude::*;
use feathrise_editor_core::SceneEditorSystemSet;
use feathrise_editor_documents_model::{
    components, constants,
    navigation::types::NavigationSystemSet,
    session::{DocumentStage, animation_controller, cinematic, resources, source, types, ui_layout},
};

mod batch_save;
mod external;
mod history;
mod io;
mod json;
mod layout;
mod minimap;
mod native;
mod navigation;
mod recovery;
mod render;
mod scroll;
mod session;
mod syntax;

pub struct DocumentSessionPlugin;

impl Plugin for DocumentSessionPlugin {
    fn build(&self, app: &mut App) {
        layout::install(app);
        json::install(app);
        navigation::install(app);
        syntax::install(app);
        feathrise_editor_core::recovery::register(app, recovery::ADAPTER);
        app.init_resource::<feathrise_editor_documents_model::session::DocumentAccess>()
            .init_resource::<resources::DocumentState>()
            .init_resource::<resources::DocumentInputs>()
            .init_resource::<resources::PreviewRenderState>()
            .init_resource::<resources::DocumentMinimapState>()
            .init_resource::<history::HistoryCapture>()
            .add_observer(native::preserve_view_on_focus_lost)
            .add_systems(
                Update,
                (
                    history::prepare.before(bevy::text::apply_text_edits),
                    session::capture_edits.after(bevy::text::apply_text_edits)
                        .before(SceneEditorSystemSet::Input),
                ),
            )
            .add_systems(
                Update,
                (
                    session::drive_tasks.in_set(DocumentStage::Drive).after(DocumentStage::Selection),
                    json::drive.after(DocumentStage::Drive),
                ).in_set(SceneEditorSystemSet::Tasks),
            )
            .add_systems(
                Update,
                native::bind.in_set(DocumentStage::Bind)
                    .after(DocumentStage::Mount).before(DocumentStage::Present)
                    .in_set(SceneEditorSystemSet::Presentation),
            )
            .add_systems(
                Update,
                (render::sync, history::sync, batch_save::sync, minimap::systems::sync_visibility)
                    .after(DocumentStage::Present)
                    .in_set(SceneEditorSystemSet::Presentation),
            )
            .add_systems(
                PostUpdate,
                native::capture_preview.after(bevy::ui::UiSystems::Layout),
            )
            .add_systems(
                PostUpdate,
                (scroll::capture_source_scroll, scroll::restore_source_scroll)
                    .chain()
                    .after(bevy::ui::widget::update_editable_text_layout)
                    .before(bevy::ui_widgets::ImeSystems::UpdatePosition)
                    .before(bevy::input_focus::InputFocusSystems::FocusChangeEvents)
                    .in_set(DocumentStage::Scroll)
                    .in_set(bevy::ui::UiSystems::PostLayout),
            )
            .add_systems(
                PostUpdate,
                (
                    minimap::systems::update_outline,
                    minimap::systems::sync_viewport.after(NavigationSystemSet::Reveal),
                )
                    .chain()
                    .after(DocumentStage::Scroll)
                    .before(bevy::ui_widgets::ImeSystems::UpdatePosition)
                    .in_set(bevy::ui::UiSystems::PostLayout),
            );
    }
}

/// 只供宿主的小型集成测试按原顺序安装同一批真实系统。
#[cfg(feature = "test-support")]
pub mod testing {
    pub use super::layout::install as install_layout;
    pub use super::{history::prepare, io::{save, save_source}, session::{drive_tasks, capture_edits}};
    pub mod history { pub use crate::history::HistoryCapture; }
    pub mod native { pub use crate::native::bind; }
    pub mod render { pub use crate::render::sync; }
    pub mod external { pub use crate::external::{drive, check, adopt}; }
    pub mod json { pub use crate::json::{drive, install, control}; }
    pub mod minimap { pub use crate::minimap::systems::update_outline; }
    pub mod navigation { pub use crate::navigation::{control, resources, types, index, replace}; }
    pub mod syntax { pub use crate::syntax::{index, resources, paint}; }
}
