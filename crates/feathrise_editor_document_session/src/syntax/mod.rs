//! JSON、Rust和WGSL源码着色；后台分词，只复用现有排版，不接管原生输入。

use bevy::prelude::*;

pub mod index;
pub mod paint;
pub mod resources;
mod types;

pub(super) fn install(app: &mut App) {
    app.init_resource::<resources::SyntaxIndex>()
        .add_systems(
            Update,
            index::drive
                .after(super::session::drive_tasks)
                .in_set(crate::SceneEditorSystemSet::Tasks),
        )
        .add_systems(
            PostUpdate,
            paint::sync.after(bevy::ui::UiSystems::PostLayout),
        );
}
