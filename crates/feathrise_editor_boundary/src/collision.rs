//! 未保存碰撞只发布完整点集。拖动写入尚未提交，不能提前替换正式碰撞。

use bevy::prelude::*;
use feathrise_scene_content::{SceneBoundaryCapture, SceneId};
use feathrise_editor_scene_queries::boundary::BoundaryOverride;

pub(super) fn publisher() -> BoundaryOverride {
    let mut identity: Option<(SceneId, u64)> = None;
    let mut capture = SceneBoundaryCapture::default();
    // 原样传递 ResMut，仅在确实发布或撤回时触发运行时的资源变更检测。
    BoundaryOverride(Box::new(move |scene, revision, source, editing, mut live, mut runtime| {
        if live.scene_id.as_ref() != scene {
            if live.active && let Some(id) = live.scene_id.as_ref() {
                runtime.clear_for_scene(id);
            }
            live.scene_id = scene.cloned();
            live.revision = 0;
            live.active = false;
            identity = None;
            capture = default();
        }
        let Some(id) = scene else { return; };
        let Some(source) = source else {
            if live.active {
                runtime.clear_for_scene(id);
                live.active = false;
                live.revision = revision;
            }
            identity = None;
            capture = default();
            return;
        };
        if editing {
            identity = None;
            capture = default();
            return;
        }
        if live.active && live.revision == revision { return; }
        if identity.as_ref().is_none_or(|(map, old)| map != id || *old != revision) {
            identity = Some((id.clone(), revision));
            capture = default();
        }
        if capture.step(source, 4096, 64) && let Some(document) = capture.take() {
            runtime.publish(id.clone(), revision, document);
            live.revision = revision;
            live.active = true;
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::system::SystemState;
    use feathrise_editor_scene_model::boundary::BoundaryLiveOverrideState;
    use feathrise_scene::DynamicSceneBoundaryOverride;
    use feathrise_scene_content::SceneBoundariesAsset;

    #[test]
    fn collision_waits_for_the_current_complete_revision_and_releases_it_on_save() {
        let mut app = App::new();
        app.add_plugins(crate::BoundaryPlugin)
            .init_resource::<BoundaryLiveOverrideState>()
            .init_resource::<DynamicSceneBoundaryOverride>();
        let world = app.world_mut();
        let mut system = SystemState::<(
            ResMut<BoundaryOverride>, ResMut<BoundaryLiveOverrideState>, ResMut<DynamicSceneBoundaryOverride>,
        )>::new(world);
        let id = SceneId::parse("MAP-boundary-publish").unwrap();
        let current = SceneBoundariesAsset::rectangular_default(&id, [-5.; 2], [5.; 2], 0., 2.).unwrap();
        let mut previous = current.clone();
        previous.paths[0].points.resize(4097, [1., 1.]); // 超过单帧捕获预算，强制进入未完成状态。
        let mut step = |world: &mut World, revision, source: Option<&SceneBoundariesAsset>, editing| {
            let (mut publish, live, runtime) = system.get_mut(world).unwrap();
            (publish.0)(Some(&id), revision, source, editing, live, runtime);
        };
        step(world, 1, Some(&previous), false);
        step(world, 2, Some(&current), true);
        assert!(world.resource::<DynamicSceneBoundaryOverride>().document.is_none());
        step(world, 2, Some(&current), false);
        let adopted = world.resource_ref::<DynamicSceneBoundaryOverride>();
        let tick = adopted.last_changed();
        assert_eq!(adopted.revision, 2);
        assert_eq!(adopted.document.as_ref().unwrap().paths, current.paths);
        step(world, 2, Some(&current), false);
        assert_eq!(world.resource_ref::<DynamicSceneBoundaryOverride>().last_changed(), tick);
        step(world, 2, None, false);
        assert!(world.resource::<DynamicSceneBoundaryOverride>().document.is_none());
    }
}
