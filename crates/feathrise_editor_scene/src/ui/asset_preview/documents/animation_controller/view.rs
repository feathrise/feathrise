//! 动画图、属性与模型画布在原文档标签显示；骨骼画面继续使用现有资产相机。

mod input;
pub(super) use input::{gestures, input, picks};

use super::{Selection, Studio, active};
use crate::ui::asset_preview::documents::{DocumentState, components::DocumentCenterHost};
use bevy::{prelude::*, text::EditableText, ui::{FocusPolicy, RelativeCursorPosition, UiTransform}};
use feathrise_editor_ui::{InteractionButton, UiInteraction, colors as c, localization::EditorLocale};
use feathrise_scene::character_animation::{ConditionTest, ControllerStatus, LayerKind, Mask, Value};
use std::collections::{HashMap, HashSet};

#[derive(Component)]
pub(super) struct Panel;
#[derive(Component)]
pub(super) struct Canvas;
#[derive(Component)]
pub(super) struct Inspector;
#[derive(Component)]
pub(super) struct Details;
#[derive(Component)]
pub(super) struct SceneBody;
#[derive(Component)]
pub(super) struct Notice;
#[derive(Component)]
pub(crate) struct ControllerPreviewHost;

#[derive(Component, Clone)]
pub(super) struct GraphNode(pub String);

#[derive(Component)]
pub(super) struct EdgeLine(String);

#[derive(Component)]
pub(super) struct WireLine;

#[derive(Component)]
pub(super) struct SpeedSlider;
#[derive(Component)]
pub(super) struct PreviewValue(String);

#[derive(Component, Clone, PartialEq, Eq)]
pub(super) enum Action {
    Layer(LayerKind), Template, NewState, DeleteState, Initial, StateSettings, ToggleLoop,
    ToggleMask, Clip, ClearClip, PickModel, Save, Reload, Undo, Redo, Source, Fit,
    State(String), Port(String), Edge(String),
    EdgeSettings, EdgeExit, DeleteEdge, Priority(bool),
    AddCondition, RemoveCondition(usize), ConditionParameter(usize), ConditionTest(usize),
    AddParameter, Parameter(String), ParameterKind, ParameterSettings, DeleteParameter,
    Playback, Step, TestBool(String), TestFloat(String), TestTrigger(String), UpperBody,
}

#[derive(Component, Clone, Debug, PartialEq, Eq)]
pub(super) enum Field { Name, Seconds, Threshold(usize), InitialValue, TestValue(String), UpperBody }

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Gesture {
    Moving { id: String, initial: Vec2, at: Vec2 },
    Panning,
    Wire { from: String, at: Vec2 },
}

pub(super) const CARD: Vec2 = Vec2::new(138.0, 42.0);

#[derive(Clone, Copy)]
struct Words(bool);
impl Words {
    fn label(self, chinese: &'static str, english: &'static str) -> &'static str {
        if self.0 { english } else { chinese }
    }
}

fn font(handle: &Handle<Font>, size: f32) -> TextFont {
    TextFont { font: handle.clone().into(), font_size: size.into(), ..default() }
}

fn row() -> Node {
    Node {
        width: percent(100.0), min_width: px(0.), column_gap: px(4.), row_gap: px(3.),
        align_items: AlignItems::Center, flex_wrap: FlexWrap::Wrap, flex_shrink: 0., ..default()
    }
}

fn caption(parent: &mut ChildSpawnerCommands, h: &Handle<Font>, value: impl Into<String>, color: Color) {
    parent.spawn((Text::new(value), font(h, 11.), TextColor(color), Pickable::IGNORE));
}

fn button(parent: &mut ChildSpawnerCommands, h: &Handle<Font>, value: impl Into<String>, action: Action) {
    parent.spawn((
        InteractionButton, action, FocusPolicy::Block,
        Node {
            min_height: px(23.), align_items: AlignItems::Center,
            padding: UiRect::horizontal(px(5.)), border: UiRect::all(px(1.)),
            border_radius: BorderRadius::all(px(3.)), ..default()
        },
        BackgroundColor(c::SLOT_BG), BorderColor::all(c::COPPER_BORDER_WEAK),
    )).with_children(|p| caption(p, h, value, c::TEXT_PRIMARY));
}

fn field(parent: &mut ChildSpawnerCommands, h: &Handle<Font>, kind: Field, value: &str) {
    let mut input = EditableText { allow_newlines: false, ..default() };
    crate::ui::text_input::replace_single_line_value(&mut input, value, None);
    parent.spawn((
        kind, crate::ui::text_input::EditorTextInput, bevy::input_focus::tab_navigation::TabIndex(0),
        FocusPolicy::Block, input, bevy::text::TextCursorStyle::default(), TextLayout::no_wrap(),
        font(h, 11.), TextColor(c::TEXT_VALUE), BackgroundColor(c::INPUT_BG), BorderColor::all(c::COPPER_BORDER_WEAK),
        Node {
            min_width: px(60.), flex_grow: 1., flex_basis: px(60.), height: px(22.),
            border: UiRect::all(px(1.)), padding: UiRect::horizontal(px(3.)),
            overflow: Overflow::clip(), ..default()
        },
    ));
}

pub(super) fn mount(
    mut commands: Commands,
    hosts: Query<Entity, Added<DocumentCenterHost>>,
    server: Res<AssetServer>,
) {
    let h = feathrise_editor_core::editor_font(&server, feathrise_editor_core::FONT_PATH);
    for host in &hosts {
        commands.entity(host).with_children(|parent| {
            parent.spawn((
                Panel,
                Node {
                    display: Display::None, width: percent(100.), height: percent(100.),
                    min_width: px(0.), min_height: px(0.), flex_direction: FlexDirection::Column,
                    padding: UiRect::all(px(5.)), row_gap: px(4.), overflow: Overflow::clip(), ..default()
                },
                BackgroundColor(c::PANEL_BG_STRONG),
            )).with_children(|p| {
                p.spawn((SceneBody, row()));
                p.spawn(Node {
                    width: percent(100.), flex_grow: 1., min_height: px(0.), column_gap: px(5.), ..default()
                }).with_children(|body| {
                    body.spawn((
                        Canvas, RelativeCursorPosition::default(), UiInteraction::default(),
                        Node {
                            flex_grow: 1., flex_basis: px(0.), min_width: px(0.),
                            position_type: PositionType::Relative,
                            overflow: Overflow::clip(), ..default()
                        },
                        FocusPolicy::Block, BackgroundColor(c::INPUT_BG),
                    ));
                    body.spawn((Inspector, RelativeCursorPosition::default(), ScrollPosition::default(), Node {
                        width: percent(35.), max_width: px(355.), min_width: px(130.),
                        flex_direction: FlexDirection::Column, row_gap: px(4.),
                        overflow: Overflow::scroll_y(), ..default()
                    })).with_children(|side| {
                        side.spawn((ControllerPreviewHost, Node {
                            width: percent(100.), flex_direction: FlexDirection::Column, ..default()
                        }));
                        side.spawn((Details, Node {
                            width: percent(100.), flex_direction: FlexDirection::Column,
                            row_gap: px(4.), ..default()
                        }));
                    });
                });
                p.spawn((Notice, Text::default(), font(&h, 11.), TextColor(c::TEXT_MUTED)));
            });
        });
    }
}

pub(super) fn present(
    mut commands: Commands,
    studio: Res<Studio>,
    docs: Res<DocumentState>,
    editor: Res<crate::resources::SceneEditorState>,
    locale: Option<Res<EditorLocale>>,
    server: Res<AssetServer>,
    mut panels: Query<(Entity, &mut Node), With<Panel>>,
    toolbar: Query<(Entity, Option<&Children>), With<SceneBody>>,
    canvases: Query<(Entity, Option<&Children>), With<Canvas>>,
    details: Query<(Entity, Option<&Children>), With<Details>>,
    mut painted: Local<Option<(Entity, u64, bool)>>,
) {
    let Ok((panel, mut node)) = panels.single_mut() else { return; };
    let visible = editor.open && active(&docs).is_some();
    let display = if visible { Display::Flex } else { Display::None };
    if node.display != display { node.display = display; }
    if !visible { return; }
    let english = matches!(locale.as_deref(), Some(EditorLocale::English));
    let key = (panel, studio.visual_revision, english);
    if *painted == Some(key) { return; }
    let (Ok((top, top_old)), Ok((graph, graph_old)), Ok((props, props_old))) =
        (toolbar.single(), canvases.single(), details.single()) else { return; };
    *painted = Some(key);
    for children in [top_old, graph_old, props_old].into_iter().flatten() {
        for child in children.iter() { commands.entity(child).despawn(); }
    }
    let h = feathrise_editor_core::editor_font(&server, feathrise_editor_core::FONT_PATH);
    let w = Words(english);
    commands.entity(top).with_children(|p| {
        for (zh, en, action) in [
            ("保存", "Save", Action::Save), ("撤销", "Undo", Action::Undo), ("重做", "Redo", Action::Redo),
            ("重新载入", "Reload", Action::Reload), ("源码", "Source", Action::Source),
        ] { button(p, &h, w.label(zh, en), action); }
        if studio.definition.is_some() {
            for (zh, en, action) in [
                ("人形模板", "Humanoid template", Action::Template),
                ("移动层", "Movement", Action::Layer(LayerKind::Movement)),
                ("动作层", "Action", Action::Layer(LayerKind::Action)),
                ("添加状态", "Add state", Action::NewState),
                ("适应窗口", "Fit graph", Action::Fit),
            ] { button(p, &h, w.label(zh, en), action); }
        }
    });
    let Some(definition) = &studio.definition else { return; };
    if let Some(layer) = studio.layer() {
        commands.entity(graph).with_children(|p| {
            p.spawn((
                WireLine, Pickable::IGNORE,
                Node { display: Display::None, position_type: PositionType::Absolute, ..default() },
                UiTransform::default(), BackgroundColor(c::TEXT_VALUE),
            ));
            for edge in &layer.transitions {
                p.spawn((
                    EdgeLine(edge.id.clone()), Pickable::IGNORE,
                    Node { position_type: PositionType::Absolute, height: px(2.), ..default() },
                    UiTransform::default(),
                    BackgroundColor(c::COPPER_BORDER),
                ));
            }
            for state in &layer.states {
                let label = if state.id == layer.initial { format!("◇ {}", state.name) } else { state.name.clone() };
                p.spawn((
                    GraphNode(state.id.clone()), Action::State(state.id.clone()), InteractionButton,
                    RelativeCursorPosition::default(), FocusPolicy::Block,
                    Node {
                        position_type: PositionType::Absolute, min_width: px(0.), align_items: AlignItems::Center,
                        justify_content: JustifyContent::SpaceBetween, padding: UiRect::all(px(5.)),
                        border: UiRect::all(px(1.)), border_radius: BorderRadius::all(px(4.)),
                        overflow: Overflow::clip(), ..default()
                    },
                    BackgroundColor(c::SLOT_BG), BorderColor::all(c::COPPER_BORDER_WEAK),
                )).with_children(|p| {
                    p.spawn((Text::new(label), font(&h, 11.), TextLayout::no_wrap(), TextColor(c::TEXT_PRIMARY), Pickable::IGNORE,
                        Node { min_width: px(0.), overflow: Overflow::clip(), ..default() }));
                    button(p, &h, "●", Action::Port(state.id.clone()));
                });
            }
            for edge in &layer.transitions {
                p.spawn((
                    Action::Edge(edge.id.clone()), InteractionButton, FocusPolicy::Block,
                    Node {
                        position_type: PositionType::Absolute, width: px(24.), height: px(20.),
                        align_items: AlignItems::Center, justify_content: JustifyContent::Center,
                        border_radius: BorderRadius::all(px(3.)), ..default()
                    },
                    BackgroundColor(c::SLOT_BG),
                    UiTransform::default(),
                )).with_children(|p| caption(p, &h, "›", c::TEXT_PRIMARY));
            }
        });
    }
    commands.entity(props).with_children(|p| {
        match studio.selected.as_ref() {
            Some(Selection::State(id)) => {
                if let Some(state) = studio.layer().and_then(|l| l.states.iter().find(|state| &state.id == id)) {
                    p.spawn(row()).with_children(|r| {
                        caption(r, &h, w.label("状态", "State"), c::TEXT_MUTED);
                        field(r, &h, Field::Name, &state.name);
                        button(r, &h, w.label("应用", "Apply"), Action::StateSettings);
                    });
                    if let Some(clip) = &state.clip {
                        caption(p, &h, format!("{} · {}", clip.path, clip.name), c::TEXT_VALUE);
                    } else {
                        caption(p, &h, w.label("尚未绑定动作片段", "No clip assigned"), c::TEXT_MUTED);
                    }
                    p.spawn(row()).with_children(|r| {
                        button(r, &h, w.label("选择片段", "Choose clip"), Action::Clip);
                        if state.clip.is_some() { button(r, &h, w.label("清除片段", "Clear clip"), Action::ClearClip); }
                        button(r, &h, if state.looping { w.label("循环 ✓", "Loop ✓") } else {
                            w.label("循环", "Loop") }, Action::ToggleLoop);
                        if studio.layer == LayerKind::Action {
                            let mask = if matches!(state.mask, Mask::UpperBody) {
                                w.label("上半身", "Upper body")
                            } else { w.label("全身", "Full body") };
                            button(r, &h, mask, Action::ToggleMask);
                        }
                        button(r, &h, w.label("设为默认", "Set default"), Action::Initial);
                        button(r, &h, w.label("删除状态", "Delete state"), Action::DeleteState);
                    });
                }
            }
            Some(Selection::Edge(id)) => {
                if let Some(layer) = studio.layer()
                    && let Some(edge) = layer.transitions.iter().find(|edge| &edge.id == id)
                {
                    let state_name = |id: &str| layer.states.iter().find(|state| state.id == id)
                        .map(|state| state.name.clone()).unwrap_or_else(|| id.to_owned());
                    caption(p, &h, format!("{} → {}", state_name(&edge.from), state_name(&edge.to)), c::TEXT_PRIMARY);
                    p.spawn(row()).with_children(|r| {
                        caption(r, &h, w.label("混合秒数", "Blend (s)"), c::TEXT_MUTED);
                        field(r, &h, Field::Seconds, &edge.blend_seconds.to_string());
                        button(r, &h, w.label("应用", "Apply"), Action::EdgeSettings);
                    });
                    p.spawn(row()).with_children(|r| {
                        button(r, &h, if edge.exit_on_finish { w.label("播完再切 ✓", "Wait for end ✓") } else {
                            w.label("播完再切", "Wait for end") }, Action::EdgeExit);
                        button(r, &h, w.label("提高优先级", "Move up"), Action::Priority(true));
                        button(r, &h, w.label("降低优先级", "Move down"), Action::Priority(false));
                        button(r, &h, w.label("删除过渡", "Delete transition"), Action::DeleteEdge);
                    });
                    for (i, condition) in edge.conditions.iter().enumerate() {
                        p.spawn(row()).with_children(|r| {
                            let name = definition.parameters.iter().find(|p| p.id == condition.parameter)
                                .map_or(condition.parameter.as_str(), |p| p.name.as_str());
                            button(r, &h, name, Action::ConditionParameter(i));
                            let test = match condition.test {
                                ConditionTest::Bool(true) => "= true",
                                ConditionTest::Bool(false) => "= false",
                                ConditionTest::Greater(_) => ">",
                                ConditionTest::Less(_) => "<",
                                ConditionTest::Triggered => w.label("已触发", "Triggered"),
                            };
                            button(r, &h, test, Action::ConditionTest(i));
                            if let ConditionTest::Greater(n) | ConditionTest::Less(n) = condition.test {
                                field(r, &h, Field::Threshold(i), &n.to_string());
                            }
                            button(r, &h, "×", Action::RemoveCondition(i));
                        });
                    }
                    button(p, &h, w.label("添加条件", "Add condition"), Action::AddCondition);
                }
            }
            Some(Selection::Parameter(id)) => {
                if let Some(parameter) = definition.parameters.iter().find(|p| &p.id == id) {
                    p.spawn(row()).with_children(|r| {
                        field(r, &h, Field::Name, &parameter.name);
                        button(r, &h, value_kind(w, &parameter.default), Action::ParameterKind);
                        if !matches!(parameter.default, Value::Trigger) {
                            let value = match parameter.default {
                                Value::Bool(value) => value.to_string(),
                                Value::Float(value) => value.to_string(),
                                Value::Trigger => String::new(),
                            };
                            field(r, &h, Field::InitialValue, &value);
                        }
                        button(r, &h, w.label("应用", "Apply"), Action::ParameterSettings);
                        button(r, &h, w.label("删除参数", "Delete parameter"), Action::DeleteParameter);
                    });
                }
            }
            None => caption(p, &h, w.label("拖动状态移动位置，从 ● 拉至目标状态创建过渡。", "Drag a state to move it. Drag ● to another state to connect."),
                c::TEXT_MUTED),
        }
        p.spawn(row()).with_children(|r| {
            caption(r, &h, w.label("参数", "Parameters"), c::TEXT_PRIMARY);
            button(r, &h, "+", Action::AddParameter);
            for parameter in &definition.parameters {
                button(r, &h, &parameter.name, Action::Parameter(parameter.id.clone()));
            }
        });
        p.spawn(row()).with_children(|r| {
            caption(r, &h, w.label("模型预览", "Model preview"), c::TEXT_PRIMARY);
            button(r, &h, w.label("选模型", "Choose model"), Action::PickModel);
            button(r, &h, w.label("播放 / 暂停", "Play / pause"), Action::Playback);
            button(r, &h, w.label("单步", "Step"), Action::Step);
        });
        p.spawn(row()).with_children(|r| {
            caption(r, &h, w.label("上半身根骨骼", "Upper-body root"), c::TEXT_MUTED);
            field(r, &h, Field::UpperBody, definition.upper_body_root.as_deref().unwrap_or_default());
            button(r, &h, w.label("应用", "Apply"), Action::UpperBody);
        });
        for parameter in &definition.parameters {
            p.spawn(row()).with_children(|r| {
                caption(r, &h, &parameter.name, c::TEXT_MUTED);
                match parameter.default {
                    Value::Bool(_) => button(r, &h, w.label("切换", "Toggle"), Action::TestBool(parameter.id.clone())),
                    Value::Float(value) => {
                        if parameter.id == "speed" {
                            // 滑条覆盖常用预览速度，精确值仍可在数值框输入。
                            r.spawn((SpeedSlider, InteractionButton, RelativeCursorPosition::default(),
                                FocusPolicy::Block, BackgroundColor(c::INPUT_ACTIVE_BG),
                                BorderColor::all(c::COPPER_BORDER),
                                Node { width: px(80.), height: px(13.), border: UiRect::all(px(1.)),
                                    border_radius: BorderRadius::all(px(3.)), ..default() }));
                        }
                        field(r, &h, Field::TestValue(parameter.id.clone()), &value.to_string());
                        button(r, &h, w.label("设值", "Set"), Action::TestFloat(parameter.id.clone()));
                    }
                    Value::Trigger => button(r, &h, w.label("触发", "Trigger"), Action::TestTrigger(parameter.id.clone())),
                }
                if !matches!(parameter.default, Value::Trigger) {
                    r.spawn((PreviewValue(parameter.id.clone()), Text::default(), font(&h, 11.), TextColor(c::TEXT_VALUE), Pickable::IGNORE));
                }
            });
        }
    });
}

fn value_kind(w: Words, value: &Value) -> &'static str {
    match value {
        Value::Bool(_) => w.label("布尔", "Boolean"),
        Value::Float(_) => w.label("数值", "Number"),
        Value::Trigger => w.label("触发器", "Trigger"),
    }
}

fn screen(studio: &Studio, id: &str, position: [f32; 2]) -> Vec2 {
    let position = match &studio.gesture {
        Some(Gesture::Moving { id: dragged, at, .. }) if id == dragged => *at,
        _ => Vec2::from_array(position),
    };
    studio.origin + position * studio.zoom
}

fn set_geometry(node: &mut Node, top_left: Vec2, size: Vec2) {
    let (left, top, width, height) = (px(top_left.x), px(top_left.y), px(size.x), px(size.y));
    if node.left != left || node.top != top || node.width != width || node.height != height {
        (node.left, node.top, node.width, node.height) = (left, top, width, height);
    }
}

#[derive(PartialEq)]
pub(super) struct PaintKey {
    canvas: Entity,
    revision: u64,
    layer: LayerKind,
    origin: Vec2,
    zoom: f32,
    gesture: Option<Gesture>,
    active_state: Option<String>,
    active_edge: Option<String>,
}

fn place_line(node: &mut Node, transform: &mut UiTransform, a: Vec2, b: Vec2) {
    let delta = b - a;
    let length = delta.length();
    set_geometry(node, (a + b) * 0.5 - Vec2::new(length * 0.5, 1.), Vec2::new(length, 2.));
    *transform = UiTransform::from_rotation(Rot2::radians(delta.y.atan2(delta.x)));
}

pub(super) fn feedback(
    studio: Res<Studio>,
    docs: Res<DocumentState>,
    preview: Res<super::preview::ControllerPreviewRequest>,
    statuses: Query<(&ControllerStatus, &feathrise_scene::character_animation::ControllerInputs)>,
    mut nodes: Query<(&Action, &mut Node, &mut BackgroundColor, Option<&mut UiTransform>), (Without<EdgeLine>, Without<WireLine>)>,
    mut edges: Query<(&EdgeLine, &mut Node, &mut UiTransform, &mut BackgroundColor), Without<WireLine>>,
    mut wire: Query<(&mut Node, &mut UiTransform), With<WireLine>>,
    canvas: Query<Entity, With<Canvas>>,
    mut notice: Query<&mut Text, With<Notice>>,
    mut values: Query<(&PreviewValue, &mut Text), Without<Notice>>,
    mut painted: Local<Option<PaintKey>>,
) {
    if !docs.in_center() || docs.current().is_none_or(|doc| !super::owns_document(&doc.path, doc.mode)) {
        *painted = None;
        return;
    }
    let live = preview.rig.and_then(|root| statuses.get(root).ok());
    let status = live.map(|(status, _)| status);
    let current = status.and_then(|status| status.layers.iter().find(|l| l.kind == studio.layer));
    let Ok(canvas) = canvas.single() else { return; };
    let key = PaintKey {
        canvas,
        revision: studio.visual_revision,
        layer: studio.layer,
        origin: studio.origin,
        zoom: studio.zoom,
        gesture: studio.gesture.clone(),
        active_state: current.map(|l| l.state.clone()),
        active_edge: current.and_then(|l| l.transition.clone()),
    };
    if painted.as_ref() != Some(&key) && let Some(layer) = studio.layer() {
        *painted = Some(key);
        let size = CARD * studio.zoom;
        // 稳定帧不遍历整张图；图结构或镜头变化时复用一次邻接查找。
        let states: HashMap<_, _> = layer.states.iter().map(|s| (s.id.as_str(), s)).collect();
        let transitions: HashMap<_, _> = layer.transitions.iter().map(|e| (e.id.as_str(), e)).collect();
        let directions: HashSet<_> = layer.transitions.iter().map(|e| (e.from.as_str(), e.to.as_str())).collect();
        let state = |id: &str| states.get(id).copied();
        let ends = |id: &str| {
            let edge = transitions.get(id)?;
            let from = state(&edge.from)?;
            let to = state(&edge.to)?;
            let from_top = screen(&studio, &from.id, from.position);
            let to_top = screen(&studio, &to.id, to.position);
            let rightward = from_top.x < to_top.x;
            let a = from_top + Vec2::new(if rightward { size.x } else { 0. }, size.y * 0.5);
            let b = to_top + Vec2::new(if rightward { 0. } else { size.x }, size.y * 0.5);
            let offset = if directions.contains(&(edge.to.as_str(), edge.from.as_str())) {
                // 两个相反方向的过渡都有独立命中点。
                7. * if edge.from < edge.to { 1. } else { -1. }
            } else { 0. };
            Some((a + Vec2::Y * offset, b + Vec2::Y * offset))
        };
        for (action, mut node, mut color, transform) in &mut nodes {
            match action {
                Action::State(id) => if let Some(state) = state(id) {
                    set_geometry(&mut node, screen(&studio, id, state.position), size);
                    color.set_if_neq(BackgroundColor(if current.is_some_and(|l| &l.state == id) { c::TAB_ACTIVE_BG }
                        else if studio.selected.as_ref().is_some_and(|s| matches!(s, Selection::State(v) if v == id)) { c::INPUT_ACTIVE_BG }
                        else { c::SLOT_BG }));
                },
                Action::Edge(id) => if let Some((a, b)) = ends(id) {
                    set_geometry(&mut node, (a + b) * 0.5 - Vec2::new(12., 10.), Vec2::new(24., 20.));
                    if let Some(mut transform) = transform {
                        let d = b - a;
                        transform.set_if_neq(UiTransform::from_rotation(Rot2::radians(d.y.atan2(d.x))));
                    }
                    color.set_if_neq(BackgroundColor(if current.is_some_and(|l| l.transition.as_ref() == Some(id))
                        || studio.selected.as_ref().is_some_and(|s| matches!(s, Selection::Edge(v) if v == id))
                        { c::TAB_ACTIVE_BG } else { c::SLOT_BG }));
                },
                _ => {}
            }
        }
        for (edge, mut node, mut transform, mut color) in &mut edges {
            let Some((a, b)) = ends(&edge.0) else { continue; };
            place_line(&mut node, &mut transform, a, b);
            color.set_if_neq(BackgroundColor(if current.is_some_and(|l| l.transition.as_ref() == Some(&edge.0))
                { c::TEXT_VALUE } else { c::COPPER_BORDER }));
        }
        if let Ok((mut node, mut transform)) = wire.single_mut() {
            if let Some(Gesture::Wire { from, at }) = &studio.gesture && let Some(state) = state(from) {
                node.display = Display::Flex;
                let start = screen(&studio, from, state.position) + Vec2::new(size.x, 0.5 * size.y);
                place_line(&mut node, &mut transform, start, *at);
            } else {
                node.display = Display::None;
            }
        }
    }
    if let Ok(mut text) = notice.single_mut() {
        let message = if !studio.notice.is_empty() { studio.notice.clone() }
        else if studio.job.is_some() { "正在准备控制器…".into() }
        else if let Some(error) = status.and_then(|status| status.error.as_ref()) { error.clone() }
        else if let Some(message) = &preview.notice { message.clone() }
        else if let Some(Selection::Edge(id)) = studio.selected.as_ref()
            && let Some(edge) = studio.layer().and_then(|layer| layer.transitions.iter().find(|edge| &edge.id == id))
            && let Some(definition) = studio.definition.as_ref() {
            let finished = current.is_some_and(|layer| layer.state == edge.from && layer.finished);
            live.and_then(|(_, inputs)| inputs.condition_failure(definition, edge, finished))
                .unwrap_or_else(|| if live.is_some() { "过渡条件满足".into() }
                    else { "选择预览模型后可检查过渡条件".into() })
        } else if let Some(layer) = current {
            let display = studio.layer().and_then(|l| l.states.iter().find(|s| s.id == layer.state))
                .map_or(layer.state.as_str(), |s| s.name.as_str());
            format!("当前状态 {display} {}", layer.last_reason.as_deref().unwrap_or_default())
        } else { docs.current().map(|doc| doc.status.clone()).unwrap_or_default() };
        text.set_if_neq(Text::new(message));
    }
    if studio.is_changed() || !values.is_empty() && studio.definition.is_some() {
        for (value, mut text) in &mut values {
            let actual = studio.values.get(&value.0).copied().or_else(|| studio.definition.as_ref()?
                .parameters.iter().find(|p| p.id == value.0).map(|p| p.default));
            let label = match actual {
                Some(Value::Bool(value)) => value.to_string(),
                Some(Value::Float(value)) => format!("{value:.2}"),
                _ => String::new(),
            };
            text.set_if_neq(Text::new(label));
        }
    }
}
