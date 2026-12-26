//! 当前玩法场景等待正式物理回执，其他场景只等待本份作者文档的空气墙校验。

use crate::{authoring::EditorSceneDraft, resources::SceneEditorState};
use feathrise_editor_scene_queries::boundary::{BoundaryCheck, BoundaryValidation};
use feathrise_scene_content::{ActiveDynamicScene, SceneId};
use feathrise_scene::DynamicSceneBoundaryOverride;
use feathrise_scene_core::state::ScenePhase;
use std::task::Poll;

pub(super) fn is_runtime_scene(
    active: Option<&ActiveDynamicScene>,
    scene: Option<&ScenePhase>,
    map: &SceneId,
) -> bool {
    scene == Some(&ScenePhase::Active)
        && active.and_then(|active| active.scene_id.as_ref()) == Some(map)
}

/// 返回 true 表示仍需等待或已取消关闭；只有同场景、同修订的通过回执才放行。
pub(super) fn blocks_close(
    validator: Option<&mut BoundaryValidation>,
    editor: &mut SceneEditorState,
    draft: &EditorSceneDraft,
    revision: u64,
    source: Option<&DynamicSceneBoundaryOverride>,
) -> bool {
    let Some(document) = draft.boundaries.as_ref() else { return false; };
    let Some(bounds) = draft.manifest.world_bounds() else {
        editor.cancel_close_request("空气墙场景范围无效，本次关闭已取消");
        return true;
    };
    let Some(validator) = validator else {
        editor.cancel_close_request("空气墙校验服务尚未就绪，本次关闭已取消");
        return true;
    };
    match (validator.0)(BoundaryCheck { scene_id: &draft.scene_id, revision, bounds, document, source }) {
        Poll::Ready(Ok(())) => return false,
        Poll::Ready(Err(error)) => editor.cancel_close_request(format!("空气墙校验未通过，本次关闭已取消：{error}")),
        Poll::Pending => editor.status = "正在后台校验所编辑场景的空气墙；完成后自动关闭编辑器".to_owned(),
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::{prelude::*, tasks::AsyncComputeTaskPool};
    use std::sync::Arc;
    #[test]
    fn foreign_scene_background_validation_finishes_without_runtime_status() {
        use feathrise_scene_content::{SceneBoundariesAsset, SceneBoundaryRole};
        use std::time::{Duration, Instant};
        AsyncComputeTaskPool::get_or_init(bevy::tasks::TaskPool::new);
        let mut draft = crate::authoring::test_heightfield_draft(Arc::new(vec![0; 121]));
        let mut document = SceneBoundariesAsset::rectangular_default(
            &draft.scene_id,
            draft.manifest.world_min,
            draft.manifest.world_max,
            -10.0,
            100.0,
        )
        .unwrap();
        document.paths[0].role = SceneBoundaryRole::Internal;
        document.paths[0].closed = false;
        document.paths[0].points.truncate(2);
        draft.boundaries = Some(document);
        let mut editor = SceneEditorState {
            open: true,
            ..default()
        };
        editor.request_close();
        let mut app = App::new();
        app.add_plugins(feathrise_editor_boundary::BoundaryPlugin);
        let mut validation = app.world_mut().resource_mut::<BoundaryValidation>();
        let deadline = Instant::now() + Duration::from_secs(2);
        while blocks_close(Some(&mut validation), &mut editor, &draft, 7, None) {
            assert!(editor.close_requested, "合法内部挡墙不能取消关闭");
            assert!(
                Instant::now() < deadline,
                "非当前场景不应永远等待另一个场景的Ready"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        draft.boundaries.as_mut().unwrap().paths[0].role = SceneBoundaryRole::Outer;
        let deadline = Instant::now() + Duration::from_secs(2);
        while editor.close_requested {
            assert!(blocks_close(Some(&mut validation), &mut editor, &draft, 8, None));
            assert!(Instant::now() < deadline, "不完整外框必须返回明确错误");
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(editor.open); // 外图仍执行严格校验，错误恢复编辑。
    }
    #[test]
    fn only_matching_active_dynamic_scene_requires_physics_ready() {
        let map = SceneId::parse("MAP-current").unwrap();
        let other = SceneId::parse("MAP-other").unwrap();
        let active = ActiveDynamicScene {
            scene_id: Some(map.clone()),
        };
        assert!(is_runtime_scene(
            Some(&active),
            Some(&ScenePhase::Active),
            &map
        ));
        assert!(!is_runtime_scene(
            Some(&active),
            Some(&ScenePhase::Active),
            &other
        ));
        assert!(!is_runtime_scene(Some(&active), None, &map)); // 菜单里没有可等待的场景物理。
        assert!(!is_runtime_scene(
            None,
            Some(&ScenePhase::Active),
            &map
        ));
    }
}
