//! 多地形重定位的真实Collider、吸附补查与单记录作者事务回归；不加载窗口或修改场景资产。
use crate::resources::SceneCursorHit;
use super::*;
use crate::{
    authoring::terrain_ground::{
        CursorIdentity, CursorRay, TerrainGroundCursor, TerrainGroundSnapshot,
        cursor_for_tests, cursor_running_for_tests, hold_cursor_result_for_tests,
    },
    ui::{asset_preview::AssetPreviewState, numeric_scrub_mouse_guard::update_scene_editor_numeric_scrub_mouse_guard},
    viewport::{modes::{ViewportMode, ViewportModeState}, snapping::{MeshSnapCursor, update_mesh_cursor}},
};
use feathrise_scene::ScenePlacementInstance;
use feathrise_scene_content::{SceneTerrainDescriptor, TerrainId, TerrainObjectTransform};
use feathrise_editor_core::EditorSettings;
use std::{sync::Arc, time::{Duration, Instant}};

fn arm(app: &mut App, index: usize) {
    let session = app.world().resource::<EditorAuthoringSession>();
    let draft = session.draft.as_ref().unwrap();
    let target = super::super::PlacementTransformTarget {
        scene_id: draft.scene_id.clone(), placement_id: draft.placements.placements[index].id.clone(),
        record_index: index, structure_revision: session.placement_structure_revision,
        authoring_revision: session.revision,
    };
    app.world_mut().resource_mut::<EditorGltfBrowserState>()
        .select_indexed_test_placement(&target.placement_id, index, target.structure_revision);
    app.world_mut().resource_mut::<PlacementTransformInputState>().relocation_target = Some(target);
}

fn identity(app: &App) -> CursorIdentity {
    let session = app.world().resource::<EditorAuthoringSession>();
    let editor = app.world().resource::<SceneEditorState>();
    let viewport = app.world().resource::<crate::resources::SceneEditorViewportState>();
    let transform = app.world().resource::<PlacementTransformInputState>();
    let (_, index, _, structure, author) = transform.relocation_ground_identity().unwrap();
    let draft = session.draft.as_ref().unwrap();
    let origin = crate::authoring::placement_pose::placement_record_world_position(
        draft, &draft.placements.placements[index]).unwrap().to_array();
    let target = transform.relocation_ground_target(
        draft.placements.placements[index].building_preset_id.is_some(),
        crate::authoring::buildings::clipmap_controls_identity(app.world().resource::<BuildingPlacementControls>()),
        app.world().get_resource::<feathrise_scene_content::BuildingPresetRegistry>().map_or(0, |r| r.revision),
    ).unwrap();
    CursorIdentity {
        wall_epoch: None,
        scene_id: session.draft.as_ref().unwrap().scene_id.clone(), revision: session.revision,
        terrain_revision: session.terrain_revision, ground_snapshot: session.draft.as_ref().unwrap().terrain_ground.as_ref()
            .map(crate::authoring::terrain_ground::CursorGroundSnapshot::capture),
        tool: editor.tool, asset: None, asset_target: None, portal: None,
        camera: Mat4::IDENTITY, size: viewport.render_size, camera_entity: viewport.camera,
        projection: Mat4::IDENTITY, view: editor.view, orthographic: editor.orthographic,
        extent: viewport.extent.to_bits(), visibility: Arc::as_ptr(&editor.terrain_hidden) as usize,
        relocation: Some((index, target, structure, author)),
        translation_snap: Some(app.world().resource::<EditorSettings>().editor_snapping.translation_snap(false, origin)),
    }
}

fn relocation_collider() -> avian3d::prelude::Collider {
    avian3d::prelude::Collider::trimesh(
        vec![Vec3::new(0.0, 2.0, 0.0), Vec3::new(10.0, 2.0, 0.0),
            Vec3::new(10.0, 2.0, 10.0), Vec3::new(0.0, 2.0, 10.0)],
        vec![[0, 2, 1], [0, 3, 2]],
    )
}

/// 夹具也先建立正式活动批次，再以它的地面身份冻结碰撞快照。
fn install_patch_terrain(app: &mut App, map: &feathrise_scene_content::SceneId,
    objects: &[feathrise_scene_content::SceneTerrainObject]) -> (Vec<Entity>, Arc<TerrainGroundSnapshot>) {
    use bevy::ecs::system::RunSystemOnce;
    let world = app.world_mut();
    let parents = feathrise_scene::runtime_test_support::install_active_terrain_instances(world, map, objects);
    let owner = map.clone();
    let epoch = world.run_system_once(move |queries: feathrise_scene::TerrainQuerySources|
        queries.ground_epoch(&owner)).unwrap().unwrap();
    let mut ground = TerrainGroundSnapshot::test_meshes(map.clone(), objects, relocation_collider());
    Arc::get_mut(&mut ground).unwrap().epoch = epoch;
    world.resource_mut::<EditorAuthoringSession>().draft.as_mut().unwrap().terrain_ground = Some(ground.clone());
    (parents, ground)
}

fn fixture(enabled: bool) -> (App, Entity, TerrainId) {
    let (mut app, root, _) = crate::viewport::placement_move::interaction_tests::app();
    let terrain = TerrainId::parse("relocation-real-island").unwrap();
    {
        let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
        session.terrain_revision = 0;
        let draft = session.draft.as_mut().unwrap();
        let mut object = draft.manifest.terrain_objects_for_edit()[0].clone();
        object.id = terrain.clone(); object.transform = TerrainObjectTransform::default();
        draft.manifest.terrains = Some(Arc::from([object]));
        draft.manifest.terrain = SceneTerrainDescriptor::empty();
        draft.terrain_mesh = None; draft.terrain_editing_index = None; draft.heights = None;
        draft.terrain_ground = Some(TerrainGroundSnapshot::test_mesh(
            draft.scene_id.clone(), terrain.clone(), TerrainObjectTransform::default(), relocation_collider()));
        let mut other = draft.placements.placements[0].clone();
        other.id = "same-pose-other".into();
        draft.placements.placements.push(other); // 已存在的另一记录位置相同，目标身份不能只靠origin区分。
    }
    app.world_mut().resource_mut::<SceneEditorState>().tool = crate::types::EditorTool::Inspect;
    app.world_mut().resource_mut::<SceneEditorState>().placement_transform_enabled = false;
    app.world_mut().resource_mut::<SceneCursorHit>().cursor_world = None;
    app.world_mut().resource_mut::<ViewportModeState>().mode = ViewportMode::Select;
    let mut settings = EditorSettings::default(); settings.editor_snapping.enabled = enabled;
    app.insert_resource(settings)
        .init_resource::<AssetPreviewState>()
        .init_resource::<VegetationGroundCursor>()
        .insert_resource(feathrise_editor_selection::snapping::OPERATIONS)
        .init_resource::<MeshSnapCursor>()
        .init_resource::<TerrainGroundCursor>()
        .add_systems(Update, (update_mesh_cursor, apply_selected_placement_relocation).chain()
            .after(update_scene_editor_numeric_scrub_mouse_guard));
    arm(&mut app, 0);
    let context = identity(&app);
    let mut cursor = app.world_mut().resource_mut::<TerrainGroundCursor>();
    cursor.identity = Some(context);
    cursor.ray = Some(CursorRay { origin: Vec3::new(6.3, 20.0, 6.3), direction: Vec3::NEG_Y, epoch: 1 });
    (app, root, terrain)
}

fn step(app: &mut App) {
    app.world_mut().resource_mut::<SceneCursorHit>().ground_click_world = None;
    cursor_for_tests(app.world_mut());
    app.update();
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().clear();
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().clear();
}

fn begin(app: &mut App, control: bool) -> std::sync::mpsc::Sender<()> {
    let context = identity(app);
    let origin = context.translation_snap.unwrap().origin();
    let settings = app.world().resource::<EditorSettings>().editor_snapping;
    let snap = if matches!(&context.relocation, Some((_, crate::viewport::vegetation_ground::GroundCursorTarget::RelocateBuilding { .. }, _, _))) {
        app.world().resource::<BuildingPlacementControls>().snap_policy(settings, control, origin)
    } else { settings.translation_snap(control, origin) };
    {
        let mut cursor = app.world_mut().resource_mut::<TerrainGroundCursor>();
        let ray = cursor.ray.unwrap();
        cursor.capture_click(context, ray, Some(snap));
    }
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
    if control { app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::ControlLeft); }
    cursor_for_tests(app.world_mut());
    let release = hold_cursor_result_for_tests(app.world_mut());
    app.update(); // 第一个真实点击仍在屏障后；不能把上一hover误用为重定位落点。
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().release(MouseButton::Left);
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().release(KeyCode::ControlLeft);
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().clear();
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().clear();
    release
}

#[test]
fn terrain_patch_relocation_uses_real_click_in_source_space_without_ordinary_binding() {
    let (mut app, root, terrain) = fixture(false);
    app.add_plugins(bevy::transform::TransformPlugin);
    let frame = TerrainObjectTransform { translation: [-18.0, 5.0, 27.0], yaw_degrees: 31.0,
        pitch_degrees: 17.0, roll_degrees: -12.0, scale: [2.0, 3.0, 5.0] };
    let (map, object, before) = {
        let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
        let draft = session.draft.as_mut().unwrap();
        let source = &mut Arc::make_mut(draft.manifest.terrains.as_mut().unwrap())[0];
        source.transform = frame;
        source.terrain.kind = feathrise_scene_content::SceneTerrainKind::SparseClipmap;
        source.world_min = [-20.0; 2]; source.world_max = [20.0; 2];
        let object = source.clone();
        let record = &mut draft.placements.placements[0];
        record.translation = [2.0, 3.0, 2.0];
        record.terrain_binding = None;
        record.terrain_patch = Some(feathrise_scene_content::ScenePlacementTerrainPatch { terrain_id: Some(terrain.clone()), ..Default::default() });
        (draft.scene_id.clone(), object, record.clone())
    };
    let parent = install_patch_terrain(&mut app, &map, &[object]).0[0];
    let local = |record: &ScenePlacementRecord| Transform::from_translation(record.translation.into())
        .with_rotation(Quat::from_rotation_y(record.yaw_degrees.to_radians())).with_scale(record.scale.into());
    app.world_mut().entity_mut(root).insert((ScenePlacementInstance::new(&map, &before), local(&before), ChildOf(parent)));
    arm(&mut app, 0);
    let hit = frame.as_transform().transform_point(Vec3::new(6.3, 2.0, 6.3));
    app.world_mut().resource_mut::<TerrainGroundCursor>().ray.as_mut().unwrap().origin = hit + Vec3::Y * 30.0;
    let context = identity(&app);
    app.world_mut().resource_mut::<TerrainGroundCursor>().identity = Some(context);
    let release = begin(&mut app, false);
    assert_eq!(app.world().resource::<EditorAuthoringSession>().draft.as_ref().unwrap().placements.placements[0], before);
    release.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while app.world().resource::<EditorAuthoringSession>().revision == 7 {
        assert!(Instant::now() < deadline, "补丁真实吸附必须在有限时间内完成");
        step(&mut app); std::thread::sleep(Duration::from_millis(1));
    }
    let session = app.world().resource::<EditorAuthoringSession>();
    let after = &session.draft.as_ref().unwrap().placements.placements[0];
    assert!(Vec3::from_array(after.translation).abs_diff_eq(Vec3::new(6.3, 2.0, 6.3), 0.001));
    assert!(after.terrain_binding.is_none());
    assert_eq!(after.terrain_patch.as_ref().unwrap().terrain_id.as_ref(), Some(&terrain));
    assert!(!after.height_mode.follows_terrain());
    assert_eq!(session.undo.len(), 1);
    assert_eq!(app.world().get::<ChildOf>(root).map(ChildOf::parent), Some(parent));
    let original_world = frame.as_transform().to_matrix() * local(&before).to_matrix();
    let expected = Mat4::from_translation(hit - original_world.w_axis.truncate()) * original_world;
    let actual = app.world().get::<GlobalTransform>(root).unwrap().to_matrix();
    for point in [Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::Z] {
        assert!(actual.transform_point3(point).abs_diff_eq(expected.transform_point3(point), 0.001));
    }
}

#[test]
fn terrain_patch_relocation_rejects_retired_source_after_real_click_freezes() {
    use bevy::ecs::system::RunSystemOnce;

    fn runtime_parents(app: &mut App) -> (Option<Entity>, Option<Entity>) {
        app.world_mut().run_system_once(|session: Res<EditorAuthoringSession>, queries: feathrise_scene::TerrainQuerySources| {
            let draft = session.draft.as_ref().unwrap();
            let objects = draft.manifest.terrains.as_ref().unwrap();
            (queries.instance(&draft.scene_id, &objects[0].id), queries.instance(&draft.scene_id, &objects[1].id))
        }).unwrap()
    }

    for missing_definition in [true, false] {
        let (mut app, root, source_id) = fixture(false);
        app.add_plugins(bevy::transform::TransformPlugin);
        let target_id = TerrainId::parse("relocation-ready-target").unwrap();
        let (map, objects, before) = {
            let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
            let draft = session.draft.as_mut().unwrap();
            let mut source = draft.manifest.terrains.as_ref().unwrap()[0].clone();
            source.terrain.kind = feathrise_scene_content::SceneTerrainKind::SparseClipmap;
            source.world_min = [-20.0; 2]; source.world_max = [20.0; 2];
            source.transform.translation = [-30.0, 0.0, 0.0];
            let mut target = source.clone();
            target.id = target_id.clone(); target.transform = TerrainObjectTransform::default();
            let objects = [source, target];
            draft.manifest.terrains = Some(Arc::from(objects.clone()));
            let record = &mut draft.placements.placements[0];
            record.translation = [2.0, 3.0, 2.0];
            record.terrain_binding = None;
            record.terrain_patch = Some(feathrise_scene_content::ScenePlacementTerrainPatch { terrain_id: Some(source_id.clone()), ..Default::default() });
            (draft.scene_id.clone(), objects, record.clone())
        };
        let (parents, ground) = install_patch_terrain(&mut app, &map, &objects);
        let transform = Transform::from_translation(before.translation.into())
            .with_rotation(Quat::from_rotation_y(before.yaw_degrees.to_radians())).with_scale(before.scale.into());
        let path = feathrise_scene_content::SceneInstancePath::root(map.clone()).terrain(source_id.clone());
        app.world_mut().entity_mut(root).insert((ScenePlacementInstance::new(&map, &before), transform,
            ChildOf(parents[0]), feathrise_scene::TerrainVolumeAuthorPreviewRoot(path.clone())));
        assert_eq!(runtime_parents(&mut app), (Some(parents[0]), Some(parents[1])));
        assert_eq!(ground.ray(Vec3::new(6.3, 20.0, 6.3), Vec3::NEG_Y).unwrap().0, target_id);
        arm(&mut app, 0);
        let context = identity(&app);
        app.world_mut().resource_mut::<TerrainGroundCursor>().identity = Some(context);
        let release = begin(&mut app, false);
        let previews = app.world().resource::<EditorAuthoringSession>().placement_previews.clone();
        let hidden = app.world().resource::<SceneEditorState>().terrain_hidden.clone();
        let dirty = app.world().resource::<SceneEditorState>().dirty;
        let visibility = *app.world().get::<Visibility>(root).unwrap();
        let world_pose = app.world().get::<GlobalTransform>(root).unwrap().to_matrix();

        // 两个源均已就绪时才冻结真实Collider点击；随后只使A的运行身份失效，B和作者修订保持有效。
        // 此例覆盖快照之后的运行时退役窗口，不绕过正常建快照对全部作者定义/姿态的校验。
        if missing_definition {
            app.world_mut().entity_mut(parents[0]).remove::<feathrise_scene::TerrainObjectInstance>();
        } else {
            app.world_mut().get_mut::<feathrise_scene::SubsceneInstance>(parents[0]).unwrap().batch = Entity::PLACEHOLDER;
        }
        assert_eq!(runtime_parents(&mut app), (None, Some(parents[1])));
        release.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while cursor_running_for_tests(app.world()) {
            assert!(Instant::now() < deadline, "源失效后的真实点击必须在有限时间内完成");
            step(&mut app); std::thread::sleep(Duration::from_millis(1));
        }
        for _ in 0..3 { step(&mut app); }
        let session = app.world().resource::<EditorAuthoringSession>();
        let draft = session.draft.as_ref().unwrap();
        assert_eq!(draft.placements.placements[0], before);
        assert!(session.undo.is_empty() && session.redo.is_empty());
        assert_eq!((session.revision, session.terrain_revision, session.placement_structure_revision), (7, 0, 3));
        assert!(Arc::ptr_eq(draft.terrain_ground.as_ref().unwrap(), &ground));
        assert_eq!(session.placement_previews, previews);
        assert_eq!(app.world().get::<ChildOf>(root).map(ChildOf::parent), Some(parents[0]));
        assert_eq!(app.world().get::<Transform>(root), Some(&transform));
        assert_eq!(app.world().get::<GlobalTransform>(root).unwrap().to_matrix(), world_pose);
        assert_eq!(app.world().get::<Visibility>(root), Some(&visibility));
        assert_eq!(app.world().get::<feathrise_scene::TerrainVolumeAuthorPreviewRoot>(root).unwrap().0, path);
        assert!(app.world().get::<ScenePlacementInstance>(root).unwrap().matches_record(&map, &before));
        let editor = app.world().resource::<SceneEditorState>();
        assert_eq!(editor.dirty, dirty);
        assert!(Arc::ptr_eq(&editor.terrain_hidden, &hidden));
        assert!(editor.status.contains("关联地形实例尚未就绪"), "{}", editor.status);
        assert_eq!(app.world().resource::<TerrainGroundCursor>().click_terrain.as_ref(), Some(&target_id));
    }
}

#[test]
fn object_relocation_uses_real_async_click_once_with_snap_enabled_or_disabled() {
    for (enabled, control) in [(false, false), (false, true), (true, false), (true, true)] {
        let (mut app, root, terrain) = fixture(enabled);
        let before = app.world().resource::<EditorAuthoringSession>().draft.as_ref().unwrap().placements.placements[0].clone();
        let release = begin(&mut app, control);
        assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
        assert_eq!(app.world().resource::<EditorAuthoringSession>().draft.as_ref().unwrap().placements.placements[0], before);
        app.world_mut().resource_mut::<TerrainGroundCursor>().ray.as_mut().unwrap().origin.x = 50.0;
        release.send(()).unwrap(); // 松键且指针移入空白后，完整真实点击仍完成一次。
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.world().resource::<EditorAuthoringSession>().revision == 7 {
            assert!(Instant::now() < deadline, "重定位真实点击必须在有限时间内完成");
            step(&mut app);
            std::thread::sleep(Duration::from_millis(1));
        }
        let session = app.world().resource::<EditorAuthoringSession>();
        let after = &session.draft.as_ref().unwrap().placements.placements[0];
        let xz = if enabled != control { 6.0 } else { 6.3 };
        assert_eq!(after.translation, [xz, 2.0, xz]);
        assert_eq!(after.terrain_binding.as_ref().unwrap().terrain_id, terrain);
        assert_eq!(after.yaw_degrees, before.yaw_degrees);
        assert_eq!(after.scale, before.scale);
        assert_eq!(session.undo.len(), 1);
        assert_eq!(session.revision, 8);
        assert_eq!(app.world().get::<Transform>(root).unwrap().translation, Vec3::from_array(after.translation));
        assert!(!app.world().resource::<PlacementTransformInputState>().relocation_armed());
        for _ in 0..3 { step(&mut app); }
        assert_eq!(app.world().resource::<EditorAuthoringSession>().undo.len(), 1);
    }
}

#[test]
fn object_relocation_cancels_raw_click_after_scene_author_terrain_or_same_pose_selection_changes() {
    for variant in 0..5 {
        let (mut app, _, _) = fixture(false);
        let before = app.world().resource::<EditorAuthoringSession>().draft.as_ref().unwrap().placements.placements.clone();
        let release = begin(&mut app, false);
        let map = app.world().resource::<SceneEditorState>().selected_scene_id.clone();
        match variant {
            0 => app.world_mut().resource_mut::<SceneEditorState>().selected_scene_id = Some(feathrise_scene_content::SceneId::parse("MAP-other").unwrap()),
            1 => app.world_mut().resource_mut::<EditorAuthoringSession>().revision += 1,
            2 => app.world_mut().resource_mut::<EditorAuthoringSession>().terrain_revision += 1,
            3 => arm(&mut app, 1),
            _ => app.world_mut().resource_mut::<EditorAuthoringSession>().placement_structure_revision += 1,
        }
        if matches!(variant, 1 | 3 | 4) {
            arm(&mut app, if variant == 3 { 1 } else { 0 });
            let changed = identity(&app);
            app.world_mut().resource_mut::<TerrainGroundCursor>().identity = Some(changed);
        }
        step(&mut app); // 身份失配时任务仍在屏障后，必须此帧作废点击权限。
        app.world_mut().resource_mut::<SceneEditorState>().selected_scene_id = map;
        app.world_mut().resource_mut::<EditorAuthoringSession>().revision = 7;
        app.world_mut().resource_mut::<EditorAuthoringSession>().terrain_revision = 0;
        app.world_mut().resource_mut::<EditorAuthoringSession>().placement_structure_revision = 3;
        arm(&mut app, 0);
        let restored = identity(&app);
        app.world_mut().resource_mut::<TerrainGroundCursor>().identity = Some(restored);
        release.send(()).unwrap(); // 恢复原身份后也不能重新获得旧点击权限。
        let deadline = Instant::now() + Duration::from_secs(5);
        while cursor_running_for_tests(app.world()) {
            assert!(Instant::now() < deadline);
            step(&mut app);
            std::thread::sleep(Duration::from_millis(1));
        }
        for _ in 0..3 { step(&mut app); }
        let session = app.world().resource::<EditorAuthoringSession>();
        assert_eq!(session.draft.as_ref().unwrap().placements.placements, before, "case {variant}");
        assert!(session.undo.is_empty(), "case {variant}");
        assert_eq!(session.revision, 7);
    }
}

/// 在建筑校验槽之前截获每帧的请求，避免短命消息掩盖抢发或重复投递。
fn building_clicks(enabled: bool, control: bool, grid: f32, interrupt: impl FnOnce(&mut App)) -> Vec<Vec2> {
    let (mut app, root, terrain) = fixture(enabled);
    let (scene, before) = {
        let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
        let draft = session.draft.as_mut().unwrap();
        draft.placements.placements[0].building_preset_id = Some("test-building".into());
        (draft.scene_id.clone(), draft.placements.placements.clone())
    };
    app.world_mut().resource_mut::<BuildingPlacementControls>().grid_step_meters = grid;
    let context = identity(&app);
    app.world_mut().resource_mut::<TerrainGroundCursor>().identity = Some(context);
    app.world_mut().resource_mut::<TerrainGroundCursor>().ray.as_mut().unwrap().origin.z = 4.7;
    let release = begin(&mut app, control);
    assert!(app.world().resource::<Messages<BuildingEditRequest>>().is_empty());
    assert!(app.world().resource::<PlacementTransformInputState>().relocation_armed());
    interrupt(&mut app);
    assert!(app.world().resource::<Messages<BuildingEditRequest>>().is_empty());
    app.world_mut().resource_mut::<TerrainGroundCursor>().ray.as_mut().unwrap().origin.x = 50.0;
    release.send(()).unwrap(); // 松手并移到空白后，仍只认按下时的真实地形射线。
    let mut points = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut tail = 3;
    while cursor_running_for_tests(app.world()) || tail > 0 {
        assert!(Instant::now() < deadline);
        step(&mut app);
        for request in app.world_mut().resource_mut::<Messages<BuildingEditRequest>>().drain() {
            let BuildingEditRequest::Relocate { target, world_xz, terrain_hit: None, object_click: Some(hit) } = request else {
                panic!("多地形只提交建筑移动种子，不能携带单地形三角")
            };
            assert_eq!(hit.terrain, terrain);
            assert!(hit.position.abs_diff_eq(Vec3::new(6.3, 2.0, 4.7), 0.001));
            assert_eq!(target.scene_id, scene);
            assert_eq!(target.placement_id, before[0].id);
            assert_eq!((target.record_index, target.structure_revision, target.author_revision), (0, 3, 7));
            points.push(world_xz);
        }
        if !cursor_running_for_tests(app.world()) { tail -= 1; }
        std::thread::sleep(Duration::from_millis(1));
    }
    let session = app.world().resource::<EditorAuthoringSession>();
    assert_eq!(session.draft.as_ref().unwrap().placements.placements, before);
    assert_eq!(app.world().get::<Transform>(root).unwrap().translation, Vec3::from_array(before[0].translation));
    assert_eq!(session.revision, 7);
    assert!(session.undo.is_empty() && !app.world().resource::<SceneEditorState>().dirty);
    if !points.is_empty() { assert!(!app.world().resource::<PlacementTransformInputState>().relocation_armed()); }
    points
}

#[test]
fn object_building_relocation_submits_once_after_release_with_frozen_snap() {
    assert_eq!(building_clicks(true, false, 0.0, |_| {}), [Vec2::new(6.0, 5.0)]);
    assert_eq!(building_clicks(true, true, 0.0, |_| {}), [Vec2::new(6.3, 4.7)]);
    assert_eq!(building_clicks(false, true, 2.0, |_| {}), [Vec2::new(6.0, 4.0)]);
}

#[test]
fn object_building_relocation_cancels_after_controls_or_revision_change_even_if_restored() {
    for controls in [true, false] {
        let clicks = building_clicks(true, false, 0.0, |app| {
            if controls {
                app.world_mut().resource_mut::<BuildingPlacementControls>().connection_snap = true;
            } else {
                app.world_mut().resource_mut::<EditorAuthoringSession>().revision += 1;
            }
            let changed = identity(app);
            app.world_mut().resource_mut::<TerrainGroundCursor>().identity = Some(changed);
            step(app); // 任务仍在屏障后，失效必须在恢复原身份之前撤销旧点击。
            app.world_mut().resource_mut::<BuildingPlacementControls>().connection_snap = false;
            app.world_mut().resource_mut::<EditorAuthoringSession>().revision = 7;
            arm(app, 0);
            let restored = identity(app);
            app.world_mut().resource_mut::<TerrainGroundCursor>().identity = Some(restored);
        });
        assert!(clicks.is_empty(), "控件变更={controls}");
    }
}

#[test]
fn object_building_relocation_rechecks_next_frame_and_validates_the_clicked_floor() {
    use bevy::ecs::system::RunSystemOnce;
    use crate::authoring::buildings::{BuildingEditValidation, move_test_support::{
        install_existing_edit_validator, poll_finished_edit_validation,
    }};
    use feathrise_scene_content::{BuildingPresetDescriptor, BuildingPresetRegistry};

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Change { None, Level, Catalog, Ground }
    let pending = |app: &mut App| app.world_mut().run_system_once(|slot: BuildingEditValidation| slot.pending()).unwrap();
    for change in [Change::None, Change::Level, Change::Catalog, Change::Ground] {
        let (mut app, root, lower) = fixture(true);
        // 原根在四米层。从两层之间发射，五点若借用原高度会错误地命中上层。
        let before = {
            let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
            let draft = session.draft.as_mut().unwrap();
            let floor = draft.manifest.terrains.as_ref().unwrap()[0].clone();
            let mut roof = floor.clone();
            roof.id = TerrainId::parse("relocation-roof").unwrap();
            roof.transform.translation[1] = 2.0;
            let objects: Arc<[_]> = Arc::from([floor, roof]);
            draft.terrain_ground = Some(TerrainGroundSnapshot::test_meshes(draft.scene_id.clone(), &objects, relocation_collider()));
            draft.manifest.terrains = Some(objects);
            let record = &mut draft.placements.placements[0];
            record.building_preset_id = Some("test-building".into());
            record.yaw_degrees = 0.0;
            record.scale = [1.0; 3];
            record.clone()
        };
        install_existing_edit_validator(&mut app, BuildingPresetDescriptor::from_asset(
            "test-building".into(), "地基测试".into(), before.asset_path.clone(), before.asset_target.clone(),
        ));
        // 模拟点击后目录才首次就绪。恢复时目录与空间索引同为修订 1，拒绝只能来自旧点击。
        let catalog = (change == Change::Catalog).then(|| app.world_mut().remove_resource::<BuildingPresetRegistry>().unwrap());
        let context = identity(&app);
        app.world_mut().resource_mut::<TerrainGroundCursor>().identity = Some(context);
        app.world_mut().resource_mut::<TerrainGroundCursor>().ray.as_mut().unwrap().origin.y = 3.0;
        let release = begin(&mut app, false);
        app.world_mut().resource_mut::<TerrainGroundCursor>().ray.as_mut().unwrap().origin.x = 50.0;
        release.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.world().resource::<Messages<BuildingEditRequest>>().is_empty() {
            assert!(Instant::now() < deadline, "未投递建筑重定位请求 {change:?}");
            step(&mut app);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(!pending(&mut app));
        assert!(app.world().resource::<SceneCursorHit>().cursor_world.is_none());
        match change {
            Change::None => {}
            Change::Level => app.world_mut().resource_mut::<BuildingPlacementControls>().level_terrain = true,
            Change::Catalog => { app.insert_resource(catalog.unwrap()); }
            Change::Ground => {
                let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
                let draft = session.draft.as_mut().unwrap();
                let old = draft.terrain_ground.as_ref().unwrap();
                let new = TerrainGroundSnapshot::test_meshes(draft.scene_id.clone(),
                    draft.manifest.terrains.as_ref().unwrap(), relocation_collider());
                assert_eq!((old.generation, old.revision), (new.generation, new.revision));
                assert!(!old.same_ground(&new));
                draft.terrain_ground = Some(new);
            }
        }
        step(&mut app);
        assert_eq!(pending(&mut app), change == Change::None, "{change:?}");
        if change == Change::None { poll_finished_edit_validation(&mut app); }
        let session = app.world().resource::<EditorAuthoringSession>();
        let editor = app.world().resource::<SceneEditorState>();
        let after = &session.draft.as_ref().unwrap().placements.placements[0];
        if change == Change::None {
            assert_eq!(after.translation, [6.0, 2.0, 6.0], "{}", editor.status);
            assert_eq!(after.terrain_binding.as_ref().unwrap().terrain_id, lower);
            assert_eq!((session.revision, session.undo.len(), editor.dirty), (8, 1, true));
        } else {
            assert_eq!(editor.status, "建筑选项、预设或承托地形已变化，请重新选择落点", "{change:?}");
            assert_eq!(after, &before);
            assert_eq!((session.revision, session.undo.len(), editor.dirty), (7, 0, false));
        }
        assert_eq!(app.world().get::<Transform>(root).unwrap().translation, Vec3::from_array(after.translation));
    }
}
