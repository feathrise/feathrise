//! 状态和规则只在主界面选择；新建、编辑使用草稿弹框，预览沿用真实资产相机。

mod input;
mod groups;
mod graph_canvas;
pub(super) use graph_canvas::graph_pointer;
pub(super) use input::{input, new_id, picks, preview_controls};
#[cfg(feature = "validation")]
pub(super) use graph_canvas::GraphPort;

pub(super) use super::components::*;
pub(super) use feathrise_editor_documents_model::session::animation_controller::ControllerPreviewHost;
use super::{Dialog, Selection, Studio, RuleKind, RowPlayback, TransitionFilter, MixFilter, owns_active_document, state_conditions};
use feathrise_editor_documents_model::{components::DocumentCenterHost, session::{DocumentContext, DocumentState}};
use feathrise_editor_scene_model::{
    sidebars::{EditorRightSidebarTab, EditorSidebarTab, SceneEditorSidebarState},
    workbench::{EditorPane, SceneEditorPane, SceneEditorRoot},
};
use bevy::{input_focus::tab_navigation::TabGroup, prelude::*, text::{EditableText, LineBreak}, ui::{FocusPolicy, InteractionDisabled, RelativeCursorPosition}};
use feathrise_editor_ui::{ButtonColors, InteractionButton, TextButtonStyle, UiInteraction, colors as c, localization::EditorLocale};
use feathrise_character::character_animation::{Condition, ConditionTest, ControllerAsset, ControllerStatus, LayerKind, LayerStatus, Mask, GroupMask, GroupBlend, Transition, Value};
use std::collections::HashSet;

#[derive(Clone, Copy)]
struct Words(bool);
impl Words {
    fn label(self, chinese: &'static str, english: &'static str) -> &'static str {
        if self.0 { english } else { chinese }
    }
}

pub(super) const PLAY_ICON_COLOR: Color = Color::srgb(0.33, 0.75, 0.48);
pub(super) const STOP_ICON_COLOR: Color = Color::srgb(0.93, 0.32, 0.32);
impl RowPlayback {
    fn icon(self) -> &'static str {
        match self { Self::Play => "▶", Self::Stop => "■" }
    }
    fn color(self) -> Color {
        match self { Self::Play => PLAY_ICON_COLOR, Self::Stop => STOP_ICON_COLOR }
    }
    fn name(self, w: Words) -> &'static str {
        match self {
            Self::Play => w.label("播放", "Play"),
            Self::Stop => w.label("停止", "Stop"),
        }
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
        Node { width: percent(100), min_width: px(0), flex_shrink: 0., ..default() }));
}

fn mask_label(w: Words, mask: Mask) -> &'static str {
    match mask {
        Mask::FullBody => w.label("全身覆盖", "Full-body override"),
        Mask::UpperBody => w.label("上半身覆盖", "Upper-body override"),
        Mask::LowerBody => w.label("下半身覆盖", "Lower-body override"),
        Mask::FullBodyBlend { .. } => w.label("全身加权混合", "Weighted full-body blend"),
        Mask::UpperBodyBlend { .. } => w.label("上半身加权混合", "Weighted upper-body blend"),
        Mask::LowerBodyBlend { .. } => w.label("下半身加权混合", "Weighted lower-body blend"),
    }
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

fn playback_button(parent: &mut ChildSpawnerCommands, h: &Handle<Font>, w: Words,
    action: Action, playback: RowPlayback, enabled: bool) -> Entity
{
    let mut style = feathrise_editor_ui::dialog_compact_button_style(false);
    // 图标颜色表示点击后的操作，透明命中区不绘制外框或悬停底色。
    style.node = Node { width: px(30), min_width: px(30), height: px(28), flex_shrink: 0.,
        justify_content: JustifyContent::Center, align_items: AlignItems::Center, ..default() };
    style.colors = ButtonColors::new(Color::NONE, Color::NONE, Color::NONE);
    style.border_color = None;
    style.text_color = playback.color();
    let button = styled_action(parent, h, playback.icon(), action, enabled, style);
    parent.commands().entity(button).insert((Name::new(playback.name(w)), feathrise_editor_ui::EditorNoButtonBackground));
    button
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
    // 表单保留标签及输入框的实际高度；空间不足交给正文滚动，不能压扁控件。
    parent.spawn(Node { flex_shrink: 0., ..column() }).with_children(|p| {
        caption(p, h, label, c::TEXT_MUTED);
        let mut input = EditableText { allow_newlines: false, ..default() };
        feathrise_editor_ui::replace_single_line_value(&mut input, value, None);
        p.spawn((kind, feathrise_editor_core::EditorTextInput, bevy::input_focus::tab_navigation::TabIndex(0),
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
    inspectors: Query<(Entity, &SceneEditorPane), Added<SceneEditorPane>>)
{
    let h = feathrise_editor_core::editor_font(&server, feathrise_editor_core::FONT_PATH);
    for host in &hosts {
        commands.entity(host).with_children(|parent| {
            parent.spawn((Panel, Node { display: Display::None, height: percent(100), row_gap: px(0),
                overflow: Overflow::clip(), ..column() }, BackgroundColor(c::PANEL_BG_STRONG))).with_children(|p| {
                // 参考稿的两块作者面板共用顶线；固定状态栏和轻分隔让关系区保持完整层级。
                p.spawn((AuthorWorkspace, Node { flex_grow: 1., flex_basis: px(0), min_height: px(170), width: percent(100), ..default() })).with_children(|p| {
                    // 两栏都只让正文接收滚轮，操作栏留在同级的固定节点上。
                    p.spawn((Node { width: px(240), max_width: percent(40), flex_shrink: 0., padding: UiRect::all(px(16)),
                        border: UiRect::right(px(1)), row_gap: px(5), ..column() },
                        BackgroundColor(c::PANEL_BG_STRONG), BorderColor::all(c::COPPER_BORDER_WEAK))).with_children(|p| {
                        p.spawn((AuthorToolbar::States, Node { flex_shrink: 0., ..column() }));
                        p.spawn((StateList, ListScroll, RelativeCursorPosition::default(), ScrollPosition::default(),
                            feathrise_editor_ui::EditorScrollArea,
                            Node { flex_grow: 1., flex_basis: px(0), row_gap: px(5), overflow: Overflow::scroll_y(), ..column() }));
                    });
                    p.spawn(Node { flex_grow: 1., flex_basis: px(0), padding: UiRect::all(px(16)), row_gap: px(8), ..column() })
                        .with_children(|p| {
                            p.spawn((AuthorToolbar::Rules, Node { flex_shrink: 0., ..column() }));
                            p.spawn((TransitionList, ListScroll, RelativeCursorPosition::default(), ScrollPosition::default(),
                                feathrise_editor_ui::EditorScrollArea,
                                Node { flex_grow: 1., flex_basis: px(0), row_gap: px(8), overflow: Overflow::scroll_y(), ..column() }));
                        });
                });
                p.spawn((Notice, Text::default(), font(&h, 11.), TextColor(c::TEXT_MUTED), Pickable::IGNORE,
                    Node { padding: UiRect::axes(px(16), px(8)), border: UiRect::top(px(1)), flex_shrink: 0., ..default() },
                    BorderColor::all(c::COPPER_BORDER_WEAK)));
            });
        });
    }
    for (host, pane) in &inspectors {
        if pane.0 != EditorPane::Inspector { continue; }
        commands.entity(host).with_children(|p| {
            // 属性栏只借用同一真实预览宿主；列表重绘、弹框开关和播放回执均不重建相机或骨架。
            p.spawn((PreviewSection, Node { display: Display::None, flex_grow: 1., flex_basis: px(0),
                padding: UiRect::all(px(10)), overflow: Overflow::clip(), ..column() }, BackgroundColor(c::PANEL_BG)))
                .with_children(|p| {
                    p.spawn((PreviewControls, row()));
                    // 多方向联播可能列出整圈动作。两块回执共用定高滚动区，长名称可换行且不挤动画布。
                    for (rules, height, color) in [(false, 56., c::TEXT_MUTED), (true, 72., c::TEXT_PRIMARY)] {
                        p.spawn((ListScroll, RelativeCursorPosition::default(), ScrollPosition::default(),
                            feathrise_editor_ui::EditorScrollArea,
                            Node { height: px(height), flex_shrink: 0., overflow: Overflow::scroll_y(), ..column() }))
                            .with_children(|p| {
                                let mut text = p.spawn((Text::default(), font(&h, 11.), TextColor(color), Pickable::IGNORE,
                                    TextLayout::linebreak(LineBreak::WordOrCharacter),
                                    Node { width: percent(100), min_width: px(0), min_height: px(height), flex_shrink: 0., ..default() }));
                                if rules { text.insert(ActiveRules); } else { text.insert(CurrentStatus); }
                            });
                    }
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
            feathrise_editor_ui::EditorScrollArea,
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
        playback_button(p, &h, w, Action::Playback, if studio.playing { RowPlayback::Stop } else { RowPlayback::Play },
            studio.definition.as_ref().is_some_and(|definition| definition.preview_model.is_some()));
        // 单步始终占据相同位置，避免播放切换时工具栏换行挤动预览画布。
        action_button(p, &h, w.label("单步", "Step"), Action::Step, !studio.playing, None);
        if studio.definition.as_ref().is_some_and(|definition| !definition.parameters.is_empty() || state_conditions(definition).next().is_some()) {
            button(p, &h, w.label("预览输入", "Preview inputs"), Action::PreviewInputs);
        }
        // 保留按钮和占位，等待条件时只改变可用性，避免窄栏换行推挤画布。
        let cancel = action_button(p, &h, w.label("取消请求", "Cancel request"), Action::CancelRequest, false, None);
        p.commands().entity(cancel).insert(CancelPreviewRequest);
    });
}

pub(super) fn present(mut commands: Commands, studio: Res<Studio>, docs: Res<DocumentState>,
    editor: Res<DocumentContext>, locale: Option<Res<EditorLocale>>, server: Res<AssetServer>,
    sidebar: Res<SceneEditorSidebarState>,
    mut panels: Query<(Entity, &mut Node), (With<Panel>, Without<DialogOverlay>, Without<PreviewSection>)>,
    mut previews: Query<&mut Node, (With<PreviewSection>, Without<Panel>, Without<DialogOverlay>)>,
    states: Query<Entity, With<StateList>>, transitions: Query<Entity, With<TransitionList>>,
    toolbars: Query<(Entity, &AuthorToolbar)>,
    children: Query<&Children>,
    mut dialogs: Query<(Entity, &DialogSlots, &mut Node, &mut Visibility, &mut FocusPolicy, &mut UiInteraction), (With<DialogOverlay>, Without<Panel>, Without<PreviewSection>)>,
    mut painted: Local<Option<(Entity, u64, bool)>>, mut modal_painted: Local<Option<(Entity, String, bool, bool, u64)>>)
{
    let Ok((panel, mut node)) = panels.single_mut() else { return; };
    let visible = editor.open && owns_active_document(&docs);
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
        for (host, toolbar) in &toolbars {
            clear(&mut commands, host, &children);
            commands.entity(host).with_children(|p| match toolbar {
                AuthorToolbar::States => {
                    management_actions(p, &h, w, w.label("状态", "States"),
                        [Action::NewState, Action::EditState, Action::DeleteState], studio.definition.is_some(), studio.author_state().is_some());
                    action_button(p, &h, w.label("新建混合规则", "Create mixing rule"), Action::AddToGroup,
                        !studio.selected_states.is_empty(), None);
                }
                AuthorToolbar::Rules => {
                    p.spawn(row()).with_children(|p| {
                        choice_button(p, &h, w.label("切换规则", "Transitions"), Action::RuleKind(RuleKind::Transition), studio.rule_kind == RuleKind::Transition);
                        choice_button(p, &h, w.label("混合规则", "Mixing rules"), Action::RuleKind(RuleKind::Mixing), studio.rule_kind == RuleKind::Mixing);
                    });
                    let mixing = studio.rule_kind == RuleKind::Mixing;
                    // 筛选与管理操作同在固定栏，正文滚动时始终可切换。
                    p.spawn(row()).with_children(|p| {
                        if mixing {
                            for (label, filter) in [(w.label("全部", "All"), MixFilter::All), (w.label("包含当前", "Contains current"), MixFilter::Contains)] {
                                choice_button(p, &h, label, Action::MixFilter(filter), studio.mix_filter == filter);
                            }
                        } else {
                            for (label, filter) in [(w.label("全部", "All"), TransitionFilter::All),
                                (w.label("源状态＝当前", "Source = current"), TransitionFilter::Source),
                                (w.label("目标状态＝当前", "Target = current"), TransitionFilter::Target)] {
                                choice_button(p, &h, label, Action::TransitionFilter(filter), studio.transition_filter == filter);
                            }
                        }
                    });
                    if let Some((kind, id)) = &studio.filter_state && let Some(definition) = studio.definition.as_deref() {
                        caption(p, &h, format!("{}：{}", w.label("当前", "Current"), state_name(definition, *kind, id)), c::TEXT_MUTED);
                    }
                    let mix = studio.selected_mix().filter(|(_, rule)| studio.mix_visible(rule));
                    let selected = if mixing { mix.is_some() } else { studio.definition.as_ref().is_some_and(|doc| {
                        doc.layers.iter().filter(|layer| layer.kind == studio.layer).flat_map(|layer| &layer.transitions)
                            .any(|rule| studio.transition_visible(studio.layer, rule) && matches!(&studio.selected, Some(Selection::Edge(id)) if *id == rule.id))
                    }) };
                    management_actions(p, &h, w, w.label("规则", "Rules"),
                        [Action::NewRule, Action::EditRule, Action::DeleteRule], if mixing { !studio.selected_states.is_empty() } else { studio.author_state().is_some() }, selected);
                    if mixing {
                        let index = mix.map(|(index, _)| index);
                        p.spawn(row()).with_children(|p| {
                            action_button(p, &h, w.label("上移", "Move up"), Action::MoveMix(true), index.is_some_and(|index| index > 0), None);
                            action_button(p, &h, w.label("下移", "Move down"), Action::MoveMix(false), index.is_some_and(|index| studio.definition.as_ref().is_some_and(|doc| index + 1 < doc.groups.len())), None);
                            if mix.is_some_and(|(_, rule)| studio.definition.as_ref().is_some_and(|doc| doc.can_play_members(rule))) {
                                button(p, &h, w.label("联播成员", "Play members"), Action::PlayMembers);
                            }
                            caption(p, &h, w.label("靠上优先", "Top first"), c::TEXT_MUTED);
                        });
                    }
                }
            });
        }
        if let (Ok(state_list), Ok(rules)) = (states.single(), transitions.single()) {
            for host in [state_list, rules] { clear(&mut commands, host, &children); }
            commands.entity(state_list).with_children(|p| {
                if let Some(definition) = &studio.definition {
                    if definition.layers.iter().all(|layer| layer.states.is_empty()) { empty_list(p, &h, w.label("尚未创建状态", "No states yet")); }
                    if definition.layers.iter().flat_map(|layer| &layer.states).nth(1).is_some() {
                        paragraph(p, &h, w.label("Ctrl／Shift 多选配置规则；Ctrl 点播放可同时播放", "Ctrl / Shift selects for rules; Ctrl + Play adds playback"), c::TEXT_MUTED);
                    }
                    let grouped = definition.layers.iter().any(|layer| layer.kind == LayerKind::Action);
                    for kind in [LayerKind::Base, LayerKind::Movement, LayerKind::Action] {
                        let Some(layer) = definition.layers.iter().find(|layer| layer.kind == kind) else { continue; };
                        if grouped {
                            heading(p, &h, if kind == LayerKind::Action { w.label("动作层", "Action layer") } else { w.label("基础层", "Base layer") });
                        }
                        for state in &layer.states {
                            let (id, name) = (state.id.as_str(), state.name.as_str());
                            p.spawn((RuleRow, Action::State(kind, id.to_owned()), InteractionButton, FocusPolicy::Block,
                                Node { width: percent(100), min_width: px(0), min_height: px(39), flex_shrink: 0., padding: UiRect::axes(px(10), px(8)),
                                    border_radius: BorderRadius::all(px(3)),
                                    justify_content: JustifyContent::SpaceBetween, align_items: AlignItems::Center, column_gap: px(5), ..default() },
                                BackgroundColor(c::SLOT_BG), BorderColor::all(Color::NONE))).with_children(|p| {
                                    p.spawn(Node { flex_grow: 1., flex_basis: px(0), width: Val::Auto, row_gap: px(2), ..column() })
                                        .with_children(|p| {
                                            paragraph(p, &h, name, c::TEXT_PRIMARY);
                                            if state.mask != Mask::FullBody || kind == LayerKind::Action {
                                                paragraph(p, &h, if state.clip.is_some() { mask_label(w, state.mask) }
                                                    else { w.label("无动作片段", "No action clip") }, c::TEXT_MUTED);
                                            }
                                        });
                                    let badge = p.spawn((Text::default(), font(&h, 11.), TextColor(c::TEXT_MUTED), Pickable::IGNORE,
                                        TextLayout::no_wrap(), Node { flex_shrink: 0., ..default() })).id();
                                    let button = playback_button(p, &h, w,
                                        Action::LayerPlayback(kind, id.to_owned()), RowPlayback::Play, true);
                                    p.commands().entity(badge).insert(StateStatus { kind, state: id.to_owned(),
                                        entry: id == layer.initial, has_clip: definition.target_has_clip(kind, id), playback: (button, RowPlayback::Play) });
                                });
                        }
                    }
                }
            });
            commands.entity(rules).with_children(|p| {
                let Some(definition) = studio.definition.as_deref() else { return; };
                if studio.rule_kind == RuleKind::Mixing { groups::list(p, &h, w, definition, &studio); return; }
                let mut rules = definition.layers.iter().flat_map(|layer| layer.transitions.iter().map(move |edge| (layer.kind, edge)))
                    .filter(|(kind, edge)| studio.transition_visible(*kind, edge)).peekable();
                if rules.peek().is_none() { empty_list(p, &h, if studio.transition_filter == TransitionFilter::All {
                    w.label("尚未创建规则\n未配置的切换请求可以直接切换。", "No rules yet.\nUnconfigured requests switch directly.")
                } else { w.label("没有符合筛选条件的切换规则。", "No transitions match this filter.") }); }
                else {
                    p.spawn((RouteLabels, route_grid())).with_children(|r| {
                        caption(r, &h, w.label("源状态", "Source"), c::TEXT_MUTED);
                        r.spawn(Node::default());
                        caption(r, &h, w.label("规则", "Rule"), c::TEXT_MUTED);
                        r.spawn(Node::default());
                        caption(r, &h, w.label("目标状态", "Target"), c::TEXT_MUTED);
                    });
                }
                for (kind, edge) in rules {
                    p.spawn((RelationRow(kind, edge.id.clone()), Node { min_height: px(80), ..route_grid() },
                        BackgroundColor(c::PANEL_BG_STRONG), BorderColor::all(c::COPPER_BORDER_WEAK))).with_children(|r| {
                        r.spawn(Node { min_width: px(0), ..default() }).with_children(|p| paragraph(p, &h, state_name(definition, kind, &edge.from), c::TEXT_PRIMARY));
                        caption(r, &h, "→", c::TEXT_MUTED);
                        r.spawn((RuleRow, Action::Edge(kind, edge.id.clone()), InteractionButton, FocusPolicy::Block,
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
                                if let Some(name) = definition.target_name(kind, id) {
                                    paragraph(p, &h, name, c::TEXT_PRIMARY);
                                }
                            }
                            link_button(p, &h, if edge.targets.is_empty() { w.label("选择目标", "Choose targets") } else { w.label("更换目标", "Change targets") }, Action::Target(kind, edge.id.clone()));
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
        // 选中、拖动和改接只失效混合规则弹框，后方的状态与规则列表继续复用。
        let graph_revision = match &studio.dialog { Some(Dialog::Group(draft)) => draft.graph.revision, _ => 0 };
        if shown && (redraw || modal_painted.as_ref().is_none_or(|old| old.4 != graph_revision))
            && let Some(dialog) = &studio.dialog {
            let key = (overlay, dialog_signature(dialog), english, studio.job.is_some(), graph_revision);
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
        Dialog::Group(draft) => format!("group:{:?}:{}:{:?}:{:?}:{:?}", draft.kind, draft.id, draft.mode,
            (&draft.parameter, &draft.direction_parameter),
            draft.members.iter().map(|member| (&member.member.state, &member.member.mask, member.member.blend, member.member.looping)).collect::<Vec<_>>()),
        Dialog::State(draft) => format!("state:{}:{:?}:{}:{}:{:?}:{:?}", draft.id, draft.kind, draft.looping, draft.initial, draft.clip, draft.mask),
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
        Dialog::Group(draft) if draft.existing => w.label("编辑混合规则", "Edit mixing rule"),
        Dialog::Group(_) => w.label("创建混合规则", "Create mixing rule"),
        Dialog::State(draft) if draft.existing => w.label("编辑状态", "Edit state"),
        Dialog::State(_) => w.label("新建状态", "New state"),
        Dialog::Rule(draft) if draft.existing => w.label("编辑规则", "Edit rule"),
        Dialog::Rule(_) => w.label("新建规则", "New rule"),
        Dialog::Target(_) => w.label("选择目标", "Choose targets"),
        Dialog::Inputs(_) => w.label("预览输入", "Preview inputs"),
    }
}

fn state_name(definition: &feathrise_character::character_animation::ControllerDefinition, kind: LayerKind, id: &str) -> String {
    definition.target_name(kind, id).unwrap_or(id).to_owned()
}

fn condition_label(w: Words, condition: &Condition, definition: &feathrise_character::character_animation::ControllerDefinition) -> String {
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

fn rule_summary(w: Words, edge: &Transition, definition: &feathrise_character::character_animation::ControllerDefinition) -> String {
    let conditions = if edge.conditions.is_empty() { w.label("无条件", "No conditions").into() }
        else { edge.conditions.iter().map(|value| condition_label(w, value, definition)).collect::<Vec<_>>().join(w.label("，", ", ")) };
    let method = if edge.blend_seconds == 0. { w.label("直接切换", "Instant").into() }
        else { format!("{} {} {}", w.label("线性交叉淡化", "Linear crossfade"), edge.blend_seconds, w.label("秒", "s")) };
    format!("{conditions}\n{method}{}", if edge.exit_on_finish { w.label(" · 播完后", " · after end") } else { "" })
}

fn render_dialog(parent: &mut ChildSpawnerCommands, h: &Handle<Font>, w: Words, dialog: &Dialog, studio: &Studio) {
    let Some(definition) = studio.definition.as_deref() else { return; };
    match dialog {
        Dialog::Group(draft) => groups::render(parent, h, w, draft, definition),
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
            {
                parent.spawn(column()).with_children(|p| {
                    caption(p, h, w.label("动作覆盖范围和权重", "Action coverage and weight"), c::TEXT_MUTED);
                    p.spawn(row()).with_children(|p| {
                        for mask in [Mask::FullBody, Mask::UpperBody, Mask::LowerBody] {
                            let selected = draft.mask.with_weight(100) == mask;
                            choice_button(p, h, mask_label(w, mask), Action::StateMask(mask), selected);
                        }
                    });
                    field(p, h, w.label("动作权重（%）", "Action weight (%)"), Field::ActionWeight, &draft.action_weight);
                    field(p, h, w.label("局部根骨骼（所有状态共享；留空自动识别）", "Partial root bone (shared; empty for auto)"),
                        Field::UpperBodyRoot, &draft.upper_body_root);
                });
            }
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
                        choice_button(p, h, w.label("线性交叉淡化", "Linear crossfade"), Action::Blend(true), draft.blend);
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
            if definition.layers.iter().filter(|layer| layer.kind == draft.kind).flat_map(|layer| &layer.states).count() <= 1 {
                paragraph(parent, h, w.label("没有其他状态可选。", "No other states are available."), c::TEXT_MUTED);
                return;
            }
            paragraph(parent, h, w.label("选择一个状态作为目标。", "Choose one state as the target."), c::TEXT_MUTED);
            parent.spawn(row()).with_children(|p| {
                // 按钮按单行文字度量，候选之间换行，避免中文被布局压成逐字竖排。
                for state in definition.layers.iter().filter(|layer| layer.kind == draft.kind).flat_map(|layer| &layer.states).filter(|state| state.id != edge.from) {
                    let (id, name) = (state.id.as_str(), state.name.as_str());
                    let mut style = feathrise_editor_ui::dialog_button_style(draft.targets.iter().any(|target| target == id));
                    style.node.min_width = px(0);
                    style.node.justify_content = JustifyContent::Start;
                    style.node.overflow = Overflow::clip();
                    styled_action(p, h, name, Action::TargetChoice(id.to_owned()), true, style);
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
    revision: u64, playback_revision: u64, english: bool, tracks: [Option<PlaybackTrack>; 2],
    waiting_target: Option<String>, waiting_reason: Option<String>, playing: bool, adopted: bool, layer: Option<LayerKind>,
    overlays: Vec<(LayerKind, String)>,
    mixing_rules: Vec<usize>,
    samples: Vec<feathrise_character::character_animation::BlendSampleStatus>,
}

struct PlaybackTrack {
    kind: LayerKind,
    state: String,
    edge: Option<String>,
    percent: u8,
}

impl PlaybackTrack {
    fn from_status(layer: &LayerStatus) -> Self {
        Self { kind: layer.kind, state: layer.state.clone(), edge: layer.transition.clone(), percent: blend_percent(layer) }
    }

    fn matches(&self, layer: &LayerStatus) -> bool {
        self.kind == layer.kind && self.state == layer.state && self.edge == layer.transition && self.percent == blend_percent(layer)
    }
}

fn blend_percent(layer: &LayerStatus) -> u8 {
    (layer.blend_progress.clamp(0., 1.) * 100.).floor() as u8
}

fn playback_label(w: Words, definition: &feathrise_character::character_animation::ControllerDefinition,
    layer: Option<&LayerStatus>, heading: &str, studio: &Studio) -> String
{
    let Some(layer) = layer.filter(|layer| !layer.state.is_empty() && studio.playing && !studio.layer_stopped(layer.kind)) else {
        return format!("{heading}：{}", w.label("未播放", "Inactive"));
    };
    let name = state_name(definition, layer.kind, &layer.state);
    let percent = blend_percent(layer);
    if percent == 100 { return format!("{heading}：{name}"); }
    let source = layer.transition.as_deref().and_then(|id| definition.layers.iter()
        .find(|track| track.kind == layer.kind)?.transitions.iter().find(|edge| edge.id == id))
        .map(|edge| state_name(definition, layer.kind, &edge.from)).unwrap_or_default();
    format!("{heading}：{source} → {name} · {} {percent}%", w.label("混合", "Blend"))
}

pub(super) fn feedback(mut commands: Commands, studio: Res<Studio>, docs: Res<DocumentState>, locale: Option<Res<EditorLocale>>,
    children: Query<&Children>, preview: Res<super::Playback>, assets: Res<Assets<ControllerAsset>>,
    statuses: Query<&ControllerStatus>,
    cancel: Query<(Entity, Has<InteractionDisabled>), With<CancelPreviewRequest>>,
    mut rows: Query<(&Action, &RuleRow, &mut BackgroundColor, &mut BorderColor), Without<RelationRow>>,
    mut relations: Query<(&RelationRow, &mut BackgroundColor, &mut BorderColor), Without<RuleRow>>,
    mut notice: Query<&mut Text, (With<Notice>, Without<CurrentStatus>, Without<DialogNotice>, Without<StateStatus>)>,
    mut current_status: Query<(&mut Text, Has<ActiveRules>), (Or<(With<CurrentStatus>, With<ActiveRules>)>, Without<Notice>, Without<DialogNotice>, Without<StateStatus>)>,
    mut dialog_notice: Query<(&mut Text, &mut Node), (With<DialogNotice>, Without<Notice>, Without<CurrentStatus>, Without<StateStatus>)>,
    mut badges: Query<(&mut StateStatus, &mut Text), (Without<Notice>, Without<CurrentStatus>, Without<DialogNotice>)>,
    mut painted: Local<Option<FeedbackKey>>)
{
    if !owns_active_document(&docs) { *painted = None; return; }
    let status = preview.rig.and_then(|root| statuses.get(root).ok());
    let adopted_status = status.and_then(|status| preview.adopted_status(&studio, status, &assets));
    let adopted = adopted_status.is_some();
    let find_track = |action| adopted_status.and_then(|status| {
        if action && status.preview_action_disabled { None } else {
            status.layers.iter().find(|layer| (layer.kind == LayerKind::Action) == action)
        }
    });
    let tracks = [find_track(false), find_track(true)];
    let overlays = adopted_status.map_or(&[][..], |status| status.overlays.as_slice());
    // 旧文档的同名 ID 可能分属不同层。只用已采用定义上的实际贡献索引显示生效规则。
    let playing = adopted_status.filter(|_| studio.playing);
    let mixing_rules = playing.map_or(&[][..], |status| status.active_mixing_rule_indices.as_slice());
    let samples = playing.map_or(&[][..], |status| status.blend_samples.as_slice());
    let english = matches!(locale.as_deref(), Some(EditorLocale::English));
    let w = Words(english);
    // 状态栏只显示当前支撑脚。相位每帧推进，不应因此重绘全部状态和规则行。
    let support = |phase: f32| if phase < 0.5 { w.label(" · 左脚支撑", " · Left support") } else { w.label(" · 右脚支撑", " · Right support") };
    let displayed = |s: &feathrise_character::character_animation::BlendSampleStatus| (
        s.rule, s.member, s.region, s.value, s.direction_degrees, s.additive, s.weight, s.support_phase.map(support)
    );
    let live_track = |kind| tracks.into_iter().flatten().find(|layer| layer.kind == kind);
    let current = live_track(studio.preview_layer);
    let state = current.map(|layer| layer.state.as_str());
    let requested = studio.preview_target();
    // 直接切换会先记录目标，再收到播放器回执；停止的层不显示过期请求。
    let waiting = requested.filter(|target| adopted && state != Some(*target)).and_then(|target| {
        let reason = if studio.layer_stopped(studio.preview_layer) {
            None
        } else if studio.playing {
            adopted_status.and_then(|status| {
                let (request, blocker) = if studio.preview_layer == LayerKind::Action {
                    (&status.requested_action, &status.action_request_blocker)
                } else { (&status.requested_state, &status.request_blocker) };
                (request.as_deref() == Some(target)).then_some(blocker.as_deref()).flatten()
            })
        } else {
            Some(w.label("请先播放或单步", "Play or step first"))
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
    let changed = painted.as_ref().is_none_or(|key| key.revision != studio.visual_revision
        || key.playback_revision != studio.playback_revision || key.english != english
        || key.tracks.iter().zip(tracks).any(|(old, now)| match (old, now) {
            (Some(old), Some(now)) => !old.matches(now),
            (None, None) => false,
            _ => true,
        })
        || key.waiting_target.as_deref() != waiting_target || key.waiting_reason.as_deref() != waiting_reason
        || key.overlays.len() != overlays.len() || key.overlays.iter().zip(overlays).any(|((kind, state), now)| *kind != now.kind || *state != now.state)
        || key.mixing_rules != mixing_rules || key.samples.iter().map(displayed).ne(samples.iter().map(displayed))
        || key.playing != studio.playing || key.adopted != adopted
        || key.layer != Some(studio.preview_layer));
    if changed {
        *painted = Some(FeedbackKey { revision: studio.visual_revision, playback_revision: studio.playback_revision, english,
            tracks: tracks.map(|layer| layer.map(PlaybackTrack::from_status)),
            overlays: overlays.iter().map(|item| (item.kind, item.state.clone())).collect(),
            mixing_rules: mixing_rules.to_vec(), samples: samples.to_vec(),
            waiting_target: waiting_target.map(str::to_owned), waiting_reason: waiting_reason.map(str::to_owned),
            playing: studio.playing, adopted, layer: Some(studio.preview_layer) });
        // 主体与 Ctrl 加入的状态都读取播放器回执，不把作者选择冒充正在播放。
        let blending_edge = |kind, id: &str| live_track(kind).is_some_and(|layer| {
            blend_percent(layer) < 100 && layer.transition.as_deref() == Some(id)
        });
        for (action, _, mut background, mut border) in &mut rows {
            let (selected, border_color) = match action {
                Action::State(kind, id) => {
                    (if studio.definition.as_ref().is_some_and(|doc| doc.state(*kind, id).is_some()) {
                        studio.selected_states.contains(&(*kind, id.clone()))
                    } else { studio.layer == *kind && studio.source.as_deref() == Some(id) }, Color::NONE)
                }
                Action::Edge(kind, id) => (false, if blending_edge(*kind, id) { c::COPPER_BORDER } else { c::COPPER_BORDER_WEAK }),
                Action::Mix(kind, id) => (matches!(&studio.selected, Some(Selection::Mix(layer, selected)) if layer == kind && selected == id), Color::NONE),
                _ => continue,
            };
            background.set_if_neq(BackgroundColor(if selected { c::TAB_ACTIVE_BG } else { c::SLOT_BG }));
            border.set_if_neq(BorderColor::all(border_color));
        }
        for (row, mut background, mut border) in &mut relations {
            let selected = studio.layer == row.0 && matches!(studio.selected.as_ref(), Some(Selection::Edge(id)) if *id == row.1);
            let live = blending_edge(row.0, &row.1);
            background.set_if_neq(BackgroundColor(if selected { c::TAB_ACTIVE_BG } else { c::PANEL_BG_STRONG }));
            border.set_if_neq(BorderColor::all(if live { c::COPPER_BORDER } else { c::COPPER_BORDER_WEAK }));
        }
        if let Some(definition) = studio.definition.as_deref() {
            for (mut badge, mut text) in &mut badges {
                let mut words = Vec::new();
                if badge.entry { words.push(w.label("入口", "Entry")); }
                let live = live_track(badge.kind).filter(|layer| studio.preview_started && layer.state == badge.state);
                if let Some(layer) = live {
                    if blend_percent(layer) < 100 { words.push(w.label("切换中", "Blending")); }
                    else if !badge.has_clip { words.push(w.label("无片段", "No clip")); }
                } else if studio.preview_layer == badge.kind && waiting_target == Some(badge.state.as_str()) { words.push(w.label("等待中", "Waiting")); }
                text.set_if_neq(Text::new(words.join(" · ")));
                // 播放中的行显示红色停止，其余行显示绿色播放。
                let overlay = overlays.iter().any(|item| item.kind == badge.kind && item.state == badge.state);
                let playback = if studio.playing && (overlay || (live.is_some() && !studio.layer_stopped(badge.kind))) { RowPlayback::Stop }
                    else { RowPlayback::Play };
                if badge.playback.1 != playback
                    && let Some(&label) = children.get(badge.playback.0).ok().and_then(|labels| labels.first())
                {
                    commands.entity(label).insert((Text::new(playback.icon()), TextColor(playback.color())));
                    commands.entity(badge.playback.0).insert(Name::new(playback.name(w)));
                    badge.playback.1 = playback;
                }
            }
            let mut label = if definition.preview_model.is_none() { w.label("选择模型后，点击状态的播放按钮预览。", "Choose a model, then use a state's Play button.").into() }
                else if !adopted { w.label("正在准备本次状态机预览。", "Preparing the current state machine.").into() }
                else if !studio.preview_started { w.label("点击状态的播放按钮开始预览。", "Use a state's Play button to begin preview.").into() }
                else if state.is_some_and(|id| !id.is_empty()) {
                    playback_label(w, definition, current, w.label("当前", "Current"), &studio)
                } else { w.label("点击状态的播放按钮开始预览。", "Use a state's Play button to begin preview.").into() };
            if studio.playing && !overlays.is_empty() {
                label.push_str(&format!("\n{}：{}", w.label("同时播放", "Also playing"), overlays.iter()
                    .map(|item| state_name(definition, item.kind, &item.state)).collect::<Vec<_>>().join("、")));
            }
            if let Some((target, reason)) = waiting {
                let name = state_name(definition, studio.preview_layer, target);
                label.push_str(&format!("\n{}：{name}\n{reason}", w.label("等待", "Waiting")));
            }
            let none = w.label("无", "None");
            let mixing = mixing_rules.iter().filter_map(|&index| definition.groups.get(index))
                .map(|rule| rule.name.as_str()).collect::<Vec<_>>();
            // 播放器已保留最近一次规则；交接完成后继续显示，避免短过渡只闪一下。
            let transitions = tracks.into_iter().flatten().filter(|layer| studio.playing && !studio.layer_stopped(layer.kind))
                .filter_map(|layer| {
                    let edge = definition.layers.iter().find(|track| track.kind == layer.kind)?.transitions.iter()
                        .find(|edge| Some(edge.id.as_str()) == layer.transition.as_deref())?;
                    let progress = blend_percent(layer);
                    let phase = if progress == 100 { w.label("已完成", "Completed").to_owned() } else { format!("{progress}%") };
                    Some(format!("{} → {} · {phase}", state_name(definition, layer.kind, &edge.from),
                        state_name(definition, layer.kind, &layer.state)))
                }).collect::<Vec<_>>();
            let mut rules = format!("{}：{}\n{}：{}", w.label("混合规则", "Mixing rules"), if mixing.is_empty() { none.to_owned() } else { mixing.join("、") },
                w.label("切换规则", "Transition rules"), if transitions.is_empty() { none.to_owned() } else { transitions.join("、") });
            // 只显示 SDK 实际写入的权重，重复的骨骼分区不重复列出相同结果。
            let mut shown = HashSet::new();
            let mut previous = None;
            for sample in samples {
                if !shown.insert((sample.rule, sample.member, sample.additive, sample.weight.to_bits())) { continue; }
                let Some(rule) = definition.groups.get(sample.rule) else { continue; };
                let Some(member) = rule.members.get(sample.member) else { continue; };
                if let Some(axis) = &rule.blend_space {
                    // 同一规则的两档走跑共享输入。每档的方向邻点排在一起，独立计时的成员不借用支撑脚。
                    let side = sample.support_phase.map(support);
                    let heading = (sample.rule, side);
                    let row = (heading, axis.thresholds[sample.member]);
                    if previous.is_none_or(|(key, _)| key != heading) {
                        rules.push_str(&format!("\n{}={}", axis.parameter, sample.value));
                        if let (Some(direction), Some(degrees)) = (&axis.direction, sample.direction_degrees) {
                            rules.push_str(&format!(" · {}={degrees}°", direction.parameter));
                        }
                        if let Some(side) = side { rules.push_str(side); }
                    }
                    rules.push_str(if previous == Some(row) { " · " } else { "\n" });
                    if sample.additive { rules.push_str(w.label("增量 ", "Add ")); }
                    rules.push_str(&format!("{} {:.1}%", state_name(definition, member.layer, &member.state), sample.weight * 100.));
                    previous = Some(row);
                }
            }
            for (mut text, active_rules) in &mut current_status { text.set_if_neq(Text::new(if active_rules { rules.clone() } else { label.clone() })); }
        }
    }
    let message = if !studio.notice.is_empty() { studio.notice.as_str() }
        else if studio.job.is_some() { w.label("正在准备控制器…", "Preparing controller…") }
        else if let Some(error) = status.and_then(|status| status.error.as_deref()) { error }
        else if let Some(error) = status.and_then(|status| status.member_window_error.as_deref()) { error }
        else if let Some(message) = preview.notice.as_deref() { message }
        else { docs.current().map_or("", |doc| doc.status.as_str()) };
    if let Ok(mut text) = notice.single_mut() { if text.0 != message { text.0 = message.to_owned(); } }
    let dialog_message = if studio.dialog.is_some() { studio.notice.as_str() } else { "" };
    if let Ok((mut text, mut node)) = dialog_notice.single_mut() {
        text.set_if_neq(Text::new(dialog_message));
        node.display = if dialog_message.is_empty() { Display::None } else { Display::Flex };
    }
}
