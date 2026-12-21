//! 中央文本编辑的代码轮廓与拖动导航；复用原生排版和EditableText.viewport，不创建第二个编辑器。

use bevy::prelude::*;

mod control;
#[cfg(test)]
use feathrise_editor_document_session::testing::minimap as systems;
#[cfg(test)]
mod tests;

pub(super) use control::handle_input;

pub(super) fn install(app: &mut App) {
    app.add_systems(
        Update,
        handle_input
            .after(crate::scene_browser::handle_scene_browser_input)
            .before(crate::ui::numeric_scrub_mouse_guard::update_scene_editor_numeric_scrub_mouse_guard)
            .before(super::interaction::actions)
            .in_set(crate::SceneEditorSystemSet::Input),
    );
}
