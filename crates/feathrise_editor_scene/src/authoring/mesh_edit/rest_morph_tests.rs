//! 非零静置形态的公共拾取与手势回归；基础坐标和显示坐标始终分别核对。

use feathrise_editor_mesh_model::ElementTransform;
use feathrise_editor_mesh::OPERATIONS;
use super::{
    mesh_geometry::{native_world_mesh_morphed, selection_center},
    native_source::{NativeOrigin, NativeSource},
    selection::MeshSelection,
    types::MeshElementKind,
};
use crate::{
    authoring::source_glbs::{SourceGlbEdits, SourceGlbTarget},
    resources::{SceneEditorState, SceneEditorViewportState},
    ui::scene_context_menu::{SceneObjectKey, SceneObjectTarget},
    viewport::placement_move::MoveCamera,
};
use bevy::prelude::*;
use std::sync::Arc;

fn geometry() -> (Vec<(Vec<Vec3>, Vec<u32>)>, Vec<Option<Vec<Vec3>>>) {
    // 两个反向共享的原边只让第一面应用形态，验证显示中已分开的接缝不再误焊。
    let positions = vec![Vec3::new(-1.0, 0.0, 0.0), Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, 1.0, 0.0),
        Vec3::new(1.0, 0.0, 0.0), Vec3::new(-1.0, 0.0, 0.0), Vec3::new(0.0, -1.0, 0.0)];
    let offsets = vec![Vec3::new(0.4, 0.0, 0.0); 3].into_iter().chain([Vec3::ZERO; 3]).collect();
    (vec![(positions, vec![0, 1, 2, 3, 4, 5])], vec![Some(offsets)])
}

fn camera() -> MoveCamera {
    let viewport = SceneEditorViewportState { _image: default(), camera: Entity::PLACEHOLDER,
        center: Vec3::ZERO, scene_center: Vec3::ZERO, scene_half_extents: Vec3::splat(10.0),
        extent: 8.0, yaw: 0.0, pitch: 0.0, framed_scene_id: None, render_size: UVec2::new(800, 600) };
    crate::viewport::placement_move::scene_move_camera(&SceneEditorState { orthographic: true, ..default() }, &viewport, 1.0).unwrap()
}

#[test]
fn default_morph_positions_drive_vertices_edges_faces_and_handle_origin() {
    let (primitives, offsets) = geometry();
    let base = native_world_mesh_morphed(&primitives, None, Mat4::IDENTITY).unwrap();
    let mesh = native_world_mesh_morphed(&primitives, Some(&offsets), Mat4::IDENTITY).unwrap();
    let source = mesh.source_vertices();
    let offsets = offsets[0].as_ref().unwrap();
    assert_eq!(base.source_vertices()[0], base.source_vertices()[4]);
    assert_ne!(source[0], source[4], "形态使接缝分离后不能继续合并两个工作点");
    for index in 0..6 {
        assert_eq!(mesh.vertices[source[index]], primitives[0].0[index] + offsets[index]);
    }
    let vertex = source[0];
    let selection = MeshSelection::single(vertex);
    let origin = selection_center(&mesh.vertices, &selection).unwrap();
    assert_eq!(origin, primitives[0].0[0] + offsets[0]);
    let edge = mesh.edges().iter().position(|indices| {
        indices.contains(&source[0]) && indices.contains(&source[2])
    }).unwrap();
    for (kind, index) in [(MeshElementKind::Vertex, vertex), (MeshElementKind::Edge, edge), (MeshElementKind::Face, 0)] {
        let point = mesh.visible_representative(kind, index, *camera()).unwrap();
        let cursor = camera().project(point).unwrap();
        assert_eq!((OPERATIONS.input.pick)(&mesh, kind, *camera(), cursor, None), Some(index));
    }
}

fn fixture(world: Mat4, primitives: &[(Vec<Vec3>, Vec<u32>)], offsets: &[Option<Vec<Vec3>>]) -> NativeSource {
    NativeSource { node: 0, mesh: 0, world,
        editing: Default::default(),
        origin: NativeOrigin::Scene {
            object: SceneObjectTarget { scene_id: feathrise_scene_content::SceneId("morph-test".into()), revision: 1,
                key: SceneObjectKey::Placement { index: 0, id: "mesh".into(), mesh: None },
                name: "测试网格".into(), hidden: false, locked: false, copyable: true },
            source: SourceGlbTarget { path: "mesh.glb".into(), node: None, world },
            edits: SourceGlbEdits::default(), hash: "frozen".into(),
        }, primitives: Arc::new(primitives.to_vec()), morph_offsets: Some(Arc::new(offsets.to_vec())) }
}

#[test]
fn symmetric_rotation_preserves_the_independent_displaced_seam() {
    let (primitives, mut offsets) = geometry();
    let values = offsets[0].as_mut().unwrap();
    values[3] = Vec3::new(0.2, 0.0, 0.0);
    values[4] = -values[3];
    let mesh = native_world_mesh_morphed(&primitives, Some(&offsets), Mat4::IDENTITY).unwrap();
    let source = fixture(Mat4::IDENTITY, &primitives, &offsets);
    let selected = MeshSelection::single(mesh.source_vertices()[3]);
    let rotation = ElementTransform::Rotate { origin: Vec3::ZERO, axis: Vec3::Z, radians: 0.5 };
    let (mut positions, mut transforms) = (OPERATIONS.transform)(&source.primitives, &mesh, &selected, source.world,
        rotation, &[], &Default::default()).unwrap();
    feathrise_editor_mesh::symmetry::sync_native(&source.preview_source(None), &mut positions, &mut transforms, &Default::default()).unwrap();
    assert_eq!(transforms[0].affected, [3]);
    assert_eq!(transforms[0].mirrored, [4]);
    assert_eq!(&positions[0][..3], &primitives[0].0[..3]);
    let preview = source.preview_mesh(Some(&source.position_change(positions, transforms).unwrap()), &Default::default()).unwrap();
    let ids = preview.source_vertices();
    let active = preview.vertices[ids[3]];
    assert!(preview.vertices[ids[4]].abs_diff_eq(Vec3::new(-active.x, active.y, active.z), 1e-6));
}

#[test]
fn world_gestures_transform_base_and_default_offset_once() {
    let (primitives, offsets) = geometry();
    let world = Mat4::from_scale_rotation_translation(Vec3::new(2.0, 0.7, 1.3),
        Quat::from_rotation_z(0.4), Vec3::new(3.0, -2.0, 0.5));
    let mesh = native_world_mesh_morphed(&primitives, Some(&offsets), world).unwrap();
    let source = fixture(world, &primitives, &offsets);
    let offsets = offsets[0].as_ref().unwrap();
    let selected = MeshSelection::all(mesh.vertices.len());
    let origin = Vec3::new(0.3, -0.7, 0.5);
    let delta = Vec3::new(0.2, 0.4, -0.1);
    for transform in [ElementTransform::Move(delta),
        ElementTransform::Rotate { origin, axis: Vec3::Z, radians: 0.6 },
        ElementTransform::Scale { origin, axes: Vec3::new(1.0, 0.0, 1.0), factor: 1.4 }] {
        let (positions, transforms) = (OPERATIONS.transform)(&primitives, &mesh, &selected, world,
            transform, &[], &Default::default()).unwrap();
        let preview = source.preview_mesh(Some(&source.position_change(positions.clone(), transforms.clone()).unwrap()), &Default::default()).unwrap();
        assert_eq!(transforms[0].affected.len(), 6);
        for index in 0..6 {
            let before = world.transform_point3(primitives[0].0[index] + offsets[index]);
            let expected = match transform {
                ElementTransform::Move(delta) => before + delta,
                ElementTransform::Rotate { origin, axis, radians } =>
                    origin + Quat::from_axis_angle(axis, radians) * (before - origin),
                ElementTransform::Scale { origin, axes, factor } =>
                    origin + (before - origin) * (Vec3::ONE + axes * (factor - 1.0)),
            };
            let after = world.transform_point3(positions[0][index] + transforms[0].local_linear * offsets[index]);
            assert!(after.abs_diff_eq(expected, 2e-5), "源角 {index}: {after:?} != {expected:?}");
            let preview_point = preview.vertices[preview.source_vertices()[index]];
            assert!(preview_point.abs_diff_eq(expected, 2e-5), "交互预览必须跟随同一候选画面");
        }
    }
}

#[test]
fn selecting_one_displaced_corner_does_not_move_the_other_seam_side() {
    let (primitives, offsets) = geometry();
    let mesh = native_world_mesh_morphed(&primitives, Some(&offsets), Mat4::IDENTITY).unwrap();
    let selected = MeshSelection::single(mesh.source_vertices()[0]);
    let (positions, transforms) = (OPERATIONS.transform)(&primitives, &mesh, &selected, Mat4::IDENTITY,
        ElementTransform::Move(Vec3::new(0.25, 0.5, 0.0)), &[], &Default::default()).unwrap();
    assert_eq!(transforms[0].affected, [0]);
    assert_eq!(positions[0][0], primitives[0].0[0] + Vec3::new(0.25, 0.5, 0.0));
    assert_eq!(&positions[0][1..], &primitives[0].0[1..]);
}
