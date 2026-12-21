//! 保存后试玩的只读提交门；只检查原文件写入/发布槽，不因未保存草稿或只读检查阻止试玩。

use crate::{authoring, resources, ui};
use bevy::{ecs::system::SystemParam, prelude::*};
use feathrise_editor_animation_model::resources::AnimationEditorState;

#[derive(SystemParam)]
pub(crate) struct PlaySaveInputs<'w> {
    session: Option<Res<'w, authoring::EditorAuthoringSession>>,
    tabs: Option<Res<'w, ui::scene_documents::SceneDocuments>>,
    pub(super) animation: Option<Res<'w, AnimationEditorState>>,
    editing: Option<Res<'w, ui::scene_source_glb::Editing>>,
}

/// 工程 3D 接手启动请求后还会等待画面同步。宿主仅观察等待期间新增的失败，不消费关闭回执。
pub fn mesh_failure_revision(world: &World) -> u64 {
    world.get_resource::<ui::scene_source_glb::Editing>().map_or(0, |edit| edit.failure_revision())
}

impl super::StandaloneEditorMode {
    /// 输入和发布共用同一笔等待。网格入栈前只持有预约，入栈后交给原文档，未请求保存的草稿不会写盘。
    pub(super) fn wait_for_save(&mut self, editor: &mut resources::SceneEditorState,
        inputs: &PlaySaveInputs,
        mesh: Option<&authoring::mesh_edit::MeshEditState>, preview: bool) -> bool {
        if preview && !self.embedded_playing() {
            let revision = inputs.editing.as_ref().map_or(0, |edit| edit.failure_revision());
            if *self.waiting_preview_failure_revision.get_or_insert(revision) != revision {
                self.cancel_waiting();
                editor.status = "等待预览期间网格确认失败，已取消本次预览".into();
                return true;
            }
        }
        let session = inputs.session.as_deref();
        let animation = inputs.animation.as_deref();
        let deferred = mesh.filter(|mesh| mesh.save_deferred());
        let file = deferred.and_then(|mesh| mesh.deferred_file_save());
        let waiting_file = file.or_else(|| animation.and_then(AnimationEditorState::requested_save_source));
        if let Some(source) = waiting_file
            && !animation.is_some_and(|state| state.track_document_save(&mut self.waiting_file_save, source)) {
            self.cancel_waiting();
            editor.status = "原 GLB 保存会话已变化，本次运行已取消".into();
            return true;
        }
        let waiting_scene = editor.save_requested || session.is_some_and(|session| session.saving)
            || deferred.is_some() && file.is_none();
        let tabs = inputs.tabs.as_deref();
        if waiting_scene && let Some(session) = session {
            self.waiting_scene_save.get_or_insert_with(|| session.save_receipt(tabs));
        }
        if let Some(wait) = self.waiting_scene_save.as_mut() {
            let Some(session) = session.filter(|session| session.owns_save(wait, editor, tabs)) else {
                self.cancel_waiting();
                editor.status = "原场景保存会话已变化，本次运行已取消".into();
                return true;
            };
            if waiting_scene {
                // 后续提交的场景修改必须等自己的成功回执。
                wait.before = session.successful_save_sequence;
            } else if !wait.succeeded(session.successful_save_sequence) {
                self.cancel_waiting();
                editor.status = "保存尚未成功，本次运行已取消；作者草稿及历史保留，请确认保存结果".into();
                return true;
            }
        }
        if !waiting_scene && waiting_file.is_none() { return false; }
        editor.status = if preview {
            "正在等待显式保存完成，完成后预览当前工程；再次点击“预览”取消等待".into()
        } else {
            "正在等待保存完成，随后启动工程".into()
        };
        true
    }
}

/// 停止按钮只取消画面上那一次等待，正在执行的保存或场景切换由原任务继续。
pub fn cancel_waiting_saved_play(world: &mut World, revision: u64) {
    if let Some(mut mode) = world.get_resource_mut::<super::StandaloneEditorMode>()
        && mode.pending_launch_revision() == Some(revision)
    {
        mode.cancel_waiting();
        // 反馈在作者任务之后采用，避免同帧保存进度吞掉取消提示。
        world.write_message(super::SavedPlayFeedback(super::resources::SAVED_PLAY_WAIT_CANCELLED.into()));
    }
}

fn any<T: Resource>(world: &World, check: impl FnOnce(&T) -> bool) -> bool {
    world.get_resource::<T>().is_some_and(check)
}

/// 宿主显式应用代码时复用原F12的已保存场景选择；不公开或复制作者文档所有权。
pub fn current_saved_play_request(
    world: &World,
    profile: feathrise_editor_core::ProjectBuildProfile,
) -> super::RunSavedProject {
    let editor = world.get_resource::<resources::SceneEditorState>();
    super::RunSavedProject {
        profile,
        scene_id: editor.and_then(|editor| editor.selected_scene_id.as_ref()).map(|id| id.0.clone()),
        has_unsaved_changes: editor.is_some_and(|editor| editor.dirty),
        stop_only: false,
    }
}

/// 在创建游戏进程前使用；拒绝的是当前在途显式提交，作者完成保存后可重新按F12。
///
/// 所有检测均为固定资源的任务标记，不读取磁盘、不遍历文档正文、不触发第二套保存。
pub fn saved_play_blocker(world: &World) -> Option<String> {
    let pending = any::<resources::SceneEditorState>(world, |state| state.save_requested)
        || any::<authoring::mesh_edit::MeshEditState>(world, |mesh| mesh.save_deferred())
        || any::<authoring::EditorAuthoringSession>(world, |state| state.saving)
        || any::<authoring::DraftSaveTask>(world, |state| state.task.is_some())
        || any::<authoring::GlobalEnvironmentSaveTask>(world, |state| state.task.is_some())
        || any::<resources::SceneCreationTask>(world, resources::SceneCreationTask::busy)
        || any::<resources::SceneDeletionTask>(world, |state| {
            state.task.is_some() || state.pending_start.is_some()
        })
        || any::<resources::SceneFolderPersistence>(world, |state| state.busy())
        || any::<ui::vegetation_preset_editor::VegetationPresetEditorState>(world, |state| {
            state.saved_play_pending()
        })
        || any::<ui::water_preset_editor::WaterPresetEditorState>(world, |state| {
            state.saved_play_pending()
        })
        || any::<ui::building_presets::BuildingPresetEditorState>(world, |state| {
            state.saved_play_pending()
        })
        || any::<ui::asset_preview::DocumentState>(world, |state| state.saved_play_pending())
        || any::<ui::asset_preview::DocumentBatchSaveState>(world, |state| state.exit_pending())
        || any::<ui::asset_preview::AnimationEditorState>(world, |state| {
            state.saved_play_pending()
        })
        || any::<feathrise_editor_surface_model::SurfacePresetEditorState>(world, |state| {
            state.write_task.is_some() || state.adoption.is_some()
        });
    if pending {
        Some("保存尚未完成，完成后请重新启动工程。草稿和历史已保留".into())
    } else {
        super::project_close::authors::saved_play_blocker(world)
            .map(|reason| format!("{reason}，完成后请重新启动工程；草稿和历史已保留"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn code_apply_captures_the_same_saved_scene_without_saving_the_draft() {
        let mut world = World::new();
        world.insert_resource(resources::SceneEditorState {
            selected_scene_id: Some(feathrise_scene_content::SceneId::parse("MAP-apply-saved").unwrap()),
            dirty: true,
            ..default()
        });
        let request = current_saved_play_request(&world, feathrise_editor_core::ProjectBuildProfile::Release);
        assert_eq!(request.scene_id.as_deref(), Some("MAP-apply-saved"));
        assert_eq!(request.profile, feathrise_editor_core::ProjectBuildProfile::Release);
        assert!(request.has_unsaved_changes && !request.stop_only);
        let editor = world.resource::<resources::SceneEditorState>();
        assert!(editor.dirty && !editor.save_requested);
    }

    #[test]
    fn dirty_drafts_allow_saved_play_but_in_flight_explicit_save_rejects_it() {
        let mut world = World::new();
        world.insert_resource(resources::SceneEditorState {
            open: true,
            dirty: true,
            ..default()
        });
        assert!(
            saved_play_blocker(&world).is_none(),
            "脏草稿仍可运行磁盘版本"
        );
        world.insert_resource(authoring::EditorAuthoringSession {
            saving: true,
            ..default()
        });
        assert!(saved_play_blocker(&world).unwrap().contains("保存尚未完成"));
        assert!(world.resource::<resources::SceneEditorState>().dirty);
        world
            .resource_mut::<authoring::EditorAuthoringSession>()
            .saving = false;
        assert!(saved_play_blocker(&world).is_none());
    }
}
