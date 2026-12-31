//! 用真实多选、草稿历史和作者预览队列验证单字段赋值，覆盖锁定、迟到输入和整组失败。

use super::*;
use crate::viewport::placement_move::interaction_tests::{batch_preview_fixture, batch_undo_resources};
use bevy::{ecs::system::RunSystemOnce, ui::RelativeCursorPosition};
use feathrise_scene::ScenePlacementInstance;
use feathrise_scene_content::{MeshCollisionLodSettings, MeshDisplayLodSettings, MeshLodMode};
use serde_json::json;

#[path = "input_tests.rs"]
mod input;

fn tick(app: &mut App) {
    app.update();
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().clear();
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().clear();
}

fn point(x: f32) -> RelativeCursorPosition {
    RelativeCursorPosition { cursor_over: true, normalized: Some(Vec2::new(x / 120., 0.)) }
}

fn records(app: &App) -> &[ScenePlacementRecord] {
    &app.world().resource::<EditorAuthoringSession>().draft.as_ref().unwrap().placements.placements
}

fn select(app: &mut App) {
    app.world_mut().resource_scope(|world, mut selection: Mut<PlacementSelectionSet>| {
        let session = world.resource::<EditorAuthoringSession>();
        let members = session.draft.as_ref().unwrap().placements.placements.iter().enumerate()
            .map(|(index, record)| SelectedMember {
                index, id: record.id.clone(), position: Vec3::from_array(record.translation),
            }).collect();
        selection.publish_from_tree(members, session, None);
    });
}

fn fixture() -> (App, [Entity; 2]) {
    let (mut app, roots, _, _) = batch_preview_fixture();
    batch_undo_resources(&mut app);
    let scene = {
        let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
        let draft = session.draft.as_mut().unwrap();
        let records = &mut draft.placements.placements;
        let mut third = records[0].clone();
        third.id = "locked-chest".into();
        Arc::make_mut(&mut third.editor).locked = true;
        records.push(third);
        // 组件内的开箱条件与编辑器的锁是两件事。未知字段也必须原样跟随各自的实例。
        for (i, record) in records.iter_mut().enumerate() {
            let coins = [10, 50, 70][i];
            Arc::make_mut(&mut record.editor).components.insert("example.chest".into(),
                json!({"coins": coins, "locked": i == 0, "old": [i, "keep"]}));
        }
        records[1].mesh_lod = Some(MeshLodPolicy {
            display: MeshLodMode::Override(MeshDisplayLodSettings { max_error_pixels: 3.0, hysteresis_ratio: 0.2 }),
            collision: MeshLodMode::Disabled,
        });
        draft.scene_id.clone()
    };
    for (index, root) in roots.into_iter().enumerate() {
        let instance = ScenePlacementInstance::new(&scene, &records(&app)[index]);
        app.world_mut().entity_mut(root).insert(instance);
    }
    select(&mut app);
    (app, roots)
}

fn capture(app: &App) -> Result<Batch, &'static str> {
    Batch::capture(app.world().resource(), app.world().resource(), None)
}

fn apply(app: &mut App, batch: &Batch, edit: Edit) -> Result<usize, String> {
    let batch = batch.clone();
    app.world_mut().run_system_once(move |mut commands: Commands, mut session: ResMut<EditorAuthoringSession>,
        selection: Res<PlacementSelectionSet>, mut queue: ResMut<CourtyardAuthoringState>, mut editor: ResMut<SceneEditorState>| {
        batch.apply(edit, &mut commands, &mut session, &selection, None, &mut queue, &mut editor)
    }).unwrap()
}

fn check_preview(app: &mut App, roots: [Entity; 2]) {
    app.world_mut().run_system_once(crate::authoring::courtyards::sync_visuals).unwrap();
    let session = app.world().resource::<EditorAuthoringSession>();
    let draft = session.draft.as_ref().unwrap();
    assert_eq!(session.placement_previews.len(), 2, "锁定宝箱不能生成新预览");
    for (index, root) in roots.into_iter().enumerate() {
        let instance = app.world().get::<ScenePlacementInstance>(root).unwrap();
        assert!(instance.matches_record(&draft.scene_id, &records(app)[index]));
    }
}

#[test]
fn display_only_keeps_instance_components_and_collision_through_one_undo_and_redo() {
    let (mut app, roots) = fixture();
    let before = records(&app).to_vec();
    let batch = capture(&app).unwrap();
    assert_eq!((batch.writable, batch.locked, batch.unwritable), (2, 1, 0));
    assert_eq!(batch.display, Value::Mixed);
    assert_eq!(batch.collision, Value::Mixed);
    assert_eq!(batch.field(Field::LodScreenError), Value::Unavailable);
    assert_eq!(batch.seed(Field::LodScreenError), None);
    let edit = Edit::Mode(Action::DisplayLodOriginal);
    assert_eq!(apply(&mut app, &batch, edit), Ok(2));
    let mut expected = before.clone();
    for record in &mut expected[..2] {
        record.mesh_lod.get_or_insert_default().display = MeshLodMode::Disabled;
    }
    assert_eq!(records(&app), expected);
    assert!(app.world().resource::<SceneEditorState>().dirty);
    let session = app.world().resource::<EditorAuthoringSession>();
    assert!(matches!(session.undo.last(), Some(EditorCommand::CourtyardBatch(change)) if change.changed.len() == 2));
    assert_eq!(session.undo.len(), 1);
    assert!(apply(&mut app, &batch, edit).is_err());
    select(&mut app);
    let fresh = capture(&app).unwrap();
    assert!(apply(&mut app, &fresh, Edit::Mode(Action::CollisionLodOriginal)).is_err(), "预览仍在投递");
    check_preview(&mut app, roots);
    assert_eq!(apply(&mut app, &fresh, edit), Ok(0));
    for undo in [true, false] {
        let mut editor = app.world_mut().resource_mut::<SceneEditorState>();
        editor.undo_requested = undo;
        editor.redo_requested = !undo;
        app.world_mut().run_system_once(crate::authoring::apply_undo_redo).unwrap();
        assert_eq!(records(&app), if undo { &before[..] } else { &expected[..] });
        let session = app.world().resource::<EditorAuthoringSession>();
        assert_eq!((session.undo.len(), session.redo.len()), (usize::from(!undo), usize::from(undo)));
        check_preview(&mut app, roots);
    }
}

#[test]
fn numeric_edit_requires_a_common_override_and_preserves_the_other_setting() {
    let (mut app, roots) = fixture();
    let original = records(&app).to_vec();
    let batch = capture(&app).unwrap();
    let set = Edit::Number(Field::LodScreenError, 1.8);
    assert!(apply(&mut app, &batch, set).is_err());
    assert_eq!(records(&app), original);
    assert_eq!(apply(&mut app, &batch, Edit::Mode(Action::DisplayLodCustom)), Ok(1));
    assert_eq!(records(&app)[1], original[1]);
    select(&mut app);
    check_preview(&mut app, roots);
    let batch = capture(&app).unwrap();
    assert_eq!(batch.display, Value::Common(Action::DisplayLodCustom));
    assert_eq!(batch.field(Field::LodScreenError), Value::Mixed);
    assert_eq!(batch.field(Field::LodHysteresis), Value::Mixed);
    assert_eq!(batch.field(Field::LodCollisionError), Value::Unavailable);
    let mut expected = records(&app).to_vec();
    for edit in [Edit::Number(Field::LodHysteresis, f32::NAN), Edit::Number(Field::LodScreenError, 17.0),
        Edit::Number(Field::TranslationX, 0.0), Edit::Mode(Action::RotateQuarterTurn)]
    {
        assert!(apply(&mut app, &batch, edit).is_err());
        assert_eq!(records(&app), expected);
    }
    assert_eq!(apply(&mut app, &batch, set), Ok(2));
    for record in &mut expected[..2] {
        let MeshLodMode::Override(settings) = &mut record.mesh_lod.as_mut().unwrap().display else { unreachable!() };
        settings.max_error_pixels = 1.8;
    }
    assert_eq!(records(&app), expected);
    assert_eq!(app.world().resource::<EditorAuthoringSession>().undo.len(), 2);
    select(&mut app);
    check_preview(&mut app, roots);
    let batch = capture(&app).unwrap();
    assert_eq!(batch.field(Field::LodScreenError), Value::Common(1.8));
    assert_eq!(batch.seed(Field::LodScreenError), Some(1.8));
    assert_eq!(apply(&mut app, &batch, Edit::Mode(Action::CollisionLodCustom)), Ok(2));
    select(&mut app);
    check_preview(&mut app, roots);
    let batch = capture(&app).unwrap();
    assert_eq!(apply(&mut app, &batch, Edit::Number(Field::LodCollisionError, 0.0001)), Ok(2));
    for record in &mut expected[..2] {
        record.mesh_lod.as_mut().unwrap().collision = MeshLodMode::Override(MeshCollisionLodSettings {
            max_error_meters: 0.0001, ..default()
        });
    }
    assert_eq!(records(&app), expected);
}

#[test]
fn stale_selection_document_permission_and_invalid_last_member_do_not_publish() {
    let (mut app, _) = fixture();
    let old = capture(&app).unwrap();
    select(&mut app);
    let edit = Edit::Mode(Action::DisplayLodOriginal);
    assert!(apply(&mut app, &old, edit).is_err());
    let old = capture(&app).unwrap();
    app.world_mut().resource_mut::<EditorAuthoringSession>().placement_deletions = default();
    assert!(apply(&mut app, &old, edit).is_err(), "同场景重开不能复用旧按钮");
    let batch = capture(&app).unwrap();
    app.world_mut().resource_mut::<EditorAuthoringSession>().saving = true;
    assert!(apply(&mut app, &batch, edit).is_err());
    {
        let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
        session.saving = false;
        session.successful_save_sequence += 1;
    }
    assert!(apply(&mut app, &batch, edit).is_err(), "保存回执前的按压不能沿用");
    let batch = capture(&app).unwrap();
    {
        let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
        let records = &mut session.draft.as_mut().unwrap().placements.placements;
        Arc::make_mut(&mut records[1].editor).locked = true;
        Arc::make_mut(&mut records[2].editor).locked = false;
    }
    let before = records(&app).to_vec();
    assert!(apply(&mut app, &batch, edit).is_err(), "可写数量相同也要核对具体成员");
    assert_eq!(records(&app), before);
    app.world_mut().resource_mut::<EditorAuthoringSession>().draft.as_mut().unwrap().placements.placements[2].scale[0] = 0.0;
    let batch = capture(&app).unwrap();
    let before = records(&app).to_vec();
    assert!(apply(&mut app, &batch, edit).is_err());
    assert_eq!(records(&app), before);
    assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
    assert!(!app.world().resource::<SceneEditorState>().dirty);
    assert!(!app.world().resource::<CourtyardAuthoringState>().visual_sync_pending());
}

#[test]
fn mixed_types_and_unwritable_members_are_visible_but_never_edited() {
    let (mut app, _) = fixture();
    {
        let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
        let second = &mut session.draft.as_mut().unwrap().placements.placements[1];
        second.asset_target = ScenePlacementAssetTarget::DEFAULT_CUBOID;
        second.asset_path.clear();
    }
    assert!(capture(&app).is_err());
    {
        let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
        let records = &mut session.draft.as_mut().unwrap().placements.placements;
        Arc::make_mut(&mut records[0].editor).disabled = true;
        Arc::make_mut(&mut records[1].editor).hidden = true;
    }
    let batch = capture(&app).unwrap();
    assert_eq!((batch.writable, batch.locked, batch.unwritable), (0, 1, 2));
    assert_eq!(batch.display, Value::Unavailable);
    assert!(apply(&mut app, &batch, Edit::Mode(Action::DisplayLodOriginal)).is_err());
    assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
}

#[test]
fn mixed_scrub_seed_comes_from_first_writable_record_only() {
    let (mut app, _) = fixture();
    {
        let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
        let records = &mut session.draft.as_mut().unwrap().placements.placements;
        Arc::make_mut(&mut records[0].editor).locked = true;
        Arc::make_mut(&mut records[2].editor).locked = false;
        lod::set_mode(Action::DisplayLodCustom, &mut records[2]).unwrap();
    }
    let batch = capture(&app).unwrap();
    assert_eq!(batch.field(Field::LodScreenError), Value::Mixed);
    assert_eq!(batch.seed(Field::LodScreenError), Some(3.0));
    assert_eq!(batch.seed(Field::LodCollisionError), None);
    assert_eq!(batch.seed(Field::TranslationX), None);
}

#[test]
fn published_placement_selection_is_not_an_edit_to_a_courtyard_preset() {
    let (mut app, _) = fixture();
    {
        let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
        let records = &mut session.draft.as_mut().unwrap().placements.placements;
        records.pop(); // 单独构造已发布的普通多选，不改变树、视口或院落模板的选区约束。
        let original = records[0].clone();
        for i in 2..257 {
            records.push(ScenePlacementRecord { id: format!("chest-{i}"), ..original.clone() });
        }
    }
    select(&mut app);
    let batch = capture(&app).unwrap();
    assert_eq!(apply(&mut app, &batch, Edit::Mode(Action::DisplayLodOriginal)), Ok(257));
    assert!(records(&app).iter().all(|record| lod::selected(Action::DisplayLodOriginal, record)));
    let session = app.world().resource::<EditorAuthoringSession>();
    assert_eq!(session.undo.len(), 1);
    assert!(matches!(session.undo.last(), Some(EditorCommand::CourtyardBatch(change)) if change.changed.len() == 257));
}

#[test]
fn mixed_number_masks_seed_but_shows_live_drag_typed_and_erased_text_then_rebinds() {
    use feathrise_editor_ui::{
        EditorUiPlugin, NumericInputDisplayText, NumericInputProgressFill, NumericInputSetValue, NumericValue,
        UiInteraction, localization::EditorLocale, spawn_numeric_scrub_field,
    };
    let mut app = App::new();
    app.init_resource::<ButtonInput<KeyCode>>().init_resource::<ButtonInput<MouseButton>>()
        .add_plugins(EditorUiPlugin)
        .add_systems(Startup, |mut commands: Commands| {
            commands.spawn((Node::default(), InheritedVisibility::VISIBLE)).with_children(|parent| {
                let property = Field::LodScreenError.numeric_property(None, false, super::super::TransformInputs::Placement);
                spawn_numeric_scrub_field(parent, MixedNumber, default(), property.options(NumericValue::F32(2.0)));
            });
        });
    install(&mut app);
    tick(&mut app);
    let world = app.world_mut();
    let root = world.query_filtered::<Entity, With<MixedNumber>>().single(world).unwrap();
    let text = world.query_filtered::<Entity, With<NumericInputDisplayText>>().single(world).unwrap();
    let fill = world.query_filtered::<Entity, With<NumericInputProgressFill>>().single(world).unwrap();
    world.entity_mut(root).insert((UiInteraction::Hovered, point(0.), InheritedVisibility::VISIBLE,
        ComputedNode { size: Vec2::new(120., 26.), ..default() }));
    let check = |app: &App, expected: &str, display: Display| {
        assert_eq!(app.world().get::<Text>(text).unwrap().0, expected);
        assert_eq!(app.world().get::<Node>(fill).unwrap().display, display);
    };
    check(&app, "多个值", Display::None);
    app.insert_resource(EditorLocale::English);
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
    tick(&mut app);
    check(&app, "Mixed", Display::None);
    for (x, value) in [(20., "3.000"), (0., "2.000")] {
        app.world_mut().entity_mut(root).insert(point(x));
        tick(&mut app);
        check(&app, value, Display::Flex);
    }
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().release(MouseButton::Left);
    tick(&mut app);
    check(&app, "Mixed", Display::None);
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
    tick(&mut app);
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().release(MouseButton::Left);
    tick(&mut app);
    check(&app, "Mixed", Display::None);
    for (key, value) in [(KeyCode::Digit7, "7"), (KeyCode::Backspace, ""), (KeyCode::Escape, "Mixed")] {
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(key);
        tick(&mut app);
        check(&app, value, Display::None);
    }
    // 从混合选区切至共同真值恰好等于起点的新选区，必须清掉占位并恢复进度。
    app.world_mut().entity_mut(root).remove::<MixedNumber>();
    app.world_mut().write_message(NumericInputSetValue { entity: root, value: NumericValue::F32(2.0), cancel_edit: true });
    tick(&mut app);
    check(&app, "2.000", Display::Flex);
}
