//! 只向世界标签提供编辑器的显示资格，距离与朝向由传送点插件在相机更新后应用。
use bevy::prelude::*;
use feathrise_editor_scene_model::portals::PortalViewportVisible;
use crate::resources::SceneEditorState;

pub(crate) fn sync_portal_visibility(editor: Res<SceneEditorState>, mut visible: ResMut<PortalViewportVisible>) {
    if visible.0 != editor.open {
        visible.0 = editor.open;
    }
}
