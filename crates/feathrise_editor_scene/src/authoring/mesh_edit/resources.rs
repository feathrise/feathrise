//! 场景和文件入口负责会话的进入意图、确认之后的保存和关闭。
use super::types::*;
use crate::viewport::modes::ViewportMode;
use bevy::prelude::*;
#[cfg(any(test, feature = "validation"))]
pub(crate) use feathrise_editor_scene_model::mesh_session::resources::ValidationMesh;

/// 后续操作只属于这次确认。等待选区、落点或可见凭据时不能把它们发给上一版文档。
#[derive(Default)]
pub(super) struct AfterConfirmation {
    pub save: bool,
    pub leave: bool,
    pub close: bool,
}

#[derive(Resource, Default, Deref, DerefMut)]
pub(crate) struct MeshEditState {
    #[deref]
    pub(super) core: feathrise_editor_scene_model::mesh_session::MeshEditState,
    pub(super) pending_entry: Option<(EntrySource, ViewportMode)>,
    pub(super) operand: Option<super::objects::Operand>,
    pub(super) after_confirmation: Option<AfterConfirmation>,
}

impl MeshEditState {
    /// 待进入意图不会隐式启动编辑；投影只为这次明确请求准备同源基础画面。
    pub(crate) fn pending_scene_entry(&self) -> Option<&super::native_source::SceneNativeEntry> {
        match &self.pending_entry.as_ref()?.0 {
            EntrySource::Scene(entry) => Some(entry),
            _ => None,
        }
    }

    pub(crate) fn owns_scene_command(&self, editor: &crate::resources::SceneEditorState) -> bool {
        self.command_scene().is_some_and(|scene| editor.selected_scene_id.as_ref() == Some(scene))
    }

    pub(crate) fn entering(&self) -> bool {
        self.pending_entry.is_some()
    }

    /// 建模手势及等待提交的候选仍占原文件；内置形状存在主 GLB，空气墙保存在自己的文档。
    pub(crate) fn changing_file(&self, draft: Option<&crate::authoring::EditorSceneDraft>) -> Option<std::path::PathBuf> {
        let target = self.target.as_ref()?;
        if !self.changing_document() { return None; }
        match target {
            EditTarget::Native(target) => Some(target.origin.file_path()),
            EditTarget::Scene(target) => {
                let draft = draft.filter(|draft| target.boundary().is_none() && target.scene_id == draft.scene_id
                    && draft.placement_glb_hash.is_some())?;
                Some(feathrise_editor_core::workspace_asset_root().join(draft.placements_path()))
            }
        }
    }
}

#[cfg(test)]
use super::jobs::JobKind;
#[cfg(test)]
use std::sync::Arc;
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inspector_matches_the_editing_file_tab_and_node_together() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../feathrise_editor_animation/tests/fixtures/animation_preview/skinned_rig.glb");
        let document = Arc::new(feathrise_editor_animation_model::data::AnimationDocument::load(&path).unwrap());
        let mut state = MeshEditState::default();
        state.set_model_target_for_test(document, Entity::PLACEHOLDER, 0, Entity::PLACEHOLDER, Mat4::IDENTITY);
        assert!(state.edits_file_node(1, 0, "skinned_rig.glb"));
        assert!(!state.edits_file_node(2, 0, "skinned_rig.glb"));
        assert!(!state.edits_file_node(1, 1, "skinned_rig.glb"));
        assert!(!state.edits_file_node(1, 0, "other.glb"));
    }

    #[test]
    fn non_entry_jobs_keep_the_existing_mouse_guard() {
        for kind in [JobKind::Motion, JobKind::Subdivide, JobKind::SelectionGeometry] {
            let mut state = MeshEditState::default();
            state.activate_for_test();
            state.jobs.submit(kind, |_| Err("测试任务结束".into()));
            assert!(state.guards_other_mouse(), "交互任务完成前不能放行其他鼠标入口");
        }
    }
}
