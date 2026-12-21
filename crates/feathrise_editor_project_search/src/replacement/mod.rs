//! 跨文件替换先中央差异预览、再原子改草稿；复用原保真变换、8份文档与各自撤销历史。

use bevy::prelude::*;
use feathrise_editor_core::SceneEditorSystemSet;
use feathrise_editor_documents_model::{
    navigation::types::NavigationSystemSet,
    project_search::{ReplacementPanel, SearchStage},
    search::replacement::{components, constants},
    session::DocumentStage,
};
pub(super) mod control;
mod presentation;
mod resources;
mod restore;
mod tasks;
#[cfg(test)]
mod tests;
mod types;
mod worker;

pub use resources::AssetReplaceState;

pub(super) fn install(app: &mut App) {
    app.init_resource::<AssetReplaceState>()
        .init_resource::<ReplacementPanel>()
        .add_systems(
            Update,
            (control::input, control::scroll, publish)
                .chain()
                .after(DocumentStage::Actions)
                .before(NavigationSystemSet::Input)
                .in_set(SearchStage::Replace)
                .in_set(SceneEditorSystemSet::Input),
        )
        .add_systems(
            Update,
            (tasks::drive, publish).chain()
                .after(super::tasks::drive)
                .in_set(SceneEditorSystemSet::Tasks),
        )
        .add_systems(
            Update,
            restore::select
                .after(DocumentStage::Bind)
                .before(NavigationSystemSet::Navigate)
                .in_set(SceneEditorSystemSet::Presentation),
        )
        .add_systems(
            Update,
            (presentation::setup, presentation::sync)
                .chain()
                .after(DocumentStage::Mount)
                .after(DocumentStage::Present)
                .in_set(SceneEditorSystemSet::Presentation),
        );
}

pub(crate) fn publish(state: Res<AssetReplaceState>, mut panel: ResMut<ReplacementPanel>) {
    panel.set_if_neq(ReplacementPanel {
        visible: state.preview_visible(),
        wheel_owned: state.owns_wheel(),
        pending: state.exit_pending(),
    });
}
