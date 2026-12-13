//! 场景权重的真实源事务回归；显示票据尚未接入，本文件不冒充实窗证明。

use super::*;
use super::super::{input, resources::{Key, PreparedSession, Reason, Session, Source, Stroke, WeightEditor},
    skeleton::BoneTargets, systems};
use crate::{authoring::{EditorAuthoringSession, source_glbs::SourceNodeAddress},
    resources::SceneEditorState, ui::{asset_preview::{AssetPreviewState, AssetPreviewWorkspace, DocumentState,
        weights::preview::WeightPreview}, gltf_browser::{EditorGltfBrowserState, EditorGltfMeshSelection},
        sidebars::SceneEditorSidebarState, vegetation_preset_editor::VegetationPresetEditorState}};
use bevy::{gltf::Gltf, prelude::*};
use feathrise_editor_glb_model::weights::{EditRequest, Operation, Tool, WeightDocument, WeightOperations};
use std::{path::PathBuf, sync::{Arc, atomic::AtomicBool}, time::{Duration, Instant}};

/// 仅在单项独占测试进程绑定临时工程；不借用用户场景或正式资源。
pub(super) struct OwnedRoot(pub(super) PathBuf);
impl OwnedRoot {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("feathrise-scene-weights-{}-{}", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        feathrise_editor_core::set_runtime_test_asset_root(Some(root.clone()));
        Self(root)
    }
}
impl Drop for OwnedRoot {
    fn drop(&mut self) {
        feathrise_editor_core::set_runtime_test_asset_root(None);
        let temporary = std::env::temp_dir().canonicalize().ok();
        let prefix = format!("feathrise-scene-weights-{}-", std::process::id());
        if self.0.parent() == temporary.as_deref()
            && self.0.file_name().is_some_and(|name| name.to_string_lossy().starts_with(&prefix))
        { let _ = std::fs::remove_dir_all(&self.0); } // 只回收当前测试进程刚创建的临时根。
    }
}

fn decoded(operations: WeightOperations, bytes: &[u8]) -> Arc<dyn WeightDocument> {
    let structure = feathrise_editor_animation_model::data::GlbStructure::from_bytes(bytes).unwrap();
    bevy::tasks::block_on((operations.load_structure)(Arc::new(structure), 0, Arc::new(AtomicBool::new(false)))).unwrap()
}

fn app() -> App {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, bevy::asset::AssetPlugin::default(), feathrise_editor_glb::GlbEditorPlugin))
        .add_message::<AssetEvent<Gltf>>()
        .init_resource::<AssetPreviewWorkspace>().init_resource::<AssetPreviewState>()
        .init_resource::<VegetationPresetEditorState>().init_resource::<DocumentState>()
        .init_resource::<SceneEditorSidebarState>().init_resource::<WeightPreview>().init_resource::<Assets<Mesh>>()
        .init_resource::<EditorGltfBrowserState>().init_resource::<crate::authoring::AuthoringRetirement>()
        .init_resource::<crate::authoring::TerrainBrushStroke>()
        .init_resource::<crate::authoring::WaterBrushStroke>()
        .init_resource::<crate::authoring::WaterPreviewState>()
        .init_resource::<crate::authoring::WaterFileHandoff>()
        .init_resource::<crate::authoring::WaterNetworkEditState>()
        .init_resource::<crate::resources::SceneCreationTask>()
        .init_resource::<crate::resources::SceneDeletionTask>()
        .add_systems(Update, crate::ui::close::finish_scene_editor_close)
        .add_systems(PostUpdate, systems::poll);
    crate::ui::scene_source_glb::install_test_transactions(&mut app);
    app
}

pub(super) fn fixture(cancel_stroke: bool) -> (OwnedRoot, App, Vec<u8>) {
    bevy::tasks::AsyncComputeTaskPool::get_or_init(Default::default);
    bevy::tasks::IoTaskPool::get_or_init(Default::default);
    let root = OwnedRoot::new();
    let original = super::super::validation::tree::fixture().unwrap();
    std::fs::write(root.0.join("fixture.glb"), &original).unwrap();

    let mut app = app();
    let operations = *app.world().resource::<WeightOperations>();
    let doc = decoded(operations, &original);
    assert_eq!(doc.surface_count(), 1);
    let info = doc.surface(0);
    assert_eq!((info.node, info.mesh, info.primitive), (65, 0, 0));
    let mut draft = crate::authoring::test_heightfield_draft(vec![0; 121].into());
    let scene = draft.scene_id.clone();
    draft.placements.placements.push(serde_json::from_value(serde_json::json!({
        "id": "actor", "asset_path": "fixture.glb", "translation": [0., 0., 0.],
        "yaw_degrees": 0., "scale": [1., 1., 1.]
    })).unwrap());
    let mesh = EditorGltfMeshSelection { placement_id: "actor".into(), node_path: vec!["FixtureMesh".into()],
        mesh_name: "FixtureMesh".into(), mesh_index: Some(0), node_index: Some(65), valid: true,
        orphaned_water_binding: false, empty_source_folder: false };
    let object = SceneObjectTarget { scene_id: scene.clone(), revision: 7,
        key: SceneObjectKey::Placement { index: 0, id: "actor".into(), mesh: Some(mesh) },
        name: "FixtureMesh".into(), hidden: false, locked: false, copyable: false };
    let source = SourceGlbTarget { path: "fixture.glb".into(), node: Some(SourceNodeAddress {
        scene: 0, index: 65, path: vec!["FixtureMesh".into()].into(), mesh: Some(0) }), world: Mat4::IDENTITY };
    let (_, hash, _) = bevy::tasks::block_on(source_glbs::freeze_source_async(&root.0, &draft.source_glb_edits, "fixture.glb")).unwrap();
    let origin = SceneSource { root: root.0.clone(), object, source, edits: draft.source_glb_edits.clone(),
        primitive: None, expected_hash: Some(hash.clone()) };
    let frozen = Arc::new(FrozenSceneSource { origin, hash });
    let key = Key { root: root.0.clone(), path: "fixture.glb".into(), tab: 0, scene: Some((scene.clone(), "actor".into())) };
    let mut weight_session = Session::with_prepared(key.clone(), Handle::default(),
        PreparedSession::new(doc, &AtomicBool::new(false)).unwrap(),
        Source::Scene { frozen: frozen.clone(), root: Entity::PLACEHOLDER, world: Mat4::IDENTITY });
    weight_session.joint = 64;
    weight_session.drafts[0].selection = vec![1].into();
    let locks = weight_session.current_locks().clone();
    let mut weights = WeightEditor { session: Some(weight_session), ..default() };
    if cancel_stroke {
        let session = weights.session.as_mut().unwrap();
        session.set_tool(Tool::Add);
        session.visible_only = false;
        session.strength = 1.;
        let view = feathrise_editor_core::view_projection::ViewProjection::from_view(Projection::default(),
            Transform::from_xyz(0., 0., 3.).looking_at(Vec3::ZERO, Vec3::Y).to_matrix(), Vec2::new(800., 600.), 1.).unwrap();
        let point = view.project(Vec3::new(0.5, 0., 0.)).unwrap();
        let brush = session.brush();
        let operation = || Operation::Paint { view, dabs: vec![point], brush: brush.clone(), pose: None };
        let check = session.doc.prepare(EditRequest { surface: 0, before: session.drafts[0].weights.clone(),
            selection: session.drafts[0].selection.clone(), joint: 64, operation: operation(), heat_peers: Vec::new() },
            &AtomicBool::new(false)).unwrap();
        assert!(check.weights[1].weight(64) > 0., "测试笔刷本身必须能修改实际顶点");
        let queued = operation();
        let stroke = Stroke { surface: 0, document: Arc::downgrade(&session.doc),
            before: session.drafts[0].weights.clone(), brush, view, latest: point, last_queued: point,
            dabs: Default::default(), extend: false, released: false, cancelled: false, cancelled_by_user: false, problem: None };
        weights.stroke = Some(stroke);
        systems::queue(&mut weights, queued, Reason::Stroke);
        app.init_resource::<crate::ui::asset_preview::AssetPreviewNavigation>()
            .init_resource::<ButtonInput<MouseButton>>().init_resource::<ButtonInput<KeyCode>>()
            .init_resource::<BoneTargets>().add_systems(Update, input::input);
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Escape);
    } else {
        // 模拟已确认的数值操作，从权重唯一后台槽出发而非预先改写结果。
        systems::queue(&mut weights, Operation::Set { joint: 64, amount: 1., locks }, Reason::Edit);
    }
    let editor = SceneEditorState { open: true, close_requested: true, selected_scene_id: Some(scene), ..default() };
    let authoring = EditorAuthoringSession { draft: Some(draft), revision: 7, ..default() };
    app.insert_resource(editor).insert_resource(authoring).insert_resource(weights);
    app.world_mut().resource_mut::<EditorGltfBrowserState>().selected_placement_id = Some("other".into());
    (root, app, original)
}

fn motion_track(y: f32) -> crate::authoring::scene_motion::SceneMotionTrack {
    use crate::authoring::scene_motion::{SceneMotionKey, SceneMotionPlayback, SceneMotionTrack};
    SceneMotionTrack {
        placement_id: "actor".into(), duration_seconds: 2.0, playback: SceneMotionPlayback::Once,
        position: vec![SceneMotionKey { time: 0.0, value: [2.0, 0.0, 0.0] },
            SceneMotionKey { time: 1.0, value: [2.0, y, 0.0] }],
        rotation: Vec::new(), scale: Vec::new(), material: Default::default(),
        curves: Default::default(), supports_material: false, collider: None,
    }
}

/// 构造主场景原生蒙皮：两个摆放共享源 mesh，保存时目标节点需要写时复制。
fn main_fixture() -> (OwnedRoot, App, Vec<u8>, String) {
    use bevy::gltf::gltf::binary::Glb;
    use feathrise_scene_content::{authoring_io::bytes_hash, read_scene_placements, SCENE_SCHEMA_VERSION};
    use std::borrow::Cow;
    bevy::tasks::AsyncComputeTaskPool::get_or_init(Default::default);
    bevy::tasks::IoTaskPool::get_or_init(Default::default);
    let root = OwnedRoot::new();
    let mut draft = crate::authoring::test_heightfield_draft(vec![0; 121].into());
    let scene = draft.scene_id.clone();
    draft.placement_glb_hash = Some(String::new()); // 夹具使用主场景 GLB 而非旧 JSON 摆放源。
    let relative = draft.placements_path();
    let path = root.0.join(&relative);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path.parent().unwrap().join(feathrise_scene_content::SCENE_MANIFEST_FILE_NAME), b"{}").unwrap();
    let fixture = super::super::validation::tree::fixture().unwrap();
    let mut glb = Glb::from_slice(&fixture).unwrap();
    let mut json: serde_json::Value = serde_json::from_slice(&glb.json).unwrap();
    json["nodes"][65]["extras"] = serde_json::json!({"feathrise_id": "actor"});
    json["nodes"].as_array_mut().unwrap().push(serde_json::json!({"name":"Witness", "mesh":0,"skin":0,
        "translation":[4.0,0.0,0.0], "extras":{"feathrise_id":"witness"}}));
    json["nodes"].as_array_mut().unwrap().push(serde_json::json!({"name":"SceneMarker", "extras":{
        "feathrise_scene_id": scene.to_string(), "feathrise_scene_version": SCENE_SCHEMA_VERSION }}));
    json["scenes"][0]["nodes"].as_array_mut().unwrap().extend([serde_json::json!(66), serde_json::json!(67)]);
    glb.json = Cow::Owned(serde_json::to_vec(&json).unwrap());
    let original = glb.to_vec().unwrap();
    std::fs::write(&path, &original).unwrap();
    let hash = bytes_hash(&original);
    let external = bevy::tasks::block_on(feathrise_editor_animation_model::data::GlbExternalSnapshot::capture_async(
        &path, Arc::new(original.clone()))).unwrap();
    draft.source_glb_edits = SourceGlbEdits::for_scene(relative.clone(), hash.clone(), external);
    draft.placement_glb_hash = Some(hash);
    draft.placements = read_scene_placements(&original, &relative).unwrap();
    assert_eq!(draft.placements.placements[0].id, "actor");
    draft.motion = crate::authoring::scene_motion::SceneMotionDocument::from_glb(&path, original.clone(), &draft.placements).unwrap();
    draft.motion.create("联合保存动作").unwrap();
    // 关键帧经过真实场景动画写入路径，不能将空片段草稿误认为 GLB animations。
    draft.motion.replace("actor", Some(motion_track(1.0)));
    draft.placements.placements[0].translation = [2.0, 0.0, 0.0];

    let object = SceneObjectTarget { scene_id: scene.clone(), revision: 7,
        key: SceneObjectKey::Placement { index: 0, id: "actor".into(), mesh: None },
        name: "FixtureMesh".into(), hidden: false, locked: false, copyable: false };
    let source = resolve_source_target(&object, &draft, false).unwrap();
    assert_eq!(source.node.as_ref().map(|node| (node.scene, node.index, node.mesh)), Some((0, 65, Some(0))));
    let expected_hash = draft.source_glb_edits.scene_content_hash(&relative).unwrap();
    let primitive = selected_primitive(&object, &draft).unwrap();
    let origin = SceneSource { root: root.0.clone(), object, source, edits: draft.source_glb_edits.clone(),
        primitive, expected_hash: Some(expected_hash.clone()) };
    let frozen = Arc::new(FrozenSceneSource { origin, hash: expected_hash });
    let mut app = app();
    let operations = *app.world().resource::<WeightOperations>();
    let doc = decoded(operations, &original);
    let mut prepared = PreparedSession::new(doc, &AtomicBool::new(false)).unwrap();
    prepared.select_scene_surface(65, 0, primitive, &AtomicBool::new(false)).unwrap();
    let key = Key { root: root.0.clone(), path: relative.clone(), tab: 0, scene: Some((scene.clone(), "actor".into())) };
    let mut session = Session::with_prepared(key, Handle::default(), prepared,
        Source::Scene { frozen, root: Entity::PLACEHOLDER, world: Mat4::IDENTITY });
    session.joint = 64;
    session.drafts[session.surface].selection = vec![1].into();
    let locks = session.current_locks().clone();
    let mut weights = WeightEditor { session: Some(session), ..default() };
    systems::queue(&mut weights, Operation::Set { joint: 64, amount: 1.0, locks }, Reason::Edit);
    app.insert_resource(SceneEditorState { open: true, dirty: true, selected_scene_id: Some(scene), ..default() })
        .insert_resource(EditorAuthoringSession { draft: Some(draft), revision: 7, ..default() })
        .insert_resource(weights);
    app.world_mut().resource_mut::<EditorGltfBrowserState>().selected_placement_id = Some("actor".into());
    (root, app, original, relative)
}

/// 使用真实保存入口和完成轮询，避免把模拟的哈希或修订当作磁盘回执。
fn install_scene_save(app: &mut App) {
    use bevy::{asset::AssetApp, world_serialization::WorldAsset};
    use crate::authoring::{DraftSaveTask, GlobalEnvironmentAuthoringState, GlobalEnvironmentSaveTask,
        PlacementTerrainFollowState, PlacementWaterEvidenceRegistry, PortalPreviewHandoff,
        TerrainExternalChangeState, VegetationCompileState, WaterPreviewState};
    use feathrise_scene::{DynamicWaterRebuildRequest, DynamicWaterStatus, ScenePlacementRebuildRequest,
        ScenePlacementRuntimeStatus, ScenePortalRuntimeStatus};
    use feathrise_scene_content::{ActiveDynamicScene, SceneManifestAsset, ScenePlacementsAsset, ScenePortalsAsset,
        SceneSurfaceAsset, SceneVegetationAsset, SceneWaterAsset};
    app.init_asset::<WorldAsset>().init_asset::<SceneManifestAsset>().init_asset::<ScenePlacementsAsset>()
        .init_asset::<ScenePortalsAsset>().init_asset::<SceneSurfaceAsset>().init_asset::<SceneVegetationAsset>()
        .init_asset::<SceneWaterAsset>().init_resource::<DraftSaveTask>()
        .init_resource::<GlobalEnvironmentAuthoringState>().init_resource::<GlobalEnvironmentSaveTask>()
        .init_resource::<VegetationCompileState>().init_resource::<ActiveDynamicScene>()
        .init_resource::<DynamicWaterStatus>().init_resource::<ScenePlacementRuntimeStatus>()
        .init_resource::<ScenePortalRuntimeStatus>().init_resource::<PlacementTerrainFollowState>()
        .init_resource::<PlacementWaterEvidenceRegistry>().init_resource::<WaterPreviewState>()
        .init_resource::<crate::ui::placement_water::PlacementInstanceIndex>()
        .init_resource::<PortalPreviewHandoff>().init_resource::<TerrainExternalChangeState>()
        .add_message::<DynamicWaterRebuildRequest>().add_message::<ScenePlacementRebuildRequest>()
        .add_systems(Update, (crate::authoring::reconcile_following_placements,
            crate::authoring::start_draft_save, crate::authoring::poll_draft_save).chain());
}

fn save_scene_until(app: &mut App, sequence: u64) {
    app.world_mut().resource_mut::<SceneEditorState>().save_requested = true;
    let deadline = Instant::now() + Duration::from_secs(45);
    loop {
        app.update();
        let authoring = app.world().resource::<EditorAuthoringSession>();
        if authoring.successful_save_sequence == sequence { break; }
        let editor = app.world().resource::<SceneEditorState>();
        assert!(Instant::now() < deadline, "真实主场景保存未完成：{}", editor.status);
        assert!(editor.save_requested || authoring.saving, "真实主场景保存失败：{}", editor.status);
        std::thread::yield_now();
    }
    app.update(); // 权重系统读取同一实际保存回执，不直接构造成功状态。
}

#[test]
#[ignore = "独占进程运行：真实主场景权重、摆放与动作联合保存及外部冲突"]
fn main_scene_weight_save_rebases_real_copy_and_preserves_conflicting_draft() {
    let (root, mut app, original, relative) = main_fixture();
    let first_clip = app.world().resource::<EditorAuthoringSession>().draft.as_ref().unwrap()
        .motion.active_clip_id().unwrap().to_owned();
    until_receipt(&mut app);
    let (old_mesh, staged_hash) = {
        let authoring = app.world().resource::<EditorAuthoringSession>();
        let staged = &authoring.draft.as_ref().unwrap().source_glb_edits;
        let weights = app.world().resource::<WeightEditor>();
        let source = weights.scene_handoff.as_ref().unwrap().source.upgrade().unwrap();
        let old_mesh = source.origin.source.node.as_ref().unwrap().mesh.unwrap();
        (old_mesh, staged.version(&relative).unwrap().content_hash.clone())
    };
    install_scene_save(&mut app);
    save_scene_until(&mut app, 1);
    let (first_proof, first_hash) = {
        let weights = app.world().resource::<WeightEditor>();
        let handoff = weights.scene_handoff.as_ref().unwrap();
        (handoff.saved.clone().unwrap(), handoff.expected_hash.clone())
    };
    let second_clip = app.world_mut().resource_scope(|world, mut authoring: Mut<EditorAuthoringSession>| {
        let id = authoring.new_scene_motion_clip("再次保存动作").unwrap();
        authoring.draft.as_mut().unwrap().motion.replace("actor", Some(motion_track(2.0)));
        authoring.mark_changed(&mut world.resource_mut::<SceneEditorState>());
        id
    });
    app.update(); // 先让原会话认领这一笔实际动作历史，再发起下一次保存。
    save_scene_until(&mut app, 2);
    let (origin, proof, expected_hash, retained) = {
        let weights = app.world().resource::<WeightEditor>();
        assert!(!weights.commit_failed, "{}", weights.notice);
        let handoff = weights.scene_handoff.as_ref().expect("实际保存回执应保留权重交接");
        let proof = handoff.saved.clone().expect("主场景联合保存必须持有 staged 核验来源");
        assert!(Arc::ptr_eq(&proof, &first_proof), "连续保存必须沿用同一已确认权重来源");
        assert_ne!(handoff.expected_hash, first_hash);
        assert_ne!(handoff.expected_hash, staged_hash, "摆放和动作修改使最终文件版本不同");
        let retained = weights.session.as_ref().unwrap().doc.clone();
        let source = handoff.source.upgrade().unwrap();
        let authoring = app.world().resource::<EditorAuthoringSession>();
        let editor = app.world().resource::<SceneEditorState>();
        let browser = app.world().resource::<EditorGltfBrowserState>();
        let origin = source.origin.rebind(editor, authoring, browser, Some(&proof)).unwrap();
        assert_ne!(origin.source.node.as_ref().unwrap().mesh, Some(old_mesh));
        (origin.with_expected_hash(handoff.expected_hash.clone()), proof, handoff.expected_hash.clone(), retained)
    };
    let operations = *app.world().resource::<WeightOperations>();
    let cancel = Arc::new(AtomicBool::new(false));
    let (frozen, document, (node, mesh, _)) = bevy::tasks::block_on(origin.clone().load(operations, cancel.clone())).unwrap();
    assert_eq!(frozen.hash, expected_hash);
    assert_eq!(node, 65);
    assert_ne!(mesh, old_mesh as usize);
    bevy::tasks::block_on(proof.verify(&origin.source, document.as_ref(), operations, cancel.clone())).unwrap();
    let actor = document.surfaces().find(|surface| surface.node == 65).unwrap();
    let witness = document.surfaces().find(|surface| surface.node == 66).unwrap();
    assert_eq!(actor.original[1].weight(64), 1.0);
    assert_eq!(witness.original[1].weight(64), 0.0);
    let saved = std::fs::read(root.0.join(&relative)).unwrap();
    assert_ne!(saved, original);
    let placements = feathrise_scene_content::read_scene_placements(&saved, &relative).unwrap();
    assert_eq!(placements.placements[0].translation, [2.0, 0.0, 0.0]);
    // 场景动作还可能以 extras 保存空片段；回读必须走正式接口并核对两次保存的真实轨道。
    let motion = crate::authoring::scene_motion::SceneMotionDocument::from_glb(
        &root.0.join(&relative), saved.clone(), &placements).unwrap();
    for (id, name, y) in [(first_clip.as_str(), "联合保存动作", 1.0), (second_clip.as_str(), "再次保存动作", 2.0)] {
        assert_eq!(motion.clip_name_for(id), Some(name));
        assert_eq!(motion.get_for(id, "actor").expect("保存后必须重读到目标摆放轨道").position,
            motion_track(y).position);
    }
    let mut wrong = origin.source.clone();
    wrong.node.as_mut().unwrap().index = 66;
    assert!(!proof.matches_target(&wrong), "同 mesh 的其他摆放不能认领目标节点");
    assert!(bevy::tasks::block_on(proof.verify(&origin.source, document.as_ref(), operations,
        Arc::new(AtomicBool::new(true)))).is_err());

    let mut external = feathrise_editor_animation_model::data::GlbStructure::from_bytes(&saved).unwrap();
    external.rename_mesh(mesh, "外部修改").unwrap();
    std::fs::write(root.0.join(&relative), external.encode().unwrap()).unwrap();
    assert!(bevy::tasks::block_on(origin.load(operations, cancel)).is_err(), "外部改盘不能继承保存回执");
    let weights = app.world().resource::<WeightEditor>();
    assert!(Arc::ptr_eq(&weights.session.as_ref().unwrap().doc, &retained));
    assert_eq!(weights.session.as_ref().unwrap().drafts[0].selection.as_ref(), &[1]);
}

#[test]
#[ignore = "独占进程运行：真实主场景保存遇到外部改盘"]
fn main_scene_weight_save_conflict_keeps_staged_weights() {
    let (root, mut app, original, relative) = main_fixture();
    until_receipt(&mut app);
    let staged = app.world().resource::<EditorAuthoringSession>().draft.as_ref().unwrap()
        .source_glb_edits.version(&relative).unwrap().bytes.clone();
    let mut external = feathrise_editor_animation_model::data::GlbStructure::from_bytes(&original).unwrap();
    external.rename_mesh(0, "外部修改").unwrap();
    let external = external.encode().unwrap();
    std::fs::write(root.0.join(&relative), &external).unwrap();
    install_scene_save(&mut app);
    app.world_mut().resource_mut::<SceneEditorState>().save_requested = true;
    let deadline = Instant::now() + Duration::from_secs(45);
    let mut started = false;
    loop {
        app.update();
        let authoring = app.world().resource::<EditorAuthoringSession>();
        let editor = app.world().resource::<SceneEditorState>();
        started |= authoring.saving || app.world().resource::<crate::authoring::DraftSaveTask>().ticket != 0;
        assert_eq!(authoring.successful_save_sequence, 0, "外部修改不能产生保存成功回执");
        if started && !authoring.saving && !editor.save_requested { break; }
        assert!(Instant::now() < deadline, "外部冲突保存未结束：{}", editor.status);
        assert!(editor.save_requested || authoring.saving, "保存未进入真实事务：{}", editor.status);
        std::thread::yield_now();
    }
    let authoring = app.world().resource::<EditorAuthoringSession>();
    let current = &authoring.draft.as_ref().unwrap().source_glb_edits.version(&relative).unwrap().bytes;
    assert!(Arc::ptr_eq(current, &staged), "失败必须保留原 staged 版本");
    assert!(app.world().resource::<SceneEditorState>().dirty);
    let weights = app.world().resource::<WeightEditor>();
    assert_eq!(weights.session.as_ref().unwrap().drafts[0].weights[1].weight(64), 1.0);
    assert_eq!(weights.session.as_ref().unwrap().drafts[0].selection.as_ref(), &[1]);
    assert_eq!(std::fs::read(root.0.join(&relative)).unwrap(), external);
}

pub(super) fn until_receipt(app: &mut App) {
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        app.update();
        if !app.world().resource::<WeightEditor>().busy() { return; }
        assert!(Instant::now() < end, "场景权重源事务未返回：{}", app.world().resource::<WeightEditor>().notice);
        std::thread::yield_now();
    }
}

#[test]
#[ignore = "独占进程运行：绑定临时工程并真实读取蒙皮来源"]
fn scene_weight_source_resolves_selected_node_and_primitive() {
    let (_root, app, _) = fixture(false);
    let weights = app.world().resource::<WeightEditor>();
    let session = weights.session.as_ref().unwrap();
    let Source::Scene { frozen, .. } = &session.source else { unreachable!() };
    let origin = frozen.origin.clone();
    let operations = *app.world().resource::<WeightOperations>();
    let cancel = Arc::new(AtomicBool::new(false));
    let (frozen, doc, (node, mesh, primitive)) =
        bevy::tasks::block_on(origin.clone().load(operations, cancel.clone())).unwrap();
    assert_eq!((node, mesh, primitive), (65, 0, None));
    let mut prepared = PreparedSession::new(doc, &cancel).unwrap();
    prepared.select_scene_surface(node, mesh, primitive, &cancel).unwrap();
    assert!(prepared.select_scene_surface(node, mesh, Some(99), &cancel).is_err());
    let session = Session::with_prepared(session.key.clone(), Handle::default(), prepared,
        Source::Scene { frozen: Arc::new(frozen), root: Entity::PLACEHOLDER, world: Mat4::IDENTITY });
    assert_eq!((session.doc.surface(session.surface).node, session.doc.surface(session.surface).mesh), (65, 0));
    let mut wrong = origin;
    wrong.source.node.as_mut().unwrap().index = 0;
    assert!(bevy::tasks::block_on(wrong.load(operations, cancel)).is_err(),
        "不同节点不能借用选中来源的路径和文件摘要");
}

#[test]
#[ignore = "独占进程运行：真实 Escape 输入及延迟权重回执"]
fn escaped_weight_task_reports_weight_cancellation_and_restores_previous_draft() {
    use super::super::resources::WorkPhase;
    use std::sync::atomic::Ordering;

    let (root, mut app, original) = fixture(true);
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let ready = app.world().resource::<WeightEditor>().work.as_ref().is_some_and(|work|
            matches!(&work.phase, WorkPhase::Compute(task) if task.is_finished()));
        if ready { break; }
        assert!(Instant::now() < deadline, "原笔画计算未结束");
        std::thread::yield_now();
    }
    let (release, waiting) = std::sync::mpsc::sync_channel::<()>(1);
    let cancel = {
        let mut state = app.world_mut().resource_mut::<WeightEditor>();
        // 已完成的上一批确实改变了草稿；取消下一批必须沿原 History 回滚到按下时版本。
        let session = state.session.as_mut().unwrap();
        let mut partial = session.drafts[0].weights.to_vec();
        partial[1] = feathrise_editor_glb_model::weights::VertexWeights {
            joints: [64, 0, 0, 0], weights: [1.0, 0.0, 0.0, 0.0],
        };
        let _ = session.set_weights(0, partial.into());
        let work = state.work.as_mut().unwrap();
        let cancel = work.cancel.clone();
        let worker_cancel = cancel.clone();
        work.phase = WorkPhase::Compute(bevy::tasks::AsyncComputeTaskPool::get().spawn(async move {
            waiting.recv().unwrap();
            if worker_cancel.load(Ordering::Acquire) { Err("已取消人形绑骨任务".into()) }
            else { Err("测试没有收到取消".into()) }
        }));
        cancel
    };
    app.update(); // 实际权重输入系统消费 Escape，而非直接改写取消状态。
    assert!(!app.world().resource::<ButtonInput<KeyCode>>().just_pressed(KeyCode::Escape));
    assert!(cancel.load(Ordering::Acquire));
    assert!(app.world().resource::<WeightEditor>().stroke.as_ref().unwrap().cancelled_by_user);
    assert_eq!(app.world().resource::<WeightEditor>().stroke_error("真实读取失败".into()), "真实读取失败",
        "用户取消不能掩盖同时发生的实际错误");
    release.send(()).unwrap();
    until_receipt(&mut app);
    let state = app.world().resource::<WeightEditor>();
    assert!(!state.dirty() && !state.commit_failed);
    assert_eq!(state.session.as_ref().unwrap().drafts[0].weights[1].weight(64), 0.0);
    assert!(state.notice.contains("本笔已取消"), "{}", state.notice);
    assert!(!state.notice.contains("人形绑骨"));
    assert_eq!(std::fs::read(root.0.join("fixture.glb")).unwrap(), original);
}

#[test]
#[ignore = "独占进程运行：绑定临时工程资产根，执行真实场景源事务"]
fn confirmed_scene_weight_transaction_finishes_after_close_and_rejects_external_change() {
    // 真实编码和源事务，但尚无场景显示票据：只证明事务，不作为画布或实窗验收。
    let (root, mut app, original) = fixture(false);
    app.update();
    assert!(app.world().resource::<SceneEditorState>().open
        && app.world().resource::<SceneEditorState>().close_requested,
        "真实 F12 关闭系统必须等待尚未入栈的权重操作");
    until_receipt(&mut app);
    let authoring = app.world().resource::<EditorAuthoringSession>();
    assert_eq!(authoring.revision, 8);
    assert!(matches!(authoring.undo.last(), Some(EditorCommand::SourceGlbsChanged {
        weight_origin: Some((path, 0, 65)), .. }) if path == "fixture.glb"));
    let staged = authoring.draft.as_ref().unwrap().source_glb_edits.version("fixture.glb").unwrap().bytes.clone();
    assert_ne!(staged.as_slice(), original.as_slice());
    assert_eq!(decoded(*app.world().resource::<WeightOperations>(), &staged).surface(0).original[1].weight(64), 1.);
    assert_eq!(std::fs::read(root.0.join("fixture.glb")).unwrap(), original);
    assert!(app.world().resource::<SceneEditorState>().close_requested);
    assert!(!app.world().resource::<WeightEditor>().dirty());
    drop(app);
    drop(root);

    let (root, mut app, original) = fixture(false);
    let mut external = feathrise_editor_animation_model::data::GlbStructure::from_bytes(&original).unwrap();
    external.rename_mesh(0, "外部修改").unwrap();
    let external = external.encode().unwrap();
    std::fs::write(root.0.join("fixture.glb"), &external).unwrap();
    until_receipt(&mut app);
    let weights = app.world().resource::<WeightEditor>();
    assert!(weights.commit_failed && weights.dirty());
    assert_eq!(weights.session.as_ref().unwrap().drafts[0].weights[1].weight(64), 1.);
    assert!(!app.world().resource::<SceneEditorState>().close_requested);
    assert_eq!(app.world().resource::<EditorAuthoringSession>().revision, 7);
    assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
    assert_eq!(std::fs::read(root.0.join("fixture.glb")).unwrap(), external);
    drop(app);
    drop(root);

    // 真实输入系统收到 Escape 时，尚未松手的后台笔刷不得形成历史或残留半笔。
    let (root, mut app, original) = fixture(true);
    app.update();
    assert!(!app.world().resource::<ButtonInput<KeyCode>>().just_pressed(KeyCode::Escape),
        "Escape 必须实际由权重输入系统消费");
    until_receipt(&mut app);
    let weights = app.world().resource::<WeightEditor>();
    assert!(!weights.dirty() && !weights.commit_failed);
    assert_eq!(weights.session.as_ref().unwrap().drafts[0].weights[1].weight(64), 0.);
    assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
    assert_eq!(std::fs::read(root.0.join("fixture.glb")).unwrap(), original);
}

#[test]
#[ignore = "独占进程运行：真实场景权重历史与外部来源校验"]
fn scene_weight_handoff_follows_real_undo_redo_and_rejects_other_history() {
    let (root, mut app, original) = fixture(false);
    until_receipt(&mut app);
    crate::viewport::placement_move::interaction_tests::batch_undo_resources(&mut app);
    app.init_resource::<crate::ui::placement_water::PlacementInstanceIndex>();
    app.world_mut().resource_mut::<SceneEditorState>().close_requested = false;
    let (document, original_compare, original_hash, changed_hash) = {
        let mut weights = app.world_mut().resource_mut::<WeightEditor>();
        let session = weights.session.as_mut().unwrap();
        let document = session.doc.clone();
        let original_compare = session.drafts[0].original.clone();
        let skin = session.doc.surface(0).skin.index;
        let mut locks = session.locks[&skin].as_ref().clone();
        locks[64] = true;
        session.locks.insert(skin, Arc::new(locks));
        let Source::Scene { frozen, .. } = &session.source else { unreachable!() };
        let original_hash = frozen.hash.clone();
        let changed_hash = weights.scene_handoff.as_ref().unwrap().expected_hash.clone();
        (document, original_compare, original_hash, changed_hash)
    };
    for (undo, expected_hash) in [(true, original_hash), (false, changed_hash)] {
        {
            let mut editor = app.world_mut().resource_mut::<SceneEditorState>();
            editor.undo_requested = undo;
            editor.redo_requested = !undo;
        }
        crate::authoring::drive_undo_redo_to_completion(&mut app); // 实际公共场景双栈，而非手写历史迁移。
        app.update();
        let weights = app.world().resource::<WeightEditor>();
        let handoff = weights.scene_handoff.as_ref().expect("同一权重历史必须保留会话交接");
        let session = weights.session.as_ref().unwrap();
        let authoring = app.world().resource::<EditorAuthoringSession>();
        assert_eq!(handoff.revision, authoring.revision);
        assert_eq!(handoff.expected_hash, expected_hash);
        assert!(handoff.edits.verify_current(&authoring.draft.as_ref().unwrap().source_glb_edits).is_ok());
        assert!(Arc::ptr_eq(&session.doc, &document) && Arc::ptr_eq(&session.drafts[0].original, &original_compare));
        assert_eq!(session.drafts[0].selection.as_ref(), &[1]);
        assert!(session.current_locks()[64]);
    }
    // 实际磁盘被改动后，即使相同路径和历史仍在，也不得重读并接管旧选区。
    let mut external = feathrise_editor_animation_model::data::GlbStructure::from_bytes(&original).unwrap();
    external.rename_mesh(0, "外部修改").unwrap();
    let external = external.encode().unwrap();
    std::fs::write(root.0.join("fixture.glb"), &external).unwrap();
    let source = {
        let weights = app.world().resource::<WeightEditor>();
        let handoff = weights.scene_handoff.as_ref().unwrap();
        let source = handoff.source.upgrade().unwrap();
        let authoring = app.world().resource::<EditorAuthoringSession>();
        let mut rebound = source.origin.clone();
        rebound.object.revision = authoring.revision;
        rebound.edits = authoring.draft.as_ref().unwrap().source_glb_edits.clone();
        rebound.expected_hash = Some(handoff.expected_hash.clone());
        rebound
    };
    let error = bevy::tasks::block_on(source.load(*app.world().resource::<WeightOperations>(),
        Arc::new(AtomicBool::new(false)))).err().expect("外部修改不得通过后台重读");
    assert!(!error.is_empty());
    assert!(Arc::ptr_eq(&app.world().resource::<WeightEditor>().session.as_ref().unwrap().doc, &document));

    // 使用真实源节点重命名提交另一类场景历史，不能误认成自己的权重撤销或重做。
    std::fs::write(root.0.join("fixture.glb"), &original).unwrap();
    let (target, expected_hash, revision) = {
        let weights = app.world().resource::<WeightEditor>();
        let handoff = weights.scene_handoff.as_ref().unwrap();
        let source = handoff.source.upgrade().unwrap();
        let revision = app.world().resource::<EditorAuthoringSession>().revision;
        let mut target = source.origin.object.clone();
        target.revision = revision;
        (target, handoff.expected_hash.clone(), revision)
    };
    app.world_mut().write_message(crate::ui::scene_source_glb::SourceGlbRequest::Rename {
        target, expected_hash, name: "普通源节点修改".into(),
    });
    let deadline = Instant::now() + Duration::from_secs(20);
    while app.world().resource::<EditorAuthoringSession>().revision == revision {
        app.update();
        assert!(Instant::now() < deadline, "普通源节点事务未完成");
        std::thread::yield_now();
    }
    let weights = app.world().resource::<WeightEditor>();
    let session = weights.session.as_ref().unwrap();
    assert!(weights.scene_handoff.is_none() && weights.commit_failed);
    assert!(Arc::ptr_eq(&session.doc, &document) && Arc::ptr_eq(&session.drafts[0].original, &original_compare));
    assert_eq!(session.drafts[0].selection.as_ref(), &[1]);
    assert!(session.current_locks()[64]);
}

#[test]
#[ignore = "独占进程运行：已有场景草稿中的真实权重历史与磁盘基线"]
fn scene_weight_history_reaches_disk_baseline_after_opening_a_staged_version() {
    let (root, mut app, original) = fixture(false);
    app.world_mut().resource_mut::<SceneEditorState>().close_requested = false;
    until_receipt(&mut app); // 第一笔使用真实后台编码和场景源事务。
    crate::viewport::placement_move::interaction_tests::batch_undo_resources(&mut app);
    app.init_resource::<crate::ui::placement_water::PlacementInstanceIndex>();
    let (mut origin, key, first_hash, baseline_hash) = {
        let weights = app.world().resource::<WeightEditor>();
        let session = weights.session.as_ref().unwrap();
        let Source::Scene { frozen, .. } = &session.source else { unreachable!() };
        let authoring = app.world().resource::<EditorAuthoringSession>();
        let mut origin = frozen.origin.clone();
        origin.object.revision = authoring.revision;
        origin.edits = authoring.draft.as_ref().unwrap().source_glb_edits.clone();
        let hash = weights.scene_handoff.as_ref().unwrap().expected_hash.clone();
        origin.expected_hash = Some(hash.clone());
        (origin, session.key.clone(), hash, frozen.hash.clone())
    };
    let operations = *app.world().resource::<WeightOperations>();
    // 模拟重新进入时的画面票据，来源和权重数据仍由生产后台加载流程解析。
    let cancel = Arc::new(AtomicBool::new(false));
    let (frozen, document, (node, mesh, primitive)) =
        bevy::tasks::block_on(origin.clone().load(operations, cancel.clone())).unwrap();
    assert_eq!(document.surface(0).original[1].weight(64), 1.0);
    let mut prepared = PreparedSession::new(document, &cancel).unwrap();
    prepared.select_scene_surface(node, mesh, primitive, &cancel).unwrap();
    let mut session = Session::with_prepared(key, Handle::default(), prepared,
        Source::Scene { frozen: Arc::new(frozen), root: Entity::PLACEHOLDER, world: Mat4::IDENTITY });
    session.joint = 0;
    session.drafts[0].selection = vec![1].into();
    let locks = session.current_locks().clone();
    {
        let mut weights = app.world_mut().resource_mut::<WeightEditor>();
        weights.session = Some(session);
        weights.scene_handoff = None;
        weights.refresh_selection = false;
        systems::queue(&mut weights, Operation::Set { joint: 0, amount: 1.0, locks }, Reason::Edit);
    }
    until_receipt(&mut app); // 第二笔仍经同一个真实源事务和历史。
    let second_hash = app.world().resource::<WeightEditor>().scene_handoff.as_ref().unwrap().expected_hash.clone();
    assert_ne!(first_hash, second_hash);

    for (undo, expected_hash, expected_weight) in [
        (true, &first_hash, 1.0), (true, &baseline_hash, 0.0),
        (false, &first_hash, 1.0), (false, &second_hash, 0.0),
    ] {
        {
            let mut editor = app.world_mut().resource_mut::<SceneEditorState>();
            editor.undo_requested = undo;
            editor.redo_requested = !undo;
        }
        crate::authoring::drive_undo_redo_to_completion(&mut app);
        app.update();
        let authoring = app.world().resource::<EditorAuthoringSession>();
        let weights = app.world().resource::<WeightEditor>();
        let handoff = weights.scene_handoff.as_ref().expect("精确权重历史必须延续原会话");
        assert_eq!(&handoff.expected_hash, expected_hash);
        assert_eq!(weights.session.as_ref().unwrap().drafts[0].selection.as_ref(), &[1]);
        origin.object.revision = authoring.revision;
        origin.edits = authoring.draft.as_ref().unwrap().source_glb_edits.clone();
        origin.expected_hash = Some(handoff.expected_hash.clone());
        let (_, loaded, _) = bevy::tasks::block_on(origin.clone().load(operations, cancel.clone())).unwrap();
        assert_eq!(loaded.surface(0).original[1].weight(64), expected_weight);
    }
    assert_eq!(std::fs::read(root.0.join("fixture.glb")).unwrap(), original);
}
