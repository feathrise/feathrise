//! 空气墙显示与场景事务。普通网格在公共表面投影中显示，手势期间保留原有碰撞。

use feathrise_editor_scene_model::mesh_session::input::PreviewWorld;
use super::{resources::MeshEditState, types::SceneTarget};
use crate::{
    authoring::{EditorAuthoringSession, EditorCommand},
    resources::SceneEditorState,
    ui::{placement_transform::sync_placement_record_world, placement_instances::PlacementInstanceIndex},
};
use bevy::{ecs::system::SystemParam, prelude::*};
use feathrise_scene_content::ScenePlacementRecord;
use feathrise_scene::ScenePlacementInstance;
use crate::authoring::{placement_deletion, source_glbs::surface::Companion};

/// 合并删除 B、分离增加新根。首次采用和撤销重做共享删除票据及作者预览所有权。
pub(in crate::authoring) fn sync_companion(commands: &mut Commands, assets: &AssetServer, session: &mut EditorAuthoringSession,
    index: &PlacementInstanceIndex, roots: &Query<(Entity, &ScenePlacementInstance)>, other: &Companion,
    bounds: Rect, undoing: bool) -> Result<(), String> {
    let map = session.draft.as_ref().ok_or("原场景已关闭")?.scene_id.clone();
    let id = &other.record.id;
    if other.adding(undoing) {
        crate::ui::placement_transform::sync_placement_record_world_impl(commands, assets, session, index,
            roots, &other.record, bounds, true, true, None, true)?;
        placement_deletion::restore_deleted(commands, session, &map, id);
    } else {
        if let Some(entity) = session.placement_previews.remove(id)
            && roots.get(entity).is_ok_and(|(_, instance)| instance.scene_id() == &map && instance.id() == id) {
            commands.entity(entity).try_despawn();
        }
        placement_deletion::mark_deleted(commands, session, &map, id);
    }
    Ok(())
}

#[derive(SystemParam)]
pub(in crate::authoring) struct EditWorld<'w, 's> {
    pub commands: Commands<'w, 's>,
    assets: Res<'w, AssetServer>,
    index: Res<'w, PlacementInstanceIndex>,
    roots: Query<'w, 's, (Entity, &'static ScenePlacementInstance)>,
    meshes: Option<ResMut<'w, Assets<Mesh>>>,
}

impl<'w, 's> EditWorld<'w, 's> {
    pub(super) fn preview(&mut self, bounds: Option<Rect>) -> PreviewWorld<'_, 'w, 's> {
        PreviewWorld { commands: &mut self.commands, meshes: self.meshes.as_mut(), bounds }
    }

    pub(super) fn retire(&mut self, old: impl Send + Sync + 'static) {
        self.preview(None).retire(old);
    }

    pub(super) fn restore(&mut self, state: &mut MeshEditState) {
        self.preview(None).restore(state);
    }

    pub(super) fn commit(
        &mut self,
        target: &SceneTarget,
        after: &ScenePlacementRecord,
        session: &mut EditorAuthoringSession,
        editor: &mut SceneEditorState,
    ) -> Result<bool, String> {
        let before = &target.record;
        if session.revision != target.author_revision {
            return Err("作者修订已经变化".into());
        }
        if before == after { return Ok(false); }
        let path = target.boundary().ok_or("普通网格缺少编辑文档")?;
        crate::authoring::boundary::commit_mesh_record(session, editor, target.index, path, after)?;
        Ok(true)
    }

    /// 表面草稿、目录、摆放及其可见版本组成一次提交。空操作和失败都不转换对象。
    pub(super) fn commit_surface(&mut self, session: &mut EditorAuthoringSession, editor: &mut SceneEditorState,
        change: crate::authoring::source_glbs::PreparedSceneMeshEdit) -> Result<usize, String> {
        let delta = change.after.surface_change_since(&change.before).ok_or("缺少场景表面改动")?;
        let draft = session.draft.as_ref().ok_or("原场景已关闭")?;
        if session.saving || session.revision != change.revision
            || !draft.source_glb_edits.same_working_copy(&change.before) {
            return Err("场景或对象已变化，请重新编辑".into());
        }
        let bounds = draft.manifest.world_bounds().ok_or("场景世界范围无效")?;
        delta.validate_records(&draft.placements.placements, false)?;
        if let Some(other) = &delta.companion {
            placement_deletion::validate_deletion_write(session)?;
            other.record.validated_transform(&draft.scene_id, bounds)?;
        }
        crate::ui::placement_transform::sync_placement_record_world_impl(&mut self.commands,
            &self.assets, session, &self.index, &self.roots, &delta.after, bounds, true, true, None, true)?;
        if delta.before.asset_target.is_builtin_mesh()
            && let Some(&owner) = session.placement_previews.get(&delta.after.id)
            && let Some(version) = change.after.scene_version(&delta.after.asset_path) {
            // 首次转换会换根。历史采用后只移交这一笔已显示的网格，不延长旧工具的输入权限。
            let document = version.mesh_document();
            self.commands.queue(move |world: &mut World|
                crate::ui::asset_preview::surface_projection::handoff_placement(world, owner, &document));
        }
        if let Some(other) = &delta.companion {
            sync_companion(&mut self.commands, &self.assets, session, &self.index, &self.roots, other, bounds, false)?;
        }
        let draft = session.draft.as_mut().expect("已校验场景");
        let index = delta.after_index();
        delta.apply_records(&mut draft.placements.placements, false);
        draft.motion.set_main_file(Some(delta.after_file.clone()));
        draft.source_glb_edits = change.after.clone();
        // 首笔转换和后续源编辑都从当前游标分叉。旧分支可能持有整份 GLB，随裁剪历史后台释放。
        let retired = session.push_history_branch(EditorCommand::SourceGlbsChanged {
            before: change.before, after: change.after, bytes: change.bytes, coupled: None,
        });
        if !retired.is_empty() { self.retire(retired); }
        session.mark_placement_structure_changed(editor);
        Ok(index)
    }

    /// Blender 与内置工具都提交单条完整记录，复用作者预览和撤销。
    /// 调用方已核对场景、对象和确实发生的几何改变。
    pub(in crate::authoring) fn commit_record(
        &mut self,
        index: usize,
        before: &ScenePlacementRecord,
        after: &ScenePlacementRecord,
        session: &mut EditorAuthoringSession,
        editor: &mut SceneEditorState,
    ) -> Result<(), String> {
        let bounds = session.draft.as_ref().and_then(|draft| draft.manifest.world_bounds())
            .ok_or("场景世界范围无效")?;
        sync_placement_record_world(
            &mut self.commands,
            &self.assets,
            session,
            &self.index,
            &self.roots,
            after,
            bounds,
            true,
            true,
        )?;
        session
            .draft
            .as_mut()
            .expect("已核对场景")
            .placements
            .placements[index] = after.clone();
        session.push_bounded_water_history(EditorCommand::PlacementChanged {
            record_index: index,
            before: before.clone(),
            after: after.clone(),
        });
        if crate::authoring::placement_structure_differs(before, after) {
            session.mark_placement_structure_changed(editor);
        } else {
            session.mark_changed(editor);
        }
        Ok(())
    }
}
