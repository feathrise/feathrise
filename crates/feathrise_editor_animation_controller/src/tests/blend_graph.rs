//! 原规则弹框与文档事务的回归。真实关节、遮罩和权重另由内置验收读播放器。
use super::*;
use crate::graph::{GraphAction as G, GraphDraft};
use feathrise_character::character_animation::{
    BlendGraph, BlendLink, BlendOp, BlendPort, BlendSpace, DirectionAxis, FootMarkers, FootSync, GroupBlend,
    GroupMask, Parameter,
};
use view::{Action as A, Field as F};

const BASE: LayerKind = LayerKind::Base;

fn motion() -> ControllerDefinition {
    let doc: ControllerDefinition = serde_json::from_str(include_str!(
        "../../tests/fixtures/blend_graph/motion.animation_controller.json"
    )).unwrap();
    doc.validate().unwrap();
    doc
}

fn edit_mix(app: &mut App) {
    click(app, A::Mix(BASE, "ensemble".into()));
    click(app, A::EditRule);
}

fn draft(app: &App) -> &GroupDraft {
    let Some(Dialog::Group(draft)) = app.world().resource::<Studio>().dialog.as_ref() else {
        panic!("需要保留原混合规则草稿");
    };
    draft
}

fn graph(app: &App) -> &BlendGraph { draft(app).graph.active().unwrap() }

fn change(app: &mut App, command: G) {
    fields(app, &[], A::Graph(command));
}

fn edge_to(from: &str, to: &str, port: BlendPort) -> G {
    G::Connect(BlendLink { from: from.into(), to: to.into(), port })
}

#[test]
fn graph_edits_share_one_transaction_and_reopen_the_original_file() {
    let fixture = Fixture::new();
    let doc = motion();
    let mut app = app(&fixture, &doc);
    let before = (source(&app), revision(&app), app.world().resource::<Studio>().asset.id());
    edit_mix(&mut app);
    change(&mut app, G::New);
    let output = graph(&app).nodes[0].id.clone();
    fields(&mut app, &[(F::GraphName, "移动挥剑叠加呼吸")], A::Graph(G::Subgraph("body".into())));
    let body = draft(&app).graph.selected.clone().unwrap();
    change(&mut app, G::Member(BASE, "breath".into()));
    let breath = draft(&app).graph.selected.clone().unwrap();
    change(&mut app, G::Mix(GroupBlend::Add));
    let add = draft(&app).graph.selected.clone().unwrap();
    fields(&mut app, &[(F::GraphFactor, "0.25")], A::Graph(edge_to(&body, &add, BlendPort::A)));
    change(&mut app, edge_to(&breath, &add, BlendPort::B));
    change(&mut app, edge_to(&add, &output, BlendPort::Pose));
    // 断线和自环必须被后台拒绝，仍可接着修复同一草稿。
    for (op, reason) in [(G::Disconnect(BlendPort::Pose), "缺少输入"), (edge_to(&add, &add, BlendPort::B), "循环引用")] {
        change(&mut app, op);
        fields(&mut app, &[], A::Confirm);
        wait(&mut app, settled);
        let studio = app.world().resource::<Studio>();
        assert!(studio.notice.contains(reason), "{}", studio.notice);
        assert_eq!((source(&app), revision(&app), studio.asset.id()), before);
        assert_eq!(studio.definition.as_deref(), Some(&doc));
        change(&mut app, edge_to(&add, &output, BlendPort::Pose));
    }
    change(&mut app, edge_to(&breath, &add, BlendPort::B));
    let expected = graph(&app).clone();
    assert_eq!(expected.name, "移动挥剑叠加呼吸");
    assert!(expected.nodes.iter().any(|n| n.id == add && n.op == BlendOp::Mix { blend: GroupBlend::Add, factor: 0.25 }));
    fields(&mut app, &[], A::Confirm);
    wait(&mut app, settled);
    let authored = source(&app);
    let saved: ControllerDefinition = serde_json::from_str(&authored).unwrap();
    assert_eq!(saved.blend_graph(&saved.groups[0]), Some(&expected));
    assert_eq!(saved.blend_graphs[0], doc.blend_graphs[0]);
    assert_eq!(saved.groups, doc.groups);
    assert_eq!(saved.layers, doc.layers);
    document_command(&mut app, EditorAction::Undo);
    assert_eq!(source(&app), before.0);
    document_command(&mut app, EditorAction::Redo);
    assert_eq!(source(&app), authored);
    let submitted = app.world().resource::<DocumentState>().current().unwrap().content_revision();
    document_command(&mut app, EditorAction::Save);
    wait(&mut app, |world| !world.resource::<DocumentState>().current().unwrap().dirty());
    assert_eq!(app.world().resource::<DocumentState>().current().unwrap().saved_revision, submitted);
    assert_eq!(std::fs::read_to_string(fixture.root.join(PATH)).unwrap(), authored);
    drop(app);
    let mut app = open_app(&fixture);
    assert_eq!(app.world().resource::<Studio>().definition.as_deref(), Some(&saved));
    edit_mix(&mut app);
    assert_eq!(graph(&app), &expected);
    change(&mut app, G::Unbind);
    change(&mut app, G::Delete);
    click(&mut app, A::Cancel);
    assert_eq!(source(&app), authored);
    click(&mut app, A::PlayMembers);
    let studio = app.world().resource::<Studio>();
    assert_eq!(studio.rule_target.as_deref(), Some("move"));
    assert_eq!(studio.overlays, [(BASE, "slash".into()), (BASE, "breath".into())]);
    assert_eq!(source(&app), authored);
}

#[test]
fn nested_references_block_deletion_even_after_the_last_user_is_unbound() {
    let fixture = Fixture::new();
    let mut app = app(&fixture, &motion());
    edit_mix(&mut app);
    change(&mut app, G::New);
    let root = graph(&app).id.clone();
    change(&mut app, G::New);
    let middle = graph(&app).id.clone();
    let output = graph(&app).nodes[0].id.clone();
    change(&mut app, G::Subgraph("body".into()));
    let child = draft(&app).graph.selected.clone().unwrap();
    change(&mut app, edge_to(&child, &output, BlendPort::Pose));
    change(&mut app, G::Show(root.clone()));
    let output = graph(&app).nodes[0].id.clone();
    change(&mut app, G::Subgraph(middle.clone()));
    let child = draft(&app).graph.selected.clone().unwrap();
    change(&mut app, G::Member(BASE, "breath".into()));
    let breath = draft(&app).graph.selected.clone().unwrap();
    change(&mut app, G::Mix(GroupBlend::Add));
    let mix = draft(&app).graph.selected.clone().unwrap();
    change(&mut app, edge_to(&child, &mix, BlendPort::A));
    change(&mut app, edge_to(&breath, &mix, BlendPort::B));
    change(&mut app, edge_to(&mix, &output, BlendPort::Pose));
    for id in ["body", &middle] {
        change(&mut app, G::Show(id.into()));
        change(&mut app, G::Delete);
        assert!(app.world().resource::<Studio>().notice.contains("引用"));
        assert_eq!(graph(&app).id, id);
    }
    fields(&mut app, &[], A::Confirm);
    wait(&mut app, settled);
    click(&mut app, A::DeleteRule);
    wait(&mut app, settled);
    let saved: ControllerDefinition = serde_json::from_str(&source(&app)).unwrap();
    assert!(saved.groups.is_empty());
    assert_eq!(saved.blend_graphs.len(), 3);
    assert!(saved.blend_graphs.iter().all(|g| g.bindings.is_empty()));
    let original = source(&app);
    click(&mut app, A::State(BASE, "move".into()));
    click(&mut app, A::DeleteState);
    wait(&mut app, settled);
    assert!(app.world().resource::<Studio>().notice.contains("混合图"));
    assert_eq!(source(&app), original);
}

#[test]
fn library_changes_preserve_legacy_entry_mask_weights_and_directional_sync() {
    for sampled in [false, true] {
        let fixture = Fixture::new();
        let mut original = motion();
        original.layers[0].initial = "ensemble".into();
        let group = &mut original.groups[0];
        group.name = " 旧规则 ".into();
        group.members[0].weight = 0.13927284;
        group.members[1].mask = GroupMask::Custom { bones: vec![" Arm;Pivot ".into()], descendants: false, invert: true };
        group.members[2].weight = -0.37;
        if sampled {
            for id in [" speed ", " facing "] {
                original.parameters.push(Parameter { id: id.into(), name: id.into(), default: Value::Float(2.) });
            }
            group.members[2].blend = GroupBlend::Blend;
            group.members[2].weight = 0.;
            group.blend_space = Some(BlendSpace {
                parameter: " speed ".into(), thresholds: vec![2., 2., 0.],
                direction: Some(DirectionAxis { parameter: " facing ".into(), degrees: vec![170., -170., 0.] }),
                sync: Some(FootSync { group: " 步伐 ".into(), markers: vec![Some(FootMarkers { left: 0.8, right: 0.2 }), None, None] }),
            });
        }
        original.validate().unwrap();
        let mut app = app(&fixture, &original);
        edit_mix(&mut app);
        change(&mut app, G::Show("body".into()));
        fields(&mut app, &[(F::GraphName, "复用上下身")], A::Confirm);
        wait(&mut app, settled);
        original.blend_graphs[0].name = "复用上下身".into();
        let edited: ControllerDefinition = serde_json::from_str(&source(&app)).unwrap();
        assert_eq!(edited, original);
    }
}

#[test]
fn stale_slots_and_destination_changes_do_not_replace_another_graph() {
    let fixture = Fixture::new();
    let mut doc = motion();
    let stale = GraphDraft::new(&std::sync::Arc::new(doc.clone()), None);
    doc.blend_graphs.clear();
    assert!(stale.apply(&mut doc).is_err());
    assert!(doc.blend_graphs.is_empty());
    let mut app = app(&fixture, &doc);
    click(&mut app, A::State(BASE, "move".into()));
    click(&mut app, A::AddToGroup);
    change(&mut app, G::New);
    let id = graph(&app).id.clone();
    fields(&mut app, &[], A::GroupDestination(Some((BASE, "ensemble".into()))));
    assert!(app.world().resource::<Studio>().notice.contains("未确认"));
    assert_eq!(graph(&app).id, id);
    assert!(!draft(&app).existing);
}

#[test]
fn single_graph_member_requests_the_rule_to_keep_its_mask() {
    let fixture = Fixture::new();
    let mut doc = motion();
    doc.groups[0].members.truncate(1);
    let graph = &mut doc.blend_graphs[0];
    graph.bindings.push(feathrise_character::character_animation::BlendBinding { layer: BASE, rule: "ensemble".into() });
    graph.nodes.retain(|node| node.id == "move" || node.id == "out");
    graph.links = vec![BlendLink { from: "move".into(), to: "out".into(), port: BlendPort::Pose }];
    doc.validate().unwrap();
    let mut app = app(&fixture, &doc);
    click(&mut app, A::Mix(BASE, "ensemble".into()));
    click(&mut app, A::PlayMembers);
    let studio = app.world().resource::<Studio>();
    assert_eq!(studio.rule_target.as_deref(), Some("ensemble"));
    assert!(studio.overlays.is_empty() && studio.playing);
}
