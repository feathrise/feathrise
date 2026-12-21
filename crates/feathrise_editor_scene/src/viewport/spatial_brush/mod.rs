//! 空间笔刷先摆放再执行；固定大小预览与完整密度事务分离，沿用原视口手柄数学。
mod components;
mod path;
mod request;
mod resources;
mod systems;
mod types;
mod ui;
use crate::SceneEditorSystemSet;
use bevy::prelude::*;
pub(crate) use resources::SpatialBrushState;
pub(crate) use types::{SpatialBrushRequest, request_matches};
#[cfg(test)]
pub(crate) use types::capture_identity;
pub(crate) use types::SpatialBrushGizmos; // 常驻视口仅按组身份只读投影原工具线条。
pub(crate) fn install(app: &mut App) {
    app.init_resource::<SpatialBrushState>()
        .init_gizmo_group::<types::SpatialBrushGizmos>()
        .add_systems(Startup, systems::configure_gizmos)
        .add_systems(Update, ui::setup.after(SceneEditorSystemSet::Tasks).before(SceneEditorSystemSet::Presentation))
        .add_systems(Update, ui::input.after(SceneEditorSystemSet::Input).after(super::modes::sync_mode).after(path::input).before(SceneEditorSystemSet::Tasks))
        .add_systems(Update, path::input.after(SceneEditorSystemSet::Input).after(super::modes::sync_mode).before(SceneEditorSystemSet::Tasks))
        .add_systems(Update, path::drive.after(ui::input).after(path::input).before(SceneEditorSystemSet::Tasks))
        .add_systems(Update, systems::handles.in_set(SceneEditorSystemSet::Input)
            .before(crate::ui::numeric_scrub_mouse_guard::update_scene_editor_numeric_scrub_mouse_guard)
            .before(super::control_editor_viewport))
        .add_systems(Update, systems::place.after(SceneEditorSystemSet::Cursor).before(SceneEditorSystemSet::Presentation))
        .add_systems(Update, (ui::sync, path::sync, systems::draw.run_if(super::context::scene_document))
            .in_set(SceneEditorSystemSet::Presentation));
}
#[cfg(test)]
mod layout_tests;
#[cfg(test)]
mod place_tests;
#[cfg(test)]
mod tests;
