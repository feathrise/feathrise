//! 独立临时工程验证整件复制的原字节、外链票据、独占提交与错误边界。运行时换源另走原作者历史用例。

use super::*;
use bevy::tasks::{AsyncComputeTaskPool, TaskPool, block_on};
use feathrise_editor_assets::glb_metadata::write_json_prefix;
use feathrise_scene_content::ScenePlacementAssetTarget as Target;
use serde_json::json;
use std::fs;

const SOURCE: &str = "doors/door.glb";
const IMAGE: &str = "doors/door paint.png";
const BINARY: &str = "shared.bin";
const CONTROLLER: &str = "door.animation_controller.json";

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        AsyncComputeTaskPool::get_or_init(TaskPool::new);
        IoTaskPool::get_or_init(TaskPool::new);
        let root = std::env::temp_dir().canonicalize().unwrap()
            .join(format!("feathrise-copy-{}", bevy::asset::uuid::Uuid::new_v4().simple()));
        fs::create_dir(&root).unwrap();
        let fixture = Self(root);
        fs::create_dir(fixture.0.join("doors")).unwrap();
        fs::write(fixture.0.join(BINARY), [0u8; 36]).unwrap();
        fs::write(fixture.0.join(IMAGE), b"\x89PNG\r\n\x1a\n").unwrap();
        fs::write(fixture.0.join(CONTROLLER), b"{}").unwrap();
        fixture.model("../shared.bin");
        fixture
    }

    fn model(&self, uri: &str) {
        let mut bytes = Vec::new();
        write_json_prefix(&mut bytes, &json!({
            "asset": {"version": "2.0"}, "scene": 0,
            "scenes": [{"nodes": [0]}], "nodes": [{"name": "Door", "mesh": 0}],
            "meshes": [{"primitives": [{"attributes": {"POSITION": 0}, "material": 0}]}],
            "materials": [{"name": "wood"}],
            "buffers": [{"uri": uri, "byteLength": 36}],
            "bufferViews": [{"buffer": 0, "byteLength": 36}],
            "accessors": [{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3",
                           "min": [0,0,0], "max": [0,0,0]}],
            "images": [{"uri": "door%20paint.png"}, {"uri": "door%20paint.png"}],
        }), 0).unwrap();
        fs::write(self.0.join(SOURCE), bytes).unwrap();
    }

    fn preview(&self, target: Target) -> Result<(Plan, Vec<String>), String> {
        block_on(Plan::preview(self.0.clone(), SOURCE.into(), target, default()))
    }
}

impl Drop for Fixture {
    fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
}

fn scene() -> Target {
    Target::Scene { collision: true, animation_controller: Some(CONTROLLER.into()) }
}

#[test]
fn placement_copy_preserves_bytes_and_keeps_uri_and_controller_shared() {
    let fixture = Fixture::new();
    let original = fs::read(fixture.0.join(SOURCE)).unwrap();
    let (plan, links) = fixture.preview(scene()).unwrap();
    assert_eq!(links, [CONTROLLER, IMAGE, BINARY]);
    let suffix = plan.destination.strip_prefix("doors/door_copy_").unwrap().strip_suffix(".glb").unwrap();
    assert_eq!(suffix.len(), 8);
    assert!(suffix.chars().all(|c| c.is_ascii_hexdigit()));
    let unrelated_missing = fixture.0.join("doors/door_copy.glb");
    let dest = fixture.0.join(&plan.destination);
    assert!(!dest.exists());
    let cancel = AtomicBool::new(false);
    plan.publish(&cancel).unwrap();
    assert!(!unrelated_missing.exists());
    plan.verify_loaded(&cancel).unwrap();
    assert_eq!(fs::read(&dest).unwrap(), original);
    assert_eq!(fs::read(fixture.0.join(SOURCE)).unwrap(), original);
    let (other, _) = fixture.preview(scene()).unwrap();
    assert_ne!(other.destination, plan.destination);
    fs::write(dest, b"replacement").unwrap();
    assert!(plan.verify_loaded(&cancel).is_err());
}

#[test]
fn placement_copy_freezes_only_recognized_extra_links_without_following_arbitrary_strings() {
    let fixture = Fixture::new();
    let path = fixture.0.join(SOURCE);
    let original = fs::read(&path).unwrap();
    let mut json: serde_json::Value = serde_json::from_slice(
        feathrise_editor_assets::glb_metadata::split_json(&original).unwrap().0
    ).unwrap();
    json["nodes"].as_array_mut().unwrap().push(json!({"extras": {
        "feathrise_id": "decor", "asset_path": "ignored.glb",
        "feathrise_placement": json!({"asset_path": "decor#east.glb", "asset_target": {
            "kind": "scene0", "animation_controller": CONTROLLER
        }}).to_string()
    }}));
    json["scenes"][0]["nodes"] = json!([0, 1]);
    let mut bytes = Vec::new();
    write_json_prefix(&mut bytes, &json, 0).unwrap();
    fs::write(path, &bytes).unwrap();
    assert!(fixture.preview(scene()).err().unwrap().contains("decor#east.glb"));
    let decor = fixture.0.join("decor#east.glb");
    fs::write(&decor, &original).unwrap();
    let (plan, shared) = fixture.preview(scene()).unwrap();
    assert_eq!(shared, ["decor#east.glb", CONTROLLER, IMAGE, BINARY]);
    fs::write(&decor, b"changed").unwrap();
    let cancel = AtomicBool::new(false);
    assert!(plan.publish(&cancel).is_err());
    assert!(!fixture.0.join(&plan.destination).exists());
    fs::write(&decor, &original).unwrap();
    plan.publish(&cancel).unwrap();
    plan.verify_loaded(&cancel).unwrap();
    assert_eq!(fs::read(fixture.0.join(plan.destination)).unwrap(), bytes);
    assert_eq!(fs::read(decor).unwrap(), original);
}

#[test]
fn placement_copy_rechecks_every_source_and_never_replaces_another_writer() {
    let fixture = Fixture::new();
    let (plan, _) = fixture.preview(scene()).unwrap();
    let destination = fixture.0.join(&plan.destination);
    let cancel = AtomicBool::new(true);
    assert!(plan.publish(&cancel).is_err());
    assert!(!destination.exists());
    cancel.store(false, Ordering::Release);
    for relative in [SOURCE, IMAGE, BINARY, CONTROLLER] {
        let path = fixture.0.join(relative);
        let original = fs::read(&path).unwrap();
        let mut changed = original.clone();
        changed[0] ^= 1;
        fs::write(&path, changed).unwrap();
        let error = plan.publish(&cancel).unwrap_err();
        if matches!(relative, IMAGE | BINARY) {
            let mut state = PlacementCopyState::default();
            state.finish(Err(error), false);
            let status = state.notice();
            assert_eq!(status, "未创建副本，原引用未变。GLB 的外链资源已变化，请重新预览。");
            assert_eq!(EditorLocale::English.editor_notice(&status),
                "No copy was created. The original reference is unchanged. A linked GLB resource changed. Preview the copy again.");
        }
        assert!(!destination.exists());
        fs::write(path, original).unwrap();
    }
    fs::write(&destination, b"other").unwrap();
    let error = plan.publish(&cancel).unwrap_err();
    assert_eq!(error, format!("副本目标已被占用：{}", plan.destination));
    let mut state = PlacementCopyState { phase: Phase::Writing, destination: plan.destination, ..default() };
    state.finish(Err(error.clone()), false);
    assert_eq!(state.phase, Phase::Failed);
    assert_eq!(state.error.as_deref(), Some(error.as_str()));
    let zh = state.notice();
    let en = EditorLocale::English.editor_notice(&zh);
    assert_eq!(zh.matches("原引用").count(), 1);
    assert!(zh.contains("未创建副本") && !zh.contains("已写入"));
    assert!(en.is_ascii() && en.contains("already exists") && en.contains(&state.destination));
    assert_eq!(fs::read(destination).unwrap(), b"other");
}

#[test]
fn placement_copy_status_switches_languages_after_a_published_copy_loses_a_link() {
    use feathrise_editor_workbench::status_bar::{components::StatusText, helpers::summary,
        resources::EditorStatusBarState, systems, types::StatusTextRole};

    let fixture = Fixture::new();
    let source = "doors/取消 #1 · {reason}.glb";
    fs::copy(fixture.0.join(SOURCE), fixture.0.join(source)).unwrap();
    let (plan, _) = block_on(Plan::preview(fixture.0.clone(), source.into(), scene(), default())).unwrap();
    let cancel = AtomicBool::new(false);
    plan.publish(&cancel).unwrap();
    fs::write(fixture.0.join(IMAGE), b"changed").unwrap();
    let error = plan.verify_loaded(&cancel).unwrap_err();
    let mut state = PlacementCopyState { destination: plan.destination, published: true, ..default() };
    state.finish(Err(error), false);

    // 同一条实际失败回执只写入一次。切换底栏语言时保留原始名称、井号、分隔符和花括号。
    let zh = format!("换用副本失败，原引用未变。GLB 的外链资源已变化，请重新预览。 · 副本已写入 {}", state.destination);
    let en = format!("Could not switch to the copy. The original reference is unchanged. A linked GLB resource changed. Preview the copy again. Copy written to {}", state.destination);
    let mut world = World::new();
    world.insert_resource(EditorStatusBarState { summary: summary(&state.notice()), ..default() });
    let text = world.spawn((StatusText(StatusTextRole::Summary), Text::default(), TextColor::default(), Node::default())).id();
    let mut schedule = Schedule::default();
    schedule.add_systems(|params: systems::StatusPresentation| systems::sync_presentation(false, false, params));
    for (locale, expected) in [(EditorLocale::English, &en), (EditorLocale::Chinese, &zh), (EditorLocale::English, &en)] {
        world.insert_resource(locale);
        schedule.run(&mut world);
        assert_eq!(world.get::<Text>(text).unwrap().as_str(), expected.as_str());
    }
}

#[test]
fn placement_copy_reports_both_changed_source_and_link_without_a_save_warning() {
    let fixture = Fixture::new();
    let (plan, _) = fixture.preview(scene()).unwrap();
    let source = fixture.0.join(SOURCE);
    fs::write(&source, b"changed").unwrap();
    fs::write(fixture.0.join(BINARY), b"changed").unwrap();
    let mut state = PlacementCopyState::default();
    state.finish(Err(plan.publish(&AtomicBool::new(false)).unwrap_err()), false);
    let status = state.notice();
    let en = EditorLocale::English.editor_notice(&status);
    assert!(status.contains("源 GLB 和外链资源已变化") && !status.contains("保存已停止"));
    assert!(en.contains("source GLB and its linked resources changed") && en.ends_with(source.to_str().unwrap()), "{en}");
    assert!(!fixture.0.join(plan.destination).exists());
}

fn copy_app(fixture: &Fixture) -> (App, LaunchTarget, ScenePlacementRecord) {
    use crate::authoring::placement_batch::PlacementBatchState;
    let (mut app, _, _) = crate::viewport::placement_move::interaction_tests::app();
    app.init_asset::<WorldAsset>().init_resource::<MeshEditState>().init_resource::<PlacementBatchState>()
        .add_message::<PlacementCopyAction>().insert_resource(EditorLocale::English);
    let world = app.world_mut();
    let (action, original) = {
        let mut session = world.resource_mut::<EditorAuthoringSession>();
        let draft = session.draft.as_mut().unwrap();
        let record = &mut draft.placements.placements[0];
        record.asset_path = SOURCE.into();
        record.asset_target = scene();
        (BlenderMeshAction { scene_id: draft.scene_id.clone(), placement_id: record.id.clone() }, record.clone())
    };
    let mut target = LaunchTarget::for_placement(world, action).unwrap();
    target.root = fixture.0.clone();
    target.path = target.root.join(SOURCE);
    (app, target, original)
}

#[test]
fn placement_copy_cancellation_and_stale_selection_never_adopt_a_late_write() {
    use std::time::{Duration, Instant};

    enum Stop { Cancel, Busy, CancelAfterWrite, StaleAfterWrite }
    for stop in [Stop::Cancel, Stop::Busy, Stop::CancelAfterWrite, Stop::StaleAfterWrite] {
        let written = matches!(stop, Stop::CancelAfterWrite | Stop::StaleAfterWrite);
        let stale = matches!(stop, Stop::StaleAfterWrite);
        let fixture = Fixture::new();
        let (plan, _) = fixture.preview(scene()).unwrap();
        let destination = plan.destination.clone();
        let (mut app, target, original) = copy_app(&fixture);
        let world = app.world_mut();
        let mut author = SystemState::new(world);
        assert!(adoption::placement_author(world, &mut author, &target, false).unwrap().is_some());
        let selection = Selection::capture(world, &target).unwrap();
        let inspection = Some(scene_drafts::CopyInspection::new(&target.root, &target.path, &target.root.join(&destination)));
        let cancel = Arc::new(AtomicBool::new(false));
        // 让真实发布先完成，回执在取消或换选后才交给原协调系统，避免依赖磁盘速度制造竞态。
        let (phase, stage) = if written {
            let receipt = plan.publish(&cancel);
            assert!(receipt.is_ok(), "{receipt:?}");
            (Phase::Writing, Stage::Writing(Arc::new(plan), IoTaskPool::get().spawn(async move { receipt })))
        } else {
            (Phase::Ready, Stage::Ready(Arc::new(plan)))
        };
        world.insert_resource(PlacementCopyState {
            phase, destination: destination.clone(), source: SOURCE.into(),
            job: Some(Job { target, selection, inspection, cancel, lease: None, stage }), ..default()
        });
        match stop {
            Stop::StaleAfterWrite => world.resource_mut::<LayerCandidateState>().selection_revision += 1,
            Stop::Busy => {
                world.resource_mut::<crate::resources::SceneEditorNumericScrubMouseGuard>().advance(true, true, false);
                world.write_message(PlacementCopyAction::Confirm);
            }
            Stop::Cancel | Stop::CancelAfterWrite => {
                world.write_message(PlacementCopyAction::Confirm);
                world.write_message(PlacementCopyAction::Cancel);
            }
        }
        let mut schedule = Schedule::default();
        schedule.add_systems(advance);
        let deadline = Instant::now() + Duration::from_secs(3);
        while world.resource::<PlacementCopyState>().job.is_some() {
            assert!(Instant::now() < deadline);
            assert_eq!(crate::standalone::saved_play_blocker(world).is_some(), written);
            schedule.run(world);
            std::thread::yield_now();
        }
        assert!(crate::standalone::saved_play_blocker(world).is_none());
        let state = world.resource::<PlacementCopyState>();
        let zh = &world.resource::<SceneEditorState>().status;
        assert_eq!(zh, &state.notice());
        let en = EditorLocale::English.editor_notice(zh);
        assert_eq!(state.phase, if stale || matches!(stop, Stop::Busy) { Phase::Failed } else { Phase::Cancelled });
        assert_eq!(en.contains("Finish saving or editing"), matches!(stop, Stop::Busy));
        assert_eq!(zh.matches("原引用").count(), 1);
        assert_eq!(zh.contains("已写入"), written);
        assert_eq!(zh.contains(&destination), written);
        assert!(en.is_ascii() && en.contains("original reference is unchanged"), "{en}");
        assert_eq!(en.contains(&destination), written);
        assert_eq!(en.contains("selection"), stale);
        assert_eq!(fixture.0.join(&destination).exists(), written);
        let session = world.resource::<EditorAuthoringSession>();
        assert_eq!(session.draft.as_ref().unwrap().placements.placements[0], original);
        assert_eq!((session.undo.len(), session.redo.len()), (0, 0));
    }
}

#[test]
fn placement_copy_close_waits_for_this_write_and_keeps_real_pointer_capture() {
    use crate::standalone::{cancel_project_close_exports, prepare_project_close_exports, project_close_snapshot, take_scene_source_close_failure};
    use feathrise_editor_core::EditorHostOverlay;
    use std::time::{Duration, Instant};

    enum Case { Writing, Loading, Scrub, Menu, CancelClose }
    for case in [Case::Writing, Case::Loading, Case::Scrub, Case::Menu, Case::CancelClose] {
        let fixture = Fixture::new();
        let (mut app, target, original) = copy_app(&fixture);
        let world = app.world_mut();
        let plan = Arc::new(fixture.preview(scene()).unwrap().0);
        let destination = plan.destination.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let selection = Selection::capture(world, &target).unwrap();
        let inspection = Some(scene_drafts::CopyInspection::new(&target.root, &target.path, &target.root.join(&destination)));
        let published = !matches!(case, Case::Writing);
        let (phase, stage) = if published {
            plan.publish(&cancel).unwrap();
            // 这里只测已加载后的作者门，加载句柄由 Bevy 受理，原盘上副本仍须通过异步字节复核。
            let handle = world.resource::<AssetServer>().add(WorldAsset::new(World::new()));
            world.run_schedule(PreUpdate);
            (Phase::Loading, Stage::Loading(plan, Some(Load::Scene(handle))))
        } else {
            // 已确认、仍待草稿重验。只能由真实发布报告目标冲突，不能被关闭浮层抢先判忙。
            fs::write(fixture.0.join(&destination), b"other").unwrap();
            (Phase::Writing, Stage::Ready(plan))
        };
        world.insert_resource(PlacementCopyState {
            phase, published, destination: destination.clone(), source: SOURCE.into(),
            job: Some(Job { target, selection, inspection, cancel, lease: None, stage }), ..default()
        });
        if !matches!(case, Case::Menu) { prepare_project_close_exports(world); }
        if matches!(case, Case::CancelClose) { cancel_project_close_exports(world); }
        if matches!(case, Case::Scrub) {
            world.resource_mut::<feathrise_editor_ui::ActiveNumericInputScrub>().entity = Some(Entity::PLACEHOLDER);
        }
        world.insert_resource(EditorHostOverlay { active: true });
        let mut schedule = Schedule::default();
        schedule.add_systems((crate::ui::numeric_scrub_mouse_guard::update_scene_editor_numeric_scrub_mouse_guard, advance).chain());
        let deadline = Instant::now() + Duration::from_secs(3);
        while world.resource::<PlacementCopyState>().job.is_some() {
            assert!(Instant::now() < deadline);
            assert!(project_close_snapshot(world).pending.is_some());
            assert!(take_scene_source_close_failure(world).is_none());
            schedule.run(world);
            std::thread::yield_now();
        }
        assert!(world.resource::<crate::resources::SceneEditorNumericScrubMouseGuard>().blocked());
        let copy = world.resource::<PlacementCopyState>();
        let session = world.resource::<EditorAuthoringSession>();
        let record = &session.draft.as_ref().unwrap().placements.placements[0];
        if matches!(case, Case::Loading) {
            assert_eq!(copy.phase, Phase::Applied, "{:?}", copy.error);
            assert_eq!(record.asset_path, destination);
            assert_eq!(session.undo.len(), 1);
            assert!(!project_close_snapshot(world).unsaved.is_empty());
        } else {
            assert_eq!(copy.phase, Phase::Failed);
            assert_eq!(record, &original);
            assert!(session.undo.is_empty());
            assert_eq!(copy.notice().contains("副本目标已被占用"), matches!(case, Case::Writing));
        }
        let failure = matches!(case, Case::Writing | Case::Scrub).then(|| copy.notice());
        assert_eq!(project_close_snapshot(world).blocked, failure);
        assert_eq!(take_scene_source_close_failure(world), failure);
        assert!(take_scene_source_close_failure(world).is_none());
        prepare_project_close_exports(world);
        assert!(take_scene_source_close_failure(world).is_none());
    }
}

#[test]
fn placement_copy_checks_original_bindings_and_blocks_escaped_buffers() {
    let fixture = Fixture::new();
    let mesh = |materials: Vec<Option<u32>>| Target::Mesh { mesh: 0, materials: materials.into(), collision: true };
    let primitive = |primitive, material| Target::Primitive { mesh: 0, primitive, material, collision: false };
    for target in [mesh(vec![Some(0)]), primitive(0, Some(0))] {
        let (_, links) = fixture.preview(target).unwrap();
        assert_eq!(links, [IMAGE, BINARY]);
    }
    for target in [mesh(vec![Some(0), None]), primitive(1, None), primitive(0, Some(1))] {
        assert!(fixture.preview(target).is_err());
    }
    fixture.model("../../outside.bin");
    assert!(fixture.preview(scene()).err().unwrap().contains("资产根"));
}

#[test]
fn placement_copy_binds_exact_subtarget_and_loses_authority_after_returning_to_a_selection() {
    let (mut app, _, _) = crate::viewport::placement_move::interaction_tests::app();
    let world = app.world_mut();
    let action = {
        let mut session = world.resource_mut::<EditorAuthoringSession>();
        let draft = session.draft.as_mut().unwrap();
        let record = &mut draft.placements.placements[0];
        record.asset_target = Target::Primitive { mesh: 1, primitive: 0, material: Some(1), collision: false };
        let action = BlenderMeshAction { scene_id: draft.scene_id.clone(), placement_id: record.id.clone() };
        let record = &draft.placements.placements[0];
        assert!(can_preview(draft, record));
        assert!(!super::super::supports(draft, record));
        action
    };
    let target = LaunchTarget::for_placement(world, action).unwrap();
    let selected = Selection::capture(world, &target).unwrap();
    world.resource_mut::<EditorAuthoringSession>().saving = true;
    assert!(Selection::capture(world, &target).is_err());
    world.resource_mut::<EditorAuthoringSession>().saving = false;
    let mut layer = world.resource_mut::<LayerCandidateState>();
    layer.selected = Some(LayerTarget::Placement("different".into()));
    layer.selection_revision += 1;
    assert!(Selection::capture(world, &target).is_err());
    let mut layer = world.resource_mut::<LayerCandidateState>();
    layer.selected = None;
    layer.selection_revision += 1;
    assert!(Selection::capture(world, &target).unwrap() != selected);
    let current = Selection::capture(world, &target).unwrap();
    world.resource_mut::<PresetWorkspaceState>().activate(PresetWorkspaceTab::Scene);
    assert!(Selection::capture(world, &target).unwrap() != current);
    let mut session = world.resource_mut::<EditorAuthoringSession>();
    session.draft.as_mut().unwrap().placements.placements[0].asset_target =
        Target::Primitive { mesh: 1, primitive: 1, material: Some(1), collision: false };
    assert!(target.current(world).is_err());
}

#[test]
fn placement_copy_notice_follows_undo_redo_save_and_document_identity() {
    let (app, _, _) = crate::viewport::placement_move::interaction_tests::app();
    let mut session = EditorAuthoringSession {
        draft: app.world().resource::<EditorAuthoringSession>().draft.clone(), successful_save_sequence: 3, ..default()
    };
    let draft = session.draft.as_ref().unwrap();
    let scene = draft.scene_id.clone();
    let mut docs = SceneDocuments::default();
    docs.upsert(scene.clone(), "门".into(), false);
    let before = draft.placements.placements[0].clone();
    let after = ScenePlacementRecord { asset_path: "gltf/test_copy.glb".into(), ..before.clone() };
    let mut state = PlacementCopyState {
        scene_id: Some(scene.clone()), placement_id: before.id.clone(),
        document: docs.sessions.identity(&scene).cloned(), applied_save_sequence: 3,
        source: before.asset_path.clone(), destination: after.asset_path.clone(), phase: Phase::Applied, ..default()
    };
    assert_eq!(state.visible_phase(&session, &before, Some(&docs)), Phase::Idle);
    assert_eq!(state.visible_phase(&session, &after, Some(&docs)), Phase::Applied);
    session.successful_save_sequence += 1;
    assert_eq!(state.visible_phase(&session, &after, Some(&docs)), Phase::Idle);
    for phase in [Phase::Cancelled, Phase::Failed] {
        state.phase = phase;
        assert_eq!(state.visible_phase(&session, &before, Some(&docs)), phase);
        assert_eq!(state.visible_phase(&session, &after, Some(&docs)), Phase::Idle);
    }
    docs.end_session(&scene);
    docs.upsert(scene, "门".into(), false);
    state.phase = Phase::Applied;
    state.applied_save_sequence = session.successful_save_sequence;
    assert_eq!(state.visible_phase(&session, &after, Some(&docs)), Phase::Idle);
}

#[test]
fn placement_copy_rejects_skinned_runtime_mesh_even_when_copy_and_gltf_root_are_valid() {
    use bevy::{asset::AssetPlugin, mesh::VertexAttributeValues};
    use std::time::{Duration, Instant};

    let fixture = Fixture::new();
    let bytes = crate::authoring::glb::build_white_terrain_glb(&[0; 9], [3, 3], [-1., -1.], [1., 1.], 0., 8.).unwrap();
    fs::write(fixture.0.join(SOURCE), bytes).unwrap();
    let mut record = crate::viewport::placement_move::interaction_tests::record();
    record.asset_path = SOURCE.into();
    record.asset_target = Target::Primitive { mesh: 0, primitive: 0, material: Some(0), collision: false };
    let (plan, _) = fixture.preview(record.asset_target.clone()).unwrap();
    let cancel = AtomicBool::new(false);
    plan.publish(&cancel).unwrap();

    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin { file_path: fixture.0.to_string_lossy().into_owned(), ..default() }));
    feathrise_editor_mesh_projection::test_glb::install_model_assets(&mut app, false);
    mesh_asset_versions::install(&mut app);
    app.finish();
    app.cleanup();
    let validate = |app: &mut App, load: &mut Load| {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            app.update();
            match load.ready(app.world_mut()) {
                Ok(false) => assert!(Instant::now() < deadline, "等待真实网格和材质标签超时"),
                result => break result,
            }
            std::thread::yield_now();
        }
    };
    let root = app.world().resource::<AssetServer>().load::<Gltf>(PathBuf::from(&plan.destination));
    let label = GltfAssetLabel::Primitive { mesh: 0, primitive: 0 }.from_asset(PathBuf::from(&plan.destination));
    let mesh = app.world().resource::<AssetServer>().load::<Mesh>(label);
    let mut load = Load::for_copy(app.world().resource::<AssetServer>(), &record, &plan.destination).unwrap();
    assert_eq!(validate(&mut app, &mut load), Ok(true));
    let _other = app.world_mut().resource_mut::<Assets<Mesh>>().add(Cuboid::default());
    assert_eq!(validate(&mut app, &mut load), Ok(true), "无关网格变化不撤销副本");

    // 文件和根加载回执保持有效，只让实际加载的副本网格带蒙皮，不能凭源 JSON 换用它。
    {
        let mut meshes = app.world_mut().resource_mut::<Assets<Mesh>>();
        let mut value = meshes.get_mut(&mesh).unwrap();
        let count = value.count_vertices();
        value.insert_attribute(Mesh::ATTRIBUTE_JOINT_INDEX, VertexAttributeValues::Uint16x4(vec![[0; 4]; count]));
        value.insert_attribute(Mesh::ATTRIBUTE_JOINT_WEIGHT, vec![[1_f32, 0., 0., 0.]; count]);
    }
    plan.verify_loaded(&cancel).unwrap();
    assert_eq!(adoption::load_state(app.world().resource::<AssetServer>(), root.id()), Ok(true));
    // 与 CheckingLoaded 一样复用已经完成的 Load。磁盘和 Gltf 根没变也要识别 Mesh 的迟写。
    assert!(!load.caught_up(app.world()), "未冲刷的网格改动不能立即回填");
    assert_eq!(validate(&mut app, &mut load).unwrap_err(), "副本在回填前重新加载，请重新检查");
    let Load::Mesh(_, _, Some(mut proof)) = load else { panic!("已通过的图元必须保持监听"); };
    let mut versions = app.world_mut().resource_mut::<MeshAssetVersions>();
    assert!(proof.retire(&mut versions));
    assert!(versions.group_version(proof.group).is_none());
    record.asset_target = Target::Mesh { mesh: 0, materials: vec![Some(0)].into(), collision: false };
    let mut load = Load::for_copy(app.world().resource::<AssetServer>(), &record, &plan.destination).unwrap();
    let error = validate(&mut app, &mut load).unwrap_err();
    assert!(error.contains("Mesh0/Primitive0") && error.contains("蒙皮"), "{error}");
    assert!(EditorLocale::English.editor_notice(&error).contains("is skinned"));
    assert_eq!(record.asset_path, SOURCE);
}

#[test]
fn placement_copy_releases_mesh_watches_across_frames() {
    let mut versions = MeshAssetVersions::default();
    let group = versions.new_group();
    let mut proof = CheckedMeshes { group, version: versions.group_version(group).unwrap(), handles: default() };
    for _ in 0..=feathrise_editor_mesh_projection_model::BUDGET {
        let mesh = Handle::<Mesh>::default();
        versions.watch_group(group, mesh.id());
        proof.handles.push_back(mesh);
    }
    assert!(!proof.retire(&mut versions));
    assert_eq!(proof.handles.len(), 1);
    assert!(proof.retire(&mut versions));
    assert!(versions.group_version(group).is_none());
}
