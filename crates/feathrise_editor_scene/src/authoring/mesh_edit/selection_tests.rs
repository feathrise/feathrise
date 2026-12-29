//! 场景表面写回和工作选区的集成验证。
use super::{selection::{AssignedFaces, MeshSelection, SelectionTransfer}, MeshElementKind};
use std::{collections::HashSet, sync::Arc};

#[test]
fn scene_surface_selection_follows_assigned_polygons_and_mixed_unchanged_parts() -> Result<(), String> {
    use bevy::math::Mat4;
    use feathrise_editor_animation_model::data::{GlbStructure, MeshSurfaceEdit};
    use feathrise_scene_content::{SCENE_SCHEMA_VERSION, ScenePlacementAssetTarget};
    use feathrise_scene_glb::write_scene_placements_glb;
    use std::sync::atomic::AtomicBool;

    let mut scene = crate::authoring::test_heightfield_draft(Arc::new(vec![0; 121])).placements;
    scene.schema_version = SCENE_SCHEMA_VERSION;
    let mut record = crate::viewport::placement_move::interaction_tests::record();
    record.asset_path.clear();
    record.asset_target = ScenePlacementAssetTarget::DEFAULT_CUBOID;
    scene.placements.push(record);
    let mut glb = GlbStructure::from_bytes(&write_scene_placements_glb(&scene, "scene.glb", None)?)?;
    glb.prepare_surface(1)?;
    let read = |glb: &GlbStructure| -> Result<_, String> {
        let (id, parts, _, editing) = crate::authoring::source_glbs::read_editable_geometry(glb, 1, &AtomicBool::new(false))?;
        let mesh = super::mesh_geometry::native_edit_mesh(&parts, None, Mat4::IDENTITY, editing)?;
        Ok((id, parts, mesh))
    };
    let color = || MeshSurfaceEdit::Create { color: [1., 0., 0., 1.], image: None };
    for (selected, edit, expected, parts) in [
        (MeshSelection::all(6), color(), MeshSelection::all(6), 1),
        (MeshSelection::single(0), color(), MeshSelection::single(5), 2),
        ([0, 5].into_iter().collect(), MeshSurfaceEdit::Assign(2), [4, 5].into_iter().collect(), 2),
        (MeshSelection::single(0), MeshSurfaceEdit::Assign(2), MeshSelection::single(5), 2),
        ((3..6).collect(), MeshSurfaceEdit::Assign(1), (3..6).collect(), 1),
    ] {
        let (id, _, old) = read(&glb)?;
        let chosen = selected.iter().flat_map(|f| old.face_sources(f).unwrap())
            .map(|source| (source.primitive, source.triangle)).collect::<Vec<_>>();
        let mut mapped = HashSet::new();
        assert!(glb.edit_mesh_surface_mapped(1, id, &chosen, edit, &AtomicBool::new(false), Some(&mut mapped))?);
        glb = GlbStructure::from_bytes(&glb.encode()?)?;
        let (_, after, new) = read(&glb)?;
        assert_eq!(after.len(), parts);
        assert_eq!(new.faces().len(), 6);
        let receipt = Arc::new(AssignedFaces::from(mapped));
        assert_eq!(SelectionTransfer::Surface(6, selected, receipt).restore(&new, &Default::default())?,
            (MeshElementKind::Face, expected));
    }
    Ok(())
}
