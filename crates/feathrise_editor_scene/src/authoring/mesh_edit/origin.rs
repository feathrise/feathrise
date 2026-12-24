//! 世界原点请求与活动文档绑定。只在后台用同一个局部偏移改写顶点和对象变换。
use super::{MeshEditState, jobs::CommitGuard, selection::SelectionTransfer};
use crate::{authoring::{EditorAuthoringSession, source_glbs::surface::MainMeshChange}, ui::asset_preview::DocumentState};
use bevy::math::Vec3;
use feathrise_editor_animation_model::resources::MeshCommitKind;
use feathrise_editor_scene_model::source_glbs::{SourceMeshHeight, SourceMeshProperties};
use std::sync::Arc;

impl MeshEditState {
    pub(super) fn set_mesh_origin(&mut self, world_point: Vec3, session: &EditorAuthoringSession,
        documents: Option<&DocumentState>) -> Result<String, String> {
        if self.modifiers().is_some() || self.stale_modifiers() {
            return Err("请先应用或移除修改器，再设置原点".into());
        }
        let world = self.surface_source().ok_or("需要可写的模型网格")?.world;
        let delta = world_point - world.w_axis.truncate();
        if delta == Vec3::ZERO { return Ok("原点未变化".into()); }
        // 先减世界平移再反算向量，避免大坐标和小物体组合时把原点放错。
        if world.determinant() == 0.0 { return Err("网格变换不可逆".into()); }
        let offset = world.inverse().transform_vector3(delta);
        if !offset.is_finite() { return Err("原点坐标无效".into()); }
        let main = self.scene_document.as_ref().is_some_and(|s| s.input.main_scene());
        let mesh = self.surface_mesh().cloned().ok_or("工作网格尚未就绪")?;
        let transfer = SelectionTransfer::Reload(mesh, self.kind, self.selected.clone());
        self.queue_document_edit(session, documents.ok_or("工程文件尚未就绪")?,
            MeshCommitKind::Surface, transfer, move |document, node, cancel| {
                let properties = document.inspect_structure(|glb| SourceMeshProperties::read(glb, node))?;
                if matches!(properties.height, Some(SourceMeshHeight::FollowTerrain { .. } | SourceMeshHeight::SnapToGround)) {
                    return Err("请先将网格设为固定高度，再设置原点".into());
                }
                let change = main.then_some(MainMeshChange::Origin(offset));
                Ok(document.move_mesh_origin(node, offset, main, cancel)?.map(|doc| (Arc::new(doc), change)))
            })?;
        self.jobs.guard_commit(Some(CommitGuard::Object));
        Ok("正在设置网格原点，Esc 取消".into())
    }
}
