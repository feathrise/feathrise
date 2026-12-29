//! UV 诊断既要捕捉面积重叠，也要允许岛之间共点、共边和一致缩放。
use super::*;

const UNIT: Triangle = [DVec2::ZERO, DVec2::X, DVec2::Y];

#[test]
fn humanoid_reopens_in_the_common_modeler_without_open_edges_or_overlapping_uvs() {
    use feathrise_editor_animation_model::data::{GlbStructure, HumanoidPose, HumanoidSpec};
    use feathrise_scene_content::{SceneId, ScenePlacementsAsset};
    use feathrise_scene_glb::write_scene_placements_glb;
    let seed = ScenePlacementsAsset { scene_id: SceneId::parse("humanoid").unwrap(), ..default() };
    let blank = write_scene_placements_glb(&seed, "person.glb", None).unwrap();
    for pose in [HumanoidPose::T, HumanoidPose::A] {
        let mut doc = GlbStructure::from_bytes(&blank).unwrap();
        let parent = doc.ensure_scene_zero().unwrap();
        let node = doc.append_humanoid(parent, HumanoidSpec { pose, ..default() }).unwrap();
        let saved = GlbStructure::from_bytes(&doc.encode().unwrap()).unwrap();
        let parts = [saved.primitive_geometry(node, 0).unwrap()];
        let mesh = feathrise_editor_mesh_model::geometry::native_world_mesh(&parts, Mat4::IDENTITY).unwrap();
        // 原始 UV 有拆点，公共编辑器仍应识别同一条反向共边和它的两个相邻面。
        assert_eq!(mesh.faces().len(), parts[0].1.len() / 3);
        assert!((0..mesh.edges().len()).all(|i| mesh.edge_faces(i).count() == 2));
        let uv = [saved.primitive_uv(node, 0).unwrap()];
        let report = analyze(&mesh, &parts, &uv, &AtomicBool::new(false)).unwrap();
        assert!(report.missing.is_empty() && report.collapsed.is_empty() && report.overlap.is_empty());
    }
}

#[test]
fn uv_check_requires_positive_area_even_for_reversed_winding() {
    let point = [DVec2::X, DVec2::new(2., 0.), DVec2::ONE];
    let edge = [DVec2::X, DVec2::ONE, DVec2::Y];
    let separate = [DVec2::splat(0.6), DVec2::new(1., 0.6), DVec2::new(0.6, 1.)];
    for mut triangle in [point, edge, separate] {
        for _ in 0..2 {
            assert!(!positive_intersection(UNIT, triangle));
            assert!(!positive_intersection(triangle, UNIT));
            triangle.swap(1, 2);
        }
    }
    let thin = [DVec2::new(1. - 1e-7, 0.), DVec2::ONE, DVec2::Y];
    let inner = UNIT.map(|p| p * 0.1 + DVec2::splat(0.1));
    for mut triangle in [thin, inner, UNIT] {
        triangle.swap(1, 2);
        assert!(positive_intersection(UNIT, triangle));
    }
}

#[test]
fn uv_check_stretch_measures_direction_not_uniform_scale_or_density() {
    let positions = [Vec3::ZERO, 2. * Vec3::Z, Vec3::Y];
    for size in [1e-10, 0.25, 1e10] {
        let reflected = [DVec2::ZERO, DVec2::Y * (2. * size), DVec2::X * size];
        assert!((stretch(positions, reflected).unwrap() - 1.).abs() < 1e-7);
    }
    assert!((stretch(positions, UNIT).unwrap() - 2.).abs() < 1e-10);
    assert_eq!(stretch(positions, [DVec2::X; 3]), None);
    assert_eq!(stretch([Vec3::Y; 3], UNIT), None);
}

#[test]
fn uv_check_distinguishes_missing_collapsed_and_rotated_corner_indices() {
    let primitives = vec![(vec![Vec3::ZERO, Vec3::X, Vec3::Y], vec![1, 2, 0]); 5];
    let mesh = feathrise_editor_mesh_model::geometry::native_world_mesh(&primitives, Mat4::IDENTITY).unwrap();
    let uv = [
        Some(vec![Vec2::ZERO, Vec2::X, Vec2::Y]),
        Some(vec![Vec2::X, Vec2::ZERO, Vec2::Y]),
        None,
        Some(vec![Vec2::ZERO; 3]),
        Some(vec![Vec2::splat(2.), Vec2::new(6., 2.), Vec2::new(2., 3.)]),
    ];
    assert!(analyze(&mesh, &primitives, &uv, &AtomicBool::new(true)).is_err());
    let report = analyze(&mesh, &primitives, &uv, &AtomicBool::new(false)).unwrap();
    assert_eq!(report.missing, MeshSelection::single(2));
    assert_eq!(report.collapsed, MeshSelection::single(3));
    assert_eq!(report.overlap.iter().collect::<Vec<_>>(), [0, 1]);
    assert!(report.stretch.contains(4));
    assert!((report.peak - 4.).abs() < 1e-8);
}

#[test]
fn uv_check_shared_spatial_index_retains_every_copy_but_not_its_neighbors() {
    let mut faces: Vec<_> = (0..120)
        .map(|i| (i, UNIT.map(|p| p + DVec2::X * i as f64)))
        .collect();
    let cancel = AtomicBool::new(false);
    assert!(overlaps(&faces, &cancel).unwrap().is_empty());
    let copy = faces[64].1;
    faces.extend((120..240).map(|i| (i, copy)));
    assert!(overlaps(&faces, &AtomicBool::new(true)).is_err());
    let result = overlaps(&faces, &cancel).unwrap();
    assert_eq!(result.len(), 121);
    assert!(result.contains(64) && (120..240).all(|i| result.contains(i)));
}
