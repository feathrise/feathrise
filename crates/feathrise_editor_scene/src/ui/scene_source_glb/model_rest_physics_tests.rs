//! 真实物理调度反例。公共时钟门存在，但它不能充当写入中选中实例的物理版本票据。

use avian3d::{
    prelude::{Collider, Physics, PhysicsPlugins, Position, RigidBody},
    schedule::PhysicsTime,
};
use bevy::{
    asset::AssetPlugin,
    mesh::MeshPlugin,
    prelude::*,
    time::TimeUpdateStrategy,
    transform::instance_pose::{InstancePoseHold, InstancePoseMember, InstancePosePass},
};
use feathrise_runtime::game_plugins::WorldInteractionPlugin;
use feathrise_scene_core::{input::EditorInputState, state::ScenePhase};
use std::time::Duration;

#[test]
fn paused_step_does_not_isolate_a_partially_written_attachment_from_physics_prepare() {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin::default(),
        TransformPlugin,
        MeshPlugin,
        PhysicsPlugins::default(),
        WorldInteractionPlugin,
    ))
    .insert_resource(State::new(ScenePhase::Active))
    .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
        17,
    )));
    // 与正式宿主一样完成插件装配，让 Avian 的物理诊断和空间查询资源进入实际调度。
    app.finish();
    let world = app.world_mut();
    let root = world.spawn(Transform::IDENTITY).id();
    let joint = world.spawn((Transform::IDENTITY, ChildOf(root))).id();
    let attach = world
        .spawn((
            ChildOf(joint),
            Transform::from_xyz(1., 0., 0.),
            RigidBody::Kinematic,
            Collider::sphere(0.25),
        ))
        .id();
    // 这是独立物理根，始终不读取正分批写入的关节。正式静态代理也从未移动的摆放根取位姿。
    let independent = world
        .spawn((
            Transform::from_xyz(-4., 0., 0.),
            RigidBody::Static,
            Collider::sphere(0.25),
        ))
        .id();
    for _ in 0..5 {
        app.update();
    }
    assert_eq!(app.world().get::<Position>(attach).unwrap().0, Vec3::X);
    assert_eq!(
        app.world().get::<Position>(independent).unwrap().0,
        -Vec3::X * 4.
    );

    let world = app.world_mut();
    world.resource_mut::<EditorInputState>().scene_editor_open = true;
    let id = world
        .resource_mut::<InstancePoseHold>()
        .reserve(root)
        .unwrap();
    for entity in [joint, attach] {
        world.entity_mut(entity).insert(InstancePoseMember::new(id));
    }
    app.update();
    assert!(app.world().resource::<Time<Physics>>().is_paused());
    assert!(app.world().resource::<Time<Virtual>>().is_paused());

    let world = app.world_mut();
    assert!(world.resource_mut::<InstancePoseHold>().hide(id));
    let pass = InstancePosePass::begin(world, id).unwrap();
    pass.propagate(world, joint, root, Some(Transform::from_xyz(5., 0., 0.)))
        .unwrap();
    assert_eq!(
        world.get::<GlobalTransform>(attach).unwrap().translation(),
        Vec3::X
    );
    pass.propagate(world, attach, joint, None).unwrap();
    assert_eq!(
        world.get::<GlobalTransform>(attach).unwrap().translation(),
        Vec3::X * 6.
    );
    assert_eq!(world.get::<Position>(attach).unwrap().0, Vec3::X);

    // 虚拟时间暂停时常规 Main 不再派发固定步。显式执行正式阶段模拟独立宿主或外部调度已进入时。
    // 测试关注 Prepare 的真实写入，物理步仍暂停，不把 Position 当成已经刷新过的查询树。
    app.world_mut().run_schedule(FixedPostUpdate);
    assert!(app.world().resource::<Time<Physics>>().is_paused());
    assert_eq!(app.world().get::<Position>(attach).unwrap().0, Vec3::X * 6.);
    assert_eq!(
        app.world().get::<Position>(independent).unwrap().0,
        -Vec3::X * 4.
    );
}
