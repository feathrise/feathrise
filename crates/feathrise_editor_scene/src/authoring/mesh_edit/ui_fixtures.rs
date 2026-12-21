//! 控件与身份检查的最小输入数据。建模、确认、保存测试使用 document_fixture 启动实际会话。

use feathrise_editor_mesh_session::test_support::SelectElements;
use super::{jobs::JobKind, resources::MeshEditState, types::*};
use crate::viewport::{components::ViewportHost, modes::ViewportMode};
use bevy::prelude::*;
use std::sync::Arc;

impl MeshEditState {
    /// 候选调度测试使用同一真实目标状态，而不伪造已显示凭据。
    pub(crate) fn set_model_target_for_test(&mut self,
        document: Arc<feathrise_editor_animation_model::data::AnimationDocument>,
        root: Entity, node: usize, entity: Entity, world: Mat4) {
        let path = document.source_path();
        let binding = crate::ui::asset_preview::gltf_tree::TreeItemBinding {
            asset_root: path.parent().unwrap().to_path_buf(), path: path.file_name().unwrap().to_string_lossy().into_owned(),
            tab: 1, revision: 1, generation: 1,
        };
        self.target = Some(EditTarget::Native(NativeTarget {
            origin: super::native_source::NativeOrigin::Asset { binding, document, viewport: ViewportHost::Asset },
            root, node, entity, world, source: None, pending_commit: None,
        }));
    }

    pub(crate) fn select_for_test(&mut self, kind: MeshElementKind, selected: u128) {
        self.set_elements(kind, selected.into());
    }

    pub(crate) fn wait_for_scene_entry_for_test(&mut self, entry: super::native_source::SceneNativeEntry) {
        self.pending_entry = Some((EntrySource::Scene(entry), ViewportMode::Select));
    }

    pub(crate) fn start_entry_job_for_test(&mut self) {
        // 实际任务已登记并等待主线程收取，不伪造鼠标手势或释放边沿。
        self.jobs.submit(JobKind::Enter, |_| Err("测试任务结束".into()));
    }

    pub(crate) fn start_mounted_commit_for_test(&mut self) {
        let Some(EditTarget::Native(target)) = &mut self.target else { unreachable!() };
        let super::native_source::NativeOrigin::Asset { viewport, .. } = &mut target.origin else { unreachable!() };
        *viewport = ViewportHost::Scene;
        // 只延迟确认任务的收取，挂载是否保留完全由真实工作台判断。
        self.jobs.submit(JobKind::Commit, |_| Err("测试任务结束".into()));
    }

    pub(crate) fn activate_for_test(&mut self) {
        let record = serde_json::from_value(serde_json::json!({
            "id":"mesh-edit-ui-test","asset_path":"",
            "asset_target":feathrise_scene_content::ScenePlacementAssetTarget::DEFAULT_CUBOID,
            "translation":[0,0,0],"yaw_degrees":0,"scale":[1,1,1]
        }))
        .expect("UI 夹具使用合法内置记录");
        let mesh = Arc::new(super::mesh_geometry::world_mesh(&record).expect("UI 夹具需要可编辑几何"));
        self.target = Some(EditTarget::Scene(SceneTarget {
            scene_id: feathrise_scene_content::SceneId::parse("MAP-mesh-edit-ui-test").unwrap(),
            index: 0,
            author_revision: 0,
            structure_revision: 0,
            record,
            binding: SceneBinding::Builtin(None), source: None,
        }));
        self.core.change_selection(&mesh, self.core.kind, true);
        self.world_mesh = Some(mesh);
    }
}
