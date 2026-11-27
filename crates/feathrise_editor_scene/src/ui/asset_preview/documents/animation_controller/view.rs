//! 状态和规则只在主界面选择；新建、编辑使用草稿弹框，预览沿用真实资产相机。

mod input;
pub(super) use input::{input, picks, preview_controls};

use super::{Dialog, Selection, Studio, active, state_conditions};
use crate::components::SceneEditorRoot;
use crate::ui::asset_preview::documents::{DocumentState, components::DocumentCenterHost};
use crate::ui::sidebars::{EditorRightSidebarTab, EditorSidebarTab, SceneEditorSidebarState};
use bevy::{input_focus::tab_navigation::TabGroup, prelude::*, text::{EditableText, LineBreak}, ui::{FocusPolicy, InteractionDisabled, RelativeCursorPosition}};
use feathrise_editor_ui::{ButtonColors, InteractionButton, TextButtonStyle, UiInteraction, colors as c, localization::EditorLocale};
use feathrise_scene::character_animation::{Condition, ConditionTest, ControllerAsset, ControllerStatus, LayerKind, Transition, Value};
use std::collections::HashSet;

#[derive(Component)]
pub(super) struct Panel;
#[derive(Component)]
pub(super) struct StateList;
#[derive(Component)]
pub(super) struct TransitionList;
#[derive(Component)]
pub(super) struct AuthorWorkspace;
#[derive(Component)]
pub(super) struct RouteLabels;
#[derive(Component)]
pub(super) struct RelationRow(pub LayerKind, pub String);
#[derive(Component)]
pub(super) struct PreviewSection;
#[derive(Component)]
pub(super) struct ListScroll;
#[derive(Component)]
pub(super) struct PreviewControls;
#[derive(Component)]
pub(super) struct CancelPreviewRequest;
#[derive(Component)]
pub(super) struct Notice;
#[derive(Component)]
pub(super) struct CurrentStatus;
#[derive(Component)]
pub(super) struct RuleRow;
#[derive(Component)]
pub(super) struct StateStatus(pub LayerKind, pub String);
#[derive(Component)]
pub(crate) struct ControllerPreviewHost;
#[derive(Component)]
pub(super) struct DialogOverlay;
#[derive(Component)]
pub(super) struct DialogBody;
#[derive(Component)]
pub(super) struct DialogFrame;
#[derive(Component)]
pub(super) struct DialogNotice;
#[derive(Component)]
pub(super) struct DialogSlots { header: Entity, body: Entity, footer: Entity }

#[derive(Component, Clone, PartialEq, Eq)]
pub(super) enum Action {
    NewState, EditState, DeleteState, NewRule, EditRule, DeleteRule,
    State(LayerKind, String), Edge(LayerKind, String), Target(LayerKind, String),
    TargetChoice(String), Confirm, Cancel, ToggleLoop, ToggleInitial,
    Clip, ClearClip, PickModel, Playback, PreviewInputs, CancelRequest, Step,
    AddCondition, RemoveCondition(usize), ChooseCondition(usize),
    ConditionState(usize, LayerKind, String), ConditionTest(usize), Blend(bool), AfterEnd,
    InputActivity(LayerKind, String), InputBool(String), InputFloat(String), InputTrigger(String),
}

#[derive(Component, Clone, Debug, PartialEq, Eq)]
pub(super) enum Field { Name, Seconds, Threshold(usize), TestValue(String) }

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
    Node { width: percent(100), min_width: px(0), column_gap: px(6), row_gap: px(5),
        align_items: AlignItems::Center, flex_wrap: FlexWrap::Wrap, flex_shrink: 0., ..default() }
}

fn column() -> Node {
    Node { width: percent(100), min_width: px(0), min_height: px(0),
        flex_direction: FlexDirection::Column, row_gap: px(7), ..default() }
}

// 表头与每条关系共用五列及内边距，长名称只在所属列换行，不能推歪箭头和目标。
fn route_grid() -> Node {
    Node { display: Display::Grid, width: percent(100), min_width: px(0), flex_shrink: 0.,
        grid_template_columns: vec![RepeatedGridTrack::flex(1, 1.), RepeatedGridTrack::px(1, 18.),
            RepeatedGridTrack::flex(1, 1.5), RepeatedGridTrack::px(1, 18.), RepeatedGridTrack::flex(1, 1.)],
        column_gap: px(8), align_items: AlignItems::Center, padding: UiRect::all(px(10)),
        border: UiRect::all(px(1)), border_radius: BorderRadius::all(px(3)), ..default() }
}

fn empty_list(parent: &mut ChildSpawnerCommands, h: &Handle<Font>, value: &str) {
    parent.spawn(Node { padding: UiRect::axes(px(8), px(24)), ..column() })
        .with_children(|p| paragraph(p, h, value, c::TEXT_MUTED));
}

fn heading(parent: &mut ChildSpawnerCommands, h: &Handle<Font>, value: &str) {
    parent.spawn((Text::new(value), font(h, 13.), TextColor(c::TEXT_PRIMARY), TextLayout::no_wrap(),
        Pickable::IGNORE, Node { flex_shrink: 0., ..default() }));
}

fn caption(parent: &mut ChildSpawnerCommands, h: &Handle<Font>, value: impl Into<String>, color: Color) {
    parent.spawn((Text::new(value), font(h, 12.), TextColor(color),
        // 短标签按真实文字宽度参与布局，不能把“新建”等按钮压成单字竖排。
        TextLayout::no_wrap(), Pickable::IGNORE, Node { flex_shrink: 0., ..default() }));
}

fn paragraph(parent: &mut ChildSpawnerCommands, h: &Handle<Font>, value: impl Into<String>, color: Color) {
    parent.spawn((Text::new(value), font(h, 12.), TextColor(color),
        TextLayout::linebreak(LineBreak::AnyCharacter), Pickable::IGNORE,
        Node { width: percent(100), min_width: px(0), flex_shrink: 1., ..default() }));
}

fn button(parent: &mut ChildSpawnerCommands, h: &Handle<Font>, label: impl Into<String>, action: Action) {
    action_button(parent, h, label, action, true, None);
}

fn action_button(parent: &mut ChildSpawnerCommands, h: &Handle<Font>, label: impl Into<String>,
    action: Action, enabled: bool, width: Option<f32>)
    -> Entity
{
    let mut style = feathrise_editor_ui::dialog_button_style(action == Action::Confirm);
    style.node.width = width.map_or(Val::Auto, px);
    if !matches!(action, Action::Confirm | Action::Cancel) { style.node.min_width = px(0); }
    styled_action(parent, h, label, action, enabled, style)
}

fn styled_action(parent: &mut ChildSpawnerCommands, h: &Handle<Font>, label: impl Into<String>,
    action: Action, enabled: bool, style: TextButtonStyle) -> Entity
{
    let mut entity = parent.spawn((InteractionButton, action, FocusPolicy::Block, style.node,
        BackgroundColor(style.colors.normal), style.colors, BorderColor::all(style.border_color.unwrap_or(Color::NONE))));
    if !enabled { entity.insert(InteractionDisabled); }
    entity.with_children(|p| caption(p, h, label, style.text_color));
    entity.id()
}

fn choice_button(parent: &mut ChildSpawnerCommands, h: &Handle<Font>, label: impl Into<String>, action: Action, selected: bool) {
    let mut style = feathrise_editor_ui::dialog_button_style(selected);
    style.node.min_width = px(0);
    styled_action(parent, h, label, action, true, style);
}

fn link_button(parent: &mut ChildSpawnerCommands, h: &Handle<Font>, label: &str, action: Action) {
    let mut style = feathrise_editor_ui::dialog_button_style(false);
    style.node = Node { height: px(24), min_width: px(0), padding: UiRect::axes(px(4), px(0)), ..style.node };
    style.node.border = UiRect::ZERO;
    style.text_color = c::TEXT_MUTED;
    style.colors = ButtonColors::new(Color::NONE, c::BUTTON_DEV_SMALL_HOVERED, c::BUTTON_DEV_SMALL_PRESSED);
    style.border_color = None;
    styled_action(parent, h, label, action, true, style);
}

fn management_actions(parent: &mut ChildSpawnerCommands, h: &Handle<Font>, w: Words,
    title: &str, actions: [Action; 3], create: bool, selected: bool)
{
    parent.spawn(Node { min_height: px(32), margin: UiRect::bottom(px(10)), ..row() }).with_children(|p| {
        heading(p, h, title);
        p.spawn(Node { flex_grow: 1., ..default() });
        p.spawn(Node { min_width: px(0), column_gap: px(4), row_gap: px(4), flex_wrap: FlexWrap::Wrap, ..default() })
            .with_children(|p| {
                // 同类列表共用文字、顺序、禁用规则和尺寸，删除不藏在详情里。
                for (label, action, enabled) in [
                    (w.label("新建", "New"), actions[0].clone(), create),
                    (w.label("编辑", "Edit"), actions[1].clone(), selected),
                    (w.label("删除", "Delete"), actions[2].clone(), selected),
                ] { action_button(p, h, label, action, enabled, Some(if w.0 { 58. } else { 48. })); }
            });
    });
}

fn field(parent: &mut ChildSpawnerCommands, h: &Handle<Font>, label: &str, kind: Field, value: &str) {
    parent.spawn(column()).with_children(|p| {
        caption(p, h, label, c::TEXT_MUTED);
        let mut input = EditableText { allow_newlines: false, ..default() };
        crate::ui::text_input::replace_single_line_value(&mut input, value, None);
        p.spawn((kind, crate::ui::text_input::EditorTextInput, bevy::input_focus::tab_navigation::TabIndex(0),
            FocusPolicy::Block, input, bevy::text::TextCursorStyle::default(), TextLayout::no_wrap(),
            font(h, 12.), TextColor(c::TEXT_VALUE), BackgroundColor(c::INPUT_BG), BorderColor::all(c::COPPER_BORDER_WEAK),
            Node { width: percent(100), min_width: px(0), height: px(28), padding: UiRect::axes(px(6), px(3)),
                border: UiRect::all(px(1)), border_radius: BorderRadius::all(px(3)), overflow: Overflow::clip(), ..default() }));
    });
}

fn toggle(parent: &mut ChildSpawnerCommands, h: &Handle<Font>, _w: Words, label: &str, value: bool, action: Action) {
    // 开关复用原业务动作，用复选框与文字组成一个命中区，避免“是/否”按钮挤散表单。
    parent.spawn((InteractionButton, action, FocusPolicy::Block, Node { min_height: px(28), column_gap: px(7), ..row() }))
        .with_children(|p| {
        p.spawn((Node { width: px(16), height: px(16), flex_shrink: 0., border: UiRect::all(px(1)),
            border_radius: BorderRadius::all(px(3)), align_items: AlignItems::Center, justify_content: JustifyContent::Center, ..default() },
            BackgroundColor(if value { c::SELECT_BG } else { c::INPUT_BG }), BorderColor::all(c::COPPER_BORDER_WEAK)))
            .with_children(|p| caption(p, h, if value { "✓" } else { "" }, c::TEXT_PRIMARY));
        caption(p, h, label, c::TEXT_PRIMARY);
    });
}

pub(super) fn mount(mut commands: Commands, hosts: Query<Entity, Added<DocumentCenterHost>>,
    roots: Query<Entity, With<SceneEditorRoot>>, overlays: Query<(), With<DialogOverlay>>, server: Res<AssetServer>,
    inspectors: Query<(Entity, &crate::components::SceneEditorPane), Added<crate::components::SceneEditorPane>>)
{
    let h = feathrise_editor_core::editor_font(&server, feathrise_editor_core::FONT_PATH);
    for host in &hosts {
        commands.entity(host).with_children(|parent| {
            parent.spawn((Panel, Node { display: Display::None, height: percent(100), row_gap: px(0),
                overflow: Overflow::clip(), ..column() }, BackgroundColor(c::PANEL_BG_STRONG))).with_children(|p| {
                // 参考稿的两块作者面板共用顶线；固定状态栏和轻分隔让关系区保持完整层级。
                p.spawn((AuthorWorkspace, Node { flex_grow: 1., flex_basis: px(0), min_height: px(170), width: percent(100), ..default() })).with_children(|p| {
                    p.spawn((StateList, ListScroll, RelativeCursorPosition::default(), ScrollPosition::default(),
                        Node { width: px(240), max_width: percent(40), flex_shrink: 0., padding: UiRect::all(px(16)),
                            border: UiRect::right(px(1)), row_gap: px(5), overflow: Overflow::scroll_y(), ..column() },
                        BackgroundColor(c::PANEL_BG_STRONG), BorderColor::all(c::COPPER_BORDER_WEAK)));
                    p.spawn((TransitionList, ListScroll, RelativeCursorPosition::default(), ScrollPosition::default(),
                        Node { flex_grow: 1., flex_basis: px(0), padding: UiRect::all(px(16)), row_gap: px(8), overflow: Overflow::scroll_y(), ..column() }));
                });
                p.spawn((Notice, Text::default(), font(&h, 11.), TextColor(c::TEXT_MUTED), Pickable::IGNORE,
                    Node { padding: UiRect::axes(px(16), px(8)), border: UiRect::top(px(1)), flex_shrink: 0., ..default() },
                    BorderColor::all(c::COPPER_BORDER_WEAK)));
            });
        });
    }
    for (host, pane) in &inspectors {
        if pane.0 != crate::types::EditorPane::Inspector { continue; }
        commands.entity(host).with_children(|p| {
            // 属性栏只借用同一真实预览宿主；列表重绘、弹框开关和播放回执均不重建相机或骨架。
            p.spawn((PreviewSection, Node { display: Display::None, flex_grow: 1., flex_basis: px(0),
                padding: UiRect::all(px(10)), overflow: Overflow::clip(), ..column() }, BackgroundColor(c::PANEL_BG)))
                .with_children(|p| {
                    p.spawn((PreviewControls, row()));
                    // 固定两行用于当前状态和实际等待原因，文本更新不能改变 3D 画布尺寸。
                    p.spawn((CurrentStatus, Text::default(), font(&h, 11.), TextColor(c::TEXT_MUTED),
                        TextLayout::no_wrap(), Pickable::IGNORE,
                        Node { width: percent(100), height: px(32), flex_shrink: 0., overflow: Overflow::clip(), ..default() }));
                    // 真实模型宿主保持稳定，重绘列表和弹框不能拆掉相机及动画时钟。
                    p.spawn((ControllerPreviewHost, Node { flex_grow: 1., flex_basis: px(0), min_height: px(70), ..column() }));
                });
        });
    }
    if overlays.is_empty() && let Ok(root) = roots.single() {
        // 模态挂到编辑器根，遮罩阻断全局命令及侧栏点透；隐藏后立即释放命中层。
        let overlay = commands.spawn((DialogOverlay, ChildOf(root), GlobalZIndex(890), Visibility::Hidden,
            UiInteraction::default(), FocusPolicy::Pass, Node { display: Display::None, position_type: PositionType::Absolute,
                left: px(0), top: px(0), width: percent(100), height: percent(100), padding: UiRect::all(px(8)),
                align_items: AlignItems::Center, justify_content: JustifyContent::Center, ..default() },
            BackgroundColor(c::DIALOG_BACKDROP))).id();
        let frame = commands.spawn((ChildOf(overlay), DialogFrame, TabGroup::modal(),
            Node { width: px(460), max_width: percent(100), max_height: percent(94), ..feathrise_editor_ui::dialog_panel_node() },
            BackgroundColor(c::DIALOG_BG), BorderColor::all(c::DIALOG_BORDER))).id();
        let header = commands.spawn((ChildOf(frame), feathrise_editor_ui::dialog_header_node(),
            BackgroundColor(c::DIALOG_HEADER_BG), BorderColor::all(c::DIALOG_BORDER))).id();
        let body = commands.spawn((ChildOf(frame), DialogBody, ListScroll, RelativeCursorPosition::default(), ScrollPosition::default(),
            // 正文按窗口剩余空间收缩滚动，标题和操作固定，不使用确认框190px正文上限。
            Node { flex_shrink: 1., row_gap: px(16), overflow: Overflow::scroll_y(), ..feathrise_editor_ui::dialog_body_node() })).id();
        commands.spawn((ChildOf(frame), DialogNotice, Text::default(), font(&h, 11.), TextColor(c::TEXT_VALUE),
            TextLayout::linebreak(LineBreak::AnyCharacter), Pickable::IGNORE,
            Node { display: Display::None, width: percent(100), padding: UiRect::axes(px(12), px(4)), ..default() }));
        let footer = commands.spawn((ChildOf(frame), feathrise_editor_ui::dialog_footer_node(), BorderColor::all(c::DIALOG_BORDER))).id();
        commands.entity(overlay).insert(DialogSlots { header, body, footer });
    }
}

fn clear(commands: &mut Commands, entity: Entity, children: &Query<&Children>) {
    if let Ok(old) = children.get(entity) { for child in old.iter() { commands.entity(child).despawn(); } }
}

pub(super) fn present_preview_toolbar(
    mut commands: Commands, studio: Res<Studio>, locale: Option<Res<EditorLocale>>, server: Res<AssetServer>,
    previews: Query<&Node, With<PreviewSection>>, controls: Query<Entity, With<PreviewControls>>,
    children: Query<&Children>,
    mut toolbar: Local<Option<(Entity, AssetId<ControllerAsset>, bool, bool)>>,
) {
    if !previews.single().is_ok_and(|preview| preview.display == Display::Flex) { return; }
    let Ok(host) = controls.single() else { return; };
    let english = matches!(locale.as_deref(), Some(EditorLocale::English));
    let key = (host, studio.asset.id(), english, studio.playing);
    if *toolbar == Some(key) { return; }
    *toolbar = Some(key);
    let w = Words(english);
    let h = feathrise_editor_core::editor_font(&server, feathrise_editor_core::FONT_PATH);
    clear(&mut commands, host, &children);
    commands.entity(host).with_children(|p| {
        heading(p, &h, w.label("实时预览", "Live preview"));
        p.spawn(Node { width: percent(100), height: px(0), ..default() });
        button(p, &h, w.label("选择模型", "Choose model"), Action::PickModel);
        action_button(p, &h, if studio.playing { w.label("暂停", "Pause") } else { w.label("播放", "Play") }, Action::Playback,
            studio.definition.as_ref().is_some_and(|definition| definition.preview_model.is_some()), None);
        if !studio.playing { button(p, &h, w.label("单步", "Step"), Action::Step); }
        if studio.definition.as_ref().is_some_and(|definition| !definition.parameters.is_empty() || state_conditions(definition).next().is_some()) {
            button(p, &h, w.label("预览输入", "Preview inputs"), Action::PreviewInputs);
        }
        // 保留按钮和占位，等待条件时只改变可用性，避免窄栏换行推挤画布。
        let cancel = action_button(p, &h, w.label("取消请求", "Cancel request"), Action::CancelRequest, false, None);
        p.commands().entity(cancel).insert(CancelPreviewRequest);
    });
}

pub(super) fn present(mut commands: Commands, studio: Res<Studio>, docs: Res<DocumentState>,
    editor: Res<crate::resources::SceneEditorState>, locale: Option<Res<EditorLocale>>, server: Res<AssetServer>,
    sidebar: Res<SceneEditorSidebarState>,
    mut panels: Query<(Entity, &mut Node), (With<Panel>, Without<DialogOverlay>, Without<PreviewSection>)>,
    mut previews: Query<&mut Node, (With<PreviewSection>, Without<Panel>, Without<DialogOverlay>)>,
    states: Query<Entity, With<StateList>>, transitions: Query<Entity, With<TransitionList>>,
    children: Query<&Children>,
    mut dialogs: Query<(Entity, &DialogSlots, &mut Node, &mut Visibility, &mut FocusPolicy, &mut UiInteraction), (With<DialogOverlay>, Without<Panel>, Without<PreviewSection>)>,
    mut painted: Local<Option<(Entity, u64, bool)>>, mut modal_painted: Local<Option<(Entity, String, bool, bool)>>)
{
    let Ok((panel, mut node)) = panels.single_mut() else { return; };
    let visible = editor.open && active(&docs).is_some();
    let display = if visible { Display::Flex } else { Display::None };
    if node.display != display { node.display = display; }
    if let Ok(mut preview) = previews.single_mut() {
        let display = if visible && sidebar.tab_active(EditorSidebarTab::Right(EditorRightSidebarTab::Scene)) {
            Display::Flex
        } else { Display::None };
        if preview.display != display { preview.display = display; }
    }
    let english = matches!(locale.as_deref(), Some(EditorLocale::English));
    let w = Words(english);
    let h = feathrise_editor_core::editor_font(&server, feathrise_editor_core::FONT_PATH);
    let key = (panel, studio.visual_revision, english);
    let redraw = *painted != Some(key);
    if visible && redraw {
        *painted = Some(key);
        if let (Ok(state_list), Ok(rules)) = (states.single(), transitions.single()) {
            for host in [state_list, rules] { clear(&mut commands, host, &children); }
            commands.entity(state_list).with_children(|p| {
                management_actions(p, &h, w, w.label("状态", "States"), [Action::NewState, Action::EditState, Action::DeleteState],
                    studio.definition.is_some(), studio.source_state().is_some());
                if let Some(definition) = &studio.definition {
                    if definition.layers.iter().all(|layer| layer.states.is_empty()) { empty_list(p, &h, w.label("尚未创建状态", "No states yet")); }
                    if definition.layers.iter().flat_map(|layer| &layer.states).nth(1).is_some() {
                        paragraph(p, &h, w.label("点击播放 · Ctrl 点击叠加", "Click to play · Ctrl-click to layer"), c::TEXT_MUTED);
                    }
                    for layer in &definition.layers { for state in &layer.states {
                        p.spawn((RuleRow, Action::State(layer.kind, state.id.clone()), InteractionButton, FocusPolicy::Block,
                            Node { width: percent(100), min_width: px(0), min_height: px(39), flex_shrink: 0., padding: UiRect::axes(px(10), px(8)),
                                border: UiRect::all(px(1)), border_radius: BorderRadius::all(px(3)),
                                justify_content: JustifyContent::SpaceBetween, align_items: AlignItems::Center, column_gap: px(5), ..default() },
                            BackgroundColor(c::SLOT_BG), BorderColor::all(c::COPPER_BORDER_WEAK))).with_children(|p| {
                                p.spawn(Node { flex_grow: 1., flex_basis: px(0), min_width: px(0), ..default() })
                                    .with_children(|p| paragraph(p, &h, &state.name, c::TEXT_PRIMARY));
                                p.spawn((StateStatus(layer.kind, state.id.clone()), Text::default(), font(&h, 11.), TextColor(c::TEXT_MUTED), Pickable::IGNORE,
                                    TextLayout::no_wrap(), Node { flex_shrink: 0., ..default() }));
                            });
                    } }
                }
            });
            commands.entity(rules).with_children(|p| {
                management_actions(p, &h, w, w.label("规则", "Rules"), [Action::NewRule, Action::EditRule, Action::DeleteRule],
                    studio.source_state().is_some(), matches!(studio.selected, Some(Selection::Edge(_))));
                let Some(definition) = studio.definition.as_deref() else { return; };
                let Some(layer) = studio.layer() else { empty_list(p, &h, w.label("选择一个状态后，查看或新建它的规则。", "Select a state to view or create its rules.")); return; };
                let Some(source) = studio.source_state() else { empty_list(p, &h, w.label("选择一个状态后，查看或新建它的规则。", "Select a state to view or create its rules.")); return; };
                let mut outgoing = layer.transitions.iter().filter(|edge| edge.from == source.id).peekable();
                if outgoing.peek().is_none() { empty_list(p, &h, w.label("尚未创建规则\n未配置的切换请求可以直接切换。", "No rules yet.\nUnconfigured requests switch directly.")); }
                else {
                    p.spawn((RouteLabels, route_grid())).with_children(|r| {
                        caption(r, &h, w.label("源状态", "Source"), c::TEXT_MUTED);
                        r.spawn(Node::default());
                        caption(r, &h, w.label("规则", "Rule"), c::TEXT_MUTED);
                        r.spawn(Node::default());
                        caption(r, &h, w.label("目标状态", "Target"), c::TEXT_MUTED);
                    });
                }
                for edge in outgoing {
                    p.spawn((RelationRow(layer.kind, edge.id.clone()), Node { min_height: px(80), ..route_grid() },
                        BackgroundColor(c::PANEL_BG_STRONG), BorderColor::all(c::COPPER_BORDER_WEAK))).with_children(|r| {
                        r.spawn(Node { min_width: px(0), ..default() }).with_children(|p| paragraph(p, &h, &source.name, c::TEXT_PRIMARY));
                        caption(r, &h, "→", c::TEXT_MUTED);
                        r.spawn((RuleRow, Action::Edge(layer.kind, edge.id.clone()), InteractionButton, FocusPolicy::Block,
                            Node { min_width: px(0), padding: UiRect::all(px(10)), row_gap: px(5),
                                border: UiRect::all(px(1)), border_radius: BorderRadius::all(px(3)), ..column() },
                            BackgroundColor(c::SLOT_BG), BorderColor::all(c::COPPER_BORDER_WEAK))).with_children(|p| {
                                let summary = rule_summary(w, edge, definition);
                                let (conditions, method) = summary.split_once('\n').unwrap_or((&summary, ""));
                                paragraph(p, &h, conditions, c::TEXT_PRIMARY);
                                p.spawn((Text::new(method), font(&h, 11.), TextColor(c::TEXT_MUTED), Pickable::IGNORE,
                                    TextLayout::linebreak(LineBreak::AnyCharacter), Node { width: percent(100), min_width: px(0), ..default() }));
                            });
                        caption(r, &h, "→", c::TEXT_MUTED);
                        r.spawn(Node { align_items: AlignItems::Start, row_gap: px(3), ..column() }).with_children(|p| {
                            for id in &edge.targets {
                                if let Some(target) = layer.states.iter().find(|state| &state.id == id) {
                                    paragraph(p, &h, &target.name, c::TEXT_PRIMARY);
                                }
                            }
                            link_button(p, &h, if edge.targets.is_empty() { w.label("选择目标", "Choose targets") } else { w.label("更换目标", "Change targets") }, Action::Target(layer.kind, edge.id.clone()));
                        });
                    });
                }
            });
        }
    }
    if let Ok((overlay, slots, mut node, mut visibility, mut focus, mut interaction)) = dialogs.single_mut() {
        let shown = visible && studio.dialog.is_some() && studio.clip_target.is_none() && studio.model_picker.is_none();
        let display = if shown { Display::Flex } else { Display::None };
        if node.display != display { node.display = display; }
        visibility.set_if_neq(if shown { Visibility::Inherited } else { Visibility::Hidden });
        focus.set_if_neq(if shown { FocusPolicy::Block } else { FocusPolicy::Pass });
        if !shown { interaction.set_if_neq(UiInteraction::None); }
        if studio.dialog.is_none() { *modal_painted = None; }
        if shown && (redraw || modal_painted.is_none()) && let Some(dialog) = &studio.dialog {
            let key = (overlay, dialog_signature(dialog), english, studio.job.is_some());
            if modal_painted.as_ref() != Some(&key) {
                if modal_painted.as_ref().is_none_or(|old| old.0 != overlay || old.1.split(':').next() != key.1.split(':').next()) {
                    commands.entity(slots.body).insert(ScrollPosition::default());
                }
                *modal_painted = Some(key);
                for host in [slots.header, slots.body, slots.footer] { clear(&mut commands, host, &children); }
                commands.entity(slots.header).with_children(|p| heading(p, &h, dialog_title(w, dialog)));
                commands.entity(slots.body).with_children(|p| render_dialog(p, &h, w, dialog, &studio));
                commands.entity(slots.footer).with_children(|p| {
                    action_button(p, &h, w.label("取消", "Cancel"), Action::Cancel, studio.job.is_none(), None);
                    action_button(p, &h, w.label("确定", "OK"), Action::Confirm, studio.job.is_none(), None);
                });
            }
        }
    }
}

// 文本框自身保留正在输入的文本；播放器回执不重建模态草稿节点。
fn dialog_signature(dialog: &Dialog) -> String {
    match dialog {
        Dialog::State(draft) => format!("state:{}:{:?}:{}:{}:{:?}", draft.id, draft.kind, draft.looping, draft.initial, draft.clip),
        Dialog::Rule(draft) => {
            let conditions: Vec<_> = draft.conditions.iter().map(|condition| match condition {
                Condition::State { layer, state, active } => format!("{layer:?}:{state}:{active}"),
                Condition::Parameter { parameter, test: ConditionTest::Bool(value) } => format!("{parameter}:{value}"),
                Condition::Parameter { parameter, test } => format!("{parameter}:{:?}", std::mem::discriminant(test)),
            }).collect();
            format!("rule:{}:{}:{}:{:?}:{conditions:?}", draft.id, draft.blend, draft.exit_on_finish, draft.choosing_condition)
        }
        Dialog::Target(draft) => format!("target:{}:{:?}", draft.edge, draft.targets),
        Dialog::Inputs(draft) => {
            let mut activities: Vec<_> = draft.activities.iter().map(|(key, value)| format!("{key:?}:{value}")).collect();
            let mut values: Vec<_> = draft.values.iter().map(|(id, value)| match value {
                Value::Bool(value) => format!("{id}:{value}"), _ => format!("{id}:{:?}", std::mem::discriminant(value)),
            }).collect();
            activities.sort_unstable(); values.sort_unstable(); format!("inputs:{activities:?}:{values:?}:{:?}", draft.trigger)
        }
    }
}

fn dialog_title(w: Words, dialog: &Dialog) -> &'static str {
    match dialog {
        Dialog::State(draft) if draft.existing => w.label("编辑状态", "Edit state"),
        Dialog::State(_) => w.label("新建状态", "New state"),
        Dialog::Rule(draft) if draft.existing => w.label("编辑规则", "Edit rule"),
        Dialog::Rule(_) => w.label("新建规则", "New rule"),
        Dialog::Target(_) => w.label("选择目标", "Choose targets"),
        Dialog::Inputs(_) => w.label("预览输入", "Preview inputs"),
    }
}

fn state_name(definition: &feathrise_scene::character_animation::ControllerDefinition, kind: LayerKind, id: &str) -> String {
    definition.layers.iter().find(|layer| layer.kind == kind).and_then(|layer| layer.states.iter().find(|state| state.id == id))
        .map_or_else(|| id.to_owned(), |state| state.name.clone())
}

fn condition_label(w: Words, condition: &Condition, definition: &feathrise_scene::character_animation::ControllerDefinition) -> String {
    match condition {
        Condition::State { layer, state, active } => format!("{}＝{}", state_name(definition, *layer, state), if *active { w.label("是", "Yes") } else { w.label("否", "No") }),
        Condition::Parameter { parameter, test } => {
            let name = definition.parameters.iter().find(|value| value.id == *parameter).map_or(parameter.as_str(), |value| value.name.as_str());
            match test {
                ConditionTest::Bool(value) => format!("{name}＝{}", if *value { w.label("是", "Yes") } else { w.label("否", "No") }),
                ConditionTest::Greater(value) => format!("{name} > {value}"), ConditionTest::Less(value) => format!("{name} < {value}"),
                ConditionTest::Triggered => format!("{name} {}", w.label("已触发", "triggered")),
            }
        }
    }
}

fn rule_summary(w: Words, edge: &Transition, definition: &feathrise_scene::character_animation::ControllerDefinition) -> String {
    let conditions = if edge.conditions.is_empty() { w.label("无条件", "No conditions").into() }
        else { edge.conditions.iter().map(|value| condition_label(w, value, definition)).collect::<Vec<_>>().join(w.label("，", ", ")) };
    let method = if edge.blend_seconds == 0. { w.label("直接切换", "Instant").into() }
        else { format!("{} {} {}", w.label("混合", "Blend"), edge.blend_seconds, w.label("秒", "s")) };
    format!("{conditions}\n{method}{}", if edge.exit_on_finish { w.label(" · 播完后", " · after end") } else { "" })
}

fn render_dialog(parent: &mut ChildSpawnerCommands, h: &Handle<Font>, w: Words, dialog: &Dialog, studio: &Studio) {
    let Some(definition) = studio.definition.as_deref() else { return; };
    match dialog {
        Dialog::State(draft) => {
            field(parent, h, w.label("名称", "Name"), Field::Name, &draft.name);
            parent.spawn(column()).with_children(|p| {
                caption(p, h, w.label("动画片段", "Animation"), c::TEXT_MUTED);
                p.spawn(Node { flex_wrap: FlexWrap::NoWrap, ..row() }).with_children(|p| {
                    p.spawn(Node { flex_grow: 1., flex_basis: px(0), min_width: px(0), ..default() }).with_children(|p| {
                        paragraph(p, h, draft.clip.as_ref().map(|clip| format!("{} · {}", clip.path, clip.name))
                            .unwrap_or_else(|| w.label("未选择", "Not selected").into()), c::TEXT_PRIMARY);
                    });
                    button(p, h, w.label("选择动画", "Choose animation"), Action::Clip);
                    if draft.clip.is_some() { link_button(p, h, w.label("移除", "Clear"), Action::ClearClip); }
                });
            });
            toggle(parent, h, w, w.label("循环播放", "Loop"), draft.looping, Action::ToggleLoop);
            toggle(parent, h, w, w.label("作为入口状态", "Initial state"), draft.initial, Action::ToggleInitial);
        }
        Dialog::Rule(draft) => {
            paragraph(parent, h, format!("{}：{}", w.label("源状态", "Source"), state_name(definition, draft.kind, &draft.from)), c::TEXT_MUTED);
            parent.spawn(column()).with_children(|p| {
                p.spawn(row()).with_children(|p| {
                    heading(p, h, w.label("条件", "Conditions"));
                    caption(p, h, w.label("全部满足", "All required"), c::TEXT_MUTED);
                    p.spawn(Node { flex_grow: 1., ..default() });
                    button(p, h, w.label("添加条件", "Add condition"), Action::AddCondition);
                });
                if draft.conditions.is_empty() { paragraph(p, h, w.label("无条件，收到请求即可切换。", "No conditions; switch when requested."), c::TEXT_MUTED); }
                for (index, condition) in draft.conditions.iter().enumerate() {
                    p.spawn(Node { flex_wrap: FlexWrap::NoWrap, ..row() }).with_children(|p| {
                    match condition {
                        Condition::State { layer, state, active } => {
                            let mut style = feathrise_editor_ui::dialog_button_style(false);
                            style.node.flex_grow = 1.;
                            style.node.min_width = px(0);
                            style.node.justify_content = JustifyContent::Start;
                            styled_action(p, h, if state.is_empty() { w.label("选择状态", "Choose state").into() } else { state_name(definition, *layer, state) }, Action::ChooseCondition(index), true, style);
                            button(p, h, if *active { w.label("是", "Yes") } else { w.label("否", "No") }, Action::ConditionTest(index));
                        }
                        Condition::Parameter { test, .. } => {
                            button(p, h, condition_label(w, condition, definition), Action::ConditionTest(index));
                            if let ConditionTest::Greater(value) | ConditionTest::Less(value) = test {
                                field(p, h, w.label("阈值", "Threshold"), Field::Threshold(index), &value.to_string());
                            }
                        }
                    }
                    link_button(p, h, w.label("删除", "Delete"), Action::RemoveCondition(index));
                });
                if draft.choosing_condition == Some(index) {
                    p.spawn(column()).with_children(|p| {
                        for layer in &definition.layers { for state in &layer.states {
                            choice_button(p, h, &state.name, Action::ConditionState(index, layer.kind, state.id.clone()),
                                matches!(condition, Condition::State { layer: kind, state: id, .. } if *kind == layer.kind && *id == state.id));
                        } }
                    });
                }
                }
            });
            parent.spawn((Node { height: px(1), flex_shrink: 0., width: percent(100), ..default() }, BackgroundColor(c::COPPER_BORDER_WEAK)));
            parent.spawn(Node { column_gap: px(16), align_items: AlignItems::Start, ..row() }).with_children(|p| {
                p.spawn(Node { flex_grow: 1., flex_basis: px(0), ..column() }).with_children(|p| {
                    caption(p, h, w.label("切换方式", "Transition"), c::TEXT_MUTED);
                    p.spawn(Node { flex_wrap: FlexWrap::NoWrap, ..row() }).with_children(|p| {
                        choice_button(p, h, w.label("直接切换", "Instant"), Action::Blend(false), !draft.blend);
                        choice_button(p, h, w.label("混合", "Blend"), Action::Blend(true), draft.blend);
                    });
                });
                if draft.blend {
                    p.spawn(Node { width: px(120), ..column() }).with_children(|p| {
                        field(p, h, w.label("时长（秒）", "Duration (s)"), Field::Seconds, &draft.seconds);
                    });
                }
            });
            toggle(parent, h, w, w.label("等待当前动画播完", "Wait for current animation to end"), draft.exit_on_finish, Action::AfterEnd);
        }
        Dialog::Target(draft) => {
            let Some(layer) = definition.layers.iter().find(|layer| layer.kind == draft.kind) else { return; };
            let Some(edge) = layer.transitions.iter().find(|edge| edge.id == draft.edge) else { return; };
            if layer.states.len() <= 1 {
                paragraph(parent, h, w.label("没有其他状态可选。", "No other states are available."), c::TEXT_MUTED);
                return;
            }
            paragraph(parent, h, w.label("可多选。自动切换时使用最先勾选的目标。",
                "Select multiple states. Automatic transitions use the first selection."), c::TEXT_MUTED);
            parent.spawn(row()).with_children(|p| {
                // 按钮按单行文字度量，候选之间换行，避免中文被布局压成逐字竖排。
                for state in layer.states.iter().filter(|state| state.id != edge.from) {
                    let mut style = feathrise_editor_ui::dialog_button_style(draft.targets.contains(&state.id));
                    style.node.min_width = px(0);
                    style.node.justify_content = JustifyContent::Start;
                    style.node.overflow = Overflow::clip();
                    styled_action(p, h, &state.name, Action::TargetChoice(state.id.clone()), true, style);
                }
            });
        }
        Dialog::Inputs(draft) => {
            let activities: HashSet<_> = state_conditions(definition).collect();
            for layer in &definition.layers { for state in layer.states.iter().filter(|state| activities.contains(&(layer.kind, state.id.as_str()))) {
                parent.spawn(row()).with_children(|p| {
                    caption(p, h, &state.name, c::TEXT_MUTED);
                    p.spawn(Node { flex_grow: 1., ..default() });
                    let value = match draft.activities.get(&(layer.kind, state.id.clone())) { Some(true) => w.label("是", "Yes"), Some(false) => w.label("否", "No"), None => w.label("未提供", "Unset") };
                    button(p, h, value, Action::InputActivity(layer.kind, state.id.clone()));
                });
            } }
            for parameter in &definition.parameters {
                parent.spawn(row()).with_children(|p| {
                    caption(p, h, &parameter.name, c::TEXT_MUTED);
                    p.spawn(Node { flex_grow: 1., ..default() });
                    match draft.values.get(&parameter.id).unwrap_or(&parameter.default) {
                        Value::Bool(value) => button(p, h, if *value { w.label("是", "Yes") } else { w.label("否", "No") }, Action::InputBool(parameter.id.clone())),
                        Value::Float(value) => {
                            field(p, h, w.label("数值", "Value"), Field::TestValue(parameter.id.clone()), &value.to_string());
                            button(p, h, w.label("设值", "Set"), Action::InputFloat(parameter.id.clone()));
                        }
                        Value::Trigger => button(p, h, if draft.trigger.as_deref() == Some(parameter.id.as_str()) { w.label("已选择触发", "Trigger selected") } else { w.label("触发", "Trigger") }, Action::InputTrigger(parameter.id.clone())),
                    }
                });
            }
        }
    }
}

#[derive(Default)]
pub(super) struct FeedbackKey {
    revision: u64, playback_revision: u64, english: bool, state: Option<String>, edge: Option<String>, waiting_target: Option<String>,
    waiting_reason: Option<String>, playing: bool, percent: u8, adopted: bool, layer: Option<LayerKind>,
}

pub(super) fn feedback(mut commands: Commands, studio: Res<Studio>, docs: Res<DocumentState>, locale: Option<Res<EditorLocale>>,
    preview: Res<super::preview::ControllerPreviewRequest>, assets: Res<Assets<ControllerAsset>>,
    statuses: Query<&ControllerStatus>,
    cancel: Query<(Entity, Has<InteractionDisabled>), With<CancelPreviewRequest>>,
    mut rows: Query<(&Action, &mut BackgroundColor, &mut BorderColor), (With<RuleRow>, Without<RelationRow>)>,
    mut relations: Query<(&RelationRow, &mut BackgroundColor, &mut BorderColor), Without<RuleRow>>,
    mut notice: Query<&mut Text, (With<Notice>, Without<CurrentStatus>, Without<DialogNotice>, Without<StateStatus>)>,
    mut current_status: Query<&mut Text, (With<CurrentStatus>, Without<Notice>, Without<DialogNotice>, Without<StateStatus>)>,
    mut dialog_notice: Query<(&mut Text, &mut Node), (With<DialogNotice>, Without<Notice>, Without<CurrentStatus>, Without<StateStatus>)>,
    mut badges: Query<(&StateStatus, &mut Text), (Without<Notice>, Without<CurrentStatus>, Without<DialogNotice>)>,
    mut painted: Local<Option<FeedbackKey>>)
{
    if active(&docs).is_none() { *painted = None; return; }
    let status = preview.rig.and_then(|root| statuses.get(root).ok());
    let current = status.and_then(|status| preview.adopted_layer(&studio, status, &assets));
    let adopted = current.is_some();
    let english = matches!(locale.as_deref(), Some(EditorLocale::English));
    let w = Words(english);
    let state = current.map(|layer| layer.state.as_str());
    let edge = current.and_then(|layer| layer.transition.as_deref());
    let requested = studio.rule_target.as_deref();
    // 直接切换会先记录目标，再收到播放器回执。只有暂停或确实受阻时才显示等待并允许取消。
    let waiting = requested.filter(|target| adopted && state != Some(*target)).and_then(|target| {
        let reason = if studio.playing {
            status.filter(|status| status.requested_state.as_deref() == Some(target))
                .and_then(|status| status.request_blocker.as_deref())
        } else {
            Some(w.label("请播放或单步继续", "Play or step to continue"))
        };
        reason.map(|reason| (target, reason))
    });
    let (waiting_target, waiting_reason) = waiting.unzip();
    if let Ok((button, disabled)) = cancel.single() && disabled == waiting.is_some() {
        if disabled {
            commands.entity(button).remove::<InteractionDisabled>();
        } else {
            commands.entity(button).insert(InteractionDisabled);
        }
    }
    let percent = current.map_or(100, |layer| (layer.blend_progress.clamp(0., 1.) * 100.).floor() as u8);
    let changed = painted.as_ref().is_none_or(|key| key.revision != studio.visual_revision
        || key.playback_revision != studio.playback_revision || key.english != english
        || key.state.as_deref() != state || key.edge.as_deref() != edge || key.waiting_target.as_deref() != waiting_target
        || key.waiting_reason.as_deref() != waiting_reason || key.playing != studio.playing || key.percent != percent || key.adopted != adopted
        || key.layer != Some(studio.preview_layer));
    if changed {
        *painted = Some(FeedbackKey { revision: studio.visual_revision, playback_revision: studio.playback_revision, english, state: state.map(str::to_owned),
            edge: edge.map(str::to_owned), waiting_target: waiting_target.map(str::to_owned), waiting_reason: waiting_reason.map(str::to_owned),
            playing: studio.playing, percent, adopted, layer: Some(studio.preview_layer) });
        for (action, mut background, mut border) in &mut rows {
            let (selected, live) = match action {
                Action::State(kind, id) => {
                    let overlay = studio.preview_overlays.iter().any(|(layer, state)| layer == kind && state == id);
                    (overlay || studio.layer == *kind && studio.source.as_deref() == Some(id),
                        overlay || adopted && *kind == studio.preview_layer && state == Some(id.as_str()))
                }
                Action::Edge(kind, id) => (false,
                    *kind == studio.preview_layer && percent < 100 && edge == Some(id.as_str())),
                _ => continue,
            };
            background.set_if_neq(BackgroundColor(if selected { c::TAB_ACTIVE_BG } else { c::SLOT_BG }));
            border.set_if_neq(BorderColor::all(if live { c::COPPER_BORDER } else { c::COPPER_BORDER_WEAK }));
        }
        for (row, mut background, mut border) in &mut relations {
            let selected = studio.layer == row.0 && matches!(studio.selected.as_ref(), Some(Selection::Edge(id)) if *id == row.1);
            let live = row.0 == studio.preview_layer && percent < 100 && edge == Some(row.1.as_str());
            background.set_if_neq(BackgroundColor(if selected { c::TAB_ACTIVE_BG } else { c::PANEL_BG_STRONG }));
            border.set_if_neq(BorderColor::all(if live { c::COPPER_BORDER } else { c::COPPER_BORDER_WEAK }));
        }
        if let Some(definition) = studio.definition.as_deref() {
            for (badge, mut text) in &mut badges {
                let layer = current.filter(|layer| layer.kind == badge.0);
                let mut words = Vec::new();
                if definition.layers.iter().any(|layer| layer.kind == badge.0 && layer.initial == badge.1) { words.push(w.label("入口", "Entry")); }
                if layer.is_some_and(|layer| layer.state == badge.1) {
                    let has_clip = definition.layers.iter().find(|layer| layer.kind == badge.0)
                        .and_then(|layer| layer.states.iter().find(|state| state.id == badge.1)).is_some_and(|state| state.clip.is_some());
                    words.push(if !has_clip { w.label("未绑定动画", "No animation") } else if percent < 100 { w.label("切换中", "Blending") }
                        else if studio.playing { w.label("播放中", "Playing") } else { w.label("已暂停", "Paused") });
                } else if studio.preview_layer == badge.0 && waiting_target == Some(badge.1.as_str()) { words.push(w.label("等待中", "Waiting")); }
                if studio.preview_overlays.iter().any(|(kind, state)| *kind == badge.0 && *state == badge.1) {
                    words.push(w.label("叠加", "Layered"));
                }
                text.set_if_neq(Text::new(words.join(" · ")));
            }
            let mut label = if definition.preview_model.is_none() { w.label("选择模型后，点击状态即可实时预览。", "Choose a model, then click a state to preview.").into() }
                else if !adopted { w.label("正在准备本次状态机预览。", "Preparing the current state machine.").into() }
                else if let Some(id) = state.filter(|id| !id.is_empty()) {
                    let name = state_name(definition, studio.preview_layer, id);
                    let paused = if studio.playing { "" } else { w.label(" · 已暂停", " · paused") };
                    if percent < 100 {
                        let source = edge.and_then(|id| definition.layers.iter().find(|layer| layer.kind == studio.preview_layer)
                            .and_then(|layer| layer.transitions.iter().find(|edge| edge.id == id)))
                            .map(|edge| state_name(definition, studio.preview_layer, &edge.from)).unwrap_or_default();
                        format!("{}：{source} → {name} · {} {percent}%{paused}", w.label("当前", "Current"), w.label("混合", "Blend"))
                    } else { format!("{}：{name}{paused}", w.label("当前", "Current")) }
                } else { w.label("点击状态开始预览。", "Click a state to begin preview.").into() };
            if let Some((target, reason)) = waiting {
                let name = state_name(definition, studio.preview_layer, target);
                label.push_str(&format!(" · {}：{name}\n{reason}", w.label("等待", "Waiting")));
            }
            if let Ok(mut text) = current_status.single_mut() { text.set_if_neq(Text::new(label)); }
        }
    }
    let message = if !studio.notice.is_empty() { studio.notice.as_str() }
        else if studio.job.is_some() { w.label("正在准备控制器…", "Preparing controller…") }
        else if let Some(error) = status.and_then(|status| status.error.as_deref()) { error }
        else if let Some(message) = preview.notice.as_deref() { message }
        else { docs.current().map_or("", |doc| doc.status.as_str()) };
    if let Ok(mut text) = notice.single_mut() { if text.0 != message { text.0 = message.to_owned(); } }
    let dialog_message = if studio.dialog.is_some() { studio.notice.as_str() } else { "" };
    if let Ok((mut text, mut node)) = dialog_notice.single_mut() {
        text.set_if_neq(Text::new(dialog_message));
        node.display = if dialog_message.is_empty() { Display::None } else { Display::Flex };
    }
}
