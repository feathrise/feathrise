//! 使用原生 VisibilityPlugin 测量稠密真实影响关节的同步 bounds 成本。

use bevy::{
    asset::{AssetEventSystems, AssetPlugin, RenderAssetUsages},
    camera::{primitives::Aabb, visibility::{DynamicSkinnedMeshBounds, VisibilityPlugin, VisibilitySystems}},
    mesh::{PrimitiveTopology, VertexAttributeValues, VertexFormat, skinning::{SkinnedMesh, SkinnedMeshInverseBindposes}},
    prelude::*,
    transform::{TransformPlugin, TransformSystems},
};
use std::time::{Duration, Instant};

#[derive(Component)]
struct MovingJoint;

#[derive(Default, Resource)]
struct FrameSample {
    positive_shift: bool,
    start: Option<Instant>,
    bounds: Duration,
}

fn animate_joints(mut frame: ResMut<FrameSample>, mut joints: Query<&mut Transform, With<MovingJoint>>) {
    frame.positive_shift = !frame.positive_shift;
    let x = if frame.positive_shift { 0.35 } else { -0.35 };
    for mut joint in &mut joints { joint.translation.x = x; }
}

fn begin_bounds(mut frame: ResMut<FrameSample>) {
    frame.start = Some(Instant::now());
}

fn end_bounds(mut frame: ResMut<FrameSample>) {
    frame.bounds = frame.start.take().unwrap().elapsed();
}

fn measure(joint_count: usize) -> (Duration, Duration, Duration, Duration) {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default(), TransformPlugin, VisibilityPlugin))
        .init_asset::<Mesh>().init_asset::<SkinnedMeshInverseBindposes>()
        .init_resource::<FrameSample>()
        .add_systems(Update, animate_joints)
        .add_systems(PostUpdate, (
            begin_bounds.after(TransformSystems::Propagate).after(AssetEventSystems).before(VisibilitySystems::CalculateBounds),
            end_bounds.after(VisibilitySystems::CalculateBounds).before(VisibilitySystems::CheckVisibility),
        ));

    let world = app.world_mut();
    let rest = world.spawn(Transform::IDENTITY).id();
    let high = 70_000;
    let mut joints = vec![rest; high];
    joints.extend((0..joint_count).map(|_| world.spawn((MovingJoint, Transform::IDENTITY)).id()));
    let inverse_bindposes = world.resource_mut::<Assets<SkinnedMeshInverseBindposes>>()
        .add(SkinnedMeshInverseBindposes::from(vec![Mat4::IDENTITY; joints.len()]));
    let mut mesh = Mesh::new(PrimitiveTopology::PointList, RenderAssetUsages::default());
    let mut attribute = Mesh::ATTRIBUTE_JOINT_INDEX;
    attribute.format = VertexFormat::Uint32x4;
    let positions = (0..joint_count).map(|index| [
        (index % 128) as f32 / 127. - 0.5, (index / 128) as f32 / 128. - 0.5, 0.,
    ]).collect::<Vec<_>>();
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(attribute, VertexAttributeValues::Uint32x4(
        (0..joint_count).map(|index| [(high + index) as u32, 0, 0, 0]).collect(),
    ));
    mesh.insert_attribute(Mesh::ATTRIBUTE_JOINT_WEIGHT, vec![[1., 0., 0., 0.]; joint_count]);
    mesh.generate_skinned_mesh_bounds().expect("本地 Bevy Mesh 补丁应接受宽关节位置属性");
    assert_eq!(mesh.skinned_mesh_bounds().unwrap().aabbs.len(), joint_count);
    let mesh = world.resource_mut::<Assets<Mesh>>().add(mesh);
    let entity = world.spawn((Mesh3d(mesh), Transform::IDENTITY,
        DynamicSkinnedMeshBounds, Aabb::from_min_max(Vec3::splat(-0.5), Vec3::splat(0.5)),
        SkinnedMesh { inverse_bindposes, joints })).id();

    app.finish();
    app.cleanup();
    for _ in 0..5 { app.update(); }
    let mut bounds_wall = Vec::with_capacity(40);
    let mut app_wall = Vec::with_capacity(40);
    let mut previous_center = app.world().get::<Aabb>(entity).unwrap().center.x;
    for _ in 0..40 {
        let start = Instant::now();
        app.update();
        app_wall.push(start.elapsed());
        bounds_wall.push(app.world().resource::<FrameSample>().bounds);
        let center = app.world().get::<Aabb>(entity).unwrap().center.x;
        assert!((center - previous_center).abs() > 0.65, "每帧须实际发布变化后的原生 bounds");
        previous_center = center;
    }
    bounds_wall.sort_unstable();
    app_wall.sort_unstable();
    (bounds_wall[20], bounds_wall[37], app_wall[20], app_wall[37])
}

#[test]
#[ignore = "本地 bevy_mesh 裁剪帧路径计量，无窗口，无 RenderApp"]
fn measure_native_wide_culling_bounds_scaling() {
    for joints in [128, 4096, 16384] {
        let (bounds_median, bounds_p95, app_median, app_p95) = measure(joints);
        println!("{joints} 个实际变化并影响顶点的关节，40 帧。CalculateBounds 调度窗中位/P95 {bounds_median:?}/{bounds_p95:?}，无 RenderApp 的 app.update {app_median:?}/{app_p95:?}");
    }
}
