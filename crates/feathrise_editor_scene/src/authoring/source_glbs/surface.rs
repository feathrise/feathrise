//! 把活动场景映射到共享表面输入，后台文档不借用场景会话。
pub(crate) use feathrise_editor_scene_model::source_glbs::surface::*;
#[cfg(test)]
pub(crate) use feathrise_editor_scene_glb::surface::open_node_fixture;
use crate::{
    authoring::{EditorAuthoringSession, source_glbs::SourceGlbTarget},
    ui::scene_context_menu::{SceneObjectKey, SceneObjectTarget},
};

pub(crate) trait SurfaceSession: Sized {
    fn new(session: &EditorAuthoringSession, index: usize) -> Result<Self, String>;
    fn for_node(session: &EditorAuthoringSession, object: &SceneObjectTarget, source: &SourceGlbTarget)
        -> Result<Self, String>;
    fn current(&self, session: &EditorAuthoringSession) -> bool;
}

impl SurfaceSession for SurfaceInput {
    fn new(session: &EditorAuthoringSession, index: usize) -> Result<Self, String> {
        let draft = session.draft.as_ref().ok_or("场景已关闭")?;
        let record = draft.placements.placements.get(index).ok_or("场景对象已变化")?.clone();
        if draft.placement_glb_hash.is_none() {
            return Err("当前场景没有 scene.glb，无法保存内嵌网格的 UV 和材质".into());
        }
        let path = draft.placements_path();
        if !record.asset_target.is_builtin_mesh() && record.asset_path != path {
            return Err("该网格不是场景内嵌对象".into());
        }
        let object = SceneObjectTarget::mesh_placement(&draft.scene_id, session.revision, index, &record);
        Ok(Self { before: draft.source_glb_edits.clone(), target: None, path, motion: draft.motion.clone(), record, object, index })
    }

    fn for_node(session: &EditorAuthoringSession, object: &SceneObjectTarget, source: &SourceGlbTarget)
        -> Result<Self, String> {
        let draft = session.draft.as_ref().ok_or("场景已关闭")?;
        let SceneObjectKey::Placement { index, id, .. } = &object.key else { return Err("未选择场景网格".into()); };
        let record = draft.placements.placements.get(*index).filter(|record| &record.id == id && record.asset_path == source.path)
            .ok_or("场景节点所属对象已变化")?;
        Ok(Self { before: draft.source_glb_edits.clone(), target: Some(source.clone()), path: source.path.clone(),
            motion: draft.motion.clone(), record: record.clone(), object: object.clone(), index: *index })
    }

    fn current(&self, session: &EditorAuthoringSession) -> bool {
        !session.saving && session.revision == self.object.revision
            && session.draft.as_ref().is_some_and(|draft| draft.scene_id == self.object.scene_id
                && self.before.same_working_copy(&draft.source_glb_edits)
                && draft.placements.placements.get(self.index) == Some(&self.record))
    }
}
