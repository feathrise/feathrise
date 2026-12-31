//! 从公共数字框的真实按键、拖动到多选事务。字符结束和拖动开始可能出现在同一次 Update。

use super::*;
use crate::ui::placement_transform::{
    PlacementTransformInputSlot, handle_placement_transform_numeric_input,
    setup_placement_transform_numeric_inputs, sync_placement_transform_panel,
};
use feathrise_editor_ui::{
    ActiveNumericInput, EditorUiPlugin, EditorUiSystemSet, NumericInputCommitSource,
    NumericInputCommitted, NumericInputDisabled, NumericInputValue, NumericValue, UiInteraction,
};

const FIELD: Field = Field::LodScreenError;

fn input(field: Field, seed: f32, mixed: bool) -> (App, Entity) {
    let (mut app, _) = fixture();
    {
        let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
        let records = &mut session.draft.as_mut().unwrap().placements.placements;
        lod::set_mode(Action::DisplayLodCustom, &mut records[0]).unwrap();
        if matches!(field, Field::LodSafeNear | Field::LodCollisionError) {
            for record in &mut records[..2] { lod::set_mode(Action::CollisionLodCustom, record).unwrap(); }
        }
        if field.value(&records[0]) != seed { assert!(field.set_value(&mut records[0], seed)); }
        if !mixed { assert!(field.set_value(&mut records[1], seed)); }
        // 第四个对象预先存在，换选时只改变成员，不改变草稿或选区大小。
        let mut spare = records[1].clone();
        spare.id = "another-chest".into();
        assert!(FIELD.set_value(&mut spare, 5.0));
        records.push(spare);
    }
    let world = app.world_mut();
    let viewport = world.query_filtered::<Entity, With<crate::components::SceneEditorViewport>>().single(world).unwrap();
    world.entity_mut(viewport).insert(RelativeCursorPosition::default());
    world.spawn((PlacementTransformInputSlot(field), Node::default(), InheritedVisibility::VISIBLE));
    app.init_resource::<feathrise_editor_core::EditorSettings>()
        .init_asset::<Font>()
        .add_plugins(EditorUiPlugin)
        .add_systems(Update, (
            handle_placement_transform_numeric_input,
            setup_placement_transform_numeric_inputs,
            sync_placement_transform_panel,
        ).chain().after(EditorUiSystemSet::NumericInput));
    install(&mut app);
    tick(&mut app);
    tick(&mut app); // 生产 Rebind 在下一轮公共输入前重置焦点，即使起点与旧值相同。
    let world = app.world_mut();
    let root = world.query_filtered::<Entity, With<Field>>().single(world).unwrap();
    assert_eq!(world.get::<MixedNumber>(root).is_some(), mixed);
    assert!(world.get::<NumericInputDisabled>(root).is_none());
    assert_eq!(world.get::<NumericInputValue>(root).unwrap().0, NumericValue::F32(seed));
    world.entity_mut(root).insert((UiInteraction::Hovered, point(0.), InheritedVisibility::VISIBLE,
        ComputedNode { size: Vec2::new(120., 26.), ..default() }));
    (app, root)
}

fn mouse(app: &mut App, pressed: bool) {
    let mut mouse = app.world_mut().resource_mut::<ButtonInput<MouseButton>>();
    if pressed { mouse.press(MouseButton::Left); } else { mouse.release(MouseButton::Left); }
    tick(app);
}

fn focus(app: &mut App, root: Entity) {
    mouse(app, true);
    mouse(app, false);
    assert_eq!(app.world().resource::<ActiveNumericInput>().entity, Some(root));
}

fn key(app: &mut App, key: KeyCode) {
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(key);
    tick(app);
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().release(key);
}

#[test]
fn focused_field_drag_survives_old_text_commit_and_return_to_origin_keeps_mixed_values() {
    for back in [false, true] {
        let (mut app, root) = input(FIELD, 1.0, true);
        let mut expected = records(&app).to_vec();
        focus(&mut app, root);
        mouse(&mut app, true);
        let mut commits = app.world().resource::<Messages<NumericInputCommitted>>().get_cursor_current();
        app.world_mut().entity_mut(root).insert(point(20.));
        tick(&mut app);
        let text = commits.read(app.world().resource::<Messages<NumericInputCommitted>>()).next().unwrap();
        assert_eq!((text.entity, text.source, text.edited), (root, NumericInputCommitSource::Text, false));
        assert_eq!(app.world().get::<NumericInputValue>(root).unwrap().0, NumericValue::F32(2.0));
        if back { app.world_mut().entity_mut(root).insert(point(0.)); }
        tick(&mut app); // 正向停在同一档，不再有新的 Changed 能补救丢失的捕获。
        assert_eq!(records(&app), expected);
        assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
        mouse(&mut app, false);
        let scrub = commits.read(app.world().resource::<Messages<NumericInputCommitted>>()).next().unwrap();
        assert_eq!((scrub.entity, scrub.source, scrub.changed), (root, NumericInputCommitSource::Scrub, !back));
        if !back {
            for record in &mut expected[..2] { assert!(FIELD.set_value(record, 2.0)); }
        }
        assert_eq!(records(&app), expected);
        assert_eq!(app.world().resource::<EditorAuthoringSession>().undo.len(), usize::from(!back));
    }
}

#[test]
fn returning_to_off_step_seed_does_not_quantize_or_unify_mixed_fields() {
    let check = |field, seed, [dragged, step]: [f32; 2], mixed| {
        let (mut app, root) = input(field, seed, mixed);
        let before = records(&app).to_vec();
        assert_eq!(field.value(&before[1]) != seed, mixed);
        assert_eq!(app.world().get::<feathrise_editor_ui::NumericInputConfig>(root).unwrap().0, field.spec(None, false));
        focus(&mut app, root);
        mouse(&mut app, true);
        for (x, expected) in [(20., dragged), (21., step)] {
            app.world_mut().entity_mut(root).insert(point(x));
            tick(&mut app);
            assert_eq!(app.world().get::<NumericInputValue>(root).unwrap().0, NumericValue::F32(expected));
        }
        // 精确回到按下像素，不能把这一笔变成有净变化的赋值。
        app.world_mut().entity_mut(root).insert(point(0.));
        tick(&mut app);
        assert_eq!(app.world().get::<NumericInputValue>(root).unwrap().0, NumericValue::F32(seed));
        let mut commits = app.world().resource::<Messages<NumericInputCommitted>>().get_cursor_current();
        mouse(&mut app, false);
        let scrub = commits.read(app.world().resource::<Messages<NumericInputCommitted>>()).next().unwrap();
        assert_eq!((scrub.entity, scrub.source, scrub.changed), (root, NumericInputCommitSource::Scrub, false));
        assert_eq!(records(&app), before);
        assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
        assert!(!app.world().resource::<SceneEditorState>().dirty);
        assert_eq!(app.world().get::<MixedNumber>(root).is_some(), mixed);
    };
    // 先越过起拖阈值，再移动 1 像素核对原倍率下每个字段的步距。
    for mixed in [true, false] {
        check(Field::LodScreenError, 1.234, [2.234, 2.284], mixed);
        check(Field::LodHysteresis, 0.123, [0.223, 0.228], mixed);
        check(Field::LodSafeNear, 34.125, [54.125, 55.125], mixed);
        check(Field::LodCollisionError, 0.0123, [0.0143, 0.0144], mixed);
    }
}

#[test]
fn enter_requires_real_typing_and_can_apply_the_seed_to_the_other_member() {
    let (mut app, root) = input(FIELD, 1.0, true);
    let mut expected = records(&app).to_vec();
    focus(&mut app, root);
    key(&mut app, KeyCode::Enter);
    focus(&mut app, root);
    key(&mut app, KeyCode::Digit7);
    key(&mut app, KeyCode::Escape);
    assert_eq!(records(&app), expected);
    assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
    focus(&mut app, root);
    key(&mut app, KeyCode::Digit1);
    key(&mut app, KeyCode::Enter);
    assert!(FIELD.set_value(&mut expected[1], 1.0));
    assert_eq!(records(&app), expected);
    assert_eq!(app.world().resource::<EditorAuthoringSession>().undo.len(), 1);
}

#[test]
fn same_size_selection_rebind_drops_pending_text_and_replaces_the_drag_seed() {
    let (mut app, root) = input(FIELD, 1.0, true);
    let before = records(&app).to_vec();
    focus(&mut app, root);
    key(&mut app, KeyCode::Digit7);
    app.world_mut().resource_scope(|world, mut selection: Mut<PlacementSelectionSet>| {
        let members = [1, 3, 2].map(|index| {
            let record = &before[index];
            SelectedMember { id: record.id.clone(), index, position: Vec3::from_array(record.translation) }
        });
        selection.publish_from_tree(members.into(), world.resource::<EditorAuthoringSession>(), None);
    });
    key(&mut app, KeyCode::Enter); // 旧焦点与新选区同帧出现，提交只能被拒绝。
    tick(&mut app);
    assert_eq!(records(&app), before);
    assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
    assert!(app.world().get::<MixedNumber>(root).is_some());
    assert_eq!(app.world().get::<NumericInputValue>(root).unwrap().0, NumericValue::F32(3.0));
}

#[test]
fn hidden_inspector_rejects_pending_text_and_drag_before_rebinding() {
    use crate::{resources::SceneEditorLayoutState, types::EditorLayoutAction, ui::layout::sync_editor_layout};

    for (dragging, resize_on_enter) in [(false, false), (false, true), (true, false)] {
        let (mut app, root) = input(FIELD, 1.0, true);
        let mut expected = records(&app).to_vec();
        if dragging {
            mouse(&mut app, true);
            app.world_mut().entity_mut(root).insert(point(20.));
            tick(&mut app);
            assert_eq!(app.world().get::<NumericInputValue>(root).unwrap().0, NumericValue::F32(2.0));
            app.world_mut().resource_mut::<SceneEditorLayoutState>().toggle(EditorLayoutAction::Inspector);
        } else {
            focus(&mut app, root);
            key(&mut app, KeyCode::Digit7);
            // 只缩窄逻辑宽度到 600，面板首选项和页签都没变。沿用工作台对右栏是否容得下的判定。
            app.insert_resource(UiScale(2.0));
            app.world_mut().spawn((Window {
                resolution: bevy::window::WindowResolution::new(1200, 900), ..default()
            }, bevy::window::PrimaryWindow));
            if resize_on_enter {
                assert!(app.world().resource::<SceneEditorLayoutState>().inspector_shown());
                key(&mut app, KeyCode::Enter); // 真实顺序先提交输入，再回显本帧布局。
                assert_eq!(records(&app), expected);
            }
            app.world_mut().run_system_once(sync_editor_layout).unwrap();
        }
        assert!(!app.world().resource::<SceneEditorLayoutState>().inspector_shown());
        if dragging || resize_on_enter { tick(&mut app); } else { key(&mut app, KeyCode::Enter); }
        assert!(app.world().get::<NumericInputDisabled>(root).is_some());

        // 在原选区重开。恢复到 960 逻辑宽的窄窗仍有右栏，旧拖动的松手不能再落到新绑定。
        if dragging {
            app.world_mut().resource_mut::<SceneEditorLayoutState>().toggle(EditorLayoutAction::Inspector);
        } else {
            app.insert_resource(UiScale(1.25));
            app.world_mut().run_system_once(sync_editor_layout).unwrap();
        }
        assert!(app.world().resource::<SceneEditorLayoutState>().inspector_shown());
        tick(&mut app);
        tick(&mut app);
        if dragging { mouse(&mut app, false); tick(&mut app); }
        assert_eq!(records(&app), expected);
        assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
        assert!(!app.world().resource::<SceneEditorState>().dirty);
        assert!(app.world().get::<MixedNumber>(root).is_some());
        assert_eq!(app.world().get::<NumericInputValue>(root).unwrap().0, NumericValue::F32(1.0));

        focus(&mut app, root);
        key(&mut app, KeyCode::Digit7);
        key(&mut app, KeyCode::Enter);
        for record in &mut expected[..2] { assert!(FIELD.set_value(record, 7.0)); }
        assert_eq!(records(&app), expected);
        assert_eq!(app.world().resource::<EditorAuthoringSession>().undo.len(), 1);
    }
}
