//! 文档查找替换、逻辑行号与跳行；复用唯一原生输入，后台单槽、标记只处理可见行。

use bevy::prelude::*;

use feathrise_editor_documents_model::navigation::{components, types::NavigationSystemSet};
pub(super) use feathrise_editor_documents_model::navigation::reveal::reveal_selection;

pub mod control;
pub mod index;
mod paint;
mod presentation;
pub mod replace;
pub mod resources;
mod reveal;
pub mod types;

pub(super) fn install(app: &mut App) {
    app.init_resource::<resources::DocumentNavigation>()
        .init_resource::<resources::NavigationPaint>()
        .add_systems(
            Update,
            control::input
                .in_set(NavigationSystemSet::Input)
                .after(super::DocumentStage::ReadInput)
                .in_set(crate::SceneEditorSystemSet::Input),
        )
        .add_systems(
            Update,
            index::drive
                .after(super::DocumentStage::Drive)
                .in_set(crate::SceneEditorSystemSet::Tasks),
        )
        .add_systems(
            Update,
            (presentation::sync, control::navigate, replace::apply)
                .chain()
                .in_set(NavigationSystemSet::Navigate)
                .after(super::DocumentStage::ReadDisplay)
                .in_set(crate::SceneEditorSystemSet::Presentation),
        )
        .add_systems(
            PostUpdate,
            (
                reveal::sync.in_set(NavigationSystemSet::Reveal),
                paint::sync,
            )
                .chain()
                .after(super::DocumentStage::Scroll)
                .before(bevy::ui_widgets::ImeSystems::UpdatePosition)
                .in_set(bevy::ui::UiSystems::PostLayout),
        );
}
