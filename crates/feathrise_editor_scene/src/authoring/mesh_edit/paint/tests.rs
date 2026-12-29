//! 用真实场景与相机验证连续两笔不会重复分配贴图。

use super::{MoveCamera, PaintAction, Stroke};
use bevy::prelude::*;
use feathrise_editor_animation_model::data::GlbStructure;
use std::sync::atomic::AtomicBool;

pub(in crate::authoring::mesh_edit) fn unwrapped_boxes()
    -> Result<(GlbStructure, feathrise_scene_content::ScenePlacementsAsset), String> {
    use feathrise_scene_content::{SCENE_SCHEMA_VERSION, ScenePlacementsAsset};
    use feathrise_scene_glb::write_scene_placements_glb;
    use feathrise_editor_animation_model::data::MeshSurfaceEdit;
    use serde_json::json;
    let boxes = ["box", "neighbor"].into_iter().map(|id| json!({
        "id": id, "asset_target": {"kind":"cuboid", "size_mm":[1000,1000,1000],
            "color_srgb":[128,128,128], "roughness_milli":500, "collision":true},
        "translation":[0,0,0], "yaw_degrees":0, "scale":[1,1,1]
    })).collect::<Vec<_>>();
    let original: ScenePlacementsAsset = serde_json::from_value(json!({
        "schema_version":SCENE_SCHEMA_VERSION, "scene_id":"SCENE-brush", "placements":boxes
    })).unwrap();
    let scene = GlbStructure::from_bytes(&write_scene_placements_glb(&original, "scene.glb", None)?)?;
    let scene = scene.edit_surface_transaction(1, |draft| {
        draft.edit_mesh_surface(1, draft.node(1)?.mesh.unwrap(),
            &(0..12).map(|i| (0, i)).collect::<Vec<_>>(), MeshSurfaceEdit::Unwrap)
    })?.unwrap();
    Ok((scene, original))
}

#[test]
fn scene_surface_brush_reuses_owned_png_across_both_triangles_of_a_quad() -> Result<(), String> {
    use feathrise_scene_glb::read_scene_placements;
    let ops = feathrise_editor_mesh::OPERATIONS.surface;
    let cancel = AtomicBool::new(false);
    let (mut scene, original) = unwrapped_boxes()?;
    let (expected, parts, _, editing) = crate::authoring::source_glbs::read_editable_geometry(&scene, 1, &cancel)?;
    let mesh = super::super::mesh_geometry::native_edit_mesh(&parts, None, Mat4::IDENTITY, editing)?;
    assert_eq!(mesh.faces().len(), 6);
    let camera = MoveCamera::from_projection(&Projection::Perspective(PerspectiveProjection::default()),
        &GlobalTransform::from_translation(Vec3::Z * 2.), Vec2::splat(512.), 1.).unwrap();
    let mut points = Vec::new();
    for i in 0..12 {
        let [a, b, c] = mesh.native_triangle(i).unwrap().map(|j| mesh.vertices[j]);
        if [a, b, c].iter().all(|v| v.z > 0.) {
            let point = camera.project((a + b + c) / 3.).unwrap();
            assert_eq!(mesh.surface_hit(*camera, point, Mat4::IDENTITY, Some(&cancel)).unwrap().triangle, i);
            points.push(point);
        }
    }
    assert_eq!(points.len(), 2);
    let mut allocations = None;
    let mut strokes = Vec::new();
    for (point, color) in points.into_iter().zip([[224, 32, 24], [12, 96, 205]]) {
        let stroke = Stroke { camera, points: vec![point], color, mode: PaintAction::Brush, radius: 5.,
            node: 1, expected, mirror: None };
        assert!((ops.sample)(&stroke, &scene, &mesh, &AtomicBool::new(true)).is_err());
        let changed = scene.edit_surface_transaction(1, |draft| (ops.paint)(&stroke, draft, &mesh, &cancel))?.unwrap();
        let bytes = changed.encode()?;
        let glb = bevy::gltf::gltf::Gltf::from_slice(&bytes).unwrap();
        let count = (glb.images().len(), glb.textures().len(), glb.materials().len(), glb.views().len());
        assert_eq!(count.0, 1);
        assert_eq!(*allocations.get_or_insert(count), count);
        assert_eq!(read_scene_placements(&bytes, "scene.glb")?.placements[1], original.placements[1]);
        scene = GlbStructure::from_bytes(&bytes)?;
        strokes.push(stroke);
        for actual in &strokes { assert_eq!((ops.sample)(actual, &scene, &mesh, &cancel)?, actual.color); }
    }
    Ok(())
}
