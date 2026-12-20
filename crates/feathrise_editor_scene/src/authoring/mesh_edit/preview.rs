//! 空气墙显示与场景事务。普通网格在公共表面投影中显示，手势期间保留原有碰撞。

use super::{resources::MeshEditState, types::SceneTarget};
use crate::{
    authoring::{EditorAuthoringSession, EditorCommand},
    resources::SceneEditorState,
    ui::{placement_transform::sync_placement_record_world, placement_instances::PlacementInstanceIndex},
};
use bevy::{ecs::system::SystemParam, prelude::*};
use feathrise_scene_content::ScenePlacementRecord;
use feathrise_scene::ScenePlacementInstance;

#[derive(SystemParam)]
pub(in crate::authoring) struct EditWorld<'w, 's> {
    pub commands: Commands<'w, 's>,
    assets: Res<'w, AssetServer>,
    index: Res<'w, PlacementInstanceIndex>,
    roots: Query<'w, 's, (Entity, &'static ScenePlacementInstance)>,
    meshes: Option<ResMut<'w, Assets<Mesh>>>,
}

impl EditWorld<'_, '_> {
    /// 预览、选区和草稿可能持有最后一份邻接表。沿用作者版本的后台批次统一析构。
    pub(super) fn retire(&mut self, old: impl Send + Sync + 'static) {
        self.commands.queue(move |world: &mut World|
            world.get_resource_or_init::<crate::authoring::AuthoringRetirement>().push(old));
    }

    /// 只有空气墙没有常驻模型。把当前候选交给边界绘制池，实体、材质、描边及回收仍由该池负责。
    pub(super) fn show_prepared(
        &mut self,
        state: &mut MeshEditState,
        session: &EditorAuthoringSession,
        record: &ScenePlacementRecord,
        mesh: Mesh,
    ) -> Result<(), String> {
        let target = state.target.as_ref().and_then(|target| target.scene()).ok_or("场景编辑目标失效")?;
        if target.boundary().is_none() { return Err("只有空气墙使用边界预览".into()); }
        let bounds = session.draft.as_ref().and_then(|draft| draft.manifest.world_bounds())
            .ok_or("场景世界范围无效")?;
        let transform = record.validated_transform(&target.scene_id, bounds)?;
        let meshes = self.meshes.as_deref_mut().ok_or("空气墙网格资源不可用")?;
        if let Some((handle, pose)) = &mut state.wall_preview {
            meshes.insert(handle.id(), mesh).map_err(|error| error.to_string())?;
            *pose = transform;
        } else {
            state.wall_preview = Some((meshes.add(mesh), transform));
        }
        Ok(())
    }

    pub(super) fn restore(&mut self, state: &mut MeshEditState) {
        state.wall_preview = None;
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
            || !draft.source_glb_edits.same_working_copy(&change.before)
            || draft.placements.placements.get(delta.index) != Some(&delta.before) {
            return Err("场景或对象已变化，请重新编辑".into());
        }
        let bounds = draft.manifest.world_bounds().ok_or("场景世界范围无效")?;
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
        let draft = session.draft.as_mut().expect("已校验场景");
        let index = delta.index;
        draft.placements.placements[index] = delta.after.clone();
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

/// 边界手势使用与正式墙面相同的双面网格，密集几何仍在原有后台任务中生成。
pub(super) fn make_preview_mesh(record: &ScenePlacementRecord) -> Result<Mesh, String> {
    let geometry = record.asset_target.editable_geometry().ok_or("空气墙缺少可显示的网格")?;
    Ok(feathrise_scene::editable_mesh_mesh(geometry))
}
