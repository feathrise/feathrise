//! 将选中的模型交给 Blender，保存后通过普通 GLB 加载和摆放事务更新该对象。

use feathrise_editor_file_access::blender as files;
mod handoff;
mod model_drafts;
mod scene_drafts;
mod systems;

pub(crate) use scene_drafts::{matches_path, same_identity};
pub(crate) use systems::{BlenderMainSceneAction, BlenderMeshAction, BlenderMeshSession, supports};
pub(crate) use systems::placement_copy::{PlacementCopyAction, PlacementCopyPhase, PlacementCopyState, can_preview};
#[cfg(feature = "validation")]
pub(crate) use systems::stop_validation_file;

use bevy::prelude::*;

pub(crate) fn install(app: &mut App) {
    systems::placement_copy::install(app);
    app.init_resource::<systems::BlenderMeshSession>()
        .init_resource::<handoff::Handoffs>()
        .add_message::<BlenderMeshAction>()
        .add_message::<BlenderMainSceneAction>()
        .add_systems(
            Update,
            systems::collect_scene_requests
                .in_set(crate::SceneEditorSystemSet::Tasks)
                .after(super::poll_draft_save),
        )
        // 文件窗口不依赖活动场景；场景驻留切换时仍接收冻结的文件请求并回收进程。
        .add_systems(Update, systems::collect_file_requests
            .after(crate::ui::file_manager::FileManagerInput)
            .after(crate::ui::scene_context_menu::SceneMenuDispatch))
        .add_systems(Update, (
            handoff::advance.run_if(handoff::has_work),
            systems::update.run_if(systems::has_open_session),
        ).chain().after(systems::collect_scene_requests).after(systems::collect_file_requests));
}
