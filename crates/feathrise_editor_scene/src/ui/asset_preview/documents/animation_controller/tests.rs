//! 正式弹框输入、原文档历史与真实文件事务的无窗口回归；运行画面由实窗验收补证。

use super::*;
use crate::{
    resources::SceneEditorState,
    types::EditorAction,
    ui::asset_preview::documents::{session, tests::Fixture, DocumentCommands, RequestDocumentCommand},
};
use bevy::{asset::AssetApp, ecs::system::RunSystemOnce, input_focus::InputFocus, text::EditableText};
use feathrise_editor_ui::EditorButtonClick;
use feathrise_editor_document_session::testing::json;
use feathrise_scene::character_animation::Transition;

const PATH: &str = "角色.animation_controller.json";

fn wait(app: &mut App, ready: impl Fn(&World) -> bool) {
    for _ in 0..1000 {
        app.update();
        if ready(app.world()) { return; }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    panic!("状态机的正式后台操作尚未结清");
}

fn settled(world: &World) -> bool {
    let studio = world.resource::<Studio>();
    let documents = world.resource::<DocumentState>();
    // 撤销和重做会同时触发控制器解析与 JSON 校验。两项回执到齐才能请求下一条全局命令。
    studio.definition.is_some() && studio.job.is_none()
        && studio.key == active(documents) && !documents.json.exit_pending()
}

fn app(fixture: &Fixture, definition: &ControllerDefinition) -> App {
    std::fs::write(fixture.root.join(PATH), serde_json::to_vec_pretty(definition).unwrap()).unwrap();
    let mut document = fixture.document_at(PATH);
    document.mode = ViewMode::Preview;
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default()))
        .init_asset::<ControllerAsset>()
        .init_resource::<Studio>()
        .init_resource::<ControllerPreviewRequest>()
        .init_resource::<ButtonInput<KeyCode>>()
        .init_resource::<InputFocus>()
        .init_resource::<crate::ui::text_input::EditorTextInputGuard>()
        .init_resource::<crate::resources::SceneEditorNumericScrubMouseGuard>()
        .insert_resource(SceneEditorState { open: true, ..default() })
        .insert_resource(feathrise_editor_documents::content_operations())
        .insert_resource(DocumentState {
            root: fixture.root.clone(), active: Some(PATH.into()), central_active: true, visible: true,
            load_ticket: document.generation, documents: vec![document], ..default()
        })
        .configure_sets(Update, (SceneEditorSystemSet::Input, SceneEditorSystemSet::Tasks).chain())
        .add_systems(Update, view::input.in_set(SceneEditorSystemSet::Input))
        .add_systems(Update, (session::drive_tasks, json::drive, sync).chain().in_set(SceneEditorSystemSet::Tasks));
    super::super::commands::install(&mut app);
    wait(&mut app, settled);
    app
}

fn click(app: &mut App, action: view::Action) {
    let button = app.world_mut().spawn((action, EditorButtonClick::triggered())).id();
    app.update();
    app.world_mut().despawn(button);
}

#[test]
fn rule_filters_keep_the_selected_state_and_do_not_change_playback_or_document() {
    use feathrise_scene::character_animation::{Layer, StateGroup, GroupMember, GroupMask, GroupBlend};
    use view::Action as A;
    let fixture = Fixture::new();
    let state = |id: &str| AnimationState { id: id.into(), name: id.into(), clip: None, looping: true,
        position: [0.; 2], mask: feathrise_scene::character_animation::Mask::FullBody };
    let rule = |id: &str, from: &str, targets: &[&str]| Transition { id: id.into(), from: from.into(),
        targets: targets.iter().map(|id| (*id).into()).collect(), conditions: Vec::new(), blend_seconds: 0., exit_on_finish: false };
    let mut definition = ControllerDefinition::empty();
    definition.layers = vec![
        Layer { kind: LayerKind::Base, initial: "walk".into(), states: vec![state("walk"), state("run"), state("idle")],
            transitions: vec![rule("out", "walk", &["run"]), rule("in", "run", &["walk", "idle"])] },
        Layer { kind: LayerKind::Action, initial: "walk".into(), states: vec![state("walk"), state("run")],
            transitions: vec![rule("action-out", "walk", &["run"])] },
    ];
    definition.groups = [LayerKind::Base, LayerKind::Action].into_iter().enumerate().map(|(index, kind)| StateGroup {
        id: format!("mix-{index}"), name: format!("混合{index}"), layer: kind,
        members: ["walk", "run"].into_iter().map(|id| GroupMember { layer: kind, state: id.into(),
            mask: GroupMask::FullBody, weight: 1., blend: GroupBlend::Blend, looping: true }).collect(),
    }).collect();
    let mut app = app(&fixture, &definition);
    let original = source(&app);
    let original_revision = revision(&app);
    let transitions = |app: &App| {
        let studio = app.world().resource::<Studio>();
        studio.definition.as_ref().unwrap().layers.iter().flat_map(|layer| layer.transitions.iter()
            .filter(|edge| studio.transition_visible(layer.kind, edge)).map(|edge| edge.id.clone())).collect::<Vec<_>>()
    };
    let mixes = |app: &App| {
        let studio = app.world().resource::<Studio>();
        studio.definition.as_ref().unwrap().groups.iter().filter(|rule| studio.mix_visible(rule)).map(|rule| rule.id.clone()).collect::<Vec<_>>()
    };
    assert_eq!(transitions(&app), ["out", "in", "action-out"]);
    assert_eq!(mixes(&app), ["mix-0", "mix-1"]);
    click(&mut app, A::State(LayerKind::Base, "walk".into()));
    click(&mut app, A::TransitionFilter(TransitionFilter::Source));
    assert_eq!(transitions(&app), ["out"]);
    click(&mut app, A::TransitionFilter(TransitionFilter::Target));
    assert_eq!(transitions(&app), ["in"]);
    click(&mut app, A::Edge(LayerKind::Base, "in".into()));
    assert_eq!(transitions(&app), ["in"], "查看入边不能改变筛选的当前状态");
    click(&mut app, A::EditRule);
    assert!(matches!(app.world().resource::<Studio>().dialog.as_ref(), Some(Dialog::Rule(draft)) if draft.from == "run"));
    click(&mut app, A::Cancel);
    click(&mut app, A::EditState);
    assert!(matches!(app.world().resource::<Studio>().dialog.as_ref(), Some(Dialog::State(draft)) if draft.id == "walk"));
    click(&mut app, A::Cancel);
    click(&mut app, A::NewRule);
    assert!(matches!(app.world().resource::<Studio>().dialog.as_ref(), Some(Dialog::Rule(draft)) if draft.from == "walk"));
    click(&mut app, A::Cancel);
    click(&mut app, A::RuleKind(RuleKind::Mixing));
    click(&mut app, A::MixFilter(MixFilter::Contains));
    assert_eq!(mixes(&app), ["mix-0"]);
    click(&mut app, A::State(LayerKind::Action, "walk".into()));
    assert_eq!(mixes(&app), ["mix-1"], "相同状态 ID 必须按层区分");
    assert!(transitions(&app).is_empty());
    click(&mut app, A::State(LayerKind::Base, "idle".into()));
    assert!(mixes(&app).is_empty());
    assert_eq!(transitions(&app), ["in"], "旧多目标规则仍应按任一目标匹配");
    click(&mut app, A::MixFilter(MixFilter::All));
    click(&mut app, A::TransitionFilter(TransitionFilter::All));
    assert_eq!(transitions(&app), ["out", "in", "action-out"]);
    assert_eq!(mixes(&app), ["mix-0", "mix-1"]);
    assert_eq!(source(&app), original);
    assert_eq!(revision(&app), original_revision);
    let studio = app.world().resource::<Studio>();
    assert!(!studio.playing && studio.rule_target.is_none() && studio.overlays.is_empty());
    assert_eq!(studio.playback_revision, 0);
}

#[test]
fn preview_rule_feedback_initializes_the_actual_text_nodes() {
    let fixture = Fixture::new();
    let mut app = app(&fixture, &ControllerDefinition::empty());
    let current = app.world_mut().spawn((view::CurrentStatus, Text::default())).id();
    let rules = app.world_mut().spawn((view::ActiveRules, Text::default())).id();
    app.world_mut().run_system_once(view::feedback).unwrap();
    assert!(!app.world().get::<Text>(current).unwrap().0.is_empty());
    assert_eq!(app.world().get::<Text>(rules).unwrap().0, "混合规则：无\n切换规则：无");
}

/// 夹具提供已完成的官方文本值，仍由生产确认按钮读取并提交，不能直接写草稿或成功状态。
fn fields(app: &mut App, values: &[(view::Field, &str)], action: view::Action) {
    let mut entities: Vec<_> = values.iter().map(|(field, value)| {
        let mut text = EditableText { allow_newlines: false, ..default() };
        text.editor.set_text(value);
        app.world_mut().spawn((field.clone(), text)).id()
    }).collect();
    if let Some(Dialog::Group(draft)) = app.world().resource::<Studio>().dialog.clone() {
        let defaults = [(view::Field::Name, draft.name), (view::Field::UpperBodyRoot, draft.upper_body_root)].into_iter()
            .chain(draft.members.into_iter().enumerate().flat_map(|(index, member)|
                [(view::Field::MemberWeight(index), member.weight), (view::Field::MemberBones(index), member.bones)]));
        for (field, value) in defaults.filter(|(field, _)| !values.iter().any(|(given, _)| given == field)) {
            let mut text = EditableText { allow_newlines: false, ..default() };
            text.editor.set_text(&value);
            entities.push(app.world_mut().spawn((field, text)).id());
        }
    }
    if !values.iter().any(|(field, _)| *field == view::Field::ActionWeight)
        && let Some(Dialog::State(draft)) = app.world().resource::<Studio>().dialog.as_ref()
    {
        let mut text = EditableText { allow_newlines: false, ..default() };
        text.editor.set_text(&draft.action_weight);
        entities.push(app.world_mut().spawn((view::Field::ActionWeight, text)).id());
    }
    if !values.iter().any(|(field, _)| *field == view::Field::UpperBodyRoot)
        && let Some(Dialog::State(draft)) = app.world().resource::<Studio>().dialog.as_ref()
    {
        let mut text = EditableText { allow_newlines: false, ..default() };
        text.editor.set_text(&draft.upper_body_root);
        entities.push(app.world_mut().spawn((view::Field::UpperBodyRoot, text)).id());
    }
    click(app, action);
    for entity in entities { app.world_mut().despawn(entity); }
}

#[test]
fn multi_selection_creates_independent_group_members_and_uses_original_history() {
    use feathrise_scene::character_animation::{GroupBlend, GroupMask, Mask};
    use view::{Action as A, Field as F};
    let fixture = Fixture::new();
    let mut app = app(&fixture, &ControllerDefinition::empty());
    let walk = create_state(&mut app, "行走");
    let attack = create_state(&mut app, "攻击");
    click(&mut app, A::State(LayerKind::Base, walk.clone()));
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::ControlLeft);
    click(&mut app, A::State(LayerKind::Base, attack.clone()));
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().release(KeyCode::ControlLeft);
    assert_eq!(app.world().resource::<Studio>().selected_states.len(), 2);
    let original = source(&app);
    click(&mut app, A::AddToGroup);
    fields(&mut app, &[(F::Name, "边走边攻击")], A::MemberMask(0, GroupMask::LowerBody));
    fields(&mut app, &[], A::MemberMask(1, GroupMask::UpperBody));
    fields(&mut app, &[], A::MemberBlend(1, GroupBlend::Add));
    assert_eq!(source(&app), original);
    fields(&mut app, &[(F::MemberWeight(1), "37")], A::Confirm);
    wait(&mut app, settled);
    let doc = app.world().resource::<Studio>().definition.as_ref().unwrap().clone();
    let [group] = doc.groups.as_slice() else { panic!("未创建状态组"); };
    assert_eq!(group.name, "边走边攻击");
    assert_eq!(group.members[0].mask, GroupMask::LowerBody);
    assert_eq!(group.members[1].mask, GroupMask::UpperBody);
    assert_eq!(group.members[1].blend, GroupBlend::Add);
    assert_eq!(group.members[1].weight, 0.37);
    assert_eq!(doc.state(LayerKind::Base, &walk).unwrap().mask, Mask::FullBody);
    assert_eq!(doc.state(LayerKind::Base, &attack).unwrap().mask, Mask::FullBody);
    let group_id = group.id.clone();
    assert_eq!(app.world().resource::<Studio>().selected, Some(Selection::Mix(group_id.clone())));
    assert!(doc.layers.iter().all(|layer| layer.initial != group_id));
    let authored = source(&app);
    global(&mut app, EditorAction::Undo);
    assert_eq!(source(&app), original);
    global(&mut app, EditorAction::Redo);
    assert_eq!(source(&app), authored);
    global(&mut app, EditorAction::Save);
    wait(&mut app, |world| !world.resource::<DocumentState>().current().unwrap().dirty());
    let saved: ControllerDefinition = serde_json::from_slice(&std::fs::read(fixture.root.join(PATH)).unwrap()).unwrap();
    assert_eq!(saved.groups, doc.groups);
    click(&mut app, A::Mix(group_id.clone()));
    click(&mut app, A::EditRule);
    fields(&mut app, &[(F::Name, "取消改名")], A::Cancel);
    assert_eq!(source(&app), authored);
    click(&mut app, A::DeleteRule);
    wait(&mut app, settled);
    let doc = app.world().resource::<Studio>().definition.as_ref().unwrap();
    assert!(doc.groups.is_empty());
    assert!(doc.state(LayerKind::Base, &walk).is_some() && doc.state(LayerKind::Base, &attack).is_some());
}

#[test]
fn generic_state_stores_partial_overlay_weight_without_action_layer() {
    let fixture = Fixture::new();
    let mut app = app(&fixture, &ControllerDefinition::empty());
    click(&mut app, view::Action::NewState);
    fields(&mut app, &[(view::Field::Name, "挥剑"), (view::Field::ActionWeight, "37")],
        view::Action::StateMask(feathrise_scene::character_animation::Mask::UpperBody));
    fields(&mut app, &[(view::Field::Name, "挥剑"), (view::Field::ActionWeight, "37"),
        (view::Field::UpperBodyRoot, "Spine")], view::Action::Confirm);
    wait(&mut app, settled);
    let definition = app.world().resource::<Studio>().definition.as_ref().unwrap();
    assert_eq!(definition.layers.len(), 1);
    assert_eq!(definition.layers[0].kind, LayerKind::Base);
    assert_eq!(definition.upper_body_root.as_deref(), Some("Spine"));
    assert_eq!(definition.layers[0].states[0].mask,
        feathrise_scene::character_animation::Mask::UpperBodyBlend { action_percent: 37 });
}

#[test]
fn ctrl_play_adds_independent_states_and_plain_play_replaces_the_set() {
    use view::Action as A;
    let fixture = Fixture::new();
    let mut app = app(&fixture, &ControllerDefinition::humanoid_template());
    let original = source(&app);
    click(&mut app, A::LayerPlayback(LayerKind::Movement, "walk".into()));
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::ControlLeft);
    click(&mut app, A::LayerPlayback(LayerKind::Action, "attack".into()));
    click(&mut app, A::LayerPlayback(LayerKind::Movement, "run".into()));
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().release(KeyCode::ControlLeft);
    let studio = app.world().resource::<Studio>();
    assert_eq!(studio.preview_layer, LayerKind::Movement);
    assert_eq!(studio.rule_target.as_deref(), Some("walk"));
    assert_eq!(studio.overlays, [(LayerKind::Action, "attack".into()), (LayerKind::Movement, "run".into())]);
    click(&mut app, A::State(LayerKind::Movement, "idle".into()));
    assert_eq!(app.world().resource::<Studio>().overlays.len(), 2);
    click(&mut app, A::LayerPlayback(LayerKind::Movement, "jump".into()));
    let studio = app.world().resource::<Studio>();
    assert_eq!(studio.rule_target.as_deref(), Some("jump"));
    assert!(studio.overlays.is_empty());
    assert_eq!(source(&app), original);
}

#[test]
fn mixing_rule_priority_uses_saved_list_order_and_original_undo() {
    use view::{Action as A, Field as F};
    let fixture = Fixture::new();
    let mut app = app(&fixture, &ControllerDefinition::empty());
    let walk = create_state(&mut app, "行走");
    let attack = create_state(&mut app, "攻击");
    for name in ["普通", "优先"] {
        click(&mut app, A::State(LayerKind::Base, walk.clone()));
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::ControlLeft);
        click(&mut app, A::State(LayerKind::Base, attack.clone()));
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().release(KeyCode::ControlLeft);
        click(&mut app, A::AddToGroup);
        fields(&mut app, &[(F::Name, name)], A::Confirm);
        wait(&mut app, settled);
    }
    let names = |app: &App| app.world().resource::<Studio>().definition.as_ref().unwrap().groups.iter().map(|rule| rule.name.clone()).collect::<Vec<_>>();
    click(&mut app, A::MoveMix(true));
    wait(&mut app, settled);
    assert_eq!(names(&app), ["优先", "普通"]);
    global(&mut app, EditorAction::Undo);
    assert_eq!(names(&app), ["普通", "优先"]);
    global(&mut app, EditorAction::Redo);
    assert_eq!(names(&app), ["优先", "普通"]);
    global(&mut app, EditorAction::Save);
    wait(&mut app, |world| !world.resource::<DocumentState>().current().unwrap().dirty());
    let saved: ControllerDefinition = serde_json::from_slice(&std::fs::read(fixture.root.join(PATH)).unwrap()).unwrap();
    assert_eq!(saved.groups[0].name, "优先");
}

fn source(app: &App) -> String {
    app.world().resource::<DocumentState>().current().unwrap().source_text().to_owned()
}

fn revision(app: &App) -> u64 { app.world().resource::<DocumentState>().current().unwrap().revision }

fn create_state(app: &mut App, name: &str) -> String {
    click(app, view::Action::NewState);
    let id = match app.world().resource::<Studio>().dialog.as_ref().unwrap() {
        Dialog::State(draft) => draft.id.clone(), _ => panic!("状态新建没有打开原弹框"),
    };
    fields(app, &[(view::Field::Name, name)], view::Action::Confirm);
    wait(app, settled);
    assert!(app.world().resource::<Studio>().dialog.is_none());
    id
}

fn edge<'a>(app: &'a App, id: &str) -> &'a Transition {
    app.world().resource::<Studio>().definition.as_ref().unwrap().layers.iter()
        .flat_map(|layer| &layer.transitions).find(|edge| edge.id == id).unwrap()
}

fn global(app: &mut App, action: EditorAction) {
    let request = app.world_mut().run_system_once(move |commands: DocumentCommands| {
        commands.request(action).unwrap_or_else(|| {
            let reason = commands.status().and_then(|status| status.reason(action));
            panic!("全局文档命令 {action:?} 未通过资格检查，原因 {reason:?}");
        })
    }).unwrap();
    app.world_mut().resource_mut::<Messages<RequestDocumentCommand>>().write(request);
    app.update();
    wait(app, settled);
    let editor = app.world().resource::<SceneEditorState>();
    assert!(!editor.save_requested && !editor.undo_requested && !editor.redo_requested,
        "状态机命令不能写入隐藏场景的事务请求");
}

fn rule_settings(app: &mut App, idle: &str, walk: &str, seconds: &str, confirm: bool) {
    click(app, view::Action::EditRule);
    click(app, view::Action::AddCondition);
    click(app, view::Action::ConditionState(0, LayerKind::Base, idle.into()));
    click(app, view::Action::ConditionTest(0)); // 初建条件默认否，待机项显式改为是。
    click(app, view::Action::AddCondition);
    click(app, view::Action::ConditionState(1, LayerKind::Base, walk.into()));
    click(app, view::Action::Blend(true));
    fields(app, &[(view::Field::Seconds, seconds)], if confirm { view::Action::Confirm } else { view::Action::Cancel });
    if confirm { wait(app, settled); }
}

#[test]
fn empty_controller_dialogs_global_history_and_saved_reopen() {
    let fixture = Fixture::new();
    let mut app = app(&fixture, &ControllerDefinition::empty());
    let original = source(&app);
    assert!(app.world().resource::<Studio>().definition.as_ref().unwrap().layers.is_empty());
    assert!(app.world().resource::<Studio>().definition.as_ref().unwrap().parameters.is_empty());
    click(&mut app, view::Action::NewState);
    fields(&mut app, &[(view::Field::Name, "取消的状态")], view::Action::Cancel);
    assert_eq!(source(&app), original);
    assert!(!app.world().resource::<DocumentState>().current().unwrap().history.can_undo());

    let before = revision(&app);
    let idle = create_state(&mut app, "待机");
    assert_eq!(revision(&app), before + 1);
    assert_eq!(app.world().resource::<Studio>().definition.as_ref().unwrap().layers[0].kind, LayerKind::Base);
    assert!(app.world().resource::<Studio>().definition.as_ref().unwrap().layers[0].initial.is_empty());
    let walk = create_state(&mut app, "走路");
    let attack = create_state(&mut app, "普通攻击");
    click(&mut app, view::Action::State(LayerKind::Base, idle.clone()));
    click(&mut app, view::Action::NewRule);
    let rule = match app.world().resource::<Studio>().dialog.as_ref().unwrap() {
        Dialog::Rule(draft) => { assert_eq!(draft.from, idle); draft.id.clone() },
        _ => panic!("规则新建没有先打开原弹框"),
    };
    let before_rule = source(&app);
    click(&mut app, view::Action::Confirm);
    wait(&mut app, settled);
    assert!(edge(&app, &rule).targets.is_empty(), "规则确认前后都不能私自选择目标");
    let unlinked = source(&app);
    global(&mut app, EditorAction::Undo);
    assert_eq!(source(&app), before_rule);
    global(&mut app, EditorAction::Redo);
    assert_eq!(source(&app), unlinked);
    global(&mut app, EditorAction::Save);
    wait(&mut app, |world| !world.resource::<DocumentState>().current().unwrap().dirty());
    let partial: ControllerDefinition = serde_json::from_slice(&std::fs::read(fixture.root.join(PATH)).unwrap()).unwrap();
    assert!(partial.layers[0].transitions[0].targets.is_empty());

    click(&mut app, view::Action::Target(LayerKind::Base, rule.clone()));
    click(&mut app, view::Action::TargetChoice(walk.clone()));
    click(&mut app, view::Action::TargetChoice(attack.clone()));
    assert!(matches!(app.world().resource::<Studio>().dialog.as_ref(),
        Some(Dialog::Target(draft)) if draft.edge == rule && draft.targets == [attack.clone()]));
    click(&mut app, view::Action::Cancel);
    assert!(app.world().resource::<Studio>().dialog.is_none());
    assert_eq!(source(&app), unlinked);
    assert!(edge(&app, &rule).targets.is_empty());
    click(&mut app, view::Action::Target(LayerKind::Base, rule.clone()));
    click(&mut app, view::Action::TargetChoice(attack.clone()));
    click(&mut app, view::Action::TargetChoice(walk.clone()));
    assert_eq!(source(&app), unlinked, "目标候选不是已确认文档修改");
    let before_link = revision(&app);
    click(&mut app, view::Action::Confirm);
    wait(&mut app, settled);
    assert_eq!(revision(&app), before_link + 1);
    assert_eq!(edge(&app, &rule).targets, [walk.clone()]);
    global(&mut app, EditorAction::Undo);
    assert!(edge(&app, &rule).targets.is_empty());
    global(&mut app, EditorAction::Redo);
    assert_eq!(edge(&app, &rule).targets, [walk.clone()]);
    click(&mut app, view::Action::Edge(LayerKind::Base, rule.clone()));
    let linked = source(&app);
    let before_edit = revision(&app);
    rule_settings(&mut app, &idle, &walk, "0.35", false);
    assert_eq!(source(&app), linked);
    assert_eq!(revision(&app), before_edit);
    rule_settings(&mut app, &idle, &walk, "0.35", true);
    assert_eq!(revision(&app), before_edit + 1, "弹框确认仅形成一笔原文档修改");
    let edited = source(&app);
    assert_eq!(edge(&app, &rule).blend_seconds, 0.35);
    assert_eq!(edge(&app, &rule).conditions, [
        Condition::State { layer: LayerKind::Base, state: idle.clone(), active: true },
        Condition::State { layer: LayerKind::Base, state: walk.clone(), active: false },
    ]);
    global(&mut app, EditorAction::Undo);
    assert_eq!(source(&app), linked);
    global(&mut app, EditorAction::Redo);
    assert_eq!(source(&app), edited);
    global(&mut app, EditorAction::Save);
    wait(&mut app, |world| !world.resource::<DocumentState>().current().unwrap().dirty());
    let saved: ControllerDefinition = serde_json::from_slice(&std::fs::read(fixture.root.join(PATH)).unwrap()).unwrap();
    assert_eq!(saved.layers[0].transitions[0], *edge(&app, &rule));

    let generation = app.world().resource::<DocumentState>().current().unwrap().generation;
    app.world_mut().resource_mut::<DocumentState>().request_load(PATH.into());
    wait(&mut app, |world| settled(world) && world.resource::<DocumentState>().current().unwrap().generation != generation);
    assert_eq!(app.world().resource::<Studio>().definition.as_deref(), Some(&saved));
    click(&mut app, view::Action::State(LayerKind::Base, attack));
    click(&mut app, view::Action::DeleteState);
    wait(&mut app, settled);
    assert_eq!(edge(&app, &rule).targets, [walk.clone()]);
    click(&mut app, view::Action::State(LayerKind::Base, walk));
    click(&mut app, view::Action::DeleteState);
    wait(&mut app, settled);
    click(&mut app, view::Action::State(LayerKind::Base, idle));
    click(&mut app, view::Action::DeleteState);
    wait(&mut app, settled);
    assert!(app.world().resource::<Studio>().definition.as_ref().unwrap().layers.is_empty(),
        "最后一个状态删除后必须真正回到空白");
}

#[test]
fn selection_preserves_live_preview_and_playback_requires_button() {
    let fixture = Fixture::new();
    let mut app = app(&fixture, &ControllerDefinition::humanoid_template());
    let original = source(&app);
    let original_revision = revision(&app);
    click(&mut app, view::Action::State(LayerKind::Movement, "idle".into()));
    assert_eq!(app.world().resource::<Studio>().rule_target, None);
    click(&mut app, view::Action::LayerPlayback(LayerKind::Movement, "idle".into()));
    assert_eq!(app.world().resource::<Studio>().rule_target.as_deref(), Some("idle"));
    click(&mut app, view::Action::LayerPlayback(LayerKind::Movement, "walk".into()));
    let playback = app.world().resource::<Studio>().playback_revision;
    assert_eq!(app.world().resource::<Studio>().rule_target.as_deref(), Some("walk"));
    click(&mut app, view::Action::State(LayerKind::Movement, "idle".into()));
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::ControlLeft);
    click(&mut app, view::Action::State(LayerKind::Action, "attack".into()));
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().release(KeyCode::ControlLeft);
    let studio = app.world().resource::<Studio>();
    assert_eq!(studio.selected, Some(Selection::State("attack".into())));
    assert_eq!(studio.preview_layer, LayerKind::Movement);
    assert_eq!(studio.rule_target.as_deref(), Some("walk"));
    assert_eq!(app.world().resource::<Studio>().playback_revision, playback,
        "选中状态不能改变待处理的播放请求");
    click(&mut app, view::Action::Edge(LayerKind::Movement, "walk-idle".into()));
    click(&mut app, view::Action::EditRule);
    click(&mut app, view::Action::Cancel);
    assert_eq!(app.world().resource::<Studio>().rule_target.as_deref(), Some("walk"));
    click(&mut app, view::Action::PreviewInputs);
    fields(&mut app, &[(view::Field::TestValue("speed".into()), "2.5")],
        view::Action::InputActivity(LayerKind::Movement, "jump".into()));
    fields(&mut app, &[(view::Field::TestValue("speed".into()), "2.5")], view::Action::InputFloat("speed".into()));
    click(&mut app, view::Action::Cancel);
    assert!(app.world().resource::<Studio>().activities.is_empty());
    assert!(app.world().resource::<Studio>().values.is_empty());
    click(&mut app, view::Action::PreviewInputs);
    fields(&mut app, &[(view::Field::TestValue("speed".into()), "2.5")],
        view::Action::InputActivity(LayerKind::Movement, "jump".into()));
    fields(&mut app, &[(view::Field::TestValue("speed".into()), "2.5")],
        view::Action::InputActivity(LayerKind::Movement, "jump".into()));
    fields(&mut app, &[(view::Field::TestValue("speed".into()), "2.5")], view::Action::InputFloat("speed".into()));
    fields(&mut app, &[(view::Field::TestValue("speed".into()), "2.5")], view::Action::Confirm);
    let studio = app.world().resource::<Studio>();
    assert_eq!(studio.activities.get(&(LayerKind::Movement, "jump".into())), Some(&false));
    assert_eq!(studio.values.get("speed"), Some(&Value::Float(2.5)));
    assert_eq!(studio.rule_target.as_deref(), Some("walk"));
    assert_eq!(studio.playback_revision, playback);
    assert_eq!(source(&app), original);
    assert_eq!(revision(&app), original_revision);
    assert!(!app.world().resource::<DocumentState>().current().unwrap().dirty());
}

#[test]
fn controller_busy_preparation_and_stale_dialog_cannot_submit_edits() {
    let fixture = Fixture::new();
    let mut app = app(&fixture, &ControllerDefinition::empty());
    let original = source(&app);
    let key = active(app.world().resource::<DocumentState>()).unwrap();
    // 只冻结准备资格，不向文档投递任何成功结果；业务提交仍必须走后面的原确认入口。
    let result = AsyncComputeTaskPool::get().spawn(std::future::pending());
    app.world_mut().resource_mut::<Studio>().job = Some(Job { key, editing: false, result });
    click(&mut app, view::Action::NewState);
    assert!(app.world().resource::<Studio>().dialog.is_none());
    assert_eq!(source(&app), original);
    app.world_mut().resource_mut::<Studio>().job.take();
    click(&mut app, view::Action::NewState);
    let newer = format!("{original}\n");
    app.world_mut().resource_mut::<DocumentState>().current_mut().unwrap().edit(&newer);
    fields(&mut app, &[(view::Field::Name, "失效草稿")], view::Action::Confirm);
    wait(&mut app, settled);
    assert_eq!(source(&app), newer);
    assert!(app.world().resource::<Studio>().definition.as_ref().unwrap().layers.is_empty());
}

#[test]
fn legacy_layers_can_confirm_a_rule_before_selecting_its_target() {
    let fixture = Fixture::new();
    let mut app = app(&fixture, &ControllerDefinition::humanoid_template());
    for (kind, from, to) in [(LayerKind::Movement, "idle", "walk"), (LayerKind::Action, "none", "attack")] {
        click(&mut app, view::Action::State(kind, from.into()));
        click(&mut app, view::Action::NewRule);
        let id = match app.world().resource::<Studio>().dialog.as_ref().unwrap() {
            Dialog::Rule(draft) => draft.id.clone(), _ => panic!("新建规则未进入弹框"),
        };
        click(&mut app, view::Action::Confirm);
        wait(&mut app, settled);
        assert!(app.world().resource::<Studio>().dialog.is_none());
        assert!(edge(&app, &id).targets.is_empty());
        click(&mut app, view::Action::Target(kind, id.clone()));
        click(&mut app, view::Action::TargetChoice(to.into()));
        click(&mut app, view::Action::Confirm);
        wait(&mut app, settled);
        assert_eq!(edge(&app, &id).targets, [to]);
    }
    click(&mut app, view::Action::State(LayerKind::Action, "none".into()));
    click(&mut app, view::Action::EditState);
    fields(&mut app, &[(view::Field::Name, "无动作")], view::Action::ToggleInitial);
    fields(&mut app, &[(view::Field::Name, "无动作")], view::Action::Confirm);
    wait(&mut app, settled);
    assert!(app.world().resource::<Studio>().definition.as_ref().unwrap().layers.iter()
        .find(|layer| layer.kind == LayerKind::Action).unwrap().initial.is_empty());
    let states: Vec<_> = app.world().resource::<Studio>().definition.as_ref().unwrap().layers.iter()
        .flat_map(|layer| layer.states.iter().map(move |state| (layer.kind, state.id.clone()))).collect();
    for (kind, id) in states {
        click(&mut app, view::Action::State(kind, id));
        click(&mut app, view::Action::DeleteState);
        wait(&mut app, settled);
    }
    assert!(app.world().resource::<Studio>().definition.as_ref().unwrap().layers.is_empty());
}

#[test]
fn stale_retarget_completion_leaves_the_newer_document_intact() {
    let fixture = Fixture::new();
    let mut app = app(&fixture, &ControllerDefinition::empty());
    let idle = create_state(&mut app, "待机");
    let walk = create_state(&mut app, "走路");
    click(&mut app, view::Action::State(LayerKind::Base, idle));
    click(&mut app, view::Action::NewRule);
    let rule = match app.world().resource::<Studio>().dialog.as_ref().unwrap() {
        Dialog::Rule(draft) => draft.id.clone(), _ => unreachable!(),
    };
    click(&mut app, view::Action::Confirm);
    wait(&mut app, settled);
    click(&mut app, view::Action::Target(LayerKind::Base, rule.clone()));
    click(&mut app, view::Action::TargetChoice(walk.clone()));
    let confirm = app.world_mut().spawn((view::Action::Confirm, EditorButtonClick::triggered())).id();
    // 通过目标确认启动真实后台修改，在采用前推进文档修订以模拟过期回执。
    app.world_mut().run_system_once(view::input).unwrap();
    app.world_mut().despawn(confirm);
    assert!(app.world().resource::<Studio>().job.is_some());
    assert!(app.world().resource::<Studio>().close_dialog_after_commit);
    let newer = format!("{}\n", source(&app));
    app.world_mut().resource_mut::<DocumentState>().current_mut().unwrap().edit(&newer);
    wait(&mut app, settled);
    assert_eq!(source(&app), newer);
    assert!(!app.world().resource::<Studio>().close_dialog_after_commit);
    assert!(app.world().resource::<Studio>().dialog.is_none());
    assert!(edge(&app, &rule).targets.is_empty());
}
