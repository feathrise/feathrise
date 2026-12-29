//! 用真实场景 GLB 验证修改器逐级求值、控制网格往返和开口桥接的首次转换。
use super::{apply_topology, evaluate, source_glbs};
use feathrise_editor_mesh_model::{MeshElementKind, ShapeEdit, geometry::native_edit_mesh};
use bevy::math::Mat4;
use feathrise_editor_animation_model::data::{GlbStructure, MeshModifierEdit, MeshModifiers};
use feathrise_scene_content::{
    EditableMeshGeometry, MeshFace, ScenePlacementAssetTarget, ScenePlacementRecord, ScenePlacementsAsset,
    SCENE_SCHEMA_VERSION,
};
use feathrise_scene_glb::{write_scene_placements_glb, read_scene_placements};
use serde_json::json;
use std::sync::atomic::AtomicBool;

fn fixture(geometry: EditableMeshGeometry) -> (GlbStructure, ScenePlacementRecord) {
    let target = ScenePlacementAssetTarget::EditableMesh {
        geometry, color_srgb: [150,130,120], roughness_milli: 700, collision: true,
    };
    let scene: ScenePlacementsAsset = serde_json::from_value(json!({
        "schema_version":SCENE_SCHEMA_VERSION,"scene_id":"SCENE-modeling","placements":[
            {"id":"source","asset_target":target,"translation":[0,0,0],"yaw_degrees":0,"scale":[1,1,1]},
            {"id":"keep","asset_target":ScenePlacementAssetTarget::DEFAULT_CUBOID,
             "translation":[2,0,0],"yaw_degrees":0,"scale":[1,1,1]}
        ]
    })).unwrap();
    let bytes = write_scene_placements_glb(&scene, "scene.glb", None).unwrap();
    (GlbStructure::from_bytes(&bytes).unwrap(), scene.placements[0].clone())
}

fn read(document: &GlbStructure) -> (usize,usize,usize) {
    let (_, parts, _, data) = source_glbs::read_editable_geometry(document, 1, &AtomicBool::new(false)).unwrap();
    assert!(!data.stale && !data.modifiers_stale);
    let mesh = native_edit_mesh(&parts, None, Mat4::IDENTITY, data).unwrap();
    let record = read_scene_placements(&document.encode().unwrap(), "scene.glb").unwrap();
    assert!(record.placements[1].asset_target.is_builtin_mesh());
    assert!(!record.placements[0].asset_target.is_builtin_mesh());
    (mesh.vertices.len(), mesh.edges().len(), mesh.faces().len())
}

fn plane() -> GlbStructure {
    let half = EditableMeshGeometry::from_open_surface(
        vec![[0,0,0],[0,0,2000],[2000,0,2000],[2000,0,0]], vec![MeshFace::new(&[0,1,2,3]).unwrap()]).unwrap();
    fixture(half).0
}

fn edit(before: &GlbStructure, command: MeshModifierEdit) -> Result<Option<GlbStructure>, String> {
    before.edit_surface_transaction(1, |draft| {
        draft.edit_mesh_modifiers(1, draft.node(1)?.mesh.unwrap(), command, |glb, mesh, options|
            evaluate(feathrise_editor_mesh::OPERATIONS.topology, glb, 1, mesh, Mat4::IDENTITY, options, &AtomicBool::new(false)))
    })
}

fn revise(before: &GlbStructure, command: MeshModifierEdit) -> GlbStructure {
    let next = edit(before, command).unwrap().unwrap();
    GlbStructure::from_bytes(&next.encode().unwrap()).unwrap()
}

#[test]
fn modifier_controls_reach_plain_mesh_and_skip_zero_spacing() {
    use super::ModifierAction::*;
    let mut current = MeshModifiers::default();
    let mut apply = |action| {
        let MeshModifierEdit::Set(next) = super::change(current, action).unwrap() else { panic!() };
        current = next;
        next
    };
    assert_eq!(apply(Solidify(1)).solidify_mm, 1);
    assert_eq!(apply(Solidify(-5)).solidify_mm, 0);
    assert_eq!(apply(Bevel(1)).bevel_mm, 1);
    assert_eq!(apply(Segments(-3)).bevel_segments, 1);
    assert_eq!(apply(Segments(2)).bevel_segments, 3);
    assert_eq!(apply(Bevel(-1)).bevel_mm, 0);
    assert_eq!(apply(Array(1)).array_count, 2);
    for axis in [1, 2, 0] { assert_eq!(apply(Axis).array_axis, axis); }
    assert_eq!(apply(Spacing(-19)).spacing_mm, 100);
    assert_eq!(apply(Spacing(-1)).spacing_mm, -100);
    assert_eq!(apply(Spacing(1)).spacing_mm, 100);
    assert_eq!(apply(Spacing(19)).spacing_mm, 2000);
    assert_eq!(apply(Array(-2)), MeshModifiers::default());
}

#[test]
fn solidify_bevel_and_array_share_the_same_editable_base() {
    use MeshModifierEdit::*;
    let solid = MeshModifiers { solidify_mm: 100, ..Default::default() };
    let one = revise(&plane(), Set(solid));
    assert_eq!(read(&one), (8, 12, 6));
    let copies = MeshModifiers { array_count: 3, array_axis: 2, spacing_mm: -3000, ..solid };
    let three = revise(&one, Set(copies));
    assert_eq!(read(&three), (24, 36, 18));
    let beveled = MeshModifiers { bevel_mm: 10, bevel_segments: 3, ..copies };
    let smooth = revise(&three, Set(beveled));
    let flat = revise(&smooth, Set(MeshModifiers { bevel_segments: 1, ..beveled }));
    assert!(read(&smooth).2 > read(&flat).2);
    for (document, min_z) in [(&one, 0.), (&three, -6.), (&flat, -6.), (&smooth, -6.)] {
        let (_, parts, _, data) = source_glbs::read_editable_geometry(document, 1, &AtomicBool::new(false)).unwrap();
        let mesh = native_edit_mesh(&parts, None, Mat4::IDENTITY, data).unwrap();
        assert!((0..mesh.edges().len()).all(|i| mesh.edge_faces(i).count() == 2));
        assert_eq!(parts[0].0.iter().map(|p| p.z).fold(f32::MAX, f32::min), min_z);
    }
    let base = revise(&smooth, Set(MeshModifiers { show_base: true, ..beveled }));
    assert_eq!(read(&base), (4, 4, 1));
    let restored = revise(&base, Set(beveled));
    assert_eq!(restored.mesh_modifiers(1).unwrap(), Some(beveled));
    assert_eq!(read(&restored), read(&smooth));
    assert_eq!(read(&revise(&restored, Set(MeshModifiers::default()))), (4, 4, 1));
    let applied = revise(&restored, Apply);
    assert_eq!(read(&applied), read(&smooth));
    assert!(applied.mesh_modifiers(1).unwrap().is_none());
}

#[test]
fn modifier_stack_welds_before_shell_and_rolls_back_unusable_bevel() {
    use MeshModifierEdit::*;
    let recipe = MeshModifiers { mirror_x: true, solidify_mm: 10, bevel_mm: 1,
        subdivisions: 1, array_count: 2, array_axis: 1, ..Default::default() };
    let doc = revise(&plane(), Set(recipe));
    let (_, parts, _, data) = source_glbs::read_editable_geometry(&doc, 1, &AtomicBool::new(false)).unwrap();
    let mesh = native_edit_mesh(&parts, None, Mat4::IDENTITY, data).unwrap();
    assert!((0..mesh.edges().len()).all(|i| mesh.edge_faces(i).count() == 2));
    assert!(mesh.faces().iter().all(|f| f.indices().len() == 4));
    let before = doc.encode().unwrap();
    let too_wide = MeshModifiers { bevel_mm: 10, ..recipe };
    assert!(edit(&doc, Set(too_wide)).is_err());
    assert_eq!(doc.encode().unwrap(), before);
    assert_eq!(read(&revise(&doc, Remove)), (4, 4, 1));
}

#[test]
fn mirror_then_subdivide_reopens_and_uses_the_edited_base() {
    let original = plane();
    let options = MeshModifiers { mirror_x: true, subdivisions: 1, ..Default::default() };
    let one = revise(&original, MeshModifierEdit::Set(options));
    assert_eq!(read(&one), (15,22,8));
    let two = revise(&one, MeshModifierEdit::Set(MeshModifiers { subdivisions: 2, ..options }));
    assert_eq!(read(&two), (45,76,32));
    let base = revise(&two, MeshModifierEdit::Set(MeshModifiers { show_base: true, ..options }));
    assert_eq!(read(&base), (4,4,1));
    let (id, parts, _, data) = source_glbs::read_editable_geometry(&base, 1, &AtomicBool::new(false)).unwrap();
    let mesh = native_edit_mesh(&parts, None, Mat4::IDENTITY, data).unwrap();
    let kind = MeshElementKind::Face;
    let cancel = AtomicBool::new(false);
    let result = (feathrise_editor_mesh::OPERATIONS.topology.shape)(&parts, &mesh, Mat4::IDENTITY, ShapeEdit::SubdivisionSurface, kind,
        &mesh.all(kind), 0., None, &cancel).unwrap();
    // 真实编辑通过场景事务同步作者摘要。单独写图元会让同场景其他内置配方失效。
    let edited = base.edit_surface_transaction(1, |draft| apply_topology(draft, 1, id, &parts, result.primitives, &cancel))
        .unwrap().unwrap();
    assert_eq!(read(&edited), (9,12,4));
    // 基础网格的边缘细分后向内收缩，镜像副本可能只在中线处相触。只检查不覆盖新控制面。
    let next = revise(&edited, MeshModifierEdit::Set(MeshModifiers { mirror_x: false, ..options }));
    assert_eq!(read(&next), (25,40,16));
    let removed = revise(&next, MeshModifierEdit::Remove);
    assert_eq!(read(&removed), (9,12,4));
    assert_eq!(removed.mesh_modifiers(1).unwrap(), None);
    let applied = revise(&one, MeshModifierEdit::Apply);
    assert_eq!(read(&applied), read(&one));
    assert!(applied.mesh_modifiers(1).unwrap().is_none());
}

#[test]
fn bridge_open_recipe_matches_edges_across_split_corners_before_commit() {
    // 一块方环，两个边界用带高度差的斜面过渡。桥接内沿形成贯通孔。
    let mut points = Vec::new();
    for (r, y) in [(2000,0),(2000,1000),(1000,1000),(1000,0)] {
        points.extend([[-r,y,-r],[-r,y,r],[r,y,r],[r,y,-r]]);
    }
    let mut faces = Vec::new();
    for ring in [0,4,8] {
        for i in 0..4 {
            let (a,b) = (ring+i, ring+(i+1)%4);
            faces.push(MeshFace::new(&[a,b,b+4,a+4]).unwrap());
        }
    }
    let (before, _) = fixture(EditableMeshGeometry::from_open_surface(points, faces).unwrap());
    let kind = MeshElementKind::Edge;
    let cancel = AtomicBool::new(false);
    let after = before.edit_surface_transaction(1, |glb| {
        let (id, parts, _, data) = source_glbs::read_editable_geometry(glb, 1, &cancel)?;
        let mesh = native_edit_mesh(&parts, None, Mat4::IDENTITY, data)?;
        let selected: super::super::selection::MeshSelection = (0..mesh.edges().len())
            .filter(|&i| mesh.edge_faces(i).count() == 1).collect();
        assert_eq!(selected.len(), 8);
        let output = (feathrise_editor_mesh::OPERATIONS.topology.shape)(&parts, &mesh, Mat4::IDENTITY, ShapeEdit::Bridge, kind, &selected, 0., None, &cancel)?;
        apply_topology(glb, 1, id, &parts, output.primitives, &cancel)
    }).unwrap().unwrap();
    assert_eq!(read(&after), (16,32,16));
    assert!(read_scene_placements(&before.encode().unwrap(), "scene.glb").unwrap().placements[0].asset_target.is_builtin_mesh());
}
