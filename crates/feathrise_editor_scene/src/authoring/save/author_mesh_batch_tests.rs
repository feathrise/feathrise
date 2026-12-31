//! 主场景网格、摆放、动画和文件夹共用实际保存批次的回归。

use std::borrow::Cow;
use crate::authoring::source_glbs::{NativeChange, surface::{MeshCommitKind, open_node_fixture, SurfaceSession}};

use bevy::gltf::gltf::binary::Glb;
use feathrise_editor_scene_glb::motion::SceneMotionGlb;
use feathrise_scene_content::{ScenePlacementRecord, authoring_io::{bytes_hash, file_hash}};
use feathrise_scene_glb::{read_scene_placements, write_scene_placements_glb};
use serde_json::{Value, json};

use super::*;
use crate::authoring::scene_motion::{
    SceneMotionDocument, SceneMotionKey, SceneMotionPlayback, SceneMotionTrack,
};

#[test]
fn scene_surface_converts_unsaved_box_and_saves_uv_material_animation_together() {
    use crate::authoring::{EditorAuthoringSession, source_glbs::{SourceGlbEdits, surface::{SurfaceInput, SurfaceSession}}};
    use bevy::{math::Mat4, tasks::block_on};
    use feathrise_editor_animation_model::data::{GlbExternalSnapshot, GlbStructure, MeshSurfaceEdit};
    use feathrise_scene_content::ScenePlacementAssetTarget;
    use std::sync::atomic::AtomicBool;

    let temporary = super::super::tests::SaveTransactionTestDirectory::new();
    let root = &temporary.path;
    let mut draft = crate::authoring::test_heightfield_draft(Arc::new(vec![0; 121]));
    draft.placements.schema_version = feathrise_scene_content::SCENE_SCHEMA_VERSION;
    draft.placements.placements = vec![serde_json::from_value(json!({
        "id":"keep", "asset_target":{"kind":"cuboid", "size_mm":[1000,1000,1000],
            "color_srgb":[128,128,128], "roughness_milli":500, "collision":true},
        "translation":[0,0,0], "yaw_degrees":0, "scale":[1,1,1]
    })).unwrap()];
    draft.placement_glb_hash = Some(String::new());
    let relative = draft.placements_path();
    let path = root.join(&relative);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut scene = GlbStructure::from_bytes(&write_scene_placements_glb(&draft.placements, &relative, None).unwrap()).unwrap();
    scene.set_node_extra(1, "vendor", Some(json!({"keep":true}))).unwrap();
    let bytes = scene.encode().unwrap();
    std::fs::write(&path, &bytes).unwrap();
    let hash = bytes_hash(&bytes);
    let external = block_on(GlbExternalSnapshot::capture_async(&path, Arc::new(bytes.clone()))).unwrap();
    draft.source_glb_edits = SourceGlbEdits::for_scene(relative.clone(), hash.clone(), external);
    draft.placement_glb_hash = Some(hash.clone());
    draft.motion = SceneMotionDocument::from_glb(&path, bytes.clone(), &draft.placements).unwrap();
    let mut new = draft.placements.placements[0].clone();
    new.id = "local".into();
    new.translation[0] = 2.;
    new.scale = [1.25, 0.75, 2.];
    new.mesh_lod = Some(feathrise_scene_content::MeshLodPolicy {
        display: feathrise_scene_content::MeshLodMode::Override(Default::default()),
        collision: feathrise_scene_content::MeshLodMode::Disabled,
    });
    draft.placements.placements.push(new.clone());
    let mut session = EditorAuthoringSession { draft: Some(draft), revision: 8, ..Default::default() };
    let cancel = AtomicBool::new(false);
    let source = block_on(feathrise_editor_scene_glb::surface::open(SurfaceInput::new(&session, 1).unwrap(), root, Mat4::IDENTITY, &cancel)).unwrap();
    let node = source.node;
    assert!(source.input.current(&session));
    assert!(source.document.edit_surface_if_changed(node, |_| Ok(false)).unwrap().is_none());
    assert_eq!(session.draft.as_ref().unwrap().placements.placements[1], new);

    let candidate = source.document.edit_surface_if_changed(node, |doc| {
        let mesh = doc.node(node)?.mesh.unwrap();
        doc.edit_mesh_surface(node, mesh, &(0..12).map(|i| (0, i)).collect::<Vec<_>>(), MeshSurfaceEdit::Unwrap)
    }).unwrap().unwrap();
    let change = block_on(feathrise_editor_scene_glb::surface::commit_document(&source, root, &cancel, Arc::new(candidate), MeshCommitKind::Surface)).unwrap();
    let delta = change.after.surface_change_since(&change.before).unwrap();
    assert_eq!(delta.before, new);
    assert!(matches!(delta.after.asset_target, ScenePlacementAssetTarget::Primitive { collision:true, .. }));
    assert_eq!(delta.after.translation, new.translation);
    assert_eq!(delta.after.scale, new.scale);
    assert_eq!(delta.after.mesh_lod, new.mesh_lod);
    let draft = session.draft.as_mut().unwrap();
    draft.placements.placements[1] = delta.after.clone();
    draft.motion.set_main_file(Some(delta.after_file.clone()));
    draft.source_glb_edits = change.after;
    assert!(!source.input.current(&session));
    let (_, target, _) = crate::authoring::mesh_edit::main_scene_source(&session, 1).unwrap();
    let source = block_on(feathrise_editor_scene_glb::surface::open(SurfaceInput::new(&session, 1).unwrap(), root, target.world, &cancel)).unwrap();
    let mut image = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgba8(2, 2).write_to(&mut image, image::ImageFormat::Png).unwrap();
    let candidate = source.document.edit_surface_if_changed(node, |doc| {
        let mesh = doc.node(node)?.mesh.unwrap();
        doc.edit_mesh_surface(node, mesh, &[(0, 0), (0, 1)], MeshSurfaceEdit::Create {
            color: [1.; 4], image: Some(image.into_inner().into())
        })
    }).unwrap().unwrap();
    let change = block_on(feathrise_editor_scene_glb::surface::commit_document(&source, root, &cancel, Arc::new(candidate), MeshCommitKind::Surface)).unwrap();
    let delta = change.after.surface_change_since(&change.before).unwrap();
    assert!(matches!(delta.after.asset_target, ScenePlacementAssetTarget::Mesh { collision:true, .. }));
    let draft = session.draft.as_mut().unwrap();
    draft.placements.placements[1] = delta.after.clone();
    draft.motion.set_main_file(Some(delta.after_file.clone()));
    draft.source_glb_edits = change.after;
    let (_, target, _) = crate::authoring::mesh_edit::main_scene_source(&session, 1).unwrap();
    let draft = session.draft.as_mut().unwrap();
    use crate::authoring::source_glbs::{SourcePrimitivePositionEdit, read_mesh};
    use bevy::math::{Mat3, Vec3};
    let (expected_mesh, parts, _) = read_mesh(root, &target, &draft.source_glb_edits).unwrap();
    assert_eq!(parts.len(), 2);
    assert_eq!(parts[1].1.len(), 6);
    // 转为多图元后，继续使用原生建模事务，验证同一节点可再次修改形状。
    let changes = parts.iter().enumerate().map(|(primitive, (positions, indices))| SourcePrimitivePositionEdit {
        primitive, expected_positions: positions.clone().into(), expected_indices: indices.clone().into(),
        positions: positions.iter().map(|p| *p + Vec3::Y).collect::<Vec<_>>().into(), local_linear: Mat3::IDENTITY,
        affected: (0..positions.len() as u32).collect::<Vec<_>>().into(), mirrored: Default::default(), weighted: Default::default(),
    }).collect::<Vec<_>>();
    let scene = open_node_fixture(root, &draft.source_glb_edits, &target).unwrap();
    let candidate = NativeChange::Positions(changes.into()).edit_document(&scene.document, scene.node, expected_mesh, &cancel).unwrap().unwrap();
    let moved = block_on(feathrise_editor_scene_glb::surface::commit_document(&scene, root, &cancel, candidate, MeshCommitKind::Geometry)).unwrap().after;
    assert!(moved.surface_change_since(&draft.source_glb_edits).is_none());
    draft.source_glb_edits = moved;
    let (_, changed, _) = read_mesh(root, &target, &draft.source_glb_edits).unwrap();
    assert_eq!(changed[1].0[0], parts[1].0[0] + Vec3::Y);
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    let version = draft.source_glb_edits.scene_version(&relative).unwrap();
    let shown = GlbStructure::from_bytes(&version.surface_preview_bytes().unwrap()).unwrap();
    assert_eq!(shown.primitive_geometry(node, 1).unwrap().0, parts[1].0);
    let current = version.structure().unwrap();
    let surface = block_on(feathrise_editor_scene_glb::surface::open(SurfaceInput::new(&session, 1).unwrap(), root, target.world, &cancel)).unwrap();
    assert!(Arc::ptr_eq(&surface.document.structure_snapshot().unwrap(), &current));
    assert_eq!(current.primitive_geometry(node, 1).unwrap().0, changed[1].0);
    let draft = session.draft.as_mut().unwrap();
    assert!(draft.source_glb_edits.scene_version(&relative).unwrap().has_deferred_geometry(),
        "打开 UV 和检查表面不能导致前序移动被编码");
    draft.motion.create("动作").unwrap();
    draft.placements.placements[0].translation[0] = 1.;
    // 工程预览与保存走同一次合并规则，保留移动后的几何、分面材质及另外编辑的摆放。
    let mut placements = draft.placements.clone();
    let mut projected = Vec::new();
    feathrise_editor_scene_glb::scene_native_merge::encode_scene_preview(&draft.source_glb_edits, &mut placements, |name, content| {
        assert_eq!(name, relative);
        projected.push(content);
        Ok(())
    }).unwrap();
    assert_eq!(projected.len(), 1);
    let preview = GlbStructure::from_bytes(&projected[0]).unwrap();
    assert_eq!(preview.primitive_geometry(node, 1).unwrap().0, changed[1].0);
    assert!(preview.primitive_uv(node, 1).unwrap().is_some());
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    let mut writes = vec![];
    let (_, digest, _, _) = prepare_placements_write(root, draft, &mut writes, &Default::default()).unwrap();
    assert_eq!(writes.len(), 1);
    commit_prepared_writes_checked(writes, |_, target| verify_placement_glb_hash(&hash, &file_hash(target)?))
        .unwrap_or_else(|e| panic!("{}", e.message()));
    let saved = std::fs::read(&path).unwrap();
    assert_eq!(digest.unwrap(), bytes_hash(&saved));
    let reopened = read_scene_placements(&saved, &relative).unwrap();
    assert_eq!(reopened.placements, draft.placements.placements);
    assert_eq!(reopened.placements, placements.placements);
    assert_eq!(reopened.placements[1].mesh_lod, new.mesh_lod);
    let actual = GlbStructure::from_bytes(&saved).unwrap();
    assert_eq!(actual.node_extra(1,"vendor").unwrap(), Some(&json!({"keep":true})));
    assert_eq!(actual.primitive_geometry(node, 1).unwrap().0, changed[1].0);
    assert!(actual.primitive_uv(node, 1).unwrap().is_some());
    assert_eq!(bevy::gltf::gltf::Gltf::from_slice(&saved).unwrap().images().count(), 1);
    assert_eq!(SceneMotionDocument::from_glb(&path, saved, &reopened).unwrap().clip_name(), Some("动作"));
}

#[test]
fn external_mesh_geometry_and_uv_share_draft_history_and_save() {
    use crate::{
        authoring::{EditorAuthoringSession, EditorCommand, drive_undo_redo_to_completion, source_glbs::{
            SourceGlbOperation, SourceGlbSave, SourcePrimitivePositionEdit,
            edit, read_mesh, surface::SurfaceInput,
        }},
        resources::SceneEditorState,
        ui::{gltf_browser::EditorGltfMeshSelection, scene_context_menu::{SceneObjectKey, SceneObjectTarget},
            scene_source_glb::resolve_source_target},
        viewport::placement_move::interaction_tests::{app, batch_undo_resources},
    };
    use bevy::{math::{Mat3, Vec2}, tasks::block_on};
    use feathrise_editor_animation_model::data::{GlbStructure, MeshSurfaceEdit};
    use std::sync::atomic::AtomicBool;

    let temporary = super::super::tests::SaveTransactionTestDirectory::new();
    let root = &temporary.path;
    let (mut app, _, _) = app();
    batch_undo_resources(&mut app);
    let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
    let draft = session.draft.as_ref().unwrap();
    let record = &draft.placements.placements[0];
    let selection = EditorGltfMeshSelection {
        placement_id: record.id.clone(), node_path: vec!["ProjectAssetNode".into()], mesh_name: "ProjectAssetQuad".into(),
        mesh_index: Some(0), node_index: Some(0), valid: true, empty_source_folder: false,
    };
    let object = SceneObjectTarget { scene_id: draft.scene_id.clone(), revision: session.revision,
        key: SceneObjectKey::Placement { index: 0, id: record.id.clone(), mesh: Some(selection) },
        name: "ProjectAssetNode".into(), hidden: false, locked: false, copyable: false };
    let target = resolve_source_target(&object, draft, false).unwrap();
    let path = root.join(&target.path);
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/scene");
    let original = std::fs::read(fixture.join("probe.glb")).unwrap();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, &original).unwrap();
    std::fs::copy(fixture.join("albedo.png"), path.with_file_name("albedo.png")).unwrap();

    let before = &draft.source_glb_edits;
    let (expected_mesh, parts, _) = read_mesh(root, &target, before).unwrap();
    let (positions, indices) = &parts[0];
    let mut moved = positions.clone();
    moved[0].z += 0.125;
    let edits = vec![SourcePrimitivePositionEdit {
        primitive: 0, expected_positions: positions.clone().into(), expected_indices: indices.clone().into(),
        positions: moved.clone().into(), local_linear: Mat3::IDENTITY, affected: vec![0].into(),
        mirrored: Default::default(), weighted: Default::default(),
    }].into();
    let cancel = AtomicBool::new(false);
    let input = SurfaceInput::for_node(&session, &object, &target).unwrap();
    let scene = block_on(feathrise_editor_scene_glb::surface::open(input, root, target.world, &cancel)).unwrap();
    let candidate = NativeChange::Positions(edits).edit_document(&scene.document, scene.node, expected_mesh, &cancel).unwrap().unwrap();
    let geometry = block_on(feathrise_editor_scene_glb::surface::commit_document(&scene, root, &cancel, candidate, MeshCommitKind::Geometry)).unwrap().after;
    session.draft.as_mut().unwrap().source_glb_edits = geometry.clone();

    // 切到 UV 必须沿用刚确认的文档，不能提前编码，也不能从磁盘重新取未移动的点。
    let input = SurfaceInput::for_node(&session, &object, &target).unwrap();
    let surface = block_on(feathrise_editor_scene_glb::surface::open(input, root, target.world, &cancel)).unwrap();
    let version = geometry.version(&target.path).unwrap();
    assert!(Arc::ptr_eq(&surface.document, &version.mesh_document()));
    assert!(version.has_deferred_geometry());
    let uv = version.structure().unwrap().primitive_uv(0, 0).unwrap().unwrap();
    let offset = Vec2::new(0.25, -0.125);
    let shifted = uv.iter().map(|p| *p + offset).collect::<Vec<_>>();
    let candidate = surface.document.edit_surface_if_changed(surface.node, |doc| doc.edit_mesh_surface(
        surface.node, expected_mesh, &[(0, 0), (0, 1)], MeshSurfaceEdit::Transform { offset, angle: 0., scale: 1. },
    )).unwrap().unwrap();
    let prepared = block_on(feathrise_editor_scene_glb::surface::commit_document(&surface, root, &cancel, Arc::new(candidate), MeshCommitKind::Surface)).unwrap();
    // 直接发布文档仍须阻止过期外链，检查候选和重新打开面板都不能触发整份编码。
    let image = path.with_file_name("albedo.png");
    std::fs::write(&image, b"unrelated replacement").unwrap();
    let stale = edit(root, &geometry, target.clone(), SourceGlbOperation::PreparedMesh(prepared.clone()));
    assert!(stale.err().unwrap().contains("外部资源"));
    std::fs::copy(fixture.join("albedo.png"), image).unwrap();
    let (after, bytes) = edit(root, &geometry, target.clone(), SourceGlbOperation::PreparedMesh(prepared)).unwrap().unwrap();
    let updated = after.version(&target.path).unwrap();
    assert!(!updated.same_revision(version));
    let (displayed, hash) = updated.displayed_surface(surface.node).unwrap();
    assert_eq!(hash, updated.content_hash);
    session.draft.as_mut().unwrap().source_glb_edits = after.clone();
    let input = SurfaceInput::for_node(&session, &object, &target).unwrap();
    let reopened = block_on(feathrise_editor_scene_glb::surface::open(input, root, target.world, &cancel)).unwrap();
    assert!(Arc::ptr_eq(&reopened.document, &updated.mesh_document()));
    assert!(Arc::ptr_eq(&displayed, &reopened.document));
    assert!(version.has_deferred_geometry() && updated.has_deferred_geometry());

    let surface_bytes = updated.surface_preview_bytes().unwrap();
    let preview = GlbStructure::from_bytes(&surface_bytes).unwrap();
    assert!(!updated.has_deferred_geometry());
    assert!(Arc::ptr_eq(&updated.encoded_bytes().unwrap(), &updated.encoded_bytes().unwrap()));
    assert_eq!(preview.primitive_geometry(0, 0).unwrap().0, moved);
    assert_eq!(preview.primitive_uv(0, 0).unwrap().unwrap(), shifted);
    // 场景引用的模型与图片来自同一次确认。磁盘外链已变时仍能预览冻结版本，保存仍须拒绝。
    let image = path.with_file_name("albedo.png");
    std::fs::write(&image, b"unrelated replacement").unwrap();
    let mut placements = session.draft.as_ref().unwrap().placements.clone();
    let mut files = Vec::new();
    feathrise_editor_scene_glb::scene_native_merge::encode_scene_preview(&after, &mut placements, |path, bytes| {
        files.push((path.to_owned(), bytes));
        Ok(())
    }).unwrap();
    assert_eq!(files, vec![(target.path.clone(), Arc::new(surface_bytes))]);
    assert!(SourceGlbSave::prepare(root, &after).is_err());
    assert_eq!(std::fs::read(&image).unwrap(), b"unrelated replacement");
    std::fs::copy(fixture.join("albedo.png"), image).unwrap();
    session.push_bounded_history_retiring(EditorCommand::SourceGlbsChanged {
        before: geometry, after, bytes, sources: [target.path.clone()].into(),
    }, &mut Vec::new());
    drop(session);

    // 撤销本次 UV 只回到改形后的快照，重做仍能从网格入口取得几何和面角属性。
    for undoing in [true, false] {
        let mut editor = app.world_mut().resource_mut::<SceneEditorState>();
        editor.undo_requested = undoing;
        editor.redo_requested = !undoing;
        drop(editor);
        drive_undo_redo_to_completion(&mut app);
        let session = app.world().resource::<EditorAuthoringSession>();
        let current = &session.draft.as_ref().unwrap().source_glb_edits;
        assert_eq!(read_mesh(root, &target, current).unwrap().1[0].0, moved);
        let doc = current.version(&target.path).unwrap().structure().unwrap();
        assert_eq!(&doc.primitive_uv(0, 0).unwrap().unwrap(), if undoing { &uv } else { &shifted });
        assert_eq!(std::fs::read(&path).unwrap(), original);
    }

    let current = &app.world().resource::<EditorAuthoringSession>().draft.as_ref().unwrap().source_glb_edits;
    let mut batch = SourceGlbSave::prepare(root, current).unwrap();
    assert_eq!(batch.writes.len(), 1);
    commit_prepared_writes_checked(std::mem::take(&mut batch.writes), |_, path| batch.check_source(path))
        .unwrap_or_else(|e| panic!("{}", e.message()));
    let saved = GlbStructure::from_bytes(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(saved.primitive_geometry(0, 0).unwrap().0, moved);
    assert_eq!(saved.primitive_uv(0, 0).unwrap().unwrap(), shifted);
}

#[test]
fn blender_locked_main_glb_allows_a_scene_transaction_to_save_an_independent_model() {
    use crate::authoring::source_glbs::{SourceGlbOperation, SourceGlbSave, SourceGlbTarget, edit};
    use crate::ui::file_manager::{BLENDER_FILE_BLOCKER, FileWriteReservations};
    let temporary = super::super::tests::SaveTransactionTestDirectory::new();
    let root = &temporary.path;
    let mut draft = crate::authoring::test_heightfield_draft(Arc::new(vec![0; 121]));
    draft.placements.schema_version = feathrise_scene_content::SCENE_SCHEMA_VERSION;
    draft.placement_glb_hash = Some(String::new());
    let relative = draft.placements_path();
    let main = root.join(&relative);
    std::fs::create_dir_all(main.parent().unwrap()).unwrap();
    let original = write_scene_placements_glb(&draft.placements, &relative, None).unwrap();
    std::fs::write(&main, &original).unwrap();
    draft.placement_glb_hash = Some(bytes_hash(&original));
    draft.placements = read_scene_placements(&original, &relative).unwrap();
    let model = root.join("other.glb");
    std::fs::write(&model, &original).unwrap();
    let mut files = FileWriteReservations::default();
    let owner = Arc::new(());
    files.extend_blender(&main, &owner).unwrap();
    let target = SourceGlbTarget { path: "other.glb".into(), node: None, world: bevy::math::Mat4::IDENTITY };
    draft.source_glb_edits = edit(root, &draft.source_glb_edits, target, SourceGlbOperation::Folder("独立文件夹".into()))
        .unwrap().unwrap().0;
    let mut writes = Vec::new();
    prepare_placements_write(root, &draft, &mut writes, &Default::default()).unwrap();
    let mut sources = SourceGlbSave::prepare(root, &draft.source_glb_edits).unwrap();
    writes.append(&mut sources.writes);
    assert_eq!(writes.len(), 1);
    let save = files.begin_scene_save();
    save.reserve_outputs(writes.iter().map(|write| write.path.as_path())).unwrap();
    commit_prepared_writes_checked(writes, |_, path| sources.check_source(path))
        .unwrap_or_else(|error| panic!("{}", error.message()));
    drop(sources);
    assert_eq!(std::fs::read(&main).unwrap(), original);
    assert_ne!(std::fs::read(&model).unwrap(), original);
    drop(save);
    Arc::make_mut(&mut draft.object_folders).insert("主文件夹".into());
    let mut writes = Vec::new();
    prepare_placements_write(root, &draft, &mut writes, &Default::default()).unwrap();
    assert_eq!(files.begin_scene_save().reserve_outputs(writes.iter().map(|write| write.path.as_path())).unwrap_err(), BLENDER_FILE_BLOCKER);
    assert_eq!(std::fs::read(main).unwrap(), original);
}

#[test]
fn main_scene_external_resources_guard_ordinary_placement_and_animation_save() {
    use crate::authoring::source_glbs::SourceGlbEdits;
    use feathrise_editor_animation_model::data::GlbExternalSnapshot;

    let temporary = super::super::tests::SaveTransactionTestDirectory::new();
    let root = &temporary.path;
    let mut draft = crate::authoring::test_heightfield_draft(Arc::new(vec![0; 121]));
    draft.placements.placements = vec![serde_json::from_value(json!({
        "id": "a", "asset_target": {"kind": "cuboid", "size_mm": [1000, 1000, 1000],
            "color_srgb": [100, 120, 140], "roughness_milli": 500, "collision": true},
        "translation": [0, 0, 0], "yaw_degrees": 0, "scale": [1, 1, 1]
    })).unwrap()];
    draft.placement_glb_hash = Some(String::new());
    let relative = draft.placements_path();
    let path = root.join(&relative);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let image = path.parent().unwrap().join("surface.png");
    std::fs::write(&image, b"original image").unwrap();
    let bytes = write_scene_placements_glb(&draft.placements, &relative, None).unwrap();
    let mut glb = Glb::from_slice(&bytes).unwrap();
    let mut json: Value = serde_json::from_slice(&glb.json).unwrap();
    json["images"] = json!([{ "uri": "surface.png" }]);
    glb.json = Cow::Owned(serde_json::to_vec(&json).unwrap());
    let bytes = glb.to_vec().unwrap();
    std::fs::write(&path, &bytes).unwrap();
    let hash = bytes_hash(&bytes);
    let external = bevy::tasks::block_on(GlbExternalSnapshot::capture_async(&path, Arc::new(bytes.clone()))).unwrap();
    draft.source_glb_edits = SourceGlbEdits::for_scene(relative.clone(), hash.clone(), external.clone());
    draft.placement_glb_hash = Some(hash.clone());
    draft.placements = read_scene_placements(&bytes, &relative).unwrap();
    draft.motion = SceneMotionDocument::from_glb_frozen(&path, bytes.clone(), &draft.placements, external).unwrap();
    draft.motion.create("动作").unwrap();
    draft.placements.placements[0].translation = [2.0, 0.0, 0.0];

    std::fs::write(&image, b"external modification").unwrap();
    assert!(prepare_placements_write(root, &draft, &mut Vec::new(), &Default::default()).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    std::fs::write(&image, b"original image").unwrap();
    let mut writes = Vec::new();
    prepare_placements_write(root, &draft, &mut writes, &Default::default()).unwrap();
    std::fs::write(&image, b"changed after preparation").unwrap();
    assert!(commit_prepared_writes_checked(writes, |_, target| {
        check_scene_file(&draft.source_glb_edits, &relative, target, &hash)
    }).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), bytes);

    std::fs::write(&image, b"original image").unwrap();
    let mut writes = Vec::new();
    let (_, saved_hash, _, _) = prepare_placements_write(root, &draft, &mut writes, &Default::default()).unwrap();
    commit_prepared_writes_checked(writes, |_, target| {
        check_scene_file(&draft.source_glb_edits, &relative, target, &hash)
    }).unwrap_or_else(|failure| panic!("主场景保存失败：{}", failure.message()));
    let saved = std::fs::read(&path).unwrap();
    assert_eq!(saved_hash.unwrap(), bytes_hash(&saved));
    let reopened = read_scene_placements(&saved, &relative).unwrap();
    assert_eq!(reopened.placements[0].translation, [2.0, 0.0, 0.0]);
    assert_eq!(SceneMotionDocument::from_glb(&path, saved, &reopened).unwrap().clip_name(), Some("动作"));
}

#[test]
fn author_mesh_motion_and_folders_share_checked_atomic_glb_save() {
    let temporary = super::super::tests::SaveTransactionTestDirectory::new();
    let root = &temporary.path;
    let mut draft = crate::authoring::test_heightfield_draft(Arc::new(vec![0; 121]));
    draft.placements.schema_version = SCENE_SCHEMA_VERSION;
    draft.placements.placements = ["a", "b"].into_iter().map(|id| {
        serde_json::from_value::<ScenePlacementRecord>(json!({
            "id": id, "asset_target": {"kind": "cuboid", "size_mm": [1000, 1000, 1000],
                "color_srgb": [100, 120, 140], "roughness_milli": 500, "collision": true},
            "translation": [0, 0, 0], "yaw_degrees": 0, "scale": [1, 1, 1]
        })).unwrap()
    }).collect();
    draft.placement_glb_hash = Some(String::new()); // 选择正式主场景 GLB 路径。
    let relative = draft.placements_path();
    let path = root.join(&relative);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let bytes = write_scene_placements_glb(&draft.placements, &relative, None).unwrap();
    let mut source = Glb::from_slice(&bytes).unwrap();
    let mut json: Value = serde_json::from_slice(&source.json).unwrap();
    json["nodes"][1]["extras"]["vendor_node"] = json!({"keep": true});
    json["extras"]["vendor_root"] = json!({"keep": 42});
    source.json = Cow::Owned(serde_json::to_vec(&json).unwrap());
    let bytes = source.to_vec().unwrap();
    std::fs::write(&path, &bytes).unwrap();
    draft.placement_glb_hash = Some(bytes_hash(&bytes));
    draft.placements = read_scene_placements(&bytes, &relative).unwrap();

    // 真实草稿同时编辑网格、节点变换、动画曲线和文件夹。
    let target = draft.placements.placements[0].asset_target.clone();
    let geometry = target.editable_geometry().unwrap();
    let mut vertices = geometry.vertices().to_vec();
    for vertex in &mut vertices { vertex[0] += 200; }
    let geometry = geometry.with_parts(vertices, geometry.faces().to_vec()).unwrap();
    draft.placements.placements[0].asset_target = target.with_editable_geometry(geometry).unwrap();
    draft.placements.placements[0].translation = [3.0, 0.0, 0.0];
    Arc::make_mut(&mut draft.placements.placements[0].editor).group = "建模".into();
    Arc::make_mut(&mut draft.object_folders).insert("建模".into());
    draft.motion = SceneMotionDocument::from_glb(&path, bytes.clone(), &draft.placements).unwrap();
    draft.motion.create("摆动").unwrap();
    let track = SceneMotionTrack {
        placement_id: "a".into(), duration_seconds: 2.0, playback: SceneMotionPlayback::Once,
        position: vec![SceneMotionKey { time: 0.0, value: [0.0, 0.0, 0.0] },
            SceneMotionKey { time: 1.0, value: [0.0, 1.0, 0.0] }],
        rotation: Vec::new(), scale: Vec::new(), material: Default::default(),
        curves: Default::default(), supports_material: true, collider: None,
    };
    draft.motion.replace("a", Some(track.clone()));

    let mut writes = Vec::new();
    let (_, _, _, _) = prepare_placements_write(root, &draft, &mut writes, &Default::default()).unwrap();
    assert_eq!(writes.len(), 1);
    assert_eq!(std::fs::read(&path).unwrap(), bytes); // 候选不会先修改正式文件。
    let expected = draft.placement_glb_hash.as_deref().unwrap();
    std::fs::write(&path, b"external replacement").unwrap();
    assert!(commit_prepared_writes_checked(writes, |_, target|
        verify_placement_glb_hash(expected, &file_hash(target)?)).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"external replacement");

    std::fs::write(&path, &bytes).unwrap();
    let mut writes = Vec::new();
    let (changed, hash, motion, _) = prepare_placements_write(root, &draft, &mut writes, &Default::default()).unwrap();
    assert!(changed && hash.is_some() && motion.is_some());
    commit_prepared_writes_checked(writes, |_, target|
        verify_placement_glb_hash(expected, &file_hash(target)?))
        .unwrap_or_else(|error| panic!("联合保存失败：{}", error.message()));
    let saved = std::fs::read(&path).unwrap();
    assert_eq!(hash.unwrap(), bytes_hash(&saved));
    let reopened = read_scene_placements(&saved, &relative).unwrap();
    assert_eq!(reopened.placements, draft.placements.placements);
    assert_eq!(feathrise_editor_scene_glb::placement_folders::read_glb(&saved).unwrap(), *draft.object_folders);
    let motion = SceneMotionDocument::from_glb(&path, saved.clone(), &reopened).unwrap();
    assert_eq!(motion.get("a"), Some(&track));
    let output = Glb::from_slice(&saved).unwrap();
    let json: Value = serde_json::from_slice(&output.json).unwrap();
    assert_eq!(json["nodes"][1]["extras"]["vendor_node"], json!({"keep": true}));
    assert_eq!(json["extras"]["vendor_root"], json!({"keep": 42}));
    assert_eq!(json["nodes"][2]["mesh"], json!(0)); // 未编辑的共享网格继续使用原 mesh。
}

/// 通过真正的普通保存 / Blender 交接入口复现历史未挂载目标，所有候选只在内存中处理。
#[test]
#[ignore = "FEATHRISE_TEST_MODEL_ASSETS 指向本次隔离的场景 2 资产根"]
fn real_scene_animation_reference_roundtrip() {
    let root = std::path::PathBuf::from(std::env::var_os("FEATHRISE_TEST_MODEL_ASSETS").unwrap());
    let relative = "scenes/2/scene.glb";
    let path = root.join(relative);
    let source = std::fs::read(&path).unwrap();
    let mut file = Glb::from_slice(&source).unwrap();
    let mut doc: Value = serde_json::from_slice(&file.json).unwrap();
    // 既可使用旧原件，也可在已修复资产的临时副本上仅移除保留场景复现。
    if doc["scenes"].as_array().unwrap().len() == 2 {
        assert!(feathrise_scene_glb::references::is_archive_scene(&doc["scenes"][1]));
        doc["scenes"].as_array_mut().unwrap().pop();
    }
    assert_eq!(doc["animations"][0]["channels"][3]["target"]["node"], 3);
    file.json = Cow::Owned(serde_json::to_vec(&doc).unwrap());
    let old = file.to_vec().unwrap();
    let placements = read_scene_placements(&old, relative).unwrap();
    assert_eq!(placements.placements.len(), 3);
    let motion = SceneMotionDocument::from_glb(&path, old.clone(), &placements).unwrap();
    let prepare = |bytes: &[u8], motion: &SceneMotionDocument, wanted: &ScenePlacementsAsset, deleted: &std::collections::HashSet<String>| {
        prepare_main_glb_write(&path, bytes, MainGlbDraft {
            display_name: "2", relative, expected: &bytes_hash(bytes), placements: wanted,
            folders: &feathrise_editor_scene_glb::placement_folders::read_glb(bytes).unwrap(),
            motion, edits: &Default::default(), deleted,
        })
    };
    let (_, _, _, _, output) = prepare(&old, &motion, &placements, &Default::default()).unwrap();
    let saved = output.unwrap();
    feathrise_scene_glb::references::validate_glb_references(&saved).unwrap();
    let fresh = Glb::from_slice(&saved).unwrap();
    let mut repaired: Value = serde_json::from_slice(&fresh.json).unwrap();
    assert_eq!(repaired["scenes"][1]["nodes"], json!([3]));
    assert_eq!(file.bin, fresh.bin);
    repaired["scenes"].as_array_mut().unwrap().pop();
    assert_eq!(repaired, doc);
    let reopened = read_scene_placements(&saved, relative).unwrap();
    assert_eq!(reopened.placements, placements.placements);
    let motion = SceneMotionDocument::from_glb(&path, saved.clone(), &reopened).unwrap();
    assert!(prepare(&saved, &motion, &reopened, &Default::default()).unwrap().4.is_none());
    let mut fewer = reopened.clone();
    let id = fewer.placements.remove(0).id;
    let error = prepare(&saved, &motion, &fewer, &[id].into()).err().expect("有动画的摆放不能被回收");
    assert!(error.to_string().contains("动画"), "{error}");
    assert_eq!(source, std::fs::read(&path).unwrap());
}

#[test]
fn deleting_a_placement_prunes_only_its_material_keys_without_an_animation_edit() {
    use feathrise_scene_content::{SceneMotionMaterialTrack, ScenePlacementAssetTarget};
    let temporary = super::super::tests::SaveTransactionTestDirectory::new();
    let mut draft = crate::authoring::test_heightfield_draft(Arc::new(vec![0; 121]));
    draft.placement_glb_hash = Some(String::new());
    let relative = draft.placements_path();
    let path = temporary.path.join(&relative);
    draft.placements.placements = ["remove", "keep"].map(|id| serde_json::from_value(json!({
        "id":id, "asset_target":ScenePlacementAssetTarget::DEFAULT_CUBOID,
        "translation":[0,0,0], "yaw_degrees":0, "scale":[1,1,1]
    })).unwrap()).into();
    let bytes = write_scene_placements_glb(&draft.placements, &relative, None).unwrap();
    let mut motion = SceneMotionDocument::from_glb(&path, bytes.clone(), &draft.placements).unwrap();
    motion.create("材质").unwrap();
    for id in ["remove", "keep"] {
        motion.replace(id, Some(SceneMotionTrack {
            placement_id: id.into(), duration_seconds: 2., playback: SceneMotionPlayback::Once,
            position: vec![], rotation: vec![], scale: vec![], collider: None, curves: Default::default(),
            supports_material: true, material: SceneMotionMaterialTrack {
                color: vec![SceneMotionKey { time: 1., value: [0.7, 0.2, 0.1] }], roughness: vec![],
            },
        }));
    }
    let (bytes, saved) = motion.encode_glb(&path, bytes, &draft.placements, false).unwrap();
    assert!(!saved.dirty);
    draft.placements.placements.remove(0);
    let prepare = |motion| prepare_main_glb_write(&path, &bytes, MainGlbDraft {
        display_name: &draft.manifest.display_name, relative: &relative, expected: &bytes_hash(&bytes),
        placements: &draft.placements, folders: &draft.object_folders, motion, edits: &draft.source_glb_edits,
        deleted: &["remove".to_owned()].into(),
    });
    let (_, _, receipt, _, output) = prepare(&saved).unwrap();
    let bytes_out = output.unwrap();
    let placements = read_scene_placements(&bytes_out, &relative).unwrap();
    let opened = SceneMotionDocument::from_glb(&path, bytes_out, &placements).unwrap();
    for document in [&receipt.unwrap(), &opened] {
        assert!(document.get("remove").is_none());
        assert_eq!(document.get("keep"), saved.get("keep"));
    }
    // 已断开的历史目标不在本次删除清单中。禁止借这次删除把它也静默清掉。
    let mut stale = saved.clone();
    stale.replace("old-unmounted", saved.get("remove").cloned());
    assert!(prepare(&stale).is_err_and(|error| error.to_string().contains("old-unmounted")));
    assert!(saved.get("remove").is_some());
}

#[test]
fn repeated_external_placement_removal_preserves_siblings_and_reclaims_nodes() {
    let temporary = super::super::tests::SaveTransactionTestDirectory::new();
    let mut draft = crate::authoring::test_heightfield_draft(Arc::new(vec![0; 121]));
    draft.placement_glb_hash = Some(String::new());
    let relative = draft.placements_path();
    let path = temporary.path.join(&relative);
    let instance = |id: &str| serde_json::from_value::<ScenePlacementRecord>(json!({
        "id":id, "asset_path":"models/123.glb", "editor":{"name":"123"},
        "translation":[0,0,0], "yaw_degrees":0, "scale":[1,1,1]
    })).unwrap();
    draft.placements.placements = vec![instance("removed"), instance("keep")];
    let mut bytes = write_scene_placements_glb(&draft.placements, &relative, None).unwrap();
    let mut motion = SceneMotionDocument::from_glb(&path, bytes.clone(), &draft.placements).unwrap();
    // 先移除中间节点，再反复增加、保存、移除同源实例。保留对象的位置及编号都不能变化。
    draft.placements.placements.remove(0);
    for step in 0..7 {
        let mut deleted = std::collections::HashSet::new();
        if step == 0 { deleted.insert("removed".to_owned()); }
        if step % 2 == 1 {
            draft.placements.placements.push(instance(&format!("new-{step}")));
        } else {
            deleted.extend(draft.placements.placements.drain(1..).map(|p| p.id));
        }
        if step == 2 { motion.create("同批动画").unwrap(); }
        let (_, hash, saved, _, output) = prepare_main_glb_write(&path, &bytes, MainGlbDraft {
            display_name: &draft.manifest.display_name, relative: &relative, expected: &bytes_hash(&bytes), placements: &draft.placements,
            folders: &draft.object_folders, motion: &motion, edits: &draft.source_glb_edits, deleted: &deleted,
        }).unwrap();
        bytes = output.unwrap();
        assert_eq!(hash.unwrap(), bytes_hash(&bytes));
        motion = saved.unwrap();
        assert_eq!(motion.main_file().unwrap().scene_node("keep").unwrap().index, 2);
        assert_eq!(read_scene_placements(&bytes, &relative).unwrap().placements, draft.placements.placements);
        let json: Value = serde_json::from_slice(&Glb::from_slice(&bytes).unwrap().json).unwrap();
        assert_eq!(json["nodes"][1], json!({"extras":{"feathrise_empty_placement_slot":true}}));
        assert_eq!(json["nodes"].as_array().unwrap().len(), 3 + step % 2);
        assert_eq!(json["nodes"][2]["extras"]["feathrise_id"], "keep");
    }
}

#[test]
fn ordinary_placement_edits_keep_original_nodes_animation_and_extensions() {
    let temporary = super::super::tests::SaveTransactionTestDirectory::new();
    let root = &temporary.path;
    let mut draft = crate::authoring::test_heightfield_draft(Arc::new(vec![0; 121]));
    draft.placements.schema_version = SCENE_SCHEMA_VERSION;
    draft.placements.placements = ["a", "b", "c"].into_iter().map(|id| {
        serde_json::from_value::<ScenePlacementRecord>(json!({
            "id": id, "asset_target": {"kind": "cuboid", "size_mm": [1000, 1000, 1000],
                "color_srgb": [100, 120, 140], "roughness_milli": 500, "collision": true},
            "translation": [0, 0, 0], "yaw_degrees": 0, "scale": [1, 1, 1]
        })).unwrap()
    }).collect();
    draft.placement_glb_hash = Some(String::new());
    let relative = draft.placements_path();
    let path = root.join(&relative);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let bytes = write_scene_placements_glb(&draft.placements, &relative, None).unwrap();
    let mut motion = SceneMotionDocument::from_glb(&path, bytes.clone(), &draft.placements).unwrap();
    motion.create("摆动").unwrap();
    let track = SceneMotionTrack {
        placement_id: "a".into(), duration_seconds: 2.0, playback: SceneMotionPlayback::Once,
        position: vec![SceneMotionKey { time: 0.0, value: [0.0, 0.0, 0.0] },
            SceneMotionKey { time: 1.0, value: [0.0, 1.0, 0.0] }],
        rotation: Vec::new(), scale: Vec::new(), material: Default::default(),
        curves: Default::default(), supports_material: true, collider: None,
    };
    motion.replace("a", Some(track.clone()));
    let (bytes, _) = motion.encode_glb(&path, bytes, &draft.placements, false).unwrap();
    let mut source = Glb::from_slice(&bytes).unwrap();
    let mut original: Value = serde_json::from_slice(&source.json).unwrap();
    original["nodes"][1]["extras"]["vendor_node"] = json!({"keep": true});
    original["extras"]["vendor_root"] = json!({"keep": 42});
    source.json = Cow::Owned(serde_json::to_vec(&original).unwrap());
    let bytes = source.to_vec().unwrap();
    std::fs::write(&path, &bytes).unwrap();
    draft.placement_glb_hash = Some(bytes_hash(&bytes));
    draft.placements = read_scene_placements(&bytes, &relative).unwrap();
    draft.motion = SceneMotionDocument::from_glb(&path, bytes.clone(), &draft.placements).unwrap();
    assert!(!draft.motion.dirty);

    // 普通摆放增删、重排与变换同样必须沿用原节点图和原动画，不能重建整个 GLB。
    let mut a = draft.placements.placements[0].clone();
    a.translation = [3.0, 0.0, 0.0];
    let b = draft.placements.placements[1].clone();
    let added: ScenePlacementRecord = serde_json::from_value(json!({"id":"new",
        "asset_path":"assets/other.glb", "translation":[5,0,0],"yaw_degrees":0,"scale":[1,1,1]})).unwrap();
    draft.placements.placements = vec![b, added, a];
    Arc::make_mut(&mut draft.object_folders).insert("场景对象".into());
    let mut writes = Vec::new();
    let (changed, hash, motion, _) = prepare_placements_write(root, &draft, &mut writes, &Default::default()).unwrap();
    assert!(changed && hash.is_some() && motion.is_some());
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    let expected = draft.placement_glb_hash.as_deref().unwrap();
    commit_prepared_writes_checked(writes, |_, target|
        verify_placement_glb_hash(expected, &file_hash(target)?))
        .unwrap_or_else(|error| panic!("联合保存失败：{}", error.message()));
    let saved = std::fs::read(&path).unwrap();
    assert_eq!(hash.unwrap(), bytes_hash(&saved));
    let reopened = read_scene_placements(&saved, &relative).unwrap();
    assert_eq!(reopened.placements, draft.placements.placements);
    assert_eq!(feathrise_editor_scene_glb::placement_folders::read_glb(&saved).unwrap(), *draft.object_folders);
    assert_eq!(SceneMotionDocument::from_glb(&path, saved.clone(), &reopened).unwrap().get("a"), Some(&track));
    let output = Glb::from_slice(&saved).unwrap();
    let json: Value = serde_json::from_slice(&output.json).unwrap();
    assert_eq!(json["animations"], original["animations"]);
    assert_eq!(json["nodes"][1]["extras"]["vendor_node"], json!({"keep": true}));
    assert_eq!(json["extras"]["vendor_root"], json!({"keep": 42}));
    assert_eq!(json["nodes"][2], original["nodes"][2]);
    assert_eq!(json["nodes"][3], original["nodes"][3]); // 无删除票据的临时脱离不能清空节点。
}

#[test]
fn material_cleanup_remaps_native_scene_slots_and_preserves_pending_placement_edits() {
    use crate::authoring::source_glbs::{SourceGlbEdits, SourceGlbOperation, SourceGlbTarget, edit};
    use feathrise_editor_animation_model::data::GlbExternalSnapshot;
    use feathrise_scene_content::ScenePlacementAssetTarget;

    let tmp = super::super::tests::SaveTransactionTestDirectory::new();
    let root = &tmp.path;
    let mut draft = crate::authoring::test_heightfield_draft(Arc::new(vec![0; 121]));
    draft.placement_glb_hash = Some(String::new());
    let relative = draft.placements_path();
    let path = root.join(&relative);
    draft.placements.placements = vec![serde_json::from_value(json!({
        "id": "native", "asset_target": {"kind":"cuboid", "size_mm":[1000,1000,1000],
            "color_srgb":[100,120,140], "roughness_milli":500, "collision":true},
        "translation":[0,0,0], "yaw_degrees":0, "scale":[1,1,1]
    })).unwrap()];
    let bytes = write_scene_placements_glb(&draft.placements, &relative, None).unwrap();
    let mut glb = Glb::from_slice(&bytes).unwrap();
    let mut doc: Value = serde_json::from_slice(&glb.json).unwrap();
    // 模拟原生网格使用第二个材质。清理首项必须同时改正文件和场景引用。
    let extras = doc["nodes"][1]["extras"].as_object_mut().unwrap();
    extras.remove("feathrise_builtin");
    extras.remove("feathrise_builtin_mesh");
    doc["materials"].as_array_mut().unwrap().insert(0, json!({"name":"闲置"}));
    doc["meshes"][0]["primitives"][0]["material"] = json!(1);
    glb.json = Cow::Owned(serde_json::to_vec(&doc).unwrap());
    let bytes = glb.to_vec().unwrap();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, &bytes).unwrap();
    let hash = bytes_hash(&bytes);
    draft.placement_glb_hash = Some(hash.clone());
    draft.placements = read_scene_placements(&bytes, &relative).unwrap();
    assert!(matches!(draft.placements.placements[0].asset_target, ScenePlacementAssetTarget::Primitive { material: Some(1), .. }));
    draft.motion = SceneMotionDocument::from_glb(&path, bytes.clone(), &draft.placements).unwrap();
    let external = bevy::tasks::block_on(GlbExternalSnapshot::capture_async(&path, Arc::new(bytes.clone()))).unwrap();
    let before = SourceGlbEdits::for_scene(relative.clone(), hash, external);
    let target = SourceGlbTarget { path: relative.clone(), world: bevy::math::Mat4::IDENTITY, node: None };
    let clean = |edits: &SourceGlbEdits, main| edit(root, edits, target.clone(), SourceGlbOperation::CleanUnusedMaterials(Some(main))).unwrap();
    let (after, _) = clean(&before, draft.motion.main_file().unwrap().clone()).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    let change = after.cleanup_since(&before).unwrap();
    assert_eq!(change.count, 1);
    assert!(clean(&after, change.after.clone()).is_none());
    draft.motion.set_main_file(Some(change.after.clone()));
    draft.source_glb_edits = after;
    draft.placements.placements[0].translation[0] = 5.;
    let mut writes = Vec::new();
    let (_, _, _, adopted) = prepare_placements_write(root, &draft, &mut writes, &Default::default()).unwrap();
    let adopted = adopted.unwrap();
    assert_eq!(adopted.placements[0].translation[0], 5.);
    assert!(matches!(adopted.placements[0].asset_target, ScenePlacementAssetTarget::Primitive { material: Some(0), .. }));
    commit_prepared_writes_checked(writes, |_, _| Ok(())).unwrap_or_else(|e| panic!("{}", e.message()));
    assert_eq!(read_scene_placements(&std::fs::read(path).unwrap(), &relative).unwrap().placements, adopted.placements);
}

#[test]
fn main_native_mesh_edits_join_scene_transaction_and_adopt_copied_mesh_identity() {
    use crate::authoring::source_glbs::{
        SourceGlbEdits, SourceGlbSave, SourceGlbTarget, SourceNodeAddress,
        SourcePrimitivePositionEdit, read_mesh, source_path,
    };
    use bevy::prelude::{Mat3, Mat4, Vec3};
    use feathrise_editor_animation_model::data::GlbStructure;

    let temporary = super::super::tests::SaveTransactionTestDirectory::new();
    let root = &temporary.path;
    let mut draft = crate::authoring::test_heightfield_draft(Arc::new(vec![0; 121]));
    draft.placements.placements = ["native", "author"].into_iter().map(|id| {
        serde_json::from_value::<ScenePlacementRecord>(json!({
            "id": id, "asset_target": {"kind": "cuboid", "size_mm": [1000, 1000, 1000],
                "color_srgb": [100, 120, 140], "roughness_milli": 500, "collision": true},
            "translation": [0, 0, 0], "yaw_degrees": 0, "scale": [1, 1, 1]
        })).unwrap()
    }).collect();
    draft.placement_glb_hash = Some(String::new());
    let relative = draft.placements_path();
    let path = root.join(&relative);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path.parent().unwrap().join(feathrise_scene_content::SCENE_MANIFEST_FILE_NAME), b"{}").unwrap();
    let bytes = write_scene_placements_glb(&draft.placements, &relative, None).unwrap();
    let mut document = GlbStructure::from_bytes(&bytes).unwrap();
    document.set_node_extra(1, "feathrise_builtin", None).unwrap();
    document.set_node_extra(1, "feathrise_builtin_mesh", None).unwrap();
    document.set_node_extra(1, "vendor_node", Some(json!({"keep": true}))).unwrap();
    let bytes = document.encode().unwrap();
    let mut glb = Glb::from_slice(&bytes).unwrap();
    let mut scene_json: Value = serde_json::from_slice(&glb.json).unwrap();
    scene_json["scenes"] = json!([{"nodes": []}, scene_json["scenes"][0].clone()]);
    scene_json["scene"] = json!(1); // 活动主场景不要求默认场景恰好为 Scene0。
    glb.json = Cow::Owned(serde_json::to_vec(&scene_json).unwrap());
    let bytes = glb.to_vec().unwrap();
    let document = GlbStructure::from_bytes(&bytes).unwrap();
    std::fs::write(&path, &bytes).unwrap();
    let hash = bytes_hash(&bytes);
    draft.placement_glb_hash = Some(hash.clone());
    draft.placements = read_scene_placements(&bytes, &relative).unwrap();
    let external = bevy::tasks::block_on(feathrise_editor_animation_model::data::GlbExternalSnapshot::capture_async(
        &path, Arc::new(bytes.clone()))).unwrap();
    draft.source_glb_edits = SourceGlbEdits::for_scene(relative.clone(), hash.clone(), external);
    assert!(source_path(root, &relative).is_err()); // 其他场景不能借普通源文件入口绕过保护。
    let mesh = document.node(1).unwrap().mesh.unwrap();
    let target = SourceGlbTarget { path: relative.clone(), world: Mat4::IDENTITY,
        node: Some(SourceNodeAddress { scene: 1, index: 1, path: document.node_path_in_scene(1, 1).unwrap().into(),
            mesh: Some(mesh as u32) }) };
    let mut wrong_scene = target.clone();
    wrong_scene.node.as_mut().unwrap().scene = 0;
    assert!(read_mesh(root, &wrong_scene, &draft.source_glb_edits).is_err());
    let (first_mesh, primitives, _) = read_mesh(root, &target, &draft.source_glb_edits).unwrap();
    let (positions, indices) = &primitives[0];
    let mut moved = positions.clone();
    moved[0] += Vec3::X;
    let edits = vec![SourcePrimitivePositionEdit { primitive: 0, expected_positions: positions.clone().into(),
        expected_indices: indices.clone().into(), positions: moved.clone().into(), local_linear: Mat3::IDENTITY,
        affected: vec![0].into(), mirrored: Default::default(), weighted: Default::default() }].into();
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let scene = open_node_fixture(root, &draft.source_glb_edits, &target).unwrap();
    let candidate = NativeChange::Positions(edits).edit_document(&scene.document, scene.node, first_mesh, &cancel).unwrap().unwrap();
    let staged = bevy::tasks::block_on(feathrise_editor_scene_glb::surface::commit_document(&scene, root, &cancel, candidate, MeshCommitKind::Geometry)).unwrap().after;
    let (copied_mesh, staged_primitives, _) = read_mesh(root, &target, &staged).unwrap();
    assert_ne!(copied_mesh, first_mesh); // 同一旧选择可读取已验证的写时复制结果。
    assert_eq!(staged_primitives[0].0, moved);
    let version = staged.scene_version(&relative).unwrap();
    assert!(version.copied_mesh_from(None, Some(&hash), 1, first_mesh as u32, copied_mesh as u32));
    assert!(!version.copied_mesh_from(None, Some(&hash), 1, first_mesh as u32, first_mesh as u32),
        "不能认领未进入该草稿的网格");
    let mut copied_target = target.clone();
    copied_target.node.as_mut().unwrap().mesh = Some(copied_mesh as u32);
    assert_eq!(read_mesh(root, &copied_target, &staged).unwrap().0, copied_mesh,
        "新旧目录的选择应读到同一份写时复制结果");
    assert!(read_mesh(root, &wrong_scene, &staged).is_err(), "相同节点编号不得跨场景认领网格");
    draft.source_glb_edits = staged;
    draft.placements.placements[0].translation = [3.0, 0.0, 0.0];
    Arc::make_mut(&mut draft.placements.placements[0].editor).group = "建模".into();
    Arc::make_mut(&mut draft.object_folders).insert("建模".into());
    draft.motion = SceneMotionDocument::from_glb(&path, bytes.clone(), &draft.placements).unwrap();
    draft.motion.create("摆动").unwrap();

    let session = crate::authoring::EditorAuthoringSession { draft: Some(draft.clone()), revision: 9, ..Default::default() };
    let (selected, selected_source, selected_hash) = crate::authoring::mesh_edit::main_scene_source(&session, 0)
        .expect("主场景建模和调权应得到相同的源节点");
    assert!(matches!(selected.key, crate::ui::scene_context_menu::SceneObjectKey::Placement { index: 0, mesh: None, .. }));
    assert_eq!(selected_source.node.as_ref().map(|node| (node.scene, node.index, node.mesh)),
        Some((1, 1, Some(first_mesh as u32))));
    assert_eq!(selected_hash, session.draft.as_ref().unwrap().source_glb_edits.version(&relative).unwrap().content_hash);
    assert!(crate::authoring::mesh_edit::main_scene_source(&session, usize::MAX).is_none());

    let source_batch = SourceGlbSave::prepare(root, &draft.source_glb_edits).unwrap();
    assert!(source_batch.writes.is_empty()); // 主场景不能再产生第二个同路径写项。
    assert_eq!(source_batch.paths, vec![relative.clone()]);
    assert!(draft.source_glb_edits.scene_version(&relative).unwrap().has_deferred_geometry());
    let mut writes = Vec::new();
    let (changed, new_hash, motion, adopted) = prepare_placements_write(root, &draft, &mut writes, &Default::default()).unwrap();
    assert!(!draft.source_glb_edits.scene_version(&relative).unwrap().has_deferred_geometry());
    assert!(changed && new_hash.is_some() && motion.is_some());
    assert_eq!(writes.len(), 1);
    let adopted = adopted.expect("写时复制的 mesh 身份须交还场景草稿");
    assert_ne!(adopted.placements[0].asset_target, draft.placements.placements[0].asset_target);
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    std::fs::write(&path, b"external replacement").unwrap();
    assert!(commit_prepared_writes_checked(writes, |_, target|
        verify_placement_glb_hash(&hash, &file_hash(target)?)).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"external replacement");

    std::fs::write(&path, &bytes).unwrap();
    let mut writes = Vec::new();
    let (_, new_hash, _, _) = prepare_placements_write(root, &draft, &mut writes, &Default::default()).unwrap();
    commit_prepared_writes_checked(writes, |_, target| verify_placement_glb_hash(&hash, &file_hash(target)?))
        .unwrap_or_else(|error| panic!("主场景联合保存失败：{}", error.message()));
    let saved = std::fs::read(&path).unwrap();
    assert_eq!(new_hash.unwrap(), bytes_hash(&saved));
    assert_eq!(read_scene_placements(&saved, &relative).unwrap().placements, adopted.placements);
    assert_eq!(feathrise_editor_scene_glb::placement_folders::read_glb(&saved).unwrap(), *draft.object_folders);
    let saved_document = GlbStructure::from_bytes(&saved).unwrap();
    assert_eq!(saved_document.primitive_geometry(1, 0).unwrap().0, moved);
    let output = Glb::from_slice(&saved).unwrap();
    let json: Value = serde_json::from_slice(&output.json).unwrap();
    assert_eq!(json["nodes"][1]["extras"]["vendor_node"], json!({"keep": true}));
    assert_eq!(json["nodes"][2]["mesh"], json!(0));
}

// 空文件夹与带关键帧的动画改名同存时，摆放没有变化。外链冲突后两笔编辑仍须独立撤销、重做。
#[test]
fn folder_and_keyed_clip_retry_keeps_history_without_marking_placements_changed() {
    use crate::authoring::{EditorAuthoringSession, drive_undo_redo_to_completion, source_glbs::SourceGlbEdits};
    use crate::resources::SceneEditorState;
    use crate::ui::scene_objects::{SceneObjectState, create_folder};
    use crate::viewport::placement_move::interaction_tests::{batch_undo_resources, record};
    use bevy::{
        asset::AssetPlugin,
        prelude::{App, MinimalPlugins},
        tasks::block_on,
    };
    use feathrise_editor_scene_io::SCENE_IO;
    use std::fs;

    let temporary = super::super::tests::SaveTransactionTestDirectory::new();
    let root = &temporary.path;
    let mut draft = crate::authoring::test_heightfield_draft(Arc::new(vec![0; 121]));
    draft.placement_glb_hash = Some(String::new());
    draft.placements.schema_version = SCENE_SCHEMA_VERSION;
    draft.placements.placements.push(record());
    let id = draft.placements.placements[0].id.clone();
    let relative = draft.placements_path();
    let path = root.join(&relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let bytes = write_scene_placements_glb(&draft.placements, &relative, None).unwrap();
    let mut motion = SceneMotionDocument::from_glb(&path, bytes.clone(), &draft.placements).unwrap();
    let clip = motion.create("抬升").unwrap().id().to_owned();
    let track = SceneMotionTrack {
        placement_id: id.clone(),
        duration_seconds: 2.0,
        playback: SceneMotionPlayback::Once,
        position: vec![
            SceneMotionKey { time: 0.0, value: [0.0; 3] },
            SceneMotionKey { time: 2.0, value: [0.0, 3.0, 0.0] },
        ],
        rotation: vec![],
        scale: vec![],
        material: Default::default(),
        curves: Default::default(),
        supports_material: false,
        collider: None,
    };
    motion.replace(&id, Some(track.clone()));
    let (bytes, _) = motion.encode_glb(&path, bytes, &draft.placements, false).unwrap();
    let mut glb = Glb::from_slice(&bytes).unwrap();
    let mut json: Value = serde_json::from_slice(&glb.json).unwrap();
    json["images"] = json!([{"uri":"tile.png"}]);
    glb.json = Cow::Owned(serde_json::to_vec(&json).unwrap());
    let image = path.with_file_name("tile.png");
    let original_image = encode_density_png(&[64], [1, 1]).unwrap();
    fs::write(&image, &original_image).unwrap();
    let vendor = b"\x04\0\0\0VEND\x01\x02\x03\x04";
    let mut source = glb.to_vec().unwrap();
    source.extend_from_slice(vendor);
    let length = source.len() as u32;
    source[8..12].copy_from_slice(&length.to_le_bytes());
    fs::write(&path, source).unwrap();

    let open = || block_on((SCENE_IO.read_main_scene_glb)(path.clone(), relative.clone())).unwrap();
    let opened = open();
    assert!(!opened.external.is_empty());
    let external_digest = opened.external.version_digest().to_owned();
    assert_eq!(opened.motion.get_for(&clip, &id), Some(&track));
    draft.placements = opened.placements;
    draft.placement_glb_hash = Some(opened.digest.clone());
    draft.source_glb_edits =
        SourceGlbEdits::for_scene(relative.clone(), opened.digest.clone(), opened.external)
            .with_placement_basis(opened.placement_basis);
    draft.motion = opened.motion;
    draft.object_folders = opened.folders;
    let mut editor = SceneEditorState {
        open: true,
        selected_scene_id: Some(draft.scene_id.clone()),
        ..Default::default()
    };
    let mut objects = SceneObjectState::default();
    let mut session = EditorAuthoringSession { draft: Some(draft), ..Default::default() };
    create_folder(&mut objects, &mut session, &mut editor, "待布置", None).unwrap();
    session.rename_scene_motion_clip(&clip, "开门").unwrap();

    let save = |session: &EditorAuthoringSession, conflict: bool| -> Result<String, DraftSaveError> {
        let draft = session.draft.as_ref().unwrap();
        let mut writes = Vec::new();
        let (changed, hash, motion, adopted) = prepare_placements_write(root, draft, &mut writes, &Default::default())?;
        assert!(!changed && adopted.is_none());
        assert_eq!(motion.unwrap().clip_name_for(&clip), Some("开门"));
        assert_eq!(writes.len(), 1);
        assert_eq!(writes[0].path, path);
        if conflict {
            // 外部作者恰在候选完成后替换贴图，直到原子替换前才有机会发现。
            fs::write(&image, encode_density_png(&[128], [1, 1]).unwrap()).unwrap();
        }
        (SCENE_IO.commit)(SaveBatch {
            root,
            writes,
            deletions: &[],
            access: None,
            check_source: &|target| check_scene_file(&draft.source_glb_edits, &relative, target, &opened.digest),
        })?;
        Ok(hash.unwrap())
    };
    let error = save(&session, true).unwrap_err();
    assert!(error.to_string().contains("外部资源"));
    assert_eq!(error.conflict_path(), Some(path.as_path()));
    assert!(error.rollback_complete() && error.reload_asset_paths().is_empty());
    assert_eq!(fs::read(&path).unwrap(), *opened.bytes);
    assert_eq!((session.undo.len(), session.redo.len()), (2, 0));
    fs::write(&image, original_image).unwrap();

    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default()))
        .init_resource::<crate::ui::placement_instances::PlacementInstanceIndex>()
        .insert_resource(editor)
        .insert_resource(objects)
        .insert_resource(session);
    batch_undo_resources(&mut app);
    for (undoing, depth, name) in
        [(true, 1, "抬升"), (true, 0, "抬升"), (false, 1, "抬升"), (false, 2, "开门")]
    {
        let mut editor = app.world_mut().resource_mut::<SceneEditorState>();
        editor.undo_requested = undoing;
        editor.redo_requested = !undoing;
        drive_undo_redo_to_completion(&mut app);
        let session = app.world().resource::<EditorAuthoringSession>();
        assert_eq!((session.undo.len(), session.redo.len()), (depth, 2 - depth));
        let draft = session.draft.as_ref().unwrap();
        assert_eq!(draft.object_folders.contains("待布置"), depth != 0);
        assert_eq!(draft.motion.clip_name_for(&clip), Some(name));
        assert_eq!(draft.motion.get_for(&clip, &id), Some(&track));
    }

    let session = app.world().resource::<EditorAuthoringSession>();
    let hash = save(session, false).unwrap();
    let saved = open();
    assert!(saved.bytes.ends_with(vendor));
    assert_ne!(saved.digest, opened.digest);
    assert_eq!(saved.digest, hash);
    let draft = session.draft.as_ref().unwrap();
    assert_eq!(saved.placements.placements, draft.placements.placements);
    assert_eq!(saved.folders, draft.object_folders);
    assert_eq!(feathrise_editor_scene_glb::placement_folders::read_glb(&saved.bytes).unwrap(), *draft.object_folders);
    assert_eq!(saved.motion.clip_name_for(&clip), Some("开门"));
    assert_eq!(saved.motion.get_for(&clip, &id), Some(&track));
    assert_eq!(saved.external.version_digest(), external_digest);
    saved.external.check_disk().unwrap();
}
