//! 面拾取复用正式作者相机的裁剪范围；不可见远面拒选，部分可见面与原遮挡规则保留。

use feathrise_editor_mesh_session::test_support::{SelectElements, BoxSelectionTools};
use feathrise_editor_mesh::OPERATIONS;
use super::*;
use crate::resources::SceneEditorViewportState;
use crate::viewport::placement_move::MoveCamera;

fn front_camera(orthographic: bool, inverse_scale: f32) -> MoveCamera {
    crate::viewport::placement_move::scene_move_camera(
        &SceneEditorState { orthographic, ..default() },
        &SceneEditorViewportState {
            _image: default(), camera: Entity::PLACEHOLDER,
            center: Vec3::ZERO, scene_center: Vec3::ZERO,
            // 高度给动态近面留出可分辨的深度，正面观察的 Z 量程仍为 ±10 米。
            scene_half_extents: Vec3::new(10.0, 1000.0, 10.0),
            extent: 8.0, yaw: 0.0, pitch: 0.0, framed_scene_id: None,
            render_size: UVec2::new((800.0 / inverse_scale) as u32, (600.0 / inverse_scale) as u32),
        },
        inverse_scale,
    ).unwrap()
}

#[test]
fn face_pick_rejects_invisible_geometry_beyond_the_actual_orthographic_far_plane() {
    let mut before = record();
    before.translation = [0.0, 0.0, -100.0];
    let mesh = world_mesh(&before).unwrap();
    for inverse_scale in [1.0, 0.5] {
        // 正式正交公式给出相机z=74、far=149；目标全部位于世界z=-75的远面之后。
        let camera = front_camera(true, inverse_scale);
        assert!(mesh.vertices.iter().all(|&point| camera.project(point).is_none()));
        assert!(mesh.nearest_face(camera.ray(Vec2::ZERO).unwrap()).is_some(),
            "负对照必须证明无穷射线仍能打中已被相机裁掉的真实三角");
        assert_eq!((OPERATIONS.input.pick)(&mesh, MeshElementKind::Face, *camera, Vec2::ZERO, None), None,
            "面模式不能选择正交远面之外的不可见几何，inverse_scale={inverse_scale}");
    }
}

#[test]
fn orthographic_clipping_protects_texture_paint_fill_and_sample() -> Result<(), String> {
    use super::super::{mesh_geometry::native_edit_mesh, paint::tests::unwrapped_boxes};
    use feathrise_editor_mesh_model::surface::Stroke;
    let ops = feathrise_editor_mesh::OPERATIONS.surface;
    use feathrise_editor_animation_model::data::GlbStructure;
    use std::sync::atomic::AtomicBool;

    let cancel = AtomicBool::new(false);
    let (scene, _) = unwrapped_boxes()?;
    let (expected, parts, _, editing) = crate::authoring::source_glbs::read_editable_geometry(&scene, 1, &cancel)?;
    let visible = native_edit_mesh(&parts, None, Mat4::IDENTITY, editing.clone())?;
    let clipped = native_edit_mesh(&parts, None, Mat4::from_translation(-100. * Vec3::Z), editing)?;
    let camera = front_camera(true, 1.);
    let cursor = camera.project(Vec3::new(0.125, 0.25, 0.5)).unwrap();
    assert!((OPERATIONS.input.pick)(&visible, MeshElementKind::Face, *camera, cursor, None).is_some());
    assert!(clipped.vertices.iter().all(|&point| camera.project(point).is_none()));
    assert!(clipped.nearest_triangle(camera.ray(cursor).unwrap()).is_some());
    assert_eq!((OPERATIONS.input.pick)(&clipped, MeshElementKind::Face, *camera, cursor, None), None);

    // 同一份 GLB、同一屏幕坐标，仅将工作网格沿正交观察方向平移到远面外。
    let mut stroke = Stroke { camera, points: vec![cursor], color: [224, 32, 24], mode: PaintAction::Brush,
        radius: 5., node: 1, expected, mirror: None };
    let scene = scene.edit_surface_transaction(1, |d| (ops.paint)(&stroke, d, &visible, &cancel))?.unwrap();
    assert_eq!((ops.sample)(&stroke, &scene, &visible, &cancel)?, stroke.color);
    assert!((ops.sample)(&stroke, &scene, &clipped, &cancel).is_err());
    stroke.color = [12, 96, 205];
    for mode in [PaintAction::Brush, PaintAction::Fill, PaintAction::Erase] {
        stroke.mode = mode;
        stroke.mirror = Some(Mat4::IDENTITY);
        let changed = scene.edit_surface_transaction(1, |d| (ops.paint)(&stroke, d, &visible, &cancel))?.unwrap();
        let reopened = GlbStructure::from_bytes(&changed.encode()?)?;
        let expected = if mode == PaintAction::Erase { [0; 3] } else { stroke.color };
        assert_eq!((ops.sample)(&stroke, &reopened, &visible, &cancel)?, expected);
        assert!(scene.edit_surface_transaction(1, |d| (ops.paint)(&stroke, d, &clipped, &cancel)).is_err(),
            "{mode:?} 不得在远面外生成候选，开启镜像也一样");
    }
    Ok(())
}

#[test]
fn real_face_click_cannot_select_a_target_outside_the_orthographic_depth_range() {
    let (mut app, root, node) = app();
    let mut before = current(&app).clone();
    before.translation = [0.0, 0.0, -100.0];
    app.world_mut().resource_mut::<EditorAuthoringSession>()
        .draft.as_mut().unwrap().placements.placements[0] = before.clone();
    app.world_mut().get_mut::<Transform>(root).unwrap().translation = Vec3::from_array(before.translation);
    app.world_mut().resource_mut::<SceneEditorState>().orthographic = true;
    {
        let mut viewport = app.world_mut().resource_mut::<SceneEditorViewportState>();
        viewport.center = Vec3::ZERO;
        viewport.scene_center = Vec3::ZERO;
        viewport.scene_half_extents = Vec3::splat(10.0);
        viewport.extent = 8.0;
        viewport.yaw = 0.0;
        viewport.pitch = 0.0;
    }
    // 场景树已有的稳定ID选择允许进入网格会话；真正的视口点击仍必须服从相机深度。
    enter(&mut app, node);
    request(&mut app, MeshEditAction::Kind(MeshElementKind::Face));
    fixture::step(&mut app, node, Vec2::ZERO);
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
    fixture::step(&mut app, node, Vec2::ZERO);
    let state = app.world().resource::<MeshEditState>();
    assert!(state.active());
    assert_eq!(state.hover, None, "被裁掉的面不能产生悬停反馈");
    assert_eq!(state.selected_count(), 0, "空白点击应清除旧选集，不能命中远面外的对象");
    assert_eq!(current(&app), &before);
    assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
    assert!(!app.world().resource::<SceneEditorState>().dirty);
}

#[test]
fn face_pick_keeps_partially_clipped_surfaces_in_both_actual_projections() {
    for orthographic in [false, true] {
        for inverse_scale in [1.0, 0.5] {
            let camera = front_camera(orthographic, inverse_scale);
            let clip = if orthographic { Vec3::ZERO } else { Vec3::Z };
            let boundary = camera.unproject(clip).unwrap();
            let mut before = record();
            before.translation = boundary.to_array();
            before.yaw_degrees = 45.0;
            if !orthographic {
                before.asset_target = ScenePlacementAssetTarget::Cuboid {
                    size_mm: [200; 3], color_srgb: [160; 3], roughness_milli: 700, collision: true,
                };
                // 透视近面随缩放改变，以近面到反向深度 0.5 的距离缩放样本，保留有效视口内命中。
                let near_depth = boundary.distance(camera.unproject(Vec3::Z * 0.5).unwrap());
                before.scale = [near_depth / 0.2; 3];
            }
            let mesh = world_mesh(&before).unwrap();
            assert!(mesh.vertices.iter().any(|&point| camera.project(point).is_none()));
            assert!(mesh.vertices.iter().any(|&point| camera.project(point).is_some()));
            let local = if orthographic { Vec3::new(0.5, 0.2, 1.0) } else { Vec3::new(-0.05, 0.02, -0.1) };
            let point = boundary + Quat::from_rotation_y(45.0_f32.to_radians()) * (local * Vec3::from_array(before.scale));
            let cursor = camera.project(point).unwrap();
            assert!(cursor.abs().max_element() < 0.5, "样本必须在实际视口内");
            let ray = camera.ray(cursor).unwrap();
            let (face, distance) = mesh.nearest_face(ray).unwrap();
            assert!(camera.project(ray.get_point(distance)).is_some());
            assert_eq!((OPERATIONS.input.pick)(&mesh, MeshElementKind::Face, *camera, cursor, None), Some(face),
                "只裁命中位置，不能因同面其他角被裁掉就拒绝可见部分");
        }
    }
}

#[test]
fn face_pick_keeps_near_clipping_and_front_surface_occlusion() {
    for orthographic in [false, true] {
        let camera = front_camera(orthographic, 1.0);
        let mut before = record();
        before.translation = [0.0; 3];
        let mesh = world_mesh(&before).unwrap();
        assert_eq!((OPERATIONS.input.pick)(&mesh, MeshElementKind::Face, *camera, Vec2::ZERO, None), Some(5));
        assert!(!mesh.visible(*camera, Vec3::new(0.0, 0.0, -1.0)), "后面仍被同一真实前面遮挡");

        let near_z = camera.unproject(Vec3::Z).unwrap().z;
        before.translation[2] = near_z + 0.0004;
        before.scale = [0.01; 3];
        before.asset_target = ScenePlacementAssetTarget::Cuboid {
            size_mm: [20; 3], color_srgb: [160; 3], roughness_milli: 700, collision: true,
        };
        let mesh = world_mesh(&before).unwrap();
        assert!(mesh.vertices.iter().all(|&point| camera.project(point).is_none()));
        assert_eq!((OPERATIONS.input.pick)(&mesh, MeshElementKind::Face, *camera, Vec2::ZERO, None), None,
            "完全位于近面之前的几何仍不可选");
    }
}

#[test]
fn edge_pick_keeps_the_visible_portion_crossing_the_near_plane() {
    use feathrise_scene_content::{EditableMeshGeometry, MeshFace};

    let geometry = EditableMeshGeometry::from_open_surface(
        vec![[-1000, 0, -1000], [1000, 0, 1000], [1000, 1200, 1000], [-1000, 1200, -1000]],
        vec![MeshFace::new(&[0, 1, 2, 3]).unwrap()],
    ).unwrap();
    let edge = geometry.edges().iter().position(|&edge| edge == [0, 1]).unwrap();
    for orthographic in [false, true] {
        let camera = front_camera(orthographic, 0.5);
        let near = camera.unproject(Vec3::Z).unwrap();
        let size = if orthographic { 2.0 } else {
            near.distance(camera.unproject(Vec3::Z * 0.5).unwrap())
        };
        let mut before = record();
        before.asset_target = ScenePlacementAssetTarget::EditableMesh {
            geometry: geometry.clone(), color_srgb: [120; 3], roughness_milli: 700, collision: false,
        };
        before.translation = near.to_array();
        before.scale = [size; 3];
        let mesh = world_mesh(&before).unwrap();
        assert!(camera.project(mesh.vertices[1]).is_none());
        let visible = camera.project(mesh.vertices[0].lerp(mesh.vertices[1], 0.25)).unwrap();
        assert_eq!((OPERATIONS.input.pick)(&mesh, MeshElementKind::Edge, *camera, visible, None), Some(edge));

        before.translation[2] += size;
        let hidden = world_mesh(&before).unwrap();
        assert_eq!((OPERATIONS.input.pick)(&hidden, MeshElementKind::Edge, *camera, visible, None), None);
    }
}

#[test]
fn cancelled_boundary_rebuild_does_not_return_a_working_mesh() {
    use super::super::native_source::NativeSource;
    let cancel = std::sync::atomic::AtomicBool::new(true);
    assert!(matches!(NativeSource::from_boundary(&record(), &cancel), Err(reason) if reason.contains("取消")));
}

#[test]
fn large_grid_keeps_exact_author_points_edges_and_faces_pickable() {
    use super::super::{selection::MeshSelection, native_source::NativeSource, mesh_geometry::boundary_record, types::MeshDraft};
    use feathrise_editor_mesh_model::SubdivisionOptions;
    let mut before = record();
    before.translation = [0.0; 3];
    let (source, original) = NativeSource::from_boundary(&before, &Default::default()).unwrap();
    let subdivided = (feathrise_editor_mesh::OPERATIONS.topology.subdivide)(
        &source.primitives, &original, source.world, MeshElementKind::Face, &MeshSelection::all(6),
        SubdivisionOptions { cuts: 15, ..Default::default() }, None, &Default::default(),
    ).unwrap();
    let change = source.topology_change(subdivided.primitives).unwrap();
    let draft = MeshDraft::new(source.into(), Some(change));
    let mesh = world_mesh(&boundary_record(&before, &draft, &subdivided.mesh).unwrap()).unwrap();
    let point_index = mesh.vertices.iter().position(|&point| point == Vec3::new(0.0, 0.0, 1.0)).unwrap();
    let mid = Vec3::new(0.0625, 0.0, 1.0);
    let edge_index = mesh.edges().iter().enumerate().find(|&(index, _)| {
        mesh.center(MeshElementKind::Edge, index) == mid
    }).unwrap().0;
    let face_center = Vec3::new(0.0625, 0.0625, 1.0);
    let face_index = (0..mesh.count(MeshElementKind::Face)).find(|&index| {
        mesh.center(MeshElementKind::Face, index) == face_center
    }).unwrap();
    assert!(point_index > 128 && edge_index > 128 && face_index > 128);
    for orthographic in [false, true] {
        let camera = front_camera(orthographic, 1.0);
        assert!((OPERATIONS.input.in_box)(&mesh, MeshElementKind::Face, *camera, -Vec2::ONE, Vec2::ONE,
            &std::sync::atomic::AtomicBool::new(true)).is_err());
        for (kind, index, point) in [
            (MeshElementKind::Vertex, point_index, mesh.vertices[point_index]),
            (MeshElementKind::Edge, edge_index, mid),
            (MeshElementKind::Face, face_index, face_center),
        ] {
            let cursor = camera.project(point).unwrap();
            assert_eq!((OPERATIONS.input.pick)(&mesh, kind, *camera, cursor, None), Some(index), "{kind:?}");
            let representative = mesh.visible_representative(kind, index, *camera).unwrap();
            let cursor = camera.project(representative).unwrap();
            let half_box = Vec2::splat(0.0005);
            assert_eq!((OPERATIONS.input.in_box)(&mesh, kind, *camera, cursor - half_box, cursor + half_box, &Default::default()).unwrap(),
                MeshSelection::single(index), "{kind:?}");
        }
        assert!(!mesh.visible(*camera, Vec3::new(0.0, 0.0, -1.0)));
    }
}

fn layered_mesh(count: usize) -> Arc<WorldMesh> {
    let mut positions = vec![Vec3::new(-3., -3., 2.), Vec3::new(3., -3., 2.), Vec3::new(0., 3., 2.)];
    let mut indices = vec![0, 1, 2];
    for i in 0..count {
        let z = -(i as f32 / 200.);
        let first = positions.len() as u32;
        positions.extend([Vec3::new(0., 0., z), Vec3::new(1., 0., z), Vec3::new(0., 1., z)]);
        indices.extend([first, first + 1, first + 2]);
    }
    Arc::new(super::super::mesh_geometry::native_world_mesh(&[(positions, indices)], Mat4::IDENTITY).unwrap())
}

#[test]
fn cancelled_stacked_surface_ray_stops_inside_hits_and_face_box_selection() {
    use super::super::mesh_geometry::{CANCEL_AT_TRIANGLE, TRIANGLE_TESTS};
    use std::sync::atomic::AtomicBool;
    let mesh = layered_mesh(1024);
    let camera = front_camera(true, 1.);
    let cursor = camera.project(Vec3::new(0.25, 0.25, 0.)).unwrap();
    for boxed in [false, true] {
        let cancel = AtomicBool::new(false);
        TRIANGLE_TESTS.set(0);
        CANCEL_AT_TRIANGLE.set(4);
        let stopped = if boxed {
            (OPERATIONS.input.in_box)(&mesh, MeshElementKind::Face, *camera, Vec2::splat(-0.5), Vec2::splat(0.5), &cancel).is_err()
        } else {
            mesh.surface_hit(*camera, cursor, Mat4::IDENTITY, Some(&cancel)).is_none()
        };
        CANCEL_AT_TRIANGLE.set(0);
        assert!(stopped, "中断时不能交回已经遇到的局部命中");
        assert_eq!(TRIANGLE_TESTS.get(), 4, "取消后不得扫完其余叠面");
        assert_eq!((OPERATIONS.input.pick)(&mesh, MeshElementKind::Face, *camera, cursor, None), Some(0));
    }
}

#[test]
fn stacked_hover_stops_at_first_blocker_and_keeps_the_nearest_face() {
    use super::super::mesh_geometry::TRIANGLE_TESTS;
    let camera = front_camera(true, 1.);
    for count in [128, 256, 512, 1024] {
        let mesh = layered_mesh(count);
        TRIANGLE_TESTS.set(0);
        assert_eq!((OPERATIONS.input.pick)(&mesh, MeshElementKind::Vertex, *camera, Vec2::ZERO, None), None);
        // 每层只需要访问第一个叶子。即使遮挡面在该叶的最后，也不应继续完整扫描后方各层。
        let visits = TRIANGLE_TESTS.get();
        assert!(visits <= count * 12, "{count} 层执行了 {visits} 次三角测试");
        assert_eq!((OPERATIONS.input.pick)(&mesh, MeshElementKind::Face, *camera, Vec2::ZERO, None), Some(0));
    }
}

#[test]
fn heavy_hover_caches_misses_but_click_and_camera_changes_keep_their_own_identity() {
    use super::super::{jobs::JobKind, mesh_geometry::TRIANGLE_TESTS};
    use std::time::{Duration, Instant};
    let mesh = layered_mesh(256);
    let camera = front_camera(true, 1.);
    let mut state = MeshEditState::default();
    let kind = MeshElementKind::Vertex;
    TRIANGLE_TESTS.set(0);
    assert_eq!(state.jobs.hover(OPERATIONS.input.pick, &mesh, kind, camera, Vec2::ZERO, false), None);
    let ticket = state.jobs.ticket();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        assert!(state.jobs.poll().is_none());
        if let Some(hit) = state.jobs.hover(OPERATIONS.input.pick, &mesh, kind, camera, Vec2::ZERO, false) {
            assert_eq!(hit, None);
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    assert_eq!(state.jobs.hover(OPERATIONS.input.pick, &mesh, kind, camera, Vec2::ZERO, true), Some(None));
    assert_eq!(ticket, state.jobs.ticket());
    assert_eq!(state.jobs.hover(OPERATIONS.input.pick, &mesh, kind, front_camera(false, 1.), Vec2::ZERO, false), None);
    assert_ne!(ticket, state.jobs.ticket());
    let press = camera.project(mesh.vertices[1]).unwrap();
    state.select_at(OPERATIONS.input.pick, &mesh, camera, press, false);
    assert!(state.jobs.waiting() == Some(JobKind::SelectionGeometry));
    loop {
        if let Some((_, result)) = state.jobs.poll() {
            state.finish_selection(OPERATIONS.input.pick, &mesh, result, true).unwrap();
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    assert_eq!(TRIANGLE_TESTS.get(), 0, "大网格不能在输入线程同步求交");
    assert!(state.selected.is_empty());
    assert_eq!(state.waiting_pick.as_ref().unwrap().proposed, MeshSelection::single(1));
}

#[test]
fn shared_vertices_do_not_hide_triangle_work_from_click_or_box_budget() {
    use super::super::{jobs::{IMMEDIATE_VERTICES, JobKind}, mesh_geometry::TRIANGLE_TESTS};
    use std::time::{Duration, Instant};
    let camera = front_camera(true, 1.);
    let mut world = World::new();
    world.init_resource::<ButtonInput<MouseButton>>();
    let mut params = bevy::ecs::system::SystemState::<feathrise_editor_ui::CanvasPointer>::new(&mut world);
    let pointer = params.get(&world).unwrap();
    let cube = world_mesh(&record()).unwrap();
    for kind in [MeshElementKind::Vertex, MeshElementKind::Edge, MeshElementKind::Face] {
        assert!(cube.immediate_pick(kind));
    }
    for triangles in [IMMEDIATE_VERTICES / 3 + 1, 4096] {
        // 斜面使射线进入所有包围盒，只有在顶点自身深度才会相交，无法靠第一个遮挡提前结束。
        let positions = vec![Vec3::ZERO, Vec3::X + Vec3::Z, Vec3::Y + Vec3::Z];
        let mesh = Arc::new(native_world_mesh(&[(positions, [0, 1, 2].repeat(triangles))], Mat4::IDENTITY).unwrap());
        assert_eq!((mesh.vertices.len(), mesh.edges().len()), (3, 3));
        assert!(!mesh.immediate_pick(MeshElementKind::Edge));
        let mut state = MeshEditState::default();
        state.world_mesh = Some(mesh.clone());
        TRIANGLE_TESTS.set(0);
        assert_eq!(state.core.jobs.hover(OPERATIONS.input.pick, &mesh, state.core.kind, camera, Vec2::ZERO, true), None);
        state.begin_box(camera);
        assert!(state.update_box(OPERATIONS.input, camera, &pointer, &mut ButtonInput::default(), Some(MeshEditAction::Confirm),
            Some(-Vec2::splat(0.4)), Some(Vec2::splat(0.4))).is_some());
        assert!(state.jobs.waiting() == Some(JobKind::SelectionGeometry));
        assert_eq!(TRIANGLE_TESTS.get(), 0, "输入阶段不能同步遍历重复三角");
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some((_, result)) = state.jobs.poll() {
                assert!(state.finish_selection(OPERATIONS.input.pick, &mesh, result, false).unwrap().is_some());
                assert_eq!(state.selected, MeshSelection::all(3));
                assert!(state.cached_origin(&mesh).is_some());
                break;
            }
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
    }
}
