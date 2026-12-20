//! 用真实场景 GLB 验证修改器逐级求值、控制网格往返和开口桥接的首次转换。
use super::{apply_topology, evaluate, source_glbs};
use crate::authoring::mesh_edit::{MeshElementKind, ShapeEdit, mesh_geometry::native_edit_mesh};
use bevy::math::Mat4;
use feathrise_editor_animation_model::data::{GlbStructure, MeshModifierEdit, MeshModifiers};
use feathrise_scene_content::{EditableMeshGeometry, MeshFace, ScenePlacementAssetTarget, ScenePlacementRecord,
    ScenePlacementsAsset, SCENE_SCHEMA_VERSION, write_scene_placements_glb, read_scene_placements};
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

#[test]
fn escape_cancels_modifier_before_and_after_builtin_conversion() {
    use crate::authoring::{EditorAuthoringSession, mesh_edit::{MeshEditAction, MeshEditState, ModifierAction, jobs::CommitGuard, tests}};
    use crate::viewport::placement_move::interaction_tests::step;
    use bevy::prelude::{ButtonInput, KeyCode, Vec2};

    let action = MeshEditAction::Modifier(ModifierAction::Subdivision(1));
    for converted in [false, true] {
        let (mut app, _, node) = tests::app();
        tests::enter(&mut app, node);
        if converted {
            tests::run_mesh_action(&mut app, node, action);
            assert_eq!(app.world().resource::<MeshEditState>().modifiers().unwrap().subdivisions, 1);
        }
        let before = tests::current(&app).clone();
        let mesh = tests::mesh(&app);
        let selected = app.world().resource::<MeshEditState>().selected.clone();
        let session = app.world().resource::<EditorAuthoringSession>();
        let history = (session.revision, session.undo.len());

        app.world_mut().resource_mut::<MeshEditState>().request = Some(action);
        step(&mut app, node, Vec2::ZERO);
        assert!(app.world().resource::<MeshEditState>().jobs.commit_guard() == Some(CommitGuard::Modifier));
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Escape);
        tests::step_until_ready(&mut app, node, Vec2::ZERO);

        let state = app.world().resource::<MeshEditState>();
        assert!(state.active() && state.jobs.commit_guard().is_none());
        assert!(state.selected.same_snapshot(&selected));
        assert!(std::sync::Arc::ptr_eq(&mesh, &tests::mesh(&app)));
        let session = app.world().resource::<EditorAuthoringSession>();
        assert_eq!((session.revision, session.undo.len()), history);
        assert_eq!(tests::current(&app), &before);
    }
}

#[test]
fn mirror_then_subdivide_reopens_and_uses_the_edited_base() {
    let half = EditableMeshGeometry::from_open_surface(
        vec![[0,0,0],[0,0,2000],[2000,0,2000],[2000,0,0]], vec![MeshFace::new(&[0,1,2,3]).unwrap()]).unwrap();
    let (original, _) = fixture(half);
    let revise = |before: &GlbStructure, command| {
        let next = before.edit_surface_transaction(1, |draft| {
            draft.edit_mesh_modifiers(1, draft.node(1)?.mesh.unwrap(), command, |glb, mesh, options|
                evaluate(feathrise_editor_mesh::OPERATIONS.topology, glb, 1, mesh, Mat4::IDENTITY, options, &AtomicBool::new(false)))
        }).unwrap().unwrap();
        GlbStructure::from_bytes(&next.encode().unwrap()).unwrap()
    };
    let options = MeshModifiers { mirror_x: true, subdivisions: 1, show_base: false };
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
