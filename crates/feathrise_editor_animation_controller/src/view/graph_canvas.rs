//! 原混合规则弹框的局部姿势图。保留唯一 DocumentCanvas，沿用曲线编辑器的 CanvasPointer 拾取。
use super::*;
use crate::{GroupDraft, active, graph::GraphAction as G};
use bevy::{input_focus::InputFocus, picking::pointer::PointerButton};
use feathrise_editor_file_manager_model::resources::FileManagerState;
use feathrise_editor_ui::CanvasPointer;
use feathrise_character::character_animation::{BlendLink, BlendNode, BlendOp, BlendPort, ControllerDefinition};
use std::collections::HashMap;

const CARD: Vec2 = Vec2::new(102., 46.);
const PORT: f32 = 6.;

#[derive(Component)]
pub(crate) struct GraphCanvas {
    graph: String,
    revision: u64,
}

#[cfg(feature = "validation")]
#[derive(Component)]
pub(crate) struct GraphPort(pub String, pub Option<BlendPort>);

#[derive(Component)]
pub(crate) struct DragPreview;

fn center(node: &BlendNode, port: Option<BlendPort>) -> Vec2 {
    let y = match port {
        Some(BlendPort::A) => 12.,
        Some(BlendPort::B) => CARD.y - 12.,
        _ => CARD.y * 0.5,
    };
    Vec2::from(node.position) + Vec2::new(if port.is_some() { 0. } else { CARD.x }, y)
}

fn port_name(port: BlendPort, w: Words) -> &'static str {
    match port { BlendPort::A => "A", BlendPort::B => "B", BlendPort::Pose => w.label("姿势", "Pose") }
}

fn bounds(origin: Vec2, size: Vec2) -> Node {
    Node { position_type: PositionType::Absolute, left: px(origin.x), top: px(origin.y),
        width: px(size.x), height: px(size.y), ..default() }
}

fn wire(a: Vec2, b: Vec2) -> (Node, UiTransform) {
    let delta = b - a;
    let size = Vec2::new(delta.length(), 2.);
    (bounds((a + b - size) * 0.5, size), UiTransform::from_rotation(Rot2::radians(delta.y.atan2(delta.x))))
}

fn subgraph_name(name: &str, w: Words) -> String {
    format!("{} {name}", w.label("子图", "Graph"))
}

fn title(node: &BlendNode, names: &HashMap<&str, &str>, doc: &ControllerDefinition, w: Words) -> String {
    match &node.op {
        BlendOp::Member { layer, state } => state_name(doc, *layer, state),
        BlendOp::Subgraph { graph } => names.get(graph.as_str())
            .map_or_else(|| graph.clone(), |name| subgraph_name(name, w)),
        BlendOp::Mix { blend, .. } => match blend {
            GroupBlend::Blend => w.label("混合", "Blend").into(),
            GroupBlend::Add => w.label("叠加", "Add").into(),
        },
        BlendOp::Output => w.label("输出", "Output").into(),
    }
}

pub(super) fn render(p: &mut ChildSpawnerCommands, h: &Handle<Font>, w: Words, draft: &GroupDraft, doc: &ControllerDefinition) {
    let library = &draft.graph;
    p.spawn(row()).with_children(|p| {
        button(p, h, w.label("新建图", "New graph"), Action::Graph(G::New));
        for graph in library.graphs() {
            let bound = graph.bound_to(draft.kind, &draft.id);
            let name = if bound { format!("{} · {}", w.label("输出", "Output"), graph.name) } else { graph.name.clone() };
            choice_button(p, h, &name, Action::Graph(G::Show(graph.id.clone())), library.current.as_ref() == Some(&graph.id));
        }
    });
    let Some(graph) = library.active() else { return; };
    let names = library.graphs().map(|g| (g.id.as_str(), g.name.as_str())).collect();
    field(p, h, w.label("共享图名称", "Shared graph name"), Field::GraphName, &graph.name);
    p.spawn(row()).with_children(|p| {
        if graph.bound_to(draft.kind, &draft.id) {
            button(p, h, w.label("解除绑定", "Unbind"), Action::Graph(G::Unbind));
        } else {
            button(p, h, w.label("用作规则输出", "Use as output"), Action::Graph(G::Bind));
        }
        button(p, h, w.label("删除图", "Delete graph"), Action::Graph(G::Delete));
        button(p, h, w.label("回到原点", "Reset view"), Action::Graph(G::Home));
    });
    paragraph(p, h, w.label("从右侧圆点拖到左侧输入。拖动节点可移动，拖空白处可平移。改动会影响所有引用此图的规则。",
        "Drag a right port to a left input. Drag cards to move or the background to pan. Edits affect all rules using this graph."), c::TEXT_MUTED);
    let pan = Vec2::from(library.pan);
    p.spawn((GraphCanvas { graph: graph.id.clone(), revision: library.revision }, InteractionButton,
        RelativeCursorPosition::default(), FocusPolicy::Block,
        Node { width: percent(100), height: px(292), flex_shrink: 0., overflow: Overflow::clip(), ..default() },
        BackgroundColor(c::DIALOG_HEADER_BG))).with_children(|p| {
        let nodes: HashMap<_, _> = graph.nodes.iter().map(|n| (&n.id, n)).collect();
        for edge in &graph.links {
            let Some((from, to)) = nodes.get(&edge.from).zip(nodes.get(&edge.to)) else { continue; };
            let start = center(from, None) + pan;
            let end = center(to, Some(edge.port)) + pan;
            let mut draw = |a, b, color| {
                let (line, transform) = wire(a, b);
                p.spawn((line, transform, Pickable::IGNORE, BackgroundColor(color)));
            };
            if edge.from == edge.to {
                // 自环直连会完全藏在卡片后面。沿端口所在侧绕出卡片，指明要改接的输入。
                let side = if edge.port == BlendPort::A { -1. } else { 1. };
                let y = start.y + side * (CARD.y * 0.5 + 10.);
                let right = start + Vec2::X * 12.;
                let left = end - Vec2::X * 12.;
                let path = [start, right, Vec2::new(right.x, y), Vec2::new(left.x, y), left, end];
                for pair in path.windows(2) { draw(pair[0], pair[1], STOP_ICON_COLOR); }
            } else {
                draw(start, end, c::TEXT_MUTED);
            }
        }
        for (i, node) in graph.nodes.iter().enumerate() {
            let selected = library.selected.as_ref() == Some(&node.id);
            let origin = Vec2::from(node.position) + pan;
            let card = Node { align_items: AlignItems::Center, justify_content: JustifyContent::Center,
                border: UiRect::all(px(1)), padding: UiRect::horizontal(px(12)), overflow: Overflow::clip(),
                ..bounds(origin, CARD) };
            p.spawn((card, Pickable::IGNORE, BackgroundColor(c::SLOT_BG),
                BorderColor::all(if selected { c::TEXT_VALUE } else { c::DIALOG_BORDER }))).with_children(|p| {
                caption(p, h, title(node, &names, doc, w), c::TEXT_PRIMARY);
                // 画布编号与校验提示一致。移动卡片不改变编号或永久 ID。
                p.spawn((Text::new(format!("#{}", i + 1)), font(h, 9.), TextColor(c::TEXT_MUTED),
                    TextLayout::no_wrap(), Pickable::IGNORE, Node { position_type: PositionType::Absolute,
                        right: px(4), top: px(2), ..default() }));
            });
            let inputs = node.op.inputs().iter().copied().map(Some);
            for port in inputs.chain((node.op != BlendOp::Output).then_some(None)) {
                let pos = center(node, port) + pan;
                let dot = Node { border_radius: BorderRadius::all(px(PORT)), ..bounds(pos - Vec2::splat(PORT), Vec2::splat(2. * PORT)) };
                p.spawn((
                    #[cfg(feature = "validation")]
                    GraphPort(node.id.clone(), port),
                    dot, Pickable::IGNORE, BackgroundColor(if port.is_some() { c::TEXT_VALUE } else { PLAY_ICON_COLOR }),
                ));
                if let Some(port @ (BlendPort::A | BlendPort::B)) = port {
                    p.spawn((Text::new(port_name(port, w)), font(h, 10.), TextColor(c::TEXT_MUTED), Pickable::IGNORE,
                        bounds(pos + Vec2::new(8., -6.), Vec2::splat(12.))));
                }
            }
        }
        p.spawn((DragPreview, Pickable::IGNORE, Node { display: Display::None, ..default() },
            BackgroundColor(c::TEXT_VALUE), UiTransform::default()));
    });
    p.spawn(row()).with_children(|p| {
        for (label, blend) in [(w.label("混合", "Blend"), GroupBlend::Blend), (w.label("叠加", "Add"), GroupBlend::Add)] {
            button(p, h, label, Action::Graph(G::Mix(blend)));
        }
        for m in &draft.members {
            let member = &m.member;
            button(p, h, state_name(doc, member.layer, &member.state), Action::Graph(G::Member(member.layer, member.state.clone())));
        }
        for sub in library.graphs().filter(|g| g.id != graph.id) {
            button(p, h, subgraph_name(&sub.name, w), Action::Graph(G::Subgraph(sub.id.clone())));
        }
    });
    if let Some(node) = library.selected_node() {
        paragraph(p, h, title(node, &names, doc, w), c::TEXT_PRIMARY);
        if let BlendOp::Mix { factor, blend } = node.op {
            let label = if blend == GroupBlend::Blend { w.label("B 比例（0 到 1）", "B ratio (0 to 1)") }
                else { w.label("B 叠加系数", "B additive weight") };
            field(p, h, label, Field::GraphFactor, &factor.to_string());
        }
        p.spawn(row()).with_children(|p| {
            for &port in node.op.inputs() {
                if graph.links.iter().any(|l| l.to == node.id && l.port == port) {
                    button(p, h, format!("{} {}", w.label("断开", "Disconnect"), port_name(port, w)), Action::Graph(G::Disconnect(port)));
                }
            }
            if node.op != BlendOp::Output { button(p, h, w.label("删除节点", "Delete node"), Action::Graph(G::Remove)); }
        });
    }
}

enum Gesture { Pan, Move(String, Vec2), Wire(String, Vec2) }

pub(crate) struct Drag {
    canvas: Entity,
    size: Vec2,
    start: Vec2,
    gesture: Gesture,
}

fn begin(nodes: &[BlendNode], point: Vec2) -> Gesture {
    for n in nodes.iter().rev() {
        let out = center(n, None);
        if n.op != BlendOp::Output && out.distance(point) <= PORT + 3. {
            return Gesture::Wire(n.id.clone(), out);
        }
        let position = Vec2::from(n.position);
        if Rect::from_corners(position, position + CARD).contains(point) {
            return Gesture::Move(n.id.clone(), position);
        }
    }
    Gesture::Pan
}

fn finish(draft: &mut GroupDraft, drag: Drag, end: Vec2) -> Result<(), String> {
    let delta = end - drag.start;
    match drag.gesture {
        Gesture::Pan => {
            draft.graph.pan = (Vec2::from(draft.graph.pan) + delta).to_array();
            draft.graph.revision = draft.graph.revision.wrapping_add(1);
            Ok(())
        }
        Gesture::Move(id, origin) => {
            if delta.length_squared() < 1. { return draft.graph_action(&G::Select(id)); }
            draft.graph.move_node(&id, (origin + delta).to_array())
        }
        Gesture::Wire(from, _) => {
            let point = end - Vec2::from(draft.graph.pan);
            let graph = draft.graph.active().ok_or("混合图已关闭")?;
            let (to, port) = graph.nodes.iter().rev().find_map(|node| {
                node.op.inputs().iter().copied().find(|port| center(node, Some(*port)).distance(point) <= PORT + 3.)
                    .map(|port| (node.id.clone(), port))
            }).ok_or("请将连线拖到节点左侧的输入端口")?;
            draft.graph_action(&G::Connect(BlendLink { from, to, port }))
        }
    }
}

/// 捕获起点、终点都用原始窗口事件，单帧拖放不使用帧末光标代替起点。
pub(crate) fn graph_pointer(
    mut studio: ResMut<Studio>, documents: Res<DocumentState>, editor: Res<DocumentContext>,
    manager: Option<Res<FileManagerState>>, settings: Option<Res<feathrise_editor_scene_model::workbench::SceneEditorSettingsState>>,
    pointer: CanvasPointer, mut drag: Local<Option<Drag>>,
    canvases: Query<(Entity, &ComputedNode, &RelativeCursorPosition, &GraphCanvas)>,
    mut preview: Query<(&mut Node, &mut UiTransform), With<DragPreview>>,
    fields: Query<(&Field, &EditableText)>, mut focus: ResMut<InputFocus>,
) {
    let mouse = &pointer.buttons;
    if drag.is_none() && !mouse.just_pressed(MouseButton::Left) { return; }
    let previous = drag.take();
    let Ok((mut ghost, mut rotation)) = preview.single_mut() else { return; };
    ghost.display = Display::None;
    if !pointer.primary_active() || !input::accepts_input(&editor, &documents, manager.as_deref(), settings.as_deref())
        || studio.job.is_some() || studio.clip_target.is_some() || studio.model_picker.is_some() { return; }
    let Some(key) = active(&documents) else { return; };
    let Some(Dialog::Group(draft)) = studio.dialog.as_ref() else { return; };
    let Ok((canvas, node, cursor, shown)) = canvases.single() else { return; };
    if studio.key.as_ref() != Some(&key) || studio.dialog_key.as_ref() != Some(&key)
        || documents.file_change_pending(&key.path) || documents.is_loading(&key.path)
        || draft.graph.current.as_ref() != Some(&shown.graph) || draft.graph.revision != shown.revision { return; }
    let size = node.size() * node.inverse_scale_factor();
    let primary = PointerButton::Primary;
    let local = |p: Vec2| (p + Vec2::splat(0.5)) * size;
    let pan = Vec2::from(draft.graph.pan);
    let gesture = if mouse.just_pressed(MouseButton::Left) {
        let Some(start) = pointer.start_on(Some(canvas), primary, cursor.normalized.filter(|_| cursor.cursor_over())).map(local) else { return; };
        let Some(graph) = draft.graph.active() else { return; };
        Drag { canvas, size, start, gesture: begin(&graph.nodes, start - pan) }
    } else if let Some(old) = previous.filter(|d| d.canvas == canvas && d.size == size) { old } else { return; };
    if mouse.just_released(MouseButton::Left) {
        let Some(end) = pointer.release_inside(canvas, primary, cursor.normalized.filter(|_| cursor.cursor_over())).map(local) else { return; };
        if !end.is_finite() || !Rect::from_corners(Vec2::ZERO, size).contains(end) { return; }
        // 先保留文本编辑，再改草稿和重绘。拖动中不触发文档事务，不在每一帧重建节点。
        if let Err(error) = input::capture(&mut studio, &fields) { studio.notice = error; return; }
        let Some(Dialog::Group(draft)) = studio.dialog.as_mut() else { return; };
        match finish(draft, gesture, end) {
            Ok(()) => { focus.clear(); studio.notice.clear(); }
            Err(error) => studio.notice = error,
        }
    } else if let Some(at) = cursor.normalized.map(local) {
        let (layout, transform) = match &gesture.gesture {
            Gesture::Wire(_, origin) => wire(*origin + pan, at),
            Gesture::Move(_, origin) => (bounds(*origin + pan + at - gesture.start, CARD), UiTransform::default()),
            Gesture::Pan => wire(gesture.start, at),
        };
        *ghost = layout;
        *rotation = transform;
        *drag = Some(gesture);
    }
}
