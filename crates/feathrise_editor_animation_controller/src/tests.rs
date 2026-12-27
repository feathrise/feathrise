//! 正式弹框输入、原文档历史与真实文件事务的无窗口回归；运行画面由实窗验收补证。

use super::{*, testing::*};
use bevy::{ecs::system::RunSystemOnce, tasks::AsyncComputeTaskPool};
use feathrise_editor_documents_model::session::testing::Fixture;
use feathrise_editor_document_session::testing::{drive_tasks, json};
use feathrise_editor_scene_model::input::EditorAction;
use feathrise_editor_ui::EditorButtonClick;
use feathrise_character::character_animation::{Condition, ControllerDefinition, LayerKind, State as AnimationState, Transition, Value};

mod blend_graph;

const PATH: &str = "角色.animation_controller.json";

#[test]
fn mapless_editor_installs_or_reuses_one_character_player() {
    use feathrise_character::character_animation::{AnimationControllerPlugin as PlayerPlugin, ControllerAsset};

    // 独立编辑器自行安装播放器，嵌入工程时复用宿主已经安装的同一个插件。
    for host_has_player in [false, true] {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()));
        if host_has_player { app.add_plugins(PlayerPlugin); }
        app.add_plugins(AnimationControllerPlugin);
        assert_eq!(app.get_added_plugins::<PlayerPlugin>().len(), 1);
        assert!(app.world().contains_resource::<Assets<ControllerAsset>>());
    }
}

fn app(fixture: &Fixture, definition: &ControllerDefinition) -> App {
    fixture.write_at(PATH, serde_json::to_vec_pretty(definition).unwrap());
    open_app(fixture)
}

fn open_app(fixture: &Fixture) -> App {
    let mut app = App::new();
    testing::install(&mut app, fixture.root.clone(), fixture.document_at(PATH));
    app.insert_resource(feathrise_editor_documents::content_operations())
        .add_systems(Update, (drive_tasks, json::drive).chain()
            .in_set(DocumentStage::Drive).in_set(SceneEditorSystemSet::Tasks));
    wait(&mut app, settled);
    app
}

#[test]
fn mapless_workbench_plays_the_loaded_skin_and_releases_it_on_close() {
    use bevy::{animation::AnimatedBy, gltf::{GltfAssetLabel, GltfPlugin}, mesh::MeshPlugin,
        world_serialization::{WorldAssetRoot, WorldInstanceReady, WorldSerializationPlugin}};
    use feathrise_character::character_animation::{ClipRef, ControllerBinding, ControllerStatus, Layer, Mask};
    use feathrise_editor_animation_model::media::{AssetPreviewContent, AssetPreviewPhase, AssetPreviewState};

    let fixture = Fixture::new();
    let model = "rig.glb";
    fixture.write_at(model, include_bytes!("../../feathrise_editor_animation/tests/fixtures/animation_preview/skinned_animated_rig.glb"));
    let mut definition = ControllerDefinition::empty();
    definition.preview_model = Some(model.into());
    definition.layers.push(Layer {
        kind: LayerKind::Base, initial: "move".into(), transitions: vec![],
        states: vec![AnimationState {
            id: "move".into(), name: "移动".into(), position: [0.; 2], looping: true, mask: Mask::FullBody,
            clip: Some(ClipRef { path: model.into(), name: "FixtureMotion".into() }),
        }],
    });
    fixture.write_at(PATH, serde_json::to_vec(&definition).unwrap());
    let mut app = App::new();
    testing::install(&mut app, fixture.root.clone(), fixture.document_at(PATH));
    // 宿主只在 Bevy 实例真正就绪时交给预览。解析播放器、绑定、点播和释放均走工作台插件。
    app.add_plugins((TransformPlugin, MeshPlugin, WorldSerializationPlugin, GltfPlugin::default(), AnimationPlugin))
        .init_asset::<Image>().init_asset::<StandardMaterial>()
        .add_observer(move |ready: On<WorldInstanceReady>, models: Query<&WorldAssetRoot>, mut commands: Commands| {
            let root = ready.entity;
            let handle = models.get(root).unwrap().0.clone();
            commands.insert_resource(AssetPreviewState {
                selected_path: Some(model.into()),
                content: AssetPreviewContent::Model { root, handle, phase: AssetPreviewPhase::Ready },
                ..default()
            });
        });
    app.finish();
    app.cleanup();
    let host = app.world_mut().spawn(view::ControllerPreviewHost).id();
    let handle = app.world().resource::<AssetServer>().load(GltfAssetLabel::Scene(0).from_asset(model));
    let root = app.world_mut().spawn(WorldAssetRoot(handle)).id();
    wait(&mut app, |world| world.get::<ControllerStatus>(root).is_some_and(ControllerStatus::ready));
    let player = app.world().get::<ControllerBinding>(root).unwrap().player;
    let world = app.world_mut();
    let (joint, rest) = world.query::<(Entity, &Name, &AnimatedBy, &Transform)>().iter(world)
        .find_map(|(e, name, owner, pose)| (owner.0 == player && name.as_str() == "LeftForeArm")
            .then_some((e, pose.translation.y))).unwrap();
    click(&mut app, view::Action::LayerPlayback(LayerKind::Base, "move".into()));
    wait(&mut app, |world| world.get::<Transform>(joint).unwrap().translation.y != rest);
    app.world_mut().despawn(host);
    app.update();
    assert!(app.world().get::<ControllerBinding>(root).is_none());
    assert!(!app.world().resource::<DocumentState>().current().unwrap().dirty());
}

#[test]
fn rule_filters_keep_the_selected_state_and_do_not_change_playback_or_document() {
    use feathrise_character::character_animation::{Layer, StateGroup, GroupMember, GroupMask, GroupBlend};
    use view::Action as A;
    let fixture = Fixture::new();
    let state = |id: &str| AnimationState { id: id.into(), name: id.into(), clip: None, looping: true,
        position: [0.; 2], mask: feathrise_character::character_animation::Mask::FullBody };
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
        id: format!("mix-{index}"), name: format!("混合{index}"), layer: kind, blend_space: None,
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

#[test]
fn multi_selection_creates_independent_group_members_and_uses_original_history() {
    use feathrise_character::character_animation::{GroupBlend, GroupMask, Mask};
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
    assert_eq!(app.world().resource::<Studio>().selected, Some(Selection::Mix(LayerKind::Base, group_id.clone())));
    assert!(doc.layers.iter().all(|layer| layer.initial != group_id));
    let authored = source(&app);
    document_command(&mut app, EditorAction::Undo);
    assert_eq!(source(&app), original);
    document_command(&mut app, EditorAction::Redo);
    assert_eq!(source(&app), authored);
    document_command(&mut app, EditorAction::Save);
    wait(&mut app, |world| !world.resource::<DocumentState>().current().unwrap().dirty());
    let saved: ControllerDefinition = serde_json::from_slice(&std::fs::read(fixture.root.join(PATH)).unwrap()).unwrap();
    assert_eq!(saved.groups, doc.groups);
    click(&mut app, A::Mix(LayerKind::Base, group_id.clone()));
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
fn blend_space_authoring_creates_float_and_uses_one_history_step() {
    use view::{Action as A, Field as F};
    let fixture = Fixture::new();
    let mut doc = ControllerDefinition::humanoid_template();
    doc.parameters.clear();
    doc.layers.truncate(1);
    doc.layers[0].transitions.clear();
    for state in &mut doc.layers[0].states {
        state.clip = Some(feathrise_character::character_animation::ClipRef { path: "motion.glb".into(), name: state.id.clone() });
    }
    let mut app = app(&fixture, &doc);
    let original = source(&app);
    click(&mut app, A::State(LayerKind::Movement, "walk".into()));
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::ControlLeft);
    click(&mut app, A::State(LayerKind::Movement, "run".into()));
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().release(KeyCode::ControlLeft);
    click(&mut app, A::AddToGroup);
    fields(&mut app, &[(F::Name, "步态")], A::BlendSpace(true));
    fields(&mut app, &[(F::AxisThreshold(0), "2"), (F::AxisThreshold(1), "2")], A::Confirm);
    wait(&mut app, settled);
    assert_eq!(source(&app), original);
    assert!(app.world().resource::<Studio>().notice.contains("阈值不能重复"));
    fields(&mut app, &[(F::AxisParameter, "velocity"), (F::AxisThreshold(1), "6")], A::Confirm);
    wait(&mut app, settled);
    let authored = source(&app);
    let saved: ControllerDefinition = serde_json::from_str(&authored).unwrap();
    assert_eq!(saved.parameters[0].id, "velocity");
    assert_eq!(saved.parameters[0].default, Value::Float(0.));
    assert_eq!(saved.groups[0].blend_space.as_ref().unwrap().thresholds, [2., 6.]);
    click(&mut app, A::PlayMembers);
    click(&mut app, A::PreviewInputs);
    fields(&mut app, &[(F::TestValue("velocity".into()), "3")], A::Confirm);
    let studio = app.world().resource::<Studio>();
    assert_eq!(studio.values.get("velocity"), Some(&Value::Float(3.)));
    assert_eq!(studio.rule_target.as_deref(), Some("walk"));
    assert_eq!(studio.overlays, [(LayerKind::Movement, "run".into())]);
    assert_eq!(source(&app), authored);
    document_command(&mut app, EditorAction::Undo);
    assert_eq!(source(&app), original);
    document_command(&mut app, EditorAction::Redo);
    assert_eq!(source(&app), authored);
    document_command(&mut app, EditorAction::Save);
    wait(&mut app, |world| !world.resource::<DocumentState>().current().unwrap().dirty());
    assert_eq!(serde_json::from_slice::<ControllerDefinition>(&std::fs::read(fixture.root.join(PATH)).unwrap()).unwrap(), saved);
}

#[test]
fn directional_space_preserves_contacts_across_edits_history_and_disk_reopen() {
    use view::{Action as A, Field as F};
    let fixture = Fixture::new();
    let mut doc = ControllerDefinition::humanoid_template();
    doc.layers.truncate(1);
    doc.layers[0].transitions.clear();
    for state in &mut doc.layers[0].states {
        state.clip = Some(feathrise_character::character_animation::ClipRef { path: "motion.glb".into(), name: state.id.clone() });
    }
    let mut app = app(&fixture, &doc);
    let original = source(&app);
    click(&mut app, A::State(LayerKind::Movement, "idle".into()));
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::ShiftLeft);
    click(&mut app, A::State(LayerKind::Movement, "run".into()));
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().release(KeyCode::ShiftLeft);
    click(&mut app, A::AddToGroup);
    fields(&mut app, &[(F::Name, "后退")], A::DirectionalBlend);
    fields(&mut app, &[(F::AxisParameter, "speed"), (F::DirectionParameter, "heading"), (F::SyncGroup, "stride"),
        (F::AxisThreshold(1), "2"), (F::AxisDegrees(1), "170"), (F::LeftFoot(1), "0.8"), (F::RightFoot(1), "0.2"),
        (F::AxisThreshold(2), "2"), (F::AxisDegrees(2), "-170"), (F::LeftFoot(2), "0.1")], A::Confirm);
    wait(&mut app, settled);
    assert_eq!(source(&app), original, "单脚标记出错时不能提交另一轴或污染文档");
    assert!(app.world().resource::<Studio>().notice.contains("左右落脚"));
    for id in ["speed", "grounded"] {
        fields(&mut app, &[(F::RightFoot(2), "0.67"), (F::DirectionParameter, id)], A::Confirm);
        wait(&mut app, settled);
        assert_eq!(source(&app), original, "两轴同名或复用开关时应拒绝整笔修改");
    }
    // 切换模式后仍要找回原成员的角度、标记和独立计时的待机样本。
    fields(&mut app, &[(F::DirectionParameter, "heading")], A::BlendSpace(false));
    fields(&mut app, &[], A::DirectionalBlend);
    fields(&mut app, &[], A::Confirm);
    wait(&mut app, settled);
    let authored = source(&app);
    let saved: ControllerDefinition = serde_json::from_str(&authored).unwrap();
    assert_eq!(saved.parameters.len(), doc.parameters.len() + 1);
    let group = &saved.groups[0];
    let space = group.blend_space.as_ref().unwrap();
    assert_eq!(space.thresholds, [0., 2., 2.]);
    let direction = space.direction.as_ref().unwrap();
    assert_eq!(direction.parameter, "heading");
    assert_eq!(direction.degrees, [0., 170., -170.]);
    let sync = space.sync.as_ref().unwrap();
    assert_eq!(sync.group, "stride");
    assert!(sync.markers[0].is_none());
    assert_eq!(sync.markers[1].as_ref().unwrap().right, 0.2);
    assert_eq!(sync.markers[2].as_ref().unwrap().right, 0.67);
    document_command(&mut app, EditorAction::Undo);
    assert_eq!(source(&app), original);
    document_command(&mut app, EditorAction::Redo);
    assert_eq!(source(&app), authored);
    document_command(&mut app, EditorAction::Save);
    wait(&mut app, |world| !world.resource::<DocumentState>().current().unwrap().dirty());
    drop(app);
    // 从原文件新建会话，不以序列化内存对象重写夹具来冒充重开结果。
    let mut app = open_app(&fixture);
    assert_eq!(app.world().resource::<Studio>().definition.as_deref(), Some(&saved));
    click(&mut app, A::Mix(group.layer, group.id.clone()));
    click(&mut app, A::PlayMembers);
    click(&mut app, A::PreviewInputs);
    fields(&mut app, &[(F::TestValue("speed".into()), "2"), (F::TestValue("heading".into()), "-179")], A::Confirm);
    let studio = app.world().resource::<Studio>();
    assert_eq!(studio.rule_target.as_deref(), Some("idle"));
    assert_eq!(studio.overlays, [(group.layer, "walk".into()), (group.layer, "run".into())]);
    assert_eq!(studio.values.get("heading"), Some(&Value::Float(-179.)));
    assert_eq!(source(&app), authored);
    click(&mut app, A::EditRule);
    fields(&mut app, &[], A::RemoveMember(0));
    fields(&mut app, &[], A::Confirm);
    wait(&mut app, settled);
    let rule = &app.world().resource::<Studio>().definition.as_ref().unwrap().groups[0];
    let space = rule.blend_space.as_ref().unwrap();
    assert_eq!(rule.members, group.members[1..]);
    assert_eq!(space.direction.as_ref().unwrap().degrees, direction.degrees[1..]);
    assert_eq!(space.sync.as_ref().unwrap().markers, sync.markers[1..]);
    // 回到一维时只移除方向轴，已配置的同步组仍跟随成员。
    click(&mut app, A::EditRule);
    fields(&mut app, &[], A::BlendSpace(true));
    fields(&mut app, &[(F::AxisThreshold(1), "6")], A::Confirm);
    wait(&mut app, settled);
    let rule = &app.world().resource::<Studio>().definition.as_ref().unwrap().groups[0];
    let space = rule.blend_space.as_ref().unwrap();
    assert_eq!(space.thresholds, [2., 6.]);
    assert!(space.direction.is_none());
    assert_eq!(space.sync.as_ref().unwrap().markers, sync.markers[1..]);
}

#[test]
fn blend_space_appending_members_avoids_conflicts_and_keeps_thresholds_on_remove() {
    use view::{Action as A, Field as F};
    let fixture = Fixture::new();
    let mut doc = ControllerDefinition::humanoid_template();
    doc.layers.truncate(1);
    doc.layers[0].transitions.clear();
    doc.parameters.truncate(1);
    doc.parameters[0].default = Value::Bool(false); // 旧文档的 speed 并非浮点数。
    let mut app = app(&fixture, &doc);
    let before = source(&app);
    click(&mut app, A::State(LayerKind::Movement, "walk".into()));
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::ControlLeft);
    click(&mut app, A::State(LayerKind::Movement, "run".into()));
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().release(KeyCode::ControlLeft);
    click(&mut app, A::AddToGroup);
    fields(&mut app, &[(F::Name, "步态")], A::BlendSpace(true));
    let Some(Dialog::Group(draft)) = &app.world().resource::<Studio>().dialog else { panic!("未打开草稿") };
    assert_eq!(draft.parameter, "speed_2");
    let id = draft.id.clone();
    fields(&mut app, &[(F::AxisParameter, "speed")], A::Confirm);
    wait(&mut app, settled);
    assert_eq!(source(&app), before);
    assert!(app.world().resource::<Studio>().notice.contains("浮点参数"));
    fields(&mut app, &[(F::AxisParameter, "speed_2"), (F::AxisThreshold(0), "2"), (F::AxisThreshold(1), "6")], A::Confirm);
    wait(&mut app, settled);
    let authored = source(&app);
    click(&mut app, A::State(LayerKind::Movement, "idle".into()));
    click(&mut app, A::AddToGroup);
    fields(&mut app, &[], A::GroupDestination(Some((LayerKind::Movement, id.clone()))));
    let Some(Dialog::Group(draft)) = &app.world().resource::<Studio>().dialog else { panic!("未打开已有规则") };
    assert_eq!(draft.members[2].threshold, "3");
    fields(&mut app, &[(F::AxisThreshold(2), "-2")], A::RemoveMember(0));
    fields(&mut app, &[], A::GroupDestination(Some((LayerKind::Movement, id))));
    fields(&mut app, &[], A::Confirm);
    wait(&mut app, settled);
    let saved: ControllerDefinition = serde_json::from_str(&source(&app)).unwrap();
    assert_eq!(saved.parameters.len(), 2);
    assert_eq!(saved.parameters[0], doc.parameters[0]);
    let rule = &saved.groups[0];
    assert_eq!(rule.members.iter().map(|m| m.state.as_str()).collect::<Vec<_>>(), ["run", "idle"]);
    assert_eq!(rule.blend_space.as_ref().unwrap().thresholds, [6., -2.]);
    document_command(&mut app, EditorAction::Undo);
    assert_eq!(source(&app), authored);
    document_command(&mut app, EditorAction::Redo);
    assert_eq!(*app.world().resource::<Studio>().definition.as_ref().unwrap().as_ref(), saved);
}

#[test]
fn directional_confirm_preserves_legacy_group_target_parameters_weights_and_mask() {
    use feathrise_character::character_animation::{BlendSpace, ClipRef, DirectionAxis, FootMarkers,
        FootSync, GroupBlend, GroupMask, GroupMember, Parameter, StateGroup};
    use view::Action as A;
    let fixture = Fixture::new();
    let mut doc = ControllerDefinition::humanoid_template();
    doc.layers.truncate(1);
    doc.layers[0].transitions.clear();
    let layer = doc.layers[0].kind;
    for state in &mut doc.layers[0].states {
        state.clip = Some(ClipRef { path: "motion.glb".into(), name: state.id.clone() });
    }
    for id in [" speed ", " heading "] {
        doc.parameters.push(Parameter { id: id.into(), name: id.into(), default: Value::Float(2.) });
    }
    doc.layers[0].initial = "move".into();
    doc.upper_body_root = Some(" Spine ".into());
    doc.groups.push(StateGroup {
        layer, id: "move".into(), name: " 旧规则 ".into(),
        members: ["walk", "run"].map(|state| GroupMember {
            layer, state: state.into(), weight: 0.13927284, looping: true, blend: GroupBlend::Blend,
            mask: GroupMask::Custom { bones: vec![" Arm;Pivot ".into()], descendants: false, invert: true },
        }).to_vec(),
        blend_space: Some(BlendSpace {
            parameter: " speed ".into(), thresholds: vec![2., 2.],
            direction: Some(DirectionAxis { parameter: " heading ".into(), degrees: vec![170., -170.] }),
            sync: Some(FootSync { group: " 步伐 ".into(), markers: vec![Some(FootMarkers { left: 0.8, right: 0.2 }), None] }),
        }),
    });
    doc.validate().unwrap();
    let mut app = app(&fixture, &doc);
    click(&mut app, A::Mix(layer, "move".into()));
    click(&mut app, A::EditRule);
    fields(&mut app, &[], A::Confirm);
    wait(&mut app, settled);
    assert!(app.world().resource::<Studio>().dialog.is_none());
    assert_eq!(serde_json::from_str::<ControllerDefinition>(&source(&app)).unwrap(), doc);
}

#[test]
fn blend_space_selection_keeps_legacy_rule_ids_scoped_to_their_layers() {
    use feathrise_character::character_animation::{BlendSpace1D, ClipRef, GroupBlend, GroupMask, GroupMember, StateGroup};
    use view::{Action as A, Field as F};
    let fixture = Fixture::new();
    let mut doc = ControllerDefinition::humanoid_template();
    for layer in &mut doc.layers {
        for state in &mut layer.states {
            state.clip = Some(ClipRef { path: "motion.glb".into(), name: state.id.clone() });
        }
    }
    let group = |layer, name: &str, states: [&str; 2]| StateGroup {
        layer, name: name.into(), id: "shared".into(),
        blend_space: Some(BlendSpace1D { parameter: "speed".into(), thresholds: vec![0., 1.], direction: None, sync: None }),
        members: states.map(|id| GroupMember { layer, state: id.into(), weight: 1.,
            mask: GroupMask::FullBody, blend: GroupBlend::Blend, looping: true }).to_vec(),
    };
    doc.groups = vec![group(LayerKind::Movement, "步态", ["walk", "run"]),
        group(LayerKind::Action, "攻击", ["attack", "none"])];
    doc.layers[0].initial = "shared".into();
    doc.validate().unwrap();
    let mut app = app(&fixture, &doc);
    click(&mut app, A::State(LayerKind::Movement, "walk".into()));
    click(&mut app, A::AddToGroup);
    fields(&mut app, &[], A::GroupDestination(Some((LayerKind::Action, "shared".into()))));
    let Some(Dialog::Group(draft)) = &app.world().resource::<Studio>().dialog else { panic!("未打开已有规则") };
    assert_eq!((draft.kind, draft.name.as_str()), (LayerKind::Action, "攻击"));
    fields(&mut app, &[], A::Cancel);
    click(&mut app, A::Mix(LayerKind::Action, "shared".into()));
    click(&mut app, A::PlayMembers);
    let studio = app.world().resource::<Studio>();
    assert_eq!(studio.action_target.as_deref(), Some("attack"));
    assert_eq!(studio.overlays, [(LayerKind::Action, "none".to_owned())]);
    click(&mut app, A::EditRule);
    fields(&mut app, &[(F::Name, "蓄力"), (F::AxisThreshold(0), "-3")], A::Confirm);
    wait(&mut app, settled);
    let saved: ControllerDefinition = serde_json::from_str(&source(&app)).unwrap();
    assert_eq!(saved.groups[0], doc.groups[0]);
    assert_eq!(saved.layers[0].initial, "shared");
    assert_eq!(saved.groups[1].name, "蓄力");
    assert_eq!(saved.groups[1].blend_space.as_ref().unwrap().thresholds, [-3., 1.]);
    click(&mut app, A::MoveMix(true));
    wait(&mut app, settled);
    assert_eq!(app.world().resource::<Studio>().selected_mix().unwrap().0, 0);
    document_command(&mut app, EditorAction::Undo);
    assert_eq!(app.world().resource::<Studio>().selected_mix().unwrap().0, 1);
    click(&mut app, A::DeleteRule);
    wait(&mut app, settled);
    let studio = app.world().resource::<Studio>();
    assert_eq!(studio.definition.as_ref().unwrap().groups, doc.groups[..1]);
    assert!(studio.selected_mix().is_none(), "删除后不能自动选中另一层的同 ID 规则");
}

#[test]
fn generic_state_stores_partial_overlay_weight_without_action_layer() {
    let fixture = Fixture::new();
    let mut app = app(&fixture, &ControllerDefinition::empty());
    click(&mut app, view::Action::NewState);
    fields(&mut app, &[(view::Field::Name, "挥剑"), (view::Field::ActionWeight, "37")],
        view::Action::StateMask(feathrise_character::character_animation::Mask::UpperBody));
    fields(&mut app, &[(view::Field::Name, "挥剑"), (view::Field::ActionWeight, "37"),
        (view::Field::UpperBodyRoot, "Spine")], view::Action::Confirm);
    wait(&mut app, settled);
    let definition = app.world().resource::<Studio>().definition.as_ref().unwrap();
    assert_eq!(definition.layers.len(), 1);
    assert_eq!(definition.layers[0].kind, LayerKind::Base);
    assert_eq!(definition.upper_body_root.as_deref(), Some("Spine"));
    assert_eq!(definition.layers[0].states[0].mask,
        feathrise_character::character_animation::Mask::UpperBodyBlend { action_percent: 37 });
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
    document_command(&mut app, EditorAction::Undo);
    assert_eq!(names(&app), ["普通", "优先"]);
    document_command(&mut app, EditorAction::Redo);
    assert_eq!(names(&app), ["优先", "普通"]);
    document_command(&mut app, EditorAction::Save);
    wait(&mut app, |world| !world.resource::<DocumentState>().current().unwrap().dirty());
    let saved: ControllerDefinition = serde_json::from_slice(&std::fs::read(fixture.root.join(PATH)).unwrap()).unwrap();
    assert_eq!(saved.groups[0].name, "优先");
}

fn source(app: &App) -> String {
    app.world().resource::<DocumentState>().current().unwrap().source_text().to_owned()
}

fn revision(app: &App) -> u64 { app.world().resource::<DocumentState>().current().unwrap().revision }

fn edge<'a>(app: &'a App, id: &str) -> &'a Transition {
    app.world().resource::<Studio>().definition.as_ref().unwrap().layers.iter()
        .flat_map(|layer| &layer.transitions).find(|edge| edge.id == id).unwrap()
}

// 这里直接验证公共会话的历史和落盘。顶栏资格与命令路由另由场景侧挂载同一套控制器测试。
fn document_command(app: &mut App, action: EditorAction) {
    let mut docs = app.world_mut().resource_mut::<DocumentState>();
    match action {
        EditorAction::Undo => { docs.current_mut().unwrap().travel(false).unwrap(); }
        EditorAction::Redo => { docs.current_mut().unwrap().travel(true).unwrap(); }
        EditorAction::Save => docs.request_save(),
        _ => unreachable!(),
    }
    wait(app, settled);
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
fn empty_controller_dialogs_history_and_saved_reopen() {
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
    document_command(&mut app, EditorAction::Undo);
    assert_eq!(source(&app), before_rule);
    document_command(&mut app, EditorAction::Redo);
    assert_eq!(source(&app), unlinked);
    document_command(&mut app, EditorAction::Save);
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
    document_command(&mut app, EditorAction::Undo);
    assert!(edge(&app, &rule).targets.is_empty());
    document_command(&mut app, EditorAction::Redo);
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
    document_command(&mut app, EditorAction::Undo);
    assert_eq!(source(&app), linked);
    document_command(&mut app, EditorAction::Redo);
    assert_eq!(source(&app), edited);
    document_command(&mut app, EditorAction::Save);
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

#[test]
fn late_picker_reply_does_not_replace_a_new_draft_in_the_same_revision() {
    use feathrise_editor_file_manager_model::{messages::OpenAnimationPicker, resources::FileManagerState};
    use view::{Action, Field};
    let fixture = Fixture::new();
    let mut app = app(&fixture, &ControllerDefinition::empty());
    app.init_resource::<FileManagerState>().add_message::<OpenAnimationPicker>();
    let pick = |app: &mut App| {
        click(app, Action::NewState);
        fields(app, &[(Field::Name, "待机")], Action::Clip);
        let request = app.world_mut().resource_mut::<Messages<OpenAnimationPicker>>().drain().next().unwrap();
        app.world_mut().resource_mut::<FileManagerState>().open_animation_picker(&request);
        app.update();
        request.target
    };
    let original = source(&app);
    let old = pick(&mut app);
    let window = app.world().resource::<FileManagerState>().windows[0].id;
    app.world_mut().resource_mut::<FileManagerState>().close(window);
    app.update();
    click(&mut app, Action::Cancel);
    let current = pick(&mut app);
    assert!(old != current);
    app.world_mut().write_message(PickControllerClip {
        target: old, path: "旧.glb".into(), name: Some("旧动作".into()),
    });
    app.update();
    assert!(matches!(&app.world().resource::<Studio>().dialog, Some(Dialog::State(draft)) if draft.clip.is_none()));
    app.world_mut().write_message(PickControllerClip {
        target: current, path: "角色.glb".into(), name: Some("待机".into()),
    });
    app.update();
    assert!(matches!(&app.world().resource::<Studio>().dialog,
        Some(Dialog::State(draft)) if draft.clip.as_ref().is_some_and(|clip| clip.name == "待机")));
    assert_eq!(source(&app), original, "选择片段尚未确认，不应产生文档修订");
}

#[test]
fn in_flight_edits_only_reach_the_original_unreserved_tab() {
    use feathrise_editor_documents_model::session::animation_controller::pending_edit;
    enum Change { Park, Reopen, Reserve }
    for change in [Change::Park, Change::Reopen, Change::Reserve] {
        let fixture = Fixture::new();
        let mut app = app(&fixture, &ControllerDefinition::empty());
        create_state(&mut app, "待机");
        let original = source(&app);
        let remove = app.world_mut().spawn((view::Action::DeleteState, EditorButtonClick::triggered())).id();
        // 只推进到输入阶段，给正式后台任务完成前后的标签操作留出可重复的窗口。
        app.world_mut().run_system_once(view::input).unwrap();
        app.world_mut().run_system_once(systems::publish).unwrap();
        app.world_mut().despawn(remove);
        assert!(pending_edit(app.world()));
        let mut docs = app.world_mut().resource_mut::<DocumentState>();
        match change {
            Change::Park => {
                let tab = docs.expanded.take().unwrap();
                docs.parked.push(tab);
                docs.central_active = false;
            }
            Change::Reopen => {
                docs.close_all_tabs();
                docs.expand(PATH.into(), &mut default()).unwrap();
                docs.central_active = true;
            }
            Change::Reserve => {
                docs.file_writes.add_operation(1, 1, [vec![fixture.root.join(PATH)].into()], None, 0);
            }
        }
        wait(&mut app, |world| !pending_edit(world));
        if matches!(change, Change::Park) {
            let updated: ControllerDefinition = serde_json::from_str(&source(&app)).unwrap();
            assert!(updated.layers.is_empty(), "停放期间应结清原标签已确认的删除");
        } else {
            assert_eq!(source(&app), original, "重开的同名标签或整理中的文件不得采用旧回执");
        }
    }
}
