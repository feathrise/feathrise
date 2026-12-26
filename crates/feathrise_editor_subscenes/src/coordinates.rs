//! 通过真实场景引用打开源文档时，冻结从源场景到原世界的坐标框架。

use bevy::{ecs::{entity_disabling::Disabled, query::Allow}, prelude::*};
use feathrise_scene::SubsceneInstance;
use feathrise_scene_content::{SceneId, SceneInstancePath, SceneInstancePlacement};
use feathrise_editor_scene_model::subscenes::{ActiveReference, ReferenceCoordinates, SceneReferenceCoordinates};

pub(super) fn freeze<'a>(
    coordinates: &SceneReferenceCoordinates,
    scene: &SceneId,
    reference: &SceneInstancePlacement,
    active_reference: &dyn Fn(Entity) -> Option<ActiveReference<'a>>,
) -> Result<ReferenceCoordinates, String> {
    let direct_path = SceneInstancePath::root(scene.clone()).child(reference.id.clone());
    let mut active = coordinates.direct_instances.get(&direct_path).into_iter().flatten().filter_map(|&entity| {
        let (path, source, pose) = active_reference(entity)?;
        (path == &direct_path && source == &reference.source_scene_id).then(|| pose.to_matrix())
    });
    let pose = active.next();
    if active.next().is_some() { return Err("当前子场景引用有多个活动实例，请等场景切换完成".into()); }
    // 子图尚在准备时读取同一个所选引用的作者变换，不能借同源兄弟实例的世界位置。
    let pose = pose.unwrap_or_else(|| reference.transform.as_transform().to_matrix());
    let world_from_scene = coordinates.world_from_scene(scene) * pose;
    if !world_from_scene.is_finite() || !world_from_scene.inverse().is_finite() {
        return Err("当前子场景引用的世界变换无效".into());
    }
    let path = coordinates.instance_path(scene).map_or(direct_path, |path| path.child(reference.id.clone()));
    Ok(ReferenceCoordinates { scene: reference.source_scene_id.clone(), path, world_from_scene })
}

pub(super) fn index_reference(
    insert: On<Insert<SubsceneInstance>>,
    instances: Query<&SubsceneInstance, Allow<Disabled>>,
    mut coordinates: ResMut<SceneReferenceCoordinates>,
) {
    if let Ok(instance) = instances.get(insert.entity)
        && instance.path.instances.len() == 1 && instance.path.terrain_id.is_none()
    {
        coordinates.direct_instances.entry(instance.path.clone()).or_default().insert(insert.entity);
    }
}

pub(super) fn unindex_reference(
    discard: On<Discard<SubsceneInstance>>,
    instances: Query<&SubsceneInstance, Allow<Disabled>>,
    mut coordinates: ResMut<SceneReferenceCoordinates>,
) {
    if let Ok(instance) = instances.get(discard.entity)
        && let Some(entities) = coordinates.direct_instances.get_mut(&instance.path)
    {
        entities.remove(&discard.entity);
        if entities.is_empty() { coordinates.direct_instances.remove(&instance.path); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use feathrise_scene::SubsceneActive;
    use feathrise_scene_content::{SceneInstanceId, SceneInstanceTransform};

    fn reference(id: &str, scene: &SceneId, fallback_x: f32) -> SceneInstancePlacement {
        SceneInstancePlacement {
            id: SceneInstanceId::parse(id).unwrap(), source_scene_id: scene.clone(), label: id.into(),
            transform: SceneInstanceTransform { translation: [fallback_x, 0., 0.], ..default() },
        }
    }

    fn capture(app: &App, scene: &SceneId, reference: &SceneInstancePlacement) -> Result<ReferenceCoordinates, String> {
        let world = app.world();
        (crate::OPERATIONS.freeze)(world.resource(), scene, reference, &|entity| {
            let instance = world.get::<SubsceneInstance>(entity)?;
            world.get::<SubsceneActive>(instance.batch)?;
            Some((&instance.path, &instance.source_scene_id, world.get::<GlobalTransform>(entity)?))
        })
    }

    fn spawn_reference(app: &mut App, parent: &SceneId, reference: &SceneInstancePlacement,
        pose: Transform, published: bool) -> Entity {
        let world = app.world_mut();
        let batch = world.spawn_empty().id();
        if published { world.entity_mut(batch).insert(SubsceneActive); }
        world.spawn((SubsceneInstance {
            path: SceneInstancePath::root(parent.clone()).child(reference.id.clone()),
            source_scene_id: reference.source_scene_id.clone(), generation: 1, batch,
        }, GlobalTransform::from(pose))).id()
    }

    #[test]
    fn reference_coordinates_compose_nested_frames_and_track_distinct_instances() {
        let mut app = App::new();
        app.init_resource::<SceneReferenceCoordinates>().add_observer(index_reference).add_observer(unindex_reference);
        let a = SceneId::parse("SCENE-ref-a").unwrap();
        let b = SceneId::parse("SCENE-ref-b").unwrap();
        let c = SceneId::parse("SCENE-ref-c").unwrap();
        let first = reference("first-b", &b, 4.);
        let second = reference("second-b", &b, 5.);
        let nested = reference("nested-c", &c, 6.);
        let first_pose = Transform::from_xyz(12., 0., 2.).with_rotation(Quat::from_rotation_y(0.5));
        let second_pose = Transform::from_xyz(-42., 1., 0.);
        spawn_reference(&mut app, &a, &first, Transform::from_xyz(999., 0., 0.), false);
        let first_entity = spawn_reference(&mut app, &a, &first, first_pose, true);
        spawn_reference(&mut app, &a, &second, second_pose, true);

        // 过渡期两个同址活动根必须拒绝。索引尚未撤回的异图根和改指另一来源的同址根都不能借用。
        let stale = spawn_reference(&mut app, &a, &first, second_pose, true);
        assert!(capture(&app, &a, &first).is_err());
        app.world_mut().get_mut::<SubsceneInstance>(stale).unwrap().path =
            SceneInstancePath::root(c.clone()).child(first.id.clone());
        spawn_reference(&mut app, &a, &reference("first-b", &c, 0.), second_pose, true);

        let first_frame = capture(&app, &a, &first).unwrap();
        let second_frame = capture(&app, &a, &second).unwrap();
        assert_ne!(first_frame.path, second_frame.path);
        assert_eq!(first_frame.world_from_scene, GlobalTransform::from(first_pose).to_matrix());
        assert_eq!(second_frame.world_from_scene, GlobalTransform::from(second_pose).to_matrix());
        app.world_mut().resource_mut::<SceneReferenceCoordinates>().adopt(&b, Some(first_frame.clone()));

        let nested_frame = capture(&app, &b, &nested).unwrap(); // 独立 B 文档里 C 还未采用时，用精确作者路径的变换。
        assert_eq!(nested_frame.path, first_frame.path.child(nested.id.clone()));
        assert_eq!(nested_frame.world_from_scene,
            first_frame.world_from_scene * nested.transform.as_transform().to_matrix());
        app.world_mut().despawn(first_entity);
        assert_eq!(capture(&app, &a, &first).unwrap().world_from_scene, first.transform.as_transform().to_matrix());
    }

}
