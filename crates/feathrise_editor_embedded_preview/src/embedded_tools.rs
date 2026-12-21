//! 捕获原工具已经发布的语义状态，宿主仅桥接纯值，不依赖工具内部或生成线段。

use super::embedded_snapshot::EmbeddedSnapshotState;
use feathrise_editor_animation_model::gizmo::resources::AuthorToolFrame;
use bevy::prelude::*;
use feathrise_editor_scene_model::embedded::overlays::OverlaySources;
pub use feathrise_editor_scene_model::embedded::overlays::EmbeddedAuthorTools;

pub(super) fn install(app: &mut App) {
    app.init_resource::<AuthorToolFrame>()
        .init_resource::<EmbeddedAuthorTools>()
        .add_systems(Last, capture);
}

fn capture(world: &mut World) {
    let snapshot = world.resource::<EmbeddedSnapshotState>();
    let revision = snapshot.revision;
    let frame = world.resource::<AuthorToolFrame>();
    let mut preview = if snapshot.enabled { frame.preview.clone() } else { default() };
    let mut error = if snapshot.enabled { frame.error.clone() } else { None };
    if let Err(reason) = preview.validate() {
        preview.items.clear();
        error = Some(format!("作者工具预览无效：{reason}"));
    }
    let scene_id = world.get_resource::<OverlaySources>()
        .and_then(|access| (access.scene)(world))
        .and_then(|scene| scene.id.map(str::to_owned));
    let mut tools = world.resource_mut::<EmbeddedAuthorTools>();
    if tools.revision != revision || tools.scene_id != scene_id || tools.preview != preview || tools.error != error {
        tools.revision = revision;
        tools.scene_id = scene_id;
        tools.preview = preview;
        tools.error = error;
        tools.generation = tools.generation.wrapping_add(1).max(1);
    }
}
