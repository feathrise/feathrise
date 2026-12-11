//! 读取同一原生提交的多视图画面，验证真实原实体的显示门和分批静置恢复。

use super::{
    SIZE, build_probe_app, camera, color_centroid, matrix_limits,
    native_skin_pass_pixels::{SHADOW_SIDE, probe_pipeline, read_attachments},
};
use bevy::{
    camera::{ClearColorConfig, NormalizedRenderTarget, visibility::RenderLayers},
    light::{CascadeShadowConfigBuilder, DirectionalLightShadowMap, GlobalAmbientLight, PointLightShadowMap},
    mesh::{morph::{MeshMorphWeights, MorphAttributes, MorphWeights}, skinning::{SkinnedMesh, SkinnedMeshInverseBindposes}},
    pbr::RenderMeshInstances,
    prelude::*,
    render::{
        Extract, ExtractSchedule, Render, RenderApp, RenderSystems,
        camera::ExtractedCamera,
        instance_render_hold::{InstanceRenderHold, InstanceRenderHoldId, InstanceRenderHoldPlugin,
            InstanceRenderMember, RenderInstanceHolds},
        render_asset::RenderAssets,
        render_resource::{BufferDescriptor, BufferUsages, CommandEncoderDescriptor, Extent3d, MapMode,
            PollType, TexelCopyBufferInfo, TexelCopyBufferLayout},
        renderer::{RenderDevice, RenderQueue},
        sync_world::MainEntity,
        texture::GpuImage,
    },
    transform::instance_pose::{InstancePoseHold, InstancePoseId, InstancePoseMember, InstancePosePass},
};
use std::{hash::{Hash, Hasher, DefaultHasher}, sync::mpsc::{self, Receiver, SyncSender},
    thread::{self, ThreadId}, time::{Duration, Instant}};

#[path = "native_instance_render_hold_picking_probe.rs"]
mod picking_probe;
use picking_probe::PickingWitness;

const VIEW_COUNT: usize = 4;
const FRAME_BYTES: u64 = SIZE as u64 * SIZE as u64 * 4;

#[derive(Clone, Resource)]
struct CaptureRequest {
    serial: u64,
    targets: [AssetId<Image>; VIEW_COUNT],
    actors: [MainEntity; 2],
}

struct CaptureFrame {
    request: u64,
    serial: u64,
    first_extract: u64,
    held: Option<InstanceRenderHoldId>,
    thread: ThreadId,
    owned_camera_active: bool,
    automatic_batching: [Option<bool>; 2],
    observer_corners: [u8; 2],
    red_halves: [[usize; 2]; 3],
    red_centers: [Option<Vec2>; 2],
    skin_center: Option<Vec2>,
    owned_target: u64,
    lit_center: u8,
}

#[derive(Resource)]
struct CaptureSender(SyncSender<CaptureFrame>);

fn extract_capture(request: Extract<Res<CaptureRequest>>, mut commands: Commands) {
    commands.insert_resource((**request).clone());
}

fn capture_rendered_frame(
    request: Option<Res<CaptureRequest>>,
    mut captured: Local<u64>,
    mut first: Local<(u64, u64)>,
    hold: Res<RenderInstanceHolds>,
    cameras: Query<&ExtractedCamera>,
    instances: Res<RenderMeshInstances>,
    sender: Res<CaptureSender>,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    images: Res<RenderAssets<GpuImage>>,
) {
    device.poll(PollType::Poll).unwrap();
    let Some(request) = request else { return; };
    let frame = hold.frame();
    if request.serial <= *captured { return; }
    if first.0 != request.serial { *first = (request.serial, frame.serial); }
    let first_extract = first.1;
    let Some(targets) = request.targets.iter().map(|id| images.get(*id)).collect::<Option<Vec<_>>>() else { return; };
    // 第一帧若没有原实例，交给断言诊断，不能等到后续正常帧才开始回读。
    let automatic_batching = request.actors.map(|entity| {
        instances.render_mesh_queue_data(entity).map(|instance| instance.shared.should_batch())
    });
    let owned_camera_active = cameras.iter().any(|camera| {
        matches!(&camera.target, Some(NormalizedRenderTarget::Image(image)) if image.handle.id() == request.targets[2])
    });
    let buffer = device.create_buffer(&BufferDescriptor {
        label: Some("实例显示门同帧目标"), size: FRAME_BYTES * VIEW_COUNT as u64,
        usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ, mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&CommandEncoderDescriptor::default());
    for (index, target) in targets.into_iter().enumerate() {
        encoder.copy_texture_to_buffer(target.texture.as_image_copy(), TexelCopyBufferInfo {
            buffer: &buffer,
            layout: TexelCopyBufferLayout { offset: FRAME_BYTES * index as u64,
                bytes_per_row: Some(SIZE * 4), rows_per_image: None },
        }, Extent3d { width: SIZE, height: SIZE, depth_or_array_layers: 1 });
    }
    queue.submit([encoder.finish()]);
    let request = request.serial;
    let thread = thread::current().id();
    let callback = buffer.clone();
    let sender = sender.0.clone();
    buffer.slice(..).map_async(MapMode::Read, move |result| {
        result.expect("实例显示门画面回读失败");
        let receipt = {
            let bytes = callback.slice(..).get_mapped_range().unwrap();
            let pixels = |index: usize| &bytes[index * FRAME_BYTES as usize..(index + 1) * FRAME_BYTES as usize];
            let mut red_sums = [Vec2::ZERO; 2];
            let red_halves = std::array::from_fn(|view| {
                let mut halves = [0; 2];
                for (index, pixel) in pixels(view).chunks_exact(4).enumerate() {
                    if pixel[2] > 100 && pixel[0].max(pixel[1]) < 64 {
                        let (x, y) = (index % SIZE as usize, index / SIZE as usize);
                        let side = usize::from(x >= SIZE as usize / 2);
                        halves[side] += 1;
                        if view == 0 { red_sums[side] += Vec2::new(x as f32, y as f32); }
                    }
                }
                halves
            });
            let center = ((SIZE / 2 * SIZE + SIZE / 2) * 4) as usize;
            let mut fingerprint = DefaultHasher::new();
            pixels(2).hash(&mut fingerprint);
            CaptureFrame { request, serial: frame.serial, first_extract, held: frame.held, thread, owned_camera_active,
                automatic_batching, observer_corners: [pixels(0)[0], pixels(1)[0]], red_halves,
                red_centers: std::array::from_fn(|side| {
                    let count = red_halves[0][side];
                    (count >= 12).then(|| red_sums[side] / count as f32)
                }),
                skin_center: color_centroid(pixels(0), 0), owned_target: fingerprint.finish(),
                lit_center: pixels(3)[center] }
        };
        callback.unmap();
        let _ = sender.try_send(receipt);
    });
    *captured = request;
}

struct Fixture {
    root: Entity,
    ancestor: Entity,
    selected: Entity,
    sibling: Entity,
    skinned: Entity,
    joint: Entity,
    morph: Entity,
    camera: Entity,
    light: Entity,
    target: Handle<Image>,
}

fn fixture(world: &mut World) -> Fixture {
    world.insert_resource(DirectionalLightShadowMap { size: SHADOW_SIDE as usize });
    world.insert_resource(PointLightShadowMap { size: SHADOW_SIDE as usize });
    world.insert_resource(GlobalAmbientLight::NONE);
    let root = world.spawn((Transform::IDENTITY, Visibility::Inherited)).id();
    let ancestor = world.spawn((ChildOf(root), Transform::from_xyz(-0.7, 0., 0.))).id();
    let mesh = world.resource_mut::<Assets<Mesh>>().add(Rectangle::new(0.48, 0.48));
    let red = world.resource_mut::<Assets<StandardMaterial>>().add(StandardMaterial {
        unlit: true, base_color: Color::srgb(1., 0., 0.), ..default()
    });
    let selected = world.spawn((ChildOf(ancestor), Mesh3d(mesh.clone()), MeshMaterial3d(red.clone()),
        Transform::IDENTITY, Visibility::Visible)).id();
    let sibling = world.spawn((Mesh3d(mesh.clone()), MeshMaterial3d(red),
        Transform::from_xyz(0.7, 0., 0.), Visibility::Visible)).id();

    let joint = world.spawn((ChildOf(root), Transform::from_xyz(0.25, 0.48, 0.05))).id();
    let inverse = world.resource_mut::<Assets<SkinnedMeshInverseBindposes>>()
        .add(SkinnedMeshInverseBindposes::from(vec![Mat4::from_translation(Vec3::X * 0.11)]));
    let mut source = Mesh::from(Rectangle::new(0.35, 0.35));
    let vertices = source.count_vertices();
    source.insert_attribute(Mesh::ATTRIBUTE_JOINT_INDEX, bevy::mesh::VertexAttributeValues::Uint16x4(vec![[0; 4]; vertices]));
    source.insert_attribute(Mesh::ATTRIBUTE_JOINT_WEIGHT, vec![[1., 0., 0., 0.]; vertices]);
    source.set_morph_targets(vec![MorphAttributes::new(Vec3::Y * 0.4, Vec3::ZERO, Vec3::ZERO); vertices]);
    let source = world.resource_mut::<Assets<Mesh>>().add(source);
    let morph = world.spawn((ChildOf(root), Transform::IDENTITY,
        MorphWeights::new(vec![0.875], Some(source.clone())).unwrap())).id();
    let blue = world.resource_mut::<Assets<StandardMaterial>>().add(StandardMaterial {
        unlit: true, base_color: Color::srgb(0., 0., 1.), ..default()
    });
    let skinned = world.spawn((ChildOf(morph), Mesh3d(source), MeshMaterial3d(blue), Visibility::Visible,
        MeshMorphWeights::Reference(morph), SkinnedMesh { joints: vec![joint], inverse_bindposes: inverse })).id();

    let light = world.spawn((ChildOf(root), DirectionalLight { illuminance: 100_000., ..default() },
        Transform::from_xyz(0., 0., 3.).looking_at(Vec3::ZERO, Vec3::Y), RenderLayers::layer(1))).id();
    let white = world.resource_mut::<Assets<StandardMaterial>>().add(StandardMaterial::default());
    world.spawn((Mesh3d(mesh), MeshMaterial3d(white), RenderLayers::layer(1)));
    world.spawn((DirectionalLight { shadow_maps_enabled: true, ..default() }, RenderLayers::layer(0),
        Transform::from_xyz(2., 4., 3.).looking_at(Vec3::ZERO, Vec3::Y), CascadeShadowConfigBuilder {
            num_cascades: 1, maximum_distance: 8., first_cascade_far_bound: 4., ..default()
        }.build()));

    let targets = [camera(world, RenderLayers::layer(0), 0, 0., false),
        camera(world, RenderLayers::layer(0), 1, 0.38, false),
        camera(world, RenderLayers::layer(0), 2, 0., false),
        camera(world, RenderLayers::layer(1), 3, 0., false)];
    let camera = world.query::<(Entity, &Camera)>().iter(world)
        .find_map(|(entity, camera)| (camera.order == 2).then_some(entity)).unwrap();
    world.entity_mut(camera).insert(ChildOf(root));
    world.insert_resource(CaptureRequest { serial: 0,
        targets: targets.each_ref().map(|target| target.id()), actors: [selected.into(), sibling.into()] });
    // 除了主取证目标，其他图片的强句柄也由原相机 RenderTarget 持有。
    Fixture { root, ancestor, selected, sibling, skinned, joint, morph, camera, light, target: targets[0].clone() }
}

fn assert_held(frame: &CaptureFrame, id: InstanceRenderHoldId, before: &CaptureFrame) {
    frame.assert_first_frame();
    assert_eq!(frame.held, Some(id));
    assert!(!frame.owned_camera_active);
    assert_eq!(frame.owned_target, before.owned_target);
    assert_eq!(frame.automatic_batching, [Some(false), Some(true)]);
    assert!(frame.skin_center.is_none());
    for [left, right] in frame.red_halves[..2].iter().copied() {
        assert_eq!(left, 0, "强制 Visible 的所选实例在持有中泄漏");
        assert!(right >= 16, "同一材质/网格的未选实体被一起抑制");
    }
    assert!(frame.lit_center < before.lit_center.saturating_sub(60));
}

impl CaptureFrame {
    fn fresh_observers(&self) -> bool {
        self.observer_corners.iter().all(|&value| (value > 32) == (self.request % 2 == 1))
    }

    fn assert_first_frame(&self) {
        assert_eq!(self.first_extract, self.serial, "跳过了尝试交接的第一提交");
        assert!(self.fresh_observers(), "观察相机颜色没有来自同一次尝试：{:?}", self.observer_corners);
    }

    fn assert_open(&self) {
        self.assert_first_frame();
        assert!(self.held.is_none());
        assert!(self.owned_camera_active);
        assert!(self.lit_center >= 100);
        assert!(self.red_halves.iter().flatten().all(|&pixels| pixels >= 16));
    }

    fn assert_same_pose(&self, original: &Self) {
        self.assert_open();
        for (shown, expected) in [(self.red_centers[0], original.red_centers[0]), (self.skin_center, original.skin_center)] {
            assert!(shown.unwrap().distance(expected.unwrap()) <= 0.75,
                "等待或取消改变了已呈现原姿态：{expected:?} → {shown:?}");
        }
    }
}

#[derive(Clone, Copy)]
struct Pose {
    ancestor: Transform,
    joint: Transform,
    morph: f32,
}

fn request_hold(world: &mut World, fixture: &Fixture, delay: bool) -> (InstanceRenderHoldId, InstancePoseId) {
    let id = world.resource_mut::<InstanceRenderHold>().reserve(fixture.root).unwrap();
    let pose_id = world.resource_mut::<InstancePoseHold>().reserve(fixture.root).unwrap();
    for actor in [fixture.selected, fixture.skinned, fixture.camera, fixture.light] {
        world.entity_mut(actor).insert(InstanceRenderMember(id));
    }
    for node in [fixture.ancestor, fixture.selected, fixture.joint, fixture.morph, fixture.skinned,
        fixture.camera, fixture.light] {
        world.entity_mut(node).insert(InstancePoseMember::new(pose_id));
    }
    if delay {
        // 超过单帧登记预算，强制在写入任何姿态前观察到仍完整呈现的等待帧。
        for _ in 0..130 { world.spawn(InstanceRenderMember(id)); }
    }
    assert!(world.resource_mut::<InstanceRenderHold>().hold(id));
    (id, pose_id)
}

fn capture_hold(app: &mut App, receiver: &Receiver<CaptureFrame>, id: InstanceRenderHoldId,
    original: &CaptureFrame, expect_wait: bool) -> CaptureFrame {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut waited = false;
    loop {
        let frame = capture(app, receiver);
        if frame.held == Some(id) {
            assert!(!expect_wait || waited, "没有观察到原实例仍完整呈现的登记等待帧");
            assert_held(&frame, id, original);
            return frame;
        }
        frame.assert_same_pose(original);
        waited = true;
        assert!(Instant::now() < deadline, "实例成员登记没有完成");
    }
}

fn begin_pose(world: &mut World, fixture: &Fixture, pose_id: InstancePoseId, pose: Pose) -> InstancePosePass {
    assert!(world.resource_mut::<InstancePoseHold>().hide(pose_id));
    let pass = InstancePosePass::begin(world, pose_id).unwrap();
    pass.propagate(world, fixture.ancestor, fixture.root, Some(pose.ancestor)).unwrap();
    pass.propagate(world, fixture.joint, fixture.root, Some(pose.joint)).unwrap();
    world.get_mut::<MorphWeights>(fixture.morph).unwrap().weights_mut()[0] = pose.morph;
    pass
}

fn propagate_dependents(world: &mut World, fixture: &Fixture, pass: &InstancePosePass) {
    for (entity, parent) in [(fixture.selected, fixture.ancestor), (fixture.morph, fixture.root),
        (fixture.skinned, fixture.morph), (fixture.camera, fixture.root), (fixture.light, fixture.root)] {
        pass.propagate(world, entity, parent, None).unwrap();
    }
}

fn release_pose(world: &mut World, pass: &InstancePosePass, pose_id: InstancePoseId, id: InstanceRenderHoldId) {
    assert!(pass.current(world));
    assert!(world.resource_mut::<InstancePoseHold>().release(pose_id));
    assert!(world.resource_mut::<InstanceRenderHold>().release(id));
}

fn exercise(pipelined: bool) {
    let mut app = build_probe_app((!pipelined).then(matrix_limits), pipelined);
    app.add_plugins(InstanceRenderHoldPlugin);
    let fixture = fixture(app.world_mut());
    let (send, receive) = mpsc::sync_channel(4);
    app.sub_app_mut(RenderApp).insert_resource(CaptureSender(send))
        .add_systems(ExtractSchedule, extract_capture)
        .add_systems(Render, capture_rendered_frame.in_set(RenderSystems::Cleanup));
    app.finish();
    app.cleanup();

    // 预热必须同时看见实际的源蒙皮、两份可合批的原 Mesh 画面，以及所选方向灯的像素。
    let deadline = Instant::now() + Duration::from_secs(10);
    let before = loop {
        let frame = capture(&mut app, &receive);
        if frame.first_extract == frame.serial && frame.fresh_observers()
            && frame.red_halves.iter().flatten().all(|&pixels| pixels >= 16)
            && frame.skin_center.is_some() && frame.lit_center >= 100 {
            break frame;
        }
        assert!(Instant::now() < deadline, "基线真实像素未就绪: {:?}, {:?}, {}",
            frame.red_halves, frame.skin_center, frame.lit_center);
    };
    before.assert_open();
    assert_eq!(before.automatic_batching, [Some(true); 2]);
    assert_eq!(before.thread != thread::current().id(), pipelined);
    let picking = PickingWitness::before(&mut app, &fixture, &before);
    let shadow_probe = (!pipelined).then(|| probe_pipeline(app.sub_app(RenderApp).world().resource::<RenderDevice>()));
    let before_passes = shadow_probe.as_ref().map(|probe| read_attachments(&mut app, &fixture.target, probe));

    let world = app.world();
    let original = Pose { ancestor: *world.get::<Transform>(fixture.ancestor).unwrap(),
        joint: *world.get::<Transform>(fixture.joint).unwrap(),
        morph: world.get::<MorphWeights>(fixture.morph).unwrap().weights()[0] };
    let rest = Pose { ancestor: Transform::from_xyz(-0.55, 0.3, 0.),
        joint: Transform::from_xyz(-0.22, 0.45, 0.05), morph: 0.25 };
    let (id, pose_id) = request_hold(app.world_mut(), &fixture, true);
    let held = capture_hold(&mut app, &receive, id, &before, true);
    assert!(held.serial >= before.serial + 2);
    if let (Some(probe), Some(before_passes)) = (&shadow_probe, before_passes) {
        let after = read_attachments(&mut app, &fixture.target, probe);
        assert!(after.depth_center.distance(before_passes.depth_center) > 5.0);
        assert!(after.shadow_center.distance(before_passes.shadow_center) > 5.0);
    }

    let world = app.world_mut();
    let old_child = *world.get::<GlobalTransform>(fixture.selected).unwrap();
    let pass = begin_pose(world, &fixture, pose_id, rest);
    world.get_mut::<Transform>(fixture.sibling).unwrap().translation.x = 0.56;
    let partial = capture(&mut app, &receive);
    assert_held(&partial, id, &before);
    assert!(partial.red_centers[1].unwrap().x < before.red_centers[1].unwrap().x - 2.0,
        "未选实例必须继续响应自己的变换");
    picking.during_hold(&mut app, &fixture, &partial);
    assert_eq!(app.world().get::<GlobalTransform>(fixture.selected), Some(&old_child));

    // 半途取消也保留显示门，直到原姿态、关节、默认形态的旧值和刚性附件全部归还。
    let world = app.world_mut();
    let rollback = InstancePosePass::begin_recovery(world, pose_id).unwrap();
    assert!(!pass.current(world));
    rollback.propagate(world, fixture.ancestor, fixture.root, Some(original.ancestor)).unwrap();
    world.get_mut::<MorphWeights>(fixture.morph).unwrap().weights_mut()[0] = original.morph;
    let cancelling = capture(&mut app, &receive);
    assert_held(&cancelling, id, &before);
    picking.during_hold(&mut app, &fixture, &cancelling);
    let world = app.world_mut();
    assert_eq!(world.get::<Transform>(fixture.joint), Some(&rest.joint));
    rollback.propagate(world, fixture.joint, fixture.root, Some(original.joint)).unwrap();
    propagate_dependents(world, &fixture, &rollback);
    release_pose(world, &rollback, pose_id, id);
    let cancelled = capture(&mut app, &receive);
    cancelled.assert_same_pose(&before);
    assert_eq!(app.world().get::<Transform>(fixture.sibling).unwrap().translation.x, 0.56);

    let cancelled_id = id;
    let (id, pose_id) = request_hold(app.world_mut(), &fixture, false);
    assert_ne!(id, cancelled_id);
    capture_hold(&mut app, &receive, id, &cancelled, false);
    let world = app.world_mut();
    let pass = begin_pose(world, &fixture, pose_id, rest);
    propagate_dependents(world, &fixture, &pass);
    let before_release = capture(&mut app, &receive);
    assert_held(&before_release, id, &cancelled);
    release_pose(app.world_mut(), &pass, pose_id, id);
    let after = capture(&mut app, &receive);
    after.assert_open();
    assert!(after.serial > before_release.serial);
    assert_ne!(after.owned_target, cancelled.owned_target);
    PickingWitness::after(&mut app, &fixture, &after);
    let (original_skin, restored_skin) = (before.skin_center.unwrap(), after.skin_center.unwrap());
    assert!(original_skin.x - restored_skin.x > 8.0 && restored_skin.y - original_skin.y > 4.0,
        "原生蒙皮必须同时采样原逆绑定和非零默认形态: {original_skin:?} → {restored_skin:?}");
    assert_eq!(*app.world().get::<Visibility>(fixture.selected).unwrap(), Visibility::Visible);
    assert!(app.world().get::<Camera>(fixture.camera).unwrap().is_active);
}

#[test]
#[ignore = "本地原生补丁，使用无 storage/compute 离屏渲染读取相机、原生附件和原实体像素"]
fn native_instance_hold_preserves_source_and_siblings_in_cpu_phases() {
    exercise(false);
}

#[test]
#[ignore = "本地原生补丁，读取真实多线程提交上的相机、灯光、蒙皮和原实体像素"]
fn native_instance_hold_preserves_source_and_siblings_on_render_thread() {
    exercise(true);
}

fn capture(app: &mut App, receiver: &Receiver<CaptureFrame>) -> CaptureFrame {
    let serial = {
        let mut request = app.world_mut().resource_mut::<CaptureRequest>();
        request.serial += 1;
        request.serial
    };
    // 两个观察视图的空背景每次换一档灰度，从真实像素排除沿用之前视图纹理的假阳性。
    let clear = if serial % 2 == 1 { Color::srgb(0.38, 0.38, 0.38) } else { Color::BLACK };
    let world = app.world_mut();
    for mut camera in world.query::<&mut Camera>().iter_mut(world) {
        if matches!(camera.order, 0 | 1) { camera.clear_color = ClearColorConfig::Custom(clear); }
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        app.update();
        if let Ok(frame) = receiver.try_recv() && frame.request == serial { return frame; }
        assert!(Instant::now() < deadline, "原生帧 {serial} 没有目标像素回执");
        thread::sleep(Duration::from_millis(2));
    }
}
