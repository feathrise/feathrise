//! 状态和规则只在主界面选择；新建、编辑使用草稿弹框，预览沿用真实资产相机。

mod input;
pub(super) use input::{input, picks, preview_controls};

use super::{Dialog, Selection, Studio, active, state_conditions};
use crate::components::SceneEditorRoot;
use crate::ui::asset_preview::documents::{DocumentState, components::DocumentCenterHost};
use crate::ui::management_dialogs::scene as modal;
use bevy::{input_focus::tab_navigation::TabGroup, prelude::*, text::{EditableText, LineBreak}, ui::{FocusPolicy, RelativeCursorPosition}};
use feathrise_editor_ui::{InteractionButton, UiInteraction, colors as c, localization::EditorLocale};
use feathrise_scene::character_animation::{Condition, ConditionTest, ControllerAsset, ControllerStatus, LayerKind, Transition, Value};
use std::collections::HashSet;

#[derive(Component)]
pub(super) struct Panel;
#[derive(Component)]
pub(super) struct StateList;
#[derive(Component)]
pub(super) struct TransitionList;
#[derive(Component)]
pub(super) struct ListScroll;
#[derive(Component)]
pub(super) struct PreviewControls;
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
pub(super) struct DialogNotice;
#[derive(Component)]
pub(super) struct DialogSlots { header: Entity, body: Entity, footer: Entity }

#[derive(Component, Clone, PartialEq, Eq)]
pub(super) enum Action {
    NewState, EditState, DeleteState, NewRule, EditRule, DeleteRule,
    State(LayerKind, String), Edge(LayerKind, String), Target(LayerKind, String),
    TargetChoice(String), NewTarget, Confirm, Cancel, ToggleLoop, ToggleInitial,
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
{
    let mut entity = parent.spawn((InteractionButton, action, FocusPolicy::Block,
        Node { width: width.map_or(Val::Auto, px), min_width: px(0), max_width: percent(100),
            min_height: px(26), align_items: AlignItems::Center, justify_content: JustifyContent::Center,
            padding: UiRect::axes(px(8), px(4)), border: UiRect::all(px(1)),
            border_radius: BorderRadius::all(px(3)), flex_shrink: 1., ..default() },
        BackgroundColor(c::SLOT_BG), BorderColor::all(c::COPPER_BORDER_WEAK)));
    if !enabled { entity.insert(bevy::ui::InteractionDisabled); }
    entity.with_children(|p| caption(p, h, label, c::TEXT_PRIMARY));
}

fn management_actions(parent: &mut ChildSpawnerCommands, h: &Handle<Font>, w: Words,
    title: &str, actions: [Action; 3], create: bool, selected: bool)
{
    parent.spawn(row()).with_children(|p| {
        caption(p, h, title, c::TEXT_PRIMARY);
        p.spawn(Node { flex_grow: 1., ..default() });
        p.spawn(Node { min_width: px(0), column_gap: px(4), row_gap: px(4), flex_wrap: FlexWrap::Wrap, ..default() })
            .with_children(|p| {
                // 同类列表共用文字、顺序、禁用规则和尺寸，删除不藏在详情里。
                for (label, action, enabled) in [
                    (w.label("新建", "New"), actions[0].clone(), create),
                    (w.label("编辑", "Edit"), actions[1].clone(), selected),
                    (w.label("删除", "Delete"), actions[2].clone(), selected),
                ] { action_button(p, h, label, action, enabled, Some(if w.0 { 58. } else { 44. })); }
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
                border: UiRect::all(px(1)), overflow: Overflow::clip(), ..default() }));
    });
}

fn toggle(parent: &mut ChildSpawnerCommands, h: &Handle<Font>, w: Words, label: &str, value: bool, action: Action) {
    parent.spawn(row()).with_children(|p| {
        caption(p, h, label, c::TEXT_MUTED);
        button(p, h, if value { w.label("是", "Yes") } else { w.label("否", "No") }, action);
    });
}

pub(super) fn mount(mut commands: Commands, hosts: Query<Entity, Added<DocumentCenterHost>>,
    roots: Query<Entity, With<SceneEditorRoot>>, overlays: Query<(), With<DialogOverlay>>, server: Res<AssetServer>)
{
    let h = feathrise_editor_core::editor_font(&server, feathrise_editor_core::FONT_PATH);
    for host in &hosts {
        commands.entity(host).with_children(|parent| {
            parent.spawn((Panel, Node { display: Display::None, height: percent(100), padding: UiRect::all(px(6)),
                overflow: Overflow::clip(), ..column() }, BackgroundColor(c::PANEL_BG_STRONG))).with_children(|p| {
                p.spawn(Node { flex_grow: 1., flex_basis: px(0), min_height: px(105), width: percent(100), column_gap: px(8), ..default() }).with_children(|p| {
                    p.spawn((StateList, ListScroll, RelativeCursorPosition::default(), ScrollPosition::default(),
                        Node { width: percent(27), max_width: px(250), min_width: px(155), padding: UiRect::all(px(6)),
                            overflow: Overflow::scroll_y(), ..column() }, BackgroundColor(c::PANEL_BG_SECTION)));
                    p.spawn((TransitionList, ListScroll, RelativeCursorPosition::default(), ScrollPosition::default(),
                        Node { flex_grow: 1., flex_basis: px(0), padding: UiRect::all(px(6)), overflow: Overflow::scroll_y(), ..column() }));
                });
                p.spawn((PreviewControls, row()));
                p.spawn((CurrentStatus, Text::default(), font(&h, 12.), TextColor(c::TEXT_PRIMARY),
                    TextLayout::linebreak(LineBreak::AnyCharacter), Pickable::IGNORE));
                // 真实模型宿主保持稳定，重绘列表和弹框不能拆掉相机及动画时钟。
                p.spawn((ControllerPreviewHost, Node { flex_grow: 1., flex_basis: px(0), min_height: px(100), ..column() }));
                p.spawn((Notice, Text::default(), font(&h, 11.), TextColor(c::TEXT_MUTED), Pickable::IGNORE));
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
        let frame = commands.spawn((ChildOf(overlay), TabGroup::modal(),
            Node { max_height: percent(94), ..modal::panel_node() }, BackgroundColor(c::DIALOG_BG), BorderColor::all(c::DIALOG_BORDER))).id();
        let header = commands.spawn((ChildOf(frame), Node { flex_shrink: 0., ..column() })).id();
        let body = commands.spawn((ChildOf(frame), DialogBody, ListScroll, RelativeCursorPosition::default(), ScrollPosition::default(),
            // 正文按窗口剩余空间收缩滚动，标题和操作固定，不使用确认框190px正文上限。
            Node { flex_shrink: 1., max_height: percent(100), padding: UiRect::right(px(4)), overflow: Overflow::scroll_y(), ..column() })).id();
        commands.spawn((ChildOf(frame), DialogNotice, Text::default(), font(&h, 11.), TextColor(c::TEXT_VALUE),
            TextLayout::linebreak(LineBreak::AnyCharacter), Pickable::IGNORE));
        let footer = commands.spawn((ChildOf(frame), modal::footer_node())).id();
        commands.entity(overlay).insert(DialogSlots { header, body, footer });
    }
}

fn clear(commands: &mut Commands, entity: Entity, children: &Query<&Children>) {
    if let Ok(old) = children.get(entity) { for child in old.iter() { commands.entity(child).despawn(); } }
}

pub(super) fn present(mut commands: Commands, studio: Res<Studio>, docs: Res<DocumentState>,
    editor: Res<crate::resources::SceneEditorState>, locale: Option<Res<EditorLocale>>, server: Res<AssetServer>,
    mut panels: Query<(Entity, &mut Node), (With<Panel>, Without<DialogOverlay>)>,
    states: Query<Entity, With<StateList>>, transitions: Query<Entity, With<TransitionList>>,
    controls: Query<Entity, With<PreviewControls>>, children: Query<&Children>,
    mut dialogs: Query<(Entity, &DialogSlots, &mut Node, &mut Visibility, &mut FocusPolicy, &mut UiInteraction), (With<DialogOverlay>, Without<Panel>)>,
    mut painted: Local<Option<(Entity, u64, bool)>>, mut modal_painted: Local<Option<(Entity, String, bool, bool)>>)
{
    let Ok((panel, mut node)) = panels.single_mut() else { return; };
    let visible = editor.open && active(&docs).is_some();
    let display = if visible { Display::Flex } else { Display::None };
    if node.display != display { node.display = display; }
    let english = matches!(locale.as_deref(), Some(EditorLocale::English));
    let w = Words(english);
    let h = feathrise_editor_core::editor_font(&server, feathrise_editor_core::FONT_PATH);
    let key = (panel, studio.visual_revision, english);
    let redraw = *painted != Some(key);
    if visible && redraw {
        *painted = Some(key);
        if let (Ok(state_list), Ok(rules), Ok(preview_controls)) = (states.single(), transitions.single(), controls.single()) {
            for host in [state_list, rules, preview_controls] { clear(&mut commands, host, &children); }
            commands.entity(state_list).with_children(|p| {
                management_actions(p, &h, w, w.label("状态", "States"), [Action::NewState, Action::EditState, Action::DeleteState],
                    studio.definition.is_some(), studio.source_state().is_some());
                if let Some(definition) = &studio.definition {
                    if definition.layers.iter().all(|layer| layer.states.is_empty()) { caption(p, &h, w.label("尚未创建状态", "No states yet"), c::TEXT_MUTED); }
                    for layer in &definition.layers { for state in &layer.states {
                        p.spawn((RuleRow, Action::State(layer.kind, state.id.clone()), InteractionButton, FocusPolicy::Block,
                            Node { width: percent(100), min_width: px(0), min_height: px(34), padding: UiRect::all(px(6)),
                                border: UiRect::all(px(1)), border_radius: BorderRadius::all(px(3)),
                                justify_content: JustifyContent::SpaceBetween, align_items: AlignItems::Center, column_gap: px(5), ..default() },
                            BackgroundColor(c::SLOT_BG), BorderColor::all(c::COPPER_BORDER_WEAK))).with_children(|p| {
                                paragraph(p, &h, &state.name, c::TEXT_PRIMARY);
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
                let Some(layer) = studio.layer() else { return; };
                let Some(source) = studio.source_state() else { return; };
                let mut outgoing = layer.transitions.iter().filter(|edge| edge.from == source.id).peekable();
                if outgoing.peek().is_none() { paragraph(p, &h, w.label("尚未创建规则；没有对应规则的请求可直接切换。", "No rules. Unconfigured requests switch directly."), c::TEXT_MUTED); }
                for edge in outgoing {
                    p.spawn(Node { width: percent(100), min_width: px(0), min_height: px(64), column_gap: px(5),
                        align_items: AlignItems::Center, padding: UiRect::all(px(7)), border: UiRect::all(px(1)),
                        border_radius: BorderRadius::all(px(3)), ..default() }).with_children(|r| {
                        r.spawn(Node { width: percent(20), min_width: px(0), ..default() }).with_children(|p| paragraph(p, &h, &source.name, c::TEXT_PRIMARY));
                        caption(r, &h, "→", c::TEXT_MUTED);
                        r.spawn((RuleRow, Action::Edge(layer.kind, edge.id.clone()), InteractionButton, FocusPolicy::Block,
                            Node { flex_grow: 1., flex_basis: px(0), min_width: px(0), padding: UiRect::all(px(6)),
                                border: UiRect::all(px(1)), border_radius: BorderRadius::all(px(3)), ..column() },
                            BackgroundColor(c::SLOT_BG), BorderColor::all(c::COPPER_BORDER_WEAK))).with_children(|p| {
                                paragraph(p, &h, rule_summary(w, edge, definition), c::TEXT_PRIMARY);
                            });
                        caption(r, &h, "→", c::TEXT_MUTED);
                        r.spawn(Node { width: percent(24), min_width: px(0), ..column() }).with_children(|p| {
                            if let Some(target) = layer.states.iter().find(|state| state.id == edge.to) { paragraph(p, &h, &target.name, c::TEXT_PRIMARY); }
                            button(p, &h, if edge.to.is_empty() { w.label("选择目标", "Choose target") } else { w.label("更换目标", "Change target") }, Action::Target(layer.kind, edge.id.clone()));
                        });
                    });
                }
            });
            commands.entity(preview_controls).with_children(|p| {
                caption(p, &h, w.label("实时预览", "Live preview"), c::TEXT_PRIMARY);
                button(p, &h, w.label("选择模型", "Choose model"), Action::PickModel);
                action_button(p, &h, if studio.playing { w.label("暂停", "Pause") } else { w.label("播放", "Play") }, Action::Playback,
                    studio.definition.as_ref().is_some_and(|definition| definition.preview_model.is_some()), None);
                if !studio.playing { button(p, &h, w.label("单步", "Step"), Action::Step); }
                if studio.definition.as_ref().is_some_and(|definition| !definition.parameters.is_empty() || state_conditions(definition).next().is_some()) {
                    button(p, &h, w.label("预览输入", "Preview inputs"), Action::PreviewInputs);
                }
                if studio.rule_target.is_some() { button(p, &h, w.label("取消请求", "Cancel request"), Action::CancelRequest); }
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
                commands.entity(slots.header).with_children(|p| caption(p, &h, dialog_title(w, dialog), c::TEXT_PRIMARY));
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
        Dialog::State { draft, .. } => format!("state:{}:{:?}:{}:{}:{:?}", draft.id, draft.kind, draft.looping, draft.initial, draft.clip),
        Dialog::Rule(draft) => {
            let conditions: Vec<_> = draft.conditions.iter().map(|condition| match condition {
                Condition::State { layer, state, active } => format!("{layer:?}:{state}:{active}"),
                Condition::Parameter { parameter, test: ConditionTest::Bool(value) } => format!("{parameter}:{value}"),
                Condition::Parameter { parameter, test } => format!("{parameter}:{:?}", std::mem::discriminant(test)),
            }).collect();
            format!("rule:{}:{}:{}:{:?}:{conditions:?}", draft.id, draft.blend, draft.exit_on_finish, draft.choosing_condition)
        }
        Dialog::Target(draft) => format!("target:{}:{}", draft.edge, draft.to),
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
        Dialog::State { draft, .. } if draft.existing => w.label("编辑状态", "Edit state"),
        Dialog::State { .. } => w.label("新建状态", "New state"),
        Dialog::Rule(draft) if draft.existing => w.label("编辑规则", "Edit rule"),
        Dialog::Rule(_) => w.label("新建规则", "New rule"),
        Dialog::Target(_) => w.label("选择目标", "Choose target"),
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
        Dialog::State { draft, .. } => {
            field(parent, h, w.label("名称", "Name"), Field::Name, &draft.name);
            caption(parent, h, w.label("动画片段", "Animation"), c::TEXT_MUTED);
            paragraph(parent, h, draft.clip.as_ref().map(|clip| format!("{} · {}", clip.path, clip.name))
                .unwrap_or_else(|| w.label("未选择", "Not selected").into()), c::TEXT_PRIMARY);
            parent.spawn(row()).with_children(|p| {
                button(p, h, w.label("选择动画", "Choose animation"), Action::Clip);
                if draft.clip.is_some() { button(p, h, w.label("移除", "Clear"), Action::ClearClip); }
            });
            toggle(parent, h, w, w.label("循环播放", "Loop"), draft.looping, Action::ToggleLoop);
            toggle(parent, h, w, w.label("作为入口状态", "Initial state"), draft.initial, Action::ToggleInitial);
        }
        Dialog::Rule(draft) => {
            paragraph(parent, h, format!("{}：{}", w.label("源状态", "Source"), state_name(definition, draft.kind, &draft.from)), c::TEXT_MUTED);
            parent.spawn(row()).with_children(|p| {
                caption(p, h, w.label("条件 · 全部满足", "Conditions · all required"), c::TEXT_PRIMARY);
                button(p, h, w.label("添加条件", "Add condition"), Action::AddCondition);
            });
            if draft.conditions.is_empty() { caption(parent, h, w.label("无条件，收到请求即可切换。", "No conditions; switch when requested."), c::TEXT_MUTED); }
            for (index, condition) in draft.conditions.iter().enumerate() {
                parent.spawn(row()).with_children(|p| {
                    match condition {
                        Condition::State { layer, state, active } => {
                            button(p, h, if state.is_empty() { w.label("选择状态", "Choose state").into() } else { state_name(definition, *layer, state) }, Action::ChooseCondition(index));
                            button(p, h, if *active { w.label("是", "Yes") } else { w.label("否", "No") }, Action::ConditionTest(index));
                        }
                        Condition::Parameter { test, .. } => {
                            button(p, h, condition_label(w, condition, definition), Action::ConditionTest(index));
                            if let ConditionTest::Greater(value) | ConditionTest::Less(value) = test {
                                field(p, h, w.label("阈值", "Threshold"), Field::Threshold(index), &value.to_string());
                            }
                        }
                    }
                    button(p, h, w.label("删除", "Delete"), Action::RemoveCondition(index));
                });
                if draft.choosing_condition == Some(index) {
                    parent.spawn(column()).with_children(|p| {
                        for layer in &definition.layers { for state in &layer.states {
                            button(p, h, &state.name, Action::ConditionState(index, layer.kind, state.id.clone()));
                        } }
                    });
                }
            }
            caption(parent, h, w.label("切换方式", "Transition"), c::TEXT_MUTED);
            parent.spawn(row()).with_children(|p| {
                button(p, h, if draft.blend { w.label("直接切换", "Instant") } else { w.label("直接切换 · 当前", "Instant · selected") }, Action::Blend(false));
                button(p, h, if draft.blend { w.label("混合 · 当前", "Blend · selected") } else { w.label("混合", "Blend") }, Action::Blend(true));
            });
            if draft.blend { field(parent, h, w.label("时长（秒）", "Duration (s)"), Field::Seconds, &draft.seconds); }
            toggle(parent, h, w, w.label("等待当前动画播完", "Wait for current animation to end"), draft.exit_on_finish, Action::AfterEnd);
        }
        Dialog::Target(draft) => {
            parent.spawn(row()).with_children(|p| {
                caption(p, h, w.label("目标状态", "Target"), c::TEXT_PRIMARY);
                button(p, h, w.label("新建", "New"), Action::NewTarget);
            });
            if let Some(layer) = definition.layers.iter().find(|layer| layer.kind == draft.kind) {
                for state in &layer.states {
                    let label = if state.id == draft.to { format!("{} · {}", state.name, w.label("已选择", "selected")) } else { state.name.clone() };
                    button(parent, h, label, Action::TargetChoice(state.id.clone()));
                }
            }
        }
        Dialog::Inputs(draft) => {
            let activities: HashSet<_> = state_conditions(definition).collect();
            for layer in &definition.layers { for state in layer.states.iter().filter(|state| activities.contains(&(layer.kind, state.id.as_str()))) {
                parent.spawn(row()).with_children(|p| {
                    caption(p, h, &state.name, c::TEXT_MUTED);
                    let value = match draft.activities.get(&(layer.kind, state.id.clone())) { Some(true) => w.label("是", "Yes"), Some(false) => w.label("否", "No"), None => w.label("未提供", "Unset") };
                    button(p, h, value, Action::InputActivity(layer.kind, state.id.clone()));
                });
            } }
            for parameter in &definition.parameters {
                parent.spawn(row()).with_children(|p| {
                    caption(p, h, &parameter.name, c::TEXT_MUTED);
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
    revision: u64, english: bool, state: Option<String>, edge: Option<String>, requested: Option<String>,
    blocker: Option<String>, playing: bool, percent: u8, adopted: bool, layer: Option<LayerKind>,
}

pub(super) fn feedback(studio: Res<Studio>, docs: Res<DocumentState>, locale: Option<Res<EditorLocale>>,
    preview: Res<super::preview::ControllerPreviewRequest>, assets: Res<Assets<ControllerAsset>>,
    statuses: Query<&ControllerStatus>, mut rows: Query<(&Action, &mut BackgroundColor, &mut BorderColor), With<RuleRow>>,
    mut notice: Query<&mut Text, (With<Notice>, Without<CurrentStatus>, Without<DialogNotice>, Without<StateStatus>)>,
    mut current_status: Query<&mut Text, (With<CurrentStatus>, Without<Notice>, Without<DialogNotice>, Without<StateStatus>)>,
    mut dialog_notice: Query<&mut Text, (With<DialogNotice>, Without<Notice>, Without<CurrentStatus>, Without<StateStatus>)>,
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
    let blocker = status.filter(|status| studio.playing && adopted && status.requested_state.as_deref() == requested)
        .and_then(|status| status.request_blocker.as_deref());
    let percent = current.map_or(100, |layer| (layer.blend_progress.clamp(0., 1.) * 100.).floor() as u8);
    let changed = painted.as_ref().is_none_or(|key| key.revision != studio.visual_revision || key.english != english
        || key.state.as_deref() != state || key.edge.as_deref() != edge || key.requested.as_deref() != requested
        || key.blocker.as_deref() != blocker || key.playing != studio.playing || key.percent != percent || key.adopted != adopted
        || key.layer != Some(studio.preview_layer));
    if changed {
        *painted = Some(FeedbackKey { revision: studio.visual_revision, english, state: state.map(str::to_owned),
            edge: edge.map(str::to_owned), requested: requested.map(str::to_owned), blocker: blocker.map(str::to_owned), playing: studio.playing, percent, adopted, layer: Some(studio.preview_layer) });
        for (action, mut background, mut border) in &mut rows {
            let (selected, live) = match action {
                Action::State(kind, id) => (studio.layer == *kind && studio.source.as_deref() == Some(id),
                    adopted && *kind == studio.preview_layer && state == Some(id.as_str())),
                Action::Edge(kind, id) => (studio.layer == *kind && matches!(studio.selected.as_ref(), Some(Selection::Edge(selected)) if selected == id),
                    *kind == studio.preview_layer && percent < 100 && edge == Some(id.as_str())),
                _ => continue,
            };
            background.set_if_neq(BackgroundColor(if selected { c::TAB_ACTIVE_BG } else { c::SLOT_BG }));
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
                } else if studio.preview_layer == badge.0 && requested == Some(badge.1.as_str()) { words.push(w.label("等待中", "Waiting")); }
                text.set_if_neq(Text::new(words.join(" · ")));
            }
            let mut label = if definition.preview_model.is_none() { w.label("选择模型后，点击状态即可实时预览。", "Choose a model, then click a state to preview.").into() }
                else if !adopted { w.label("正在准备本次状态机预览。", "Preparing the current state machine.").into() }
                else if let Some(id) = state.filter(|id| !id.is_empty()) {
                    let name = state_name(definition, studio.preview_layer, id);
                    if percent < 100 {
                        let source = edge.and_then(|id| definition.layers.iter().find(|layer| layer.kind == studio.preview_layer)
                            .and_then(|layer| layer.transitions.iter().find(|edge| edge.id == id)))
                            .map(|edge| state_name(definition, studio.preview_layer, &edge.from)).unwrap_or_default();
                        format!("{}：{source} → {name} · {} {percent}%", w.label("当前", "Current"), w.label("混合", "Blend"))
                    } else { format!("{}：{name}{}", w.label("当前", "Current"), if studio.playing { "" } else { w.label(" · 已暂停", " · paused") }) }
                } else { w.label("点击状态开始预览。", "Click a state to begin preview.").into() };
            if let Some(target) = requested.filter(|target| state != Some(*target) || percent < 100) {
                let name = state_name(definition, studio.preview_layer, target);
                label.push_str(&format!("\n{}：{name}", w.label("请求", "Requested")));
                if !studio.playing { label.push_str(w.label(" · 已暂停，请播放或单步继续", " · paused; play or step to continue")); }
                else if let Some(blocker) = blocker { label.push_str(&format!("\n{blocker}")); }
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
    if let Ok(mut text) = dialog_notice.single_mut() { if text.0 != dialog_message { text.0 = dialog_message.to_owned(); } }
}
