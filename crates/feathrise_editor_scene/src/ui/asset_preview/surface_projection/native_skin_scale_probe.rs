//! 实际非 storage 设备上按不同的真实关节实体测量运行时矩阵提取和上传。

use super::{camera, color_centroid, matrix_limits, read_rendered_image, start_app};
use bevy::{
    asset::RenderAssetUsages,
    camera::visibility::{NoFrustumCulling, RenderLayers},
    light::{DirectionalLightShadowMap, PointLightShadowMap},
    mesh::{MeshVertexAttribute, PrimitiveTopology, VertexAttributeValues, VertexFormat, skinning::{SkinnedMesh, SkinnedMeshInverseBindposes}},
    pbr::{SkinUniforms, extract_skins, prepare_skins},
    prelude::*,
    render::{ExtractSchedule, Render, RenderApp, RenderSystems, renderer::RenderDevice},
};
use std::time::{Duration, Instant};

#[derive(Resource, Default)]
struct ScheduleWindows {
    extract_start: Option<Instant>,
    prepare_start: Option<Instant>,
    extract: Duration,
    prepare: Duration,
}

fn start_extract(mut samples: ResMut<ScheduleWindows>) { samples.extract_start = Some(Instant::now()); }
fn end_extract(mut samples: ResMut<ScheduleWindows>) { samples.extract = samples.extract_start.take().unwrap().elapsed(); }
fn start_prepare(mut samples: ResMut<ScheduleWindows>) { samples.prepare_start = Some(Instant::now()); }
fn end_prepare(mut samples: ResMut<ScheduleWindows>) { samples.prepare = samples.prepare_start.take().unwrap().elapsed(); }

fn sample_scale(count: usize) {
    let mut limits = matrix_limits();
    limits.max_texture_dimension_2d = 640;
    limits.max_texture_array_layers = 8;
    let mut app = start_app(Some(limits));
    let render = app.sub_app_mut(RenderApp);
    let limits = render.world().resource::<RenderDevice>().limits();
    assert_eq!((limits.max_storage_buffers_per_shader_stage, limits.max_storage_textures_per_shader_stage,
        limits.max_compute_workgroup_size_x), (0, 0, 0));
    render.init_resource::<ScheduleWindows>().add_systems(ExtractSchedule, (
        start_extract.before(extract_skins), end_extract.after(extract_skins),
    )).add_systems(Render, (
        start_prepare.before(prepare_skins), end_prepare.after(prepare_skins),
    ).in_set(RenderSystems::PrepareResources));
    let world = app.world_mut();
    world.insert_resource(PointLightShadowMap { size: 128 });
    world.insert_resource(DirectionalLightShadowMap { size: 128 });
    let layers = RenderLayers::layer(24);
    let target = camera(world, layers.clone(), 0, 0.0, false);
    let joints = (0..count).map(|_| world.spawn(Transform::IDENTITY).id()).collect::<Vec<_>>();
    let inverse_bindposes = world.resource_mut::<Assets<SkinnedMeshInverseBindposes>>()
        .add(SkinnedMeshInverseBindposes::from(vec![Mat4::IDENTITY; count]));
    let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default());
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, [[-0.25, -0.25, 0.], [0.25, -0.25, 0.], [0., 0.25, 0.]]
        .into_iter().cycle().take(3 * count).collect::<Vec<_>>());
    let joint_index = MeshVertexAttribute { format: VertexFormat::Uint32x4, ..Mesh::ATTRIBUTE_JOINT_INDEX };
    // 每个不同的真实 ECS 关节独立影响一张非退化三角形，矩阵槽并非未使用填充。
    mesh.insert_attribute(joint_index, VertexAttributeValues::Uint32x4((0..count as u32)
        .flat_map(|index| [[index, 0, 0, 0]; 3]).collect()));
    mesh.insert_attribute(Mesh::ATTRIBUTE_JOINT_WEIGHT, vec![[1., 0., 0., 0.]; 3 * count]);
    let mesh = world.resource_mut::<Assets<Mesh>>().add(mesh);
    let material = world.resource_mut::<Assets<StandardMaterial>>().add(StandardMaterial {
        base_color: Color::srgb(1.0, 0.0, 0.0), unlit: true, ..default()
    });
    let skin = world.spawn((Mesh3d(mesh), MeshMaterial3d(material), NoFrustumCulling, layers,
        SkinnedMesh { inverse_bindposes, joints: joints.clone() })).id();
    let deadline = Instant::now() + Duration::from_secs(14);
    let stationary = loop {
        app.update();
        let render = app.sub_app(RenderApp).world();
        if render.resource::<SkinUniforms>().skin_texture_pose(skin.into()).is_some_and(|pose| pose.previous.is_some())
            && let Some(center) = color_centroid(&read_rendered_image(&app, &target), 2)
        { break center; }
        assert!(Instant::now() < deadline, "真实蒙皮纹理或像素未就绪：{count}");
    };

    for (mode, active) in [("all", count), ("sparse", count.min(4)), ("still", 0)] {
        for _ in 0..4 { app.update(); }
        let mut extract = Vec::new();
        let mut prepare = Vec::new();
        let mut updates = Vec::new();
        let mut bytes = Vec::new();
        for sample in 0..32 {
            let x = if sample % 2 == 0 { 0.15 } else { 0.50 };
            for &joint in &joints[..active] {
                app.world_mut().get_mut::<Transform>(joint).unwrap().translation.x = x;
            }
            let update_start = Instant::now();
            app.update();
            updates.push(update_start.elapsed().as_micros());
            let render = app.sub_app(RenderApp).world();
            let times = render.resource::<ScheduleWindows>();
            extract.push(times.extract.as_micros());
            prepare.push(times.prepare.as_micros());
            let pose = render.resource::<SkinUniforms>().skin_texture_pose(skin.into()).unwrap();
            assert_eq!(pose.joint_count, count);
            bytes.push(pose.current.uploaded_bytes);
        }
        if active == count {
            let moved = color_centroid(&read_rendered_image(&app, &target), 2).expect("变形后图元未绘制");
            assert!(moved.x - stationary.x > 8.0, "真实画面应随全部关节移动：{stationary:?} → {moved:?}");
            assert!(bytes.iter().all(|&value| value >= count * size_of::<Mat4>()));
        } else if active == 0 {
            assert!(bytes.iter().all(|&value| value == 0));
        } else {
            assert!(bytes.iter().all(|&value| 0 < value && value < count * size_of::<Mat4>()),
                "少量真实关节变动应只上传部分矩阵页，实际字节 {bytes:?}");
        }
        extract.sort_unstable();
        prepare.sort_unstable();
        updates.sort_unstable();
        bytes.sort_unstable();
        let stats = |sample: &[u128]| [sample[sample.len() / 2], sample[(sample.len() * 95 / 100).min(sample.len() - 1)]];
        println!("{count} 个不同的有效 ECS 关节，变更 {mode}。提取/准备/app.update 调度窗中位/P95（微秒）{:?}/{:?}/{:?}，矩阵逻辑字节中位/峰值 [{}, {}]",
            stats(&extract), stats(&prepare), stats(&updates),
            bytes[bytes.len() / 2], bytes.last().unwrap());
    }
}

#[test]
#[ignore = "独占真实离屏渲染，测量 128/4096/16384 个真活动关节的提取与纹理上传"]
fn native_texture_skin_pose_scaling_with_distinct_active_joints() {
    for count in [128, 4096, 16_384] { sample_scale(count); }
}
