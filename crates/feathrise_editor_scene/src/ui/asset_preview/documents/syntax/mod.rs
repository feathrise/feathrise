//! JSON、Rust和WGSL源码着色；后台分词，只复用现有排版，不接管原生输入。

use bevy::prelude::*;

mod index;
mod paint;
mod resources;
#[cfg(test)]
mod tests;
mod types;

#[cfg(test)]
pub(super) use tests::{gpu_assert_input, gpu_assert_syntax};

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
