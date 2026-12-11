//! 单蒙皮实际超过一份纹理时，原生透明项内部绘制两个完整形态片。

#[path = "native_shared_skin_layout_probe.rs"]
mod native_shared_skin_layout;
#[path = "native_skin_scale_probe.rs"]
mod native_skin_scale;

use super::{SIZE, camera, color_centroid, matrix_limits, read_target_pixels, start_app};
use bevy::{
    asset::{AssetId, RenderAssetUsages},
    camera::visibility::{NoFrustumCulling, RenderLayers},
    core_pipeline::core_3d::Transparent3d,
    ecs::change_detection::DetectChanges,
    light::{DirectionalLightShadowMap, PointLightShadowMap},
    mesh::{Indices, PrimitiveTopology, VertexAttributeValues, VertexFormat, morph::{MeshMorphWeights, MorphAttributes},
        skinning::{SkinnedMesh, SkinnedMeshInverseBindposes}},
    pbr::{MeshGeometrySelector, RenderMeshGeometry, SelectMeshGeometry, SkinTextureMeshPart, SkinUniforms, prepare_mesh_bind_groups},
    prelude::*,
    render::{Extract, ExtractSchedule, Render, RenderApp, RenderSystems,
        mesh::{RenderMesh, morph::{MorphTargetImage, RenderMorphTargetAllocator}}, render_asset::RenderAssets,
        render_phase::{PhaseItem, ViewSortedRenderPhases}, renderer::{RenderDevice, RenderQueue},
        render_resource::{BufferDescriptor, BufferUsages, CommandEncoderDescriptor, Extent3d, MapMode,
            PollType, TexelCopyBufferInfo, TexelCopyBufferLayout}, texture::GpuImage},
};
use std::{sync::{Arc, mpsc}, time::{Duration, Instant}};

#[derive(Resource)]
struct Projection { actor: Entity, generation: u64, parts: Arc<[SkinTextureMeshPart]> }

fn select_parts(projection: Extract<Res<Projection>>, meshes: Extract<Query<Ref<Mesh3d>>>, mut selector: MeshGeometrySelector) {
    let source = meshes.get(projection.actor).unwrap();
    let ticket = selector.register_source(projection.actor.into(), source.id(), source.added()).unwrap();
    let _ = selector.try_select_texture_parts(ticket, &projection.parts, projection.generation);
}

fn colored_mesh(colors: &[[f32; 4]], joints: &[u32]) -> Mesh {
    let count = colors.len();
    let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default());
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, [[-0.32, -0.32, 0.], [0.32, -0.32, 0.], [0., 0.32, 0.]]
        .into_iter().cycle().take(count).collect::<Vec<_>>());
    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, colors.to_vec());
    let mut joint_attribute = Mesh::ATTRIBUTE_JOINT_INDEX;
    joint_attribute.format = VertexFormat::Uint32x4;
    mesh.insert_attribute(joint_attribute, VertexAttributeValues::Uint32x4(joints.iter().map(|&joint| [joint, 0, 0, 0]).collect()));
    mesh.insert_attribute(Mesh::ATTRIBUTE_JOINT_WEIGHT, vec![[1., 0., 0., 0.]; count]);
    mesh.insert_indices(Indices::U32((0..count as u32).collect()));
    mesh.set_morph_targets(vec![MorphAttributes::new(Vec3::Y * 0.48, Vec3::ZERO, Vec3::ZERO); count]);
    mesh
}

struct Fixture {
    capacity: usize,
    high: u32,
    actor: Entity,
    right_joint: Entity,
    morph: Entity,
    neighbor: Entity,
    target: Handle<Image>,
    red: [f32; 4],
    green: [f32; 4],
}

fn fixture(oversized: bool) -> (App, Fixture) {
    let mut limits = matrix_limits();
    limits.max_texture_dimension_2d = 640;
    limits.max_texture_array_layers = 8;
    let mut app = start_app(Some(limits));
    let limits = app.sub_app(RenderApp).world().resource::<RenderDevice>().limits();
    assert_eq!((limits.max_storage_buffers_per_shader_stage, limits.max_compute_workgroup_size_x), (0, 0));
    let capacity = (limits.max_texture_dimension_2d / 4) as usize
        * limits.max_texture_dimension_2d as usize * limits.max_texture_array_layers as usize;
    let high = if oversized { u32::try_from(capacity).unwrap() } else { 1 };
    let world = app.world_mut();
    world.insert_resource(PointLightShadowMap { size: 128 });
    world.insert_resource(DirectionalLightShadowMap { size: 128 });
    let red = [1., 0., 0., 0.85];
    let green = [0., 1., 0., 0.85];
    let (source, left, right) = {
        let mut meshes = world.resource_mut::<Assets<Mesh>>();
        (meshes.add(colored_mesh(&[red, red, red, green, green, green], &[0, 0, 0, high, high, high])),
            meshes.add(colored_mesh(&[red; 3], &[0; 3])), meshes.add(colored_mesh(&[green; 3], &[0; 3])))
    };
    let left_joint = world.spawn(Transform::from_xyz(-0.68, 0., 0.)).id();
    let right_joint = world.spawn(Transform::from_xyz(0.68, 0., 0.)).id();
    let mut joints = vec![left_joint; high as usize + 1];
    joints[high as usize] = right_joint;
    let inverse_bindposes = world.resource_mut::<Assets<SkinnedMeshInverseBindposes>>()
        .add(SkinnedMeshInverseBindposes::from(vec![Mat4::IDENTITY; joints.len()]));
    let morph = world.spawn(MorphWeights::new(vec![0.15], Some(source.clone())).unwrap()).id();
    let material = world.resource_mut::<Assets<StandardMaterial>>().add(StandardMaterial {
        alpha_mode: AlphaMode::Blend, unlit: true, ..default()
    });
    let actor = world.spawn((Mesh3d(source), MeshMaterial3d(material), SkinnedMesh { joints, inverse_bindposes },
        MeshMorphWeights::Reference(morph), NoFrustumCulling, RenderLayers::layer(24))).id();
    let neighbor_mesh = world.resource_mut::<Assets<Mesh>>().add(Rectangle::new(1.96, 1.96));
    let neighbor_material = world.resource_mut::<Assets<StandardMaterial>>().add(StandardMaterial {
        base_color: Color::srgba(0., 0., 1., 0.08), alpha_mode: AlphaMode::Blend, unlit: true, ..default()
    });
    let neighbor = world.spawn((Mesh3d(neighbor_mesh), MeshMaterial3d(neighbor_material), RenderLayers::layer(24))).id();
    world.insert_resource(Projection { actor, generation: 1, parts: [SkinTextureMeshPart { mesh: left, source_joints: [0].into() },
        SkinTextureMeshPart { mesh: right, source_joints: [high].into() }].into() });
    let target = camera(world, RenderLayers::layer(24), 0, 0., false);
    app.sub_app_mut(RenderApp).add_systems(ExtractSchedule, select_parts.in_set(SelectMeshGeometry));
    (app, Fixture { capacity, high, actor, right_joint, morph, neighbor, target, red, green })
}

#[test]
#[ignore = "本地原生 PBR 补丁；真实透明项中绘制一个超单区蒙皮的两个完整片"]
fn native_skin_texture_parts_draw_one_oversized_source_in_one_phase_item() {
    let (mut app, Fixture { capacity, high, actor, right_joint, morph, neighbor, target, red, green }) = fixture(true);
    let targets = [("同一超容量透明蒙皮", target)];

    let read = |app: &mut App| {
        let pixels = read_target_pixels(app, &targets).pop().unwrap();
        color_centroid(&pixels, 2).zip(color_centroid(&pixels, 1))
    };
    let deadline = Instant::now() + Duration::from_secs(12);
    let before = loop {
        if let Some(points) = read(&mut app) { break points; }
        assert!(Instant::now() < deadline, "同一源项没有完整发出两个有效子绘制");
    };
    let render = app.sub_app(RenderApp).world();
    let phases = render.resource::<ViewSortedRenderPhases<Transparent3d>>();
    assert_eq!(phases.values().flat_map(|phase| phase.items.values())
        .filter(|item| item.main_entity() == actor.into()).count(), 1);
    let (&view, _) = phases.iter().find(|(_, phase)| phase.items.values().any(|item| item.main_entity() == actor.into())).unwrap();
    let equal_depth_order = |app: &App| {
        let render = app.sub_app(RenderApp).world();
        let phases = render.resource::<ViewSortedRenderPhases<Transparent3d>>();
        let items = phases.get(&view).unwrap().items.values().filter(|item| {
            item.main_entity() == actor.into() || item.main_entity() == neighbor.into()
        }).collect::<Vec<_>>();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].distance, items[1].distance, "两原生透明项须实际等深");
        [items[0].main_entity(), items[1].main_entity()]
    };
    let order = equal_depth_order(&app);
    let receipt = |app: &App| app.sub_app(RenderApp).world().resource::<SkinUniforms>()
        .texture_group_draw_receipt::<Transparent3d>(actor.into(), view).expect("原透明视图须记录整组已发出绘制");
    let first = receipt(&app);
    assert_eq!(first.geometry.generation, 1);
    assert!(before.1.x - before.0.x > 20.);
    app.world_mut().get_mut::<Transform>(right_joint).unwrap().translation.x = 0.25;
    app.world_mut().get_mut::<MorphWeights>(morph).unwrap().weights_mut()[0] = 0.9;
    let after = read(&mut app).unwrap();
    assert!((before.0.x - after.0.x).abs() < 2. && before.1.x - after.1.x > 6.);
    assert!(before.0.y - after.0.y > 5. && before.1.y - after.1.y > 5.);
    let overlap = |app: &mut App| {
        let pixels = read_target_pixels(app, &targets).pop().unwrap();
        let (x, y) = (after.0.x.round() as u32, after.0.y.round() as u32);
        let offset = ((y * SIZE + x) * 4) as usize;
        <[u8; 4]>::try_from(&pixels[offset..offset + 4]).unwrap()
    };
    let old_overlap = overlap(&mut app);
    assert!(old_overlap[0] > 0 && old_overlap[2] > 90, "旁例与红色片须在实际像素重叠");

    // 新一代采用不同局部资产，第二片的纹理须异步扩容；发布方不再持有旧片。
    let old_meshes = app.world().resource::<Projection>().parts.iter().map(|part| part.mesh.id()).collect::<Vec<_>>();
    let (next_left, next_right) = {
        let mut meshes = app.world_mut().resource_mut::<Assets<Mesh>>();
        let mut next_right = colored_mesh(&[green; 3], &[0; 3]);
        next_right.set_morph_targets(vec![MorphAttributes::new(Vec3::Y * 0.84, Vec3::ZERO, Vec3::ZERO); 3]);
        (meshes.add(colored_mesh(&[red; 3], &[0; 3])), meshes.add(next_right))
    };
    assert!(!old_meshes.contains(&next_left.id()) && !old_meshes.contains(&next_right.id()));
    {
        let mut request = app.world_mut().resource_mut::<Projection>();
        let mut slots = vec![0; 1024];
        slots[0] = high;
        request.parts = [SkinTextureMeshPart { mesh: next_left, source_joints: [0].into() },
            SkinTextureMeshPart { mesh: next_right, source_joints: slots.into() }].into();
        request.generation = 2;
    }
    let deadline = Instant::now() + Duration::from_secs(12);
    let mut saw_accepted_pending = false;
    loop {
        app.update();
        let frame = receipt(&app);
        assert_eq!(equal_depth_order(&app), order);
        if frame.geometry.generation == 2 {
            assert!(saw_accepted_pending, "新租约已接受、纹理仍在申请时应至少画一帧旧组");
            assert!(frame.source_epoch > first.source_epoch);
            assert_eq!(frame.geometry.source, first.geometry.source);
            break;
        }
        assert_eq!(frame.geometry, first.geometry);
        assert!(frame.render_epoch > first.render_epoch);
        let render = app.sub_app(RenderApp).world();
        if render.resource::<RenderMeshGeometry>().selection(actor.into()).is_some_and(|s| s.generation == 2) {
            let meshes = render.resource::<RenderAssets<RenderMesh>>();
            assert!(old_meshes.iter().all(|&id| meshes.get(id).is_some()), "旧组须独立保留所有真实局部资源");
            saw_accepted_pending = true;
        }
        assert!(Instant::now() < deadline, "新组未完成同帧接管");
    }
    let replacement = read(&mut app).unwrap();
    assert_eq!(replacement.0, after.0);
    assert!(after.1.y - replacement.1.y > 5., "新 Mesh 的形态位移须出现在真实像素：{after:?} → {replacement:?}");
    assert_eq!(overlap(&mut app), old_overlap, "同深旁例与不变片的实际混合像素应一致");
    println!("作者单 skin {}/{} 槽；透明原项仅一个，两个实际颜色/形态重心 {before:?} → {after:?}", capacity + 1, capacity);
}

#[derive(Resource, Default)]
struct WithheldCandidateMorph {
    asset: Option<AssetId<Mesh>>,
    image: Option<MorphTargetImage>,
    frames: usize,
}

fn withhold_candidate_morph(mut fault: ResMut<WithheldCandidateMorph>, mut targets: ResMut<RenderMorphTargetAllocator>) {
    let Some(asset) = fault.asset else { return; };
    let RenderMorphTargetAllocator::Image { mesh_id_to_image } = &mut *targets else { panic!("需要真实非 storage 设备"); };
    assert!(fault.image.is_none());
    // 只在绑定构造阶段扣留一片真实纹理。源 Mesh、候选句柄、顶点/索引和蒙皮区间仍有效。
    fault.image = Some(mesh_id_to_image.remove(&asset).expect("候选形态纹理应已经常驻"));
    fault.frames += 1;
}

fn restore_candidate_morph(mut fault: ResMut<WithheldCandidateMorph>, mut targets: ResMut<RenderMorphTargetAllocator>) {
    let Some(image) = fault.image.take() else { return; };
    let RenderMorphTargetAllocator::Image { mesh_id_to_image } = &mut *targets else { unreachable!() };
    assert!(mesh_id_to_image.insert(fault.asset.unwrap(), image).is_none());
}

fn read_rendered_image(app: &App, target: &Handle<Image>) -> Vec<u8> {
    let world = app.sub_app(RenderApp).world();
    let target = world.resource::<RenderAssets<GpuImage>>().get(target.id()).unwrap();
    let device = world.resource::<RenderDevice>();
    let queue = world.resource::<RenderQueue>();
    let buffer = device.create_buffer(&BufferDescriptor {
        label: Some("分片绑定发生变化帧的实际画面"),
        size: u64::from(SIZE * 4) * u64::from(SIZE),
        usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ, mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&CommandEncoderDescriptor::default());
    encoder.copy_texture_to_buffer(target.texture.as_image_copy(), TexelCopyBufferInfo {
        buffer: &buffer,
        layout: TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(SIZE * 4), rows_per_image: None },
    }, Extent3d { width: SIZE, height: SIZE, depth_or_array_layers: 1 });
    let submission = queue.submit([encoder.finish()]);
    let slice = buffer.slice(..);
    let (send, receive) = mpsc::sync_channel(1);
    slice.map_async(MapMode::Read, move |result| { let _ = send.send(result); });
    device.poll(PollType::Wait { submission_index: Some(submission), timeout: Some(Duration::from_secs(7)) }).unwrap();
    receive.recv_timeout(Duration::from_secs(2)).unwrap().unwrap();
    let pixels = {
        let bytes = slice.get_mapped_range().unwrap();
        bytes.to_vec()
    };
    buffer.unmap();
    pixels
}

fn read_exact_frame(app: &App, target: &Handle<Image>) -> [Vec2; 2] {
    let pixels = read_rendered_image(app, target);
    [color_centroid(&pixels, 2).expect("同一帧缺少红色片"), color_centroid(&pixels, 1).expect("同一帧缺少绿色片")]
}

#[test]
#[ignore = "本地原生 PBR 补丁；实际候选绑定缺席期间整组旧画面仍在，随后同帧恢复"]
fn native_skin_texture_parts_keep_current_group_when_a_candidate_binding_is_missing() {
    let (mut app, Fixture { high, actor, right_joint, morph, target, red, green, .. }) = fixture(false);
    app.world_mut().get_mut::<MorphWeights>(morph).unwrap().weights_mut()[0] = 0.9;
    app.sub_app_mut(RenderApp).init_resource::<WithheldCandidateMorph>().add_systems(Render, (
        withhold_candidate_morph.before(prepare_mesh_bind_groups),
        restore_candidate_morph.after(prepare_mesh_bind_groups),
    ).in_set(RenderSystems::PrepareBindGroups));
    let deadline = Instant::now() + Duration::from_secs(12);
    let mut last_incomplete_frame = None;
    let (view, old) = loop {
        app.update();
        let render = app.sub_app(RenderApp).world();
        let skins = render.resource::<SkinUniforms>();
        if let Some((view, receipt)) = render.resource::<ViewSortedRenderPhases<Transparent3d>>().keys().copied()
            .find_map(|view| skins.texture_group_draw_receipt::<Transparent3d>(actor.into(), view)
                .map(|receipt| (view, receipt)))
        {
            // DrawMesh 的回执证明命令已记录，故障注入前还要确认同一帧两片确实写进最终目标。
            let pixels = read_rendered_image(&app, &target);
            if let (Some(red), Some(green)) = (color_centroid(&pixels, 2), color_centroid(&pixels, 1)) {
                assert_eq!(receipt.geometry.generation, 1);
                break (view, [red, green]);
            }
            let mut maxima = [0; 4];
            let mut nonzero = [0; 4];
            for pixel in pixels.chunks_exact(4) {
                for (channel, &value) in pixel.iter().enumerate() {
                    maxima[channel] = maxima[channel].max(value);
                    nonzero[channel] += usize::from(value != 0);
                }
            }
            last_incomplete_frame = Some((receipt, maxima, nonzero));
        }
        assert!(Instant::now() < deadline,
            "原组未在同一帧产生绘制回执和红绿像素。最后回执、BGRA 最大值和非零像素数 {last_incomplete_frame:?}");
    };
    let receipt = |app: &App| app.sub_app(RenderApp).world().resource::<SkinUniforms>()
        .texture_group_draw_receipt::<Transparent3d>(actor.into(), view).expect("此实际帧应绘制完整组");
    let (next_left, next_right) = {
        let mut meshes = app.world_mut().resource_mut::<Assets<Mesh>>();
        let mut moved = colored_mesh(&[green; 3], &[0; 3]);
        moved.set_morph_targets(vec![MorphAttributes::new(Vec3::Y * 0.84, Vec3::ZERO, Vec3::ZERO); 3]);
        (meshes.add(colored_mesh(&[red; 3], &[0; 3])), meshes.add(moved))
    };
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        app.update();
        let render = app.sub_app(RenderApp).world();
        let RenderMorphTargetAllocator::Image { mesh_id_to_image } = render.resource::<RenderMorphTargetAllocator>() else { unreachable!() };
        if mesh_id_to_image.contains_key(&next_left.id()) && mesh_id_to_image.contains_key(&next_right.id()) { break; }
        assert!(Instant::now() < deadline, "候选实际形态资源未就绪");
    }
    let original = receipt(&app);
    assert_eq!(original.geometry.generation, 1);
    app.sub_app_mut(RenderApp).world_mut().resource_mut::<WithheldCandidateMorph>().asset = Some(next_right.id());
    {
        let mut projection = app.world_mut().resource_mut::<Projection>();
        // 两片各只需一槽，物理首帧不用异步扩容，绑定是唯一被暂扣的前置条件。
        projection.parts = [SkinTextureMeshPart { mesh: next_left, source_joints: [0].into() },
            SkinTextureMeshPart { mesh: next_right, source_joints: [high].into() }].into();
        projection.generation = 2;
    }
    app.update();
    let render = app.sub_app(RenderApp).world();
    assert_eq!(render.resource::<WithheldCandidateMorph>().frames, 1);
    assert_eq!(render.resource::<RenderMeshGeometry>().selection(actor.into()).unwrap().generation, 2);
    let blocked = receipt(&app);
    assert_eq!(blocked.render_epoch, original.render_epoch + 1);
    assert_eq!(blocked.geometry, original.geometry);
    assert_eq!(read_exact_frame(&app, &target), old);

    app.world_mut().get_mut::<Transform>(right_joint).unwrap().translation.x = 0.25;
    app.update();
    let moving_old = read_exact_frame(&app, &target);
    assert_eq!(receipt(&app).geometry, original.geometry);
    assert_eq!(moving_old[0], old[0]);
    assert!(old[1].x - moving_old[1].x > 6. && (old[1].y - moving_old[1].y).abs() < 2.0);

    app.sub_app_mut(RenderApp).world_mut().resource_mut::<WithheldCandidateMorph>().asset = None;
    app.update();
    let recovered = receipt(&app);
    let new = read_exact_frame(&app, &target);
    assert_eq!(recovered.geometry.generation, 2);
    assert_eq!(recovered.geometry.source, original.geometry.source);
    assert!(recovered.source_epoch > original.source_epoch);
    assert_eq!(new[0], old[0]);
    assert!((new[1].x - moving_old[1].x).abs() < 2. && moving_old[1].y - new[1].y > 5.0);
    println!("真实缺绑定与接管像素 {old:?} → {moving_old:?} → {new:?}");
}
