//! 工作台的片段操作。表单绑定当前来源和片段，确认后统一交给所属文档。

use super::{components::{AnimationAction, AnimationWriteControls}, context::AnimationContext, resources::{AnimationEditorState, PendingAction}, types::Command};
use bevy::{input_focus::{FocusCause, InputFocus}, prelude::*, text::{EditableText, FontSourceTemplate, TextEdit}, ui::{FocusPolicy, InteractionDisabled}};
use feathrise_editor_animation_model::{assembly::{SceneClipCommand, SceneTimelineHost}, media::{AssetPreviewState, AssetPreviewWorkspace}};
use feathrise_editor_core::{EditorTextInput, FONT_PATH, SceneEditorPresetWorkspaceScroll};
use feathrise_editor_ui::{animation_timeline::icons::{Icon, icon}, colors, localization::label_scene, metrics, EditorButtonClick, InteractionButton};

mod events;
#[cfg(test)]
pub(crate) mod quality_tests;
#[cfg(feature = "validation")]
pub use events::{event_buttons, event_fields};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action { Toggle, Open(FormKind), Duplicate, Delete, Confirm, Cancel, Mix, Quality, StepEvent(bool), RemoveEvent }

#[cfg(feature = "validation")]
pub fn mix_menu_button(world: &mut World) -> Option<Entity> {
    find_button(world, Action::Mix)
}

#[cfg(feature = "validation")]
pub fn quality_menu_button(world: &mut World) -> Option<Entity> {
    find_button(world, Action::Quality)
}

#[derive(Component, Clone, Copy, Default)]
pub(super) struct ClipMenu;
#[derive(Component)]
pub(super) struct Backdrop;
#[derive(Component, Clone, Copy, Default)]
pub(super) struct MenuList;

#[derive(Clone, Copy, PartialEq, Eq, Component)]
pub(super) enum FormKind { Rename, Trim, Scale, Event }

#[derive(Clone, Copy, PartialEq, Eq, Component)]
pub(super) enum Field { Name, Start, End, Duration, PoseName, ControllerName, EventName, EventParams }

impl Field {
    fn label(self) -> &'static str {
        match self { Self::Name => "动画名称", Self::Start => "起点（秒）", Self::End => "终点（秒）",
            Self::EventName => "事件名", Self::EventParams => "参数 (JSON)",
            Self::Duration => "目标时长（秒）", Self::PoseName => "姿势名", Self::ControllerName => "控制器名" }
    }
}

#[derive(Clone, Copy, Component)]
pub(super) struct ClipButton { action: Action, revision: u64 }
#[derive(Clone, Copy, Component, Default)]
pub(super) struct FormError;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ClipTarget {
    Model { source_revision: u64, id: Option<usize> },
    Scene(u64),
}

struct Form {
    target: ClipTarget,
    kind: FormKind,
    row: Entity,
    first: Entity,
    end: Option<Entity>,
    event: Option<events::Fields>,
    error: String,
}

impl Form {
    fn owns(&self, id: Entity) -> bool {
        id == self.first || Some(id) == self.end || self.event.as_ref().is_some_and(|e| id == e.start || id == e.params)
    }
}

#[derive(Resource, Default)]
pub(super) struct ClipManagement {
    menu: Option<ClipTarget>,
    form: Option<Form>,
    event_request: Option<(ClipTarget, usize, std::sync::Weak<crate::data::AnimationDocument>)>,
}

impl ClipManagement {
    pub(super) fn request_event(&mut self, state: &AnimationEditorState, slot: usize) {
        self.event_request = target(state, None).zip(state.current())
            .map(|(t, s)| (t, slot, std::sync::Arc::downgrade(&s.document)));
    }

    pub(super) fn open(&self) -> bool {
        self.menu.is_some() || self.form.is_some()
    }
}

fn target(state: &AnimationEditorState, scene: Option<&SceneTimelineHost>) -> Option<ClipTarget> {
    if let Some(scene) = scene { return scene.identity.filter(|_| scene.editable && scene.editing && !scene.can_reset).map(ClipTarget::Scene); }
    let session = state.current()?;
    if !state.editable() || state.busy() {
        return None;
    }
    // 撤销唯一片段后仍可按原条件重载源文件，此时没有可写的片段。
    let id = session.document.clips.get(session.clip).filter(|_| session.pose.is_none()).map(|clip| clip.source_index);
    Some(ClipTarget::Model { source_revision: state.source_revision, id })
}

fn button(action: Action, text: &'static str) -> impl Scene {
    let danger = matches!(action, Action::Delete | Action::RemoveEvent);
    let background = if danger { colors::DANGER_BG } else { colors::SLOT_BG };
    let border = if danger { colors::DANGER_BORDER } else { colors::COPPER_BORDER_WEAK };
    let foreground = if danger { colors::DANGER_TEXT } else { colors::TEXT_PRIMARY };
    let mut children: Vec<Box<dyn Scene>> = vec![Box::new(caption(text, foreground))];
    if action == Action::Toggle {
        children.push(Box::new(icon(Icon::Down, foreground)));
    }
    bsn! {
        InteractionButton ~{ClipButton { action, revision: 0 }}
        Node { height: px(26), padding: UiRect::horizontal(px(6)), flex_shrink: 0.0,
            align_items: AlignItems::Center, justify_content: JustifyContent::Center,
            border: px(1), border_radius: BorderRadius::all(px(2)) }
        BackgroundColor(background) BorderColor::all(border)
        Children [{children}]
    }
}

fn caption(text: &'static str, color: Color) -> impl Scene {
    bsn! { Text(text) @label_scene(text) Pickable::IGNORE
        TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)),
            font_size: px(metrics::FONT_CONTROL) } TextColor(color) }
}

pub(super) fn field(kind: Field) -> impl Scene {
    let title = kind.label();
    let width = match kind { Field::Name | Field::EventName => 155, Field::EventParams => 220,
        Field::PoseName | Field::ControllerName => 124, _ => 78 };
    bsn! { Node { align_items: AlignItems::Center, column_gap: px(3) }
        Children [@caption(title, colors::TEXT_PRIMARY)--
            ~{kind} ~{Name::new(title)} EditorTextInput ~{bevy::input_focus::tab_navigation::TabIndex(0)}
            ~{bevy::ui::FocusPolicy::Block} bevy::text::TextCursorStyle::default()
            ~{EditableText { allow_newlines: false, ..EditableText::new("") }}
            TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)),
                font_size: px(metrics::FONT_CONTROL) }
            TextColor(colors::TEXT_PRIMARY) TextLayout::no_wrap()
            Node { width: px(width), min_width: px(0), height: px(26),
                padding: UiRect::horizontal(px(5)), border: px(1), overflow: Overflow::clip() }
            BackgroundColor(colors::INPUT_BG) BorderColor::all(colors::INPUT_BORDER)
        ] }
}

fn form_row(kind: FormKind, inputs: impl Scene) -> impl Scene {
    let confirm = if kind == FormKind::Rename { "确认" } else { "确定" };
    bsn! { ~{kind} Node { display: Display::None, width: percent(100), min_width: px(0), flex_wrap: FlexWrap::Wrap,
            align_items: AlignItems::Center, column_gap: px(4), row_gap: px(2) }
        Children [
            @inputs Node { min_width: px(0), align_items: AlignItems::Center, column_gap: px(5), flex_wrap: FlexWrap::Wrap }--
            @button(Action::Confirm, confirm)-- @button(Action::Cancel, "取消")--
            FormError Text("") TextColor(colors::DANGER_TEXT)
            TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)),
                font_size: px(metrics::FONT_CONTROL) }
        ] }
}

pub(super) fn toggle() -> impl Scene {
    // 只在编辑时显示，沿用播放行高度，避免进出编辑时播放键上下移动。
    bsn! { ~{AnimationWriteControls::History} @button(Action::Toggle, "动作管理")
        Node { height: px(feathrise_editor_ui::animation_timeline::CONTROL_HEIGHT) } }
}

pub(super) fn scene() -> impl Scene {
    // 菜单和表单共用浮层，避免展开时挤走播放按钮、帧尺或当前通道。
    bsn! {
        ClipMenu GlobalZIndex(426) ~{FocusPolicy::Block} bevy::ui::RelativeCursorPosition::default()
        SceneEditorPresetWorkspaceScroll feathrise_editor_ui::EditorScrollArea ScrollPosition::default()
        Node { display: Display::None, position_type: PositionType::Absolute, top: px(30), left: px(0),
            width: px(170), max_width: percent(100), max_height: px(206), overflow: Overflow::scroll_y(),
            padding: px(5), border: px(1), flex_direction: FlexDirection::Column }
        BackgroundColor(colors::PANEL_BG_STRONG) BorderColor::all(colors::COPPER_BORDER_WEAK)
        Children [
            MenuList Node { flex_direction: FlexDirection::Column, row_gap: px(3), flex_shrink: 0.0 }
            Children [
                @button(Action::Open(FormKind::Rename), "重命名动画")--
                @button(Action::Duplicate, "复制动画")--
                ~{AnimationWriteControls::ModelClipMenu} @button(Action::Open(FormKind::Event), "添加事件")--
                @button(Action::Open(FormKind::Trim), "裁剪动画")--
                @button(Action::Open(FormKind::Scale), "缩放时长")--
                ~{AnimationWriteControls::ModelClipMenu} @button(Action::Mix, "组合动作")--
                ~{AnimationWriteControls::ModelClipMenu} @button(Action::Quality, "检查全部动作")--
                super::components::AnimationDirectSourceControls @super::scene::button("重载动作", AnimationAction::Reload)--
                Node { height: px(1), margin: UiRect::vertical(px(2)) } BackgroundColor(colors::COPPER_BORDER_WEAK)--
                @button(Action::Delete, "删除动画")
            ]--
            @form_row(FormKind::Rename, bsn! { Children [@field(Field::Name)] })--
            @form_row(FormKind::Trim, bsn! { Children [@caption("裁剪为新片段", colors::TEXT_MUTED)-- @field(Field::Start)-- @field(Field::End)] })--
            @form_row(FormKind::Scale, bsn! { Children [@field(Field::Duration)] })--
            @form_row(FormKind::Event, events::inputs())
        ]
    }
}

fn clip_fields<'a>(state: &'a AnimationEditorState, scene: Option<&'a SceneTimelineHost>) -> (&'a str, f32) {
    if let Some(scene) = scene { return (&scene.view.clip_name, scene.view.duration); }
    let session = state.current().expect("片段已复验");
    (&session.document.clips[session.clip].name, session.metadata.durations[session.clip])
}

/// 同一表单负责秒数、区间及操作校验，只有写入历史时才区分目标文档。
fn apply_form(
    form: &Form, state: &mut AnimationEditorState, scene: Option<&mut SceneTimelineHost>,
    first: &str, end: Option<&str>,
) -> Result<(), String> {
    let (name, duration) = clip_fields(state, scene.as_deref());
    let seconds = |text: &str| text.trim().parse::<f32>().ok().filter(|v| v.is_finite()).ok_or("请输入有效的秒数");
    let command = match form.kind {
        FormKind::Event => return Err("动画事件需要确认事件参数".into()),
        FormKind::Rename => {
            let first = first.trim();
            if first.is_empty() { return Err("动画名称不能为空".into()); }
            if first == name { return Ok(()); }
            SceneClipCommand::Rename(first.to_owned())
        }
        FormKind::Trim => {
            let start = seconds(first)?;
            let end = seconds(end.unwrap_or_default())?;
            if start < 0.0 || start >= end || end > duration {
                return Err(format!("起点须早于终点，两者须在 0 至 {duration} 秒内"));
            }
            SceneClipCommand::Trim { start, end }
        }
        FormKind::Scale => {
            let target = seconds(first)?;
            if target <= 0.0 { return Err("目标时长须大于 0 秒".into()); }
            if target == duration { return Err("请输入与当前时长不同的秒数".into()); }
            SceneClipCommand::ScaleDuration(target)
        }
    };
    if let Some(scene) = scene {
        scene.command = Some(command);
    } else {
        let ClipTarget::Model { id: Some(id), .. } = form.target else { return Err("请选择动画片段".into()); };
        let command = match command {
            SceneClipCommand::Rename(name) => {
                let name = state.current().expect("片段已复验").document.renamed_clip_name(id, &name)?;
                Command::RenameClip { id, name }
            }
            SceneClipCommand::Trim { start, end } => Command::TrimClip { id, start, end },
            SceneClipCommand::ScaleDuration(duration) => Command::ScaleClipDuration { id, duration },
            _ => unreachable!("只提交表单中的动作"),
        };
        state.pending = Some(PendingAction::Command(command));
        state.changed();
    }
    Ok(())
}

pub(super) fn input(
    mut context: ParamSet<(AnimationContext, Option<ResMut<InputFocus>>)>,
    preview: Res<AssetPreviewState>,
    media: Res<AssetPreviewWorkspace>,
    mut state: ResMut<AnimationEditorState>,
    mut management: ResMut<ClipManagement>,
    scene: Option<ResMut<SceneTimelineHost>>,
    buttons: Query<(&ClipButton, &EditorButtonClick, &ChildOf), Changed<EditorButtonClick>>,
    rows: Query<(Entity, &FormKind, &ChildOf)>,
    parents: Query<&ChildOf>,
    mut fields: Query<(Entity, &mut EditableText, &Field)>,
    keys: Option<Res<ButtonInput<KeyCode>>>,
    dismiss: Query<&EditorButtonClick, (With<Backdrop>, Changed<EditorButtonClick>)>,
) {
    let mut scene = scene.filter(|scene| scene.open);
    let (same_source, accepts_input, composing) = {
        let context = context.p0();
        (state.visible && !context.host.weights_own_viewport && !context.host.geometry_owns_viewport
            && (media.animation_target(context.host.tab).is_none() || state.timeline_shown())
            && context.source_matches(&state, &preview, &media, context.host.asset_root()),
            (scene.is_some() || context.available(&preview, &media)) && !context.guard.blocked() && !context.host.scene_dragging
            && context.numeric.as_ref().is_none_or(|input| input.entity.is_none())
            && context.numeric_text.as_ref().is_none_or(|input| input.entity.is_none()),
            context.text.as_ref().is_some_and(|guard| guard.block_shortcuts))
    };
    // 鼠标释放保护或暂时失焦只暂停输入，表单草稿继续绑定原文件与片段。
    let selected = (scene.is_some() || same_source).then(|| target(&state, scene.as_deref())).flatten();
    let revision = scene.as_deref().map_or(state.revision, |scene| scene.button_binding());
    let mut focus = context.p1();
    // 公共时间轴在按下时上报标记。释放保护结束前保留原请求，文档或动作一旦换代则取消。
    if management.event_request.as_ref().is_some_and(|(target, _, source)| Some(*target) != selected
        || state.current().is_none_or(|s| !source.ptr_eq(&std::sync::Arc::downgrade(&s.document)))) {
        management.event_request = None;
    }
    if management.menu.is_some_and(|target| selected != Some(target))
        || management.form.as_ref().is_some_and(|form| selected != Some(form.target)
        || form.event.as_ref().is_some_and(|e| !e.matches(&state))
        || fields.get(form.first).is_err() || form.end.is_some_and(|e| fields.get(e).is_err())) {
        close(&mut management, focus.as_deref_mut());
    }
    let Some(selected) = selected else { return; };
    if !accepts_input { return; }
    let requested = management.event_request.take().map(|(_, slot, _)| slot);
    // 浮层展开时由遮罩阻止穿透，仅在关闭帧占用全局释放门，避免挡住菜单自身的下一次按下。
    if management.open() && !composing && (dismiss.iter().any(|click| click.is_clicked())
        || keys.as_ref().is_some_and(|keys| keys.just_pressed(KeyCode::Escape))) {
        state.mouse_owned = true;
        close(&mut management, focus.as_deref_mut());
        return;
    }
    let clicked = buttons.iter().find_map(|(button, click, parent)|
        (click.is_clicked() && button.revision == revision).then_some((button.action, parent.parent())));
    if let Some(form) = management.form.as_mut() {
        let hit = clicked.filter(|(_, parent)| *parent == form.row || parents.iter_ancestors(*parent).any(|id| id == form.row))
            .map(|(action, _)| action);
        let keyboard = focus.as_deref().and_then(|focus| focus.get()).is_some_and(|id| form.owns(id))
            .then_some(keys.as_deref()).flatten();
        if hit == Some(Action::Cancel) {
            close(&mut management, focus.as_deref_mut());
            state.mouse_owned = true;
        } else if !composing && let Some(Action::StepEvent(next)) = hit {
            events::step(form, next, &mut state, &mut fields);
            state.mouse_owned = true;
        } else if !composing && (matches!(hit, Some(Action::Confirm | Action::RemoveEvent)) || keyboard.is_some_and(|keys|
            keys.just_pressed(KeyCode::Enter) || keys.just_pressed(KeyCode::NumpadEnter))) {
            let Ok((_, first, _)) = fields.get(form.first) else { return; };
            let end = form.end.and_then(|id| fields.get(id).ok()).map(|(_, field, _)| field);
            if first.is_composing() || end.is_some_and(|field| field.is_composing()) { return; }
            let first = first.value().to_string();
            let end = end.map(|field| field.value().to_string());
            let result = if let Some(event) = &form.event {
                event.apply(&mut state, &fields, &first, end.as_deref(), hit == Some(Action::RemoveEvent))
            } else {
                apply_form(form, &mut state, scene.as_deref_mut(), &first, end.as_deref())
            };
            match result {
                Ok(()) => close(&mut management, focus.as_deref_mut()),
                Err(error) => form.error = error,
            }
            state.mouse_owned = true;
        }
        return;
    }
    if requested.is_some() || clicked.is_some_and(|(action, _)| action == Action::Open(FormKind::Event))
        && management.menu == Some(selected) {
        let Some((row, _, _)) = rows.iter().find(|(_, mode, _)| **mode == FormKind::Event) else { return; };
        let Some(form) = events::open(selected, row, requested, &mut state, &parents, &mut fields) else { return; };
        if let Some(focus) = focus.as_deref_mut() { focus.set(form.first, FocusCause::Navigated); }
        management.menu = None;
        management.form = Some(form);
        state.playing = false;
        state.mouse_owned = true;
        state.changed();
        return;
    }
    let Some((action, controls)) = clicked else { return; };
    if action == Action::Toggle {
        management.menu = management.menu.is_none().then_some(selected);
        state.mouse_owned = true;
        return;
    }
    // 打开后若切换文件或片段，本次选择和迟到的释放都不能作用到新片段。
    if management.menu != Some(selected) { return; }
    let model = if let ClipTarget::Model { id, .. } = selected { id } else { None };
    if model.is_none() && scene.is_none() { return; }
    let command = match action {
        Action::Mix if model.is_some() && scene.is_none() => {
            super::mix::open(&mut state);
            None
        }
        Action::Quality if model.is_some() && scene.is_none() && !state.retargeting() => {
            management.menu = None;
            state.mouse_owned = true;
            super::quality::start(&mut state);
            return;
        }
        Action::Mix | Action::Quality | Action::Open(FormKind::Event) => return,
        Action::Open(kind) => {
            let Ok(menu) = parents.get(controls) else { return; };
            let Some((row, _, _)) = rows.iter().find(|(_, mode, parent)| **mode == kind && parent.parent() == menu.parent()) else { return; };
            let (name, duration) = clip_fields(&state, scene.as_deref());
            let duration = duration.to_string();
            let mut first = None;
            let mut end = None;
            for (id, mut field, slot) in &mut fields {
                if !parents.iter_ancestors(id).any(|parent| parent == row) { continue; }
                let value: &str = match slot {
                    Field::Name => name, Field::Start => "0",
                    Field::PoseName | Field::ControllerName | Field::EventName | Field::EventParams => continue,
                    Field::End | Field::Duration => &duration,
                };
                field.clear();
                field.editor.set_text(value);
                if *slot == Field::End { end = Some(id); } else {
                    first = Some(id);
                    field.queue_edit(TextEdit::SelectAll);
                }
            }
            let Some(first) = first else { return; };
            management.form = Some(Form { target: selected, kind, row, first, end, event: None, error: String::new() });
            if let Some(focus) = focus.as_deref_mut() { focus.set(first, FocusCause::Navigated); }
            None
        }
        Action::Duplicate | Action::Delete => {
            if let Some(scene) = scene.as_deref_mut() {
                scene.command = Some(if action == Action::Duplicate { SceneClipCommand::Duplicate } else { SceneClipCommand::Delete });
                None
            } else {
                model.map(|id| if action == Action::Duplicate { Command::DuplicateClip { id } } else { Command::DeleteClip { id } })
            }
        }
        Action::Toggle | Action::Confirm | Action::Cancel | Action::StepEvent(_) | Action::RemoveEvent => return,
    };
    management.menu = None;
    if scene.is_some() { return; }
    state.pending = command.map(PendingAction::Command);
    state.playing = false;
    state.mouse_owned = true;
    state.changed();
}

fn close(management: &mut ClipManagement, focus: Option<&mut InputFocus>) {
    management.menu = None;
    management.event_request = None;
    if let Some(form) = management.form.take()
        && let Some(focus) = focus.filter(|focus| focus.get().is_some_and(|id| form.owns(id)))
    {
        focus.clear();
    }
}

pub(super) fn sync(
    state: Res<AnimationEditorState>,
    management: Res<ClipManagement>,
    scene: Option<Res<SceneTimelineHost>>,
    mut commands: Commands,
    mut rows: Query<(Entity, &mut Node), With<FormKind>>,
    mut panels: Query<(&mut Node, Has<MenuList>, Has<ClipMenu>), (Or<(With<ClipMenu>, With<MenuList>, With<Backdrop>)>, Without<FormKind>)>,
    new_menus: Query<Entity, Added<ClipMenu>>,
    parents: Query<&ChildOf>,
    dock: Query<&ComputedNode, With<super::timeline_dock::Body>>,
    mut errors: Query<(&ChildOf, &mut Text), With<FormError>>,
    mut event_tools: Query<&mut Node, (With<events::Tools>, Without<FormKind>, Without<MenuList>, Without<ClipMenu>, Without<Backdrop>)>,
    mut buttons: Query<(Entity, &mut ClipButton, Has<InteractionDisabled>, Option<&mut EditorButtonClick>)>,
) {
    // 停靠区会裁切子节点。把透明遮罩挂到编辑器根，层级沿用文件菜单，实际菜单仍随时间轴移动。
    for entity in &new_menus {
        if let Some(root) = parents.iter_ancestors(entity).last() {
            commands.spawn((ChildOf(root), Backdrop, GlobalZIndex(425), InteractionButton,
                feathrise_editor_ui::EditorNoButtonBackground, FocusPolicy::Block,
                Node { display: Display::None, position_type: PositionType::Absolute,
                    left: px(0), top: px(0), width: percent(100), height: percent(100), ..default() }));
        }
    }
    for (mut panel, list, menu) in &mut panels {
        let shown = if list { management.menu.is_some() } else { management.open() };
        let display = if shown { Display::Flex } else { Display::None };
        if panel.display != display { panel.display = display; }
        if menu && shown {
            let width = if management.form.is_some() { percent(100) } else { px(170) };
            if panel.width != width { panel.width = width; }
            let height = dock.single().ok().filter(|size| !size.is_empty())
                .map_or(206.0, |size| (size.size().y * size.inverse_scale_factor() - 46.0).max(26.0));
            if panel.max_height != px(height) { panel.max_height = px(height); }
        }
    }
    let editing_event = management.form.as_ref().and_then(|form| form.event.as_ref()).is_some_and(|event| event.slot.is_some());
    for mut node in &mut event_tools {
        let display = if editing_event { Display::Flex } else { Display::None };
        if node.display != display { node.display = display; }
    }
    for (entity, mut row) in &mut rows {
        let show = management.form.as_ref().is_some_and(|form| form.row == entity);
        let desired = if show { Display::Flex } else { Display::None };
        if row.display != desired { row.display = desired; }
    }
    for (parent, mut text) in &mut errors {
        let error = management.form.as_ref().filter(|form| form.row == parent.parent()).map_or("", |form| form.error.as_str());
        if text.as_str() != error { **text = error.to_owned(); }
    }
    let scene = scene.as_deref().filter(|scene| scene.open);
    let selected = target(&state, scene);
    let revision = scene.map_or(state.revision, |scene| scene.button_binding());
    for (entity, mut button, disabled, click) in &mut buttons {
        let lock = selected.is_none_or(|target| matches!(target, ClipTarget::Model { id: None, .. }) && button.action != Action::Toggle)
            || management.form.is_some() && !matches!(button.action, Action::Confirm | Action::Cancel)
                && !(editing_event && matches!(button.action, Action::StepEvent(_) | Action::RemoveEvent));
        if lock != disabled {
            if lock { commands.entity(entity).insert(InteractionDisabled); }
            else { commands.entity(entity).remove::<InteractionDisabled>(); }
        }
        if button.revision != revision {
            if let Some(mut click) = click { click.invalidate(); }
            button.revision = revision;
        }
    }
}

#[cfg(feature = "validation")]
pub(super) fn original_button(world: &mut World, manage: bool) -> Option<Entity> {
    find_button(world, if manage { Action::Toggle } else { Action::Duplicate })
}

#[cfg(feature = "validation")]
fn find_button(world: &mut World, action: Action) -> Option<Entity> {
    use bevy::ui::ComputedNode;

    let binding = world.resource::<AnimationEditorState>().revision;
    world.query_filtered::<(Entity, &ClipButton, &ComputedNode, &InheritedVisibility), Without<InteractionDisabled>>()
        .iter(world)
        .find_map(|(entity, button, layout, visibility)| {
            (button.revision == binding && button.action == action
                && layout.size().min_element() > 1.0 && visibility.get()).then_some(entity)
        })
}

#[cfg(test)]
#[test]
fn scene_menu_routes_only_to_the_bound_clip_and_does_not_write_a_model() {
    let (mut app, _, _) = crate::editor_tests::app_context();
    app.insert_resource(SceneTimelineHost { open: true, editable: true, editing: true, identity: Some(3), ..default() })
        .init_resource::<ClipManagement>().add_systems(Update, (input, sync).chain());
    let menu = app.world_mut().spawn((ClipMenu, Node::default())).id();
    let controls = app.world_mut().spawn((MenuList, Node::default(), ChildOf(menu))).id();
    let click = |app: &mut App, action, identity: u64| {
        app.world_mut().spawn((ClipButton { action, revision: !identity }, EditorButtonClick::triggered(), ChildOf(controls)));
        app.update();
    };
    click(&mut app, Action::Toggle, 3);
    assert!(app.world().resource::<ClipManagement>().open());
    app.world_mut().resource_mut::<SceneTimelineHost>().identity = Some(5);
    click(&mut app, Action::Delete, 3);
    assert!(app.world().resource::<SceneTimelineHost>().command.is_none());
    click(&mut app, Action::Toggle, 5);
    click(&mut app, Action::Duplicate, 5);
    assert!(matches!(app.world().resource::<SceneTimelineHost>().command, Some(SceneClipCommand::Duplicate)));
    assert!(app.world().resource::<AnimationEditorState>().pending.is_none());
}

#[cfg(test)]
#[test]
fn clip_forms_use_the_current_duration_and_write_only_the_target_clip() {
    let mut state = AnimationEditorState::default();
    let mut scene = SceneTimelineHost { open: true, editing: true, identity: Some(7), ..default() };
    scene.view.duration = 4.0;
    let mut form = Form { target: ClipTarget::Scene(7), kind: FormKind::Trim, row: Entity::PLACEHOLDER,
        first: Entity::PLACEHOLDER, end: None, event: None, error: String::new() };
    assert!(apply_form(&form, &mut state, Some(&mut scene), "1", Some("5")).is_err());
    assert!(scene.command.is_none());
    apply_form(&form, &mut state, Some(&mut scene), "1", Some("3")).unwrap();
    assert!(matches!(scene.command.take(), Some(SceneClipCommand::Trim { start: 1., end: 3. })));
    form.kind = FormKind::Scale;
    apply_form(&form, &mut state, Some(&mut scene), "6", None).unwrap();
    assert!(matches!(scene.command.take(), Some(SceneClipCommand::ScaleDuration(6.))));
    assert!(state.pending.is_none());
}

#[cfg(test)]
#[test]
fn clip_form_keeps_input_across_mouse_guard_and_rejects_an_inverted_range() {
    use feathrise_editor_core::SceneEditorNumericScrubMouseGuard;
    let (mut app, _, _) = crate::editor_tests::app_context();
    app.init_resource::<ClipManagement>().add_systems(Update, (crate::control::input, input, sync).chain());
    let world = app.world_mut();
    let menu = world.spawn((ClipMenu, Node::default())).id();
    let controls = world.spawn((MenuList, Node::default(), ChildOf(menu))).id();
    let row = world.spawn((FormKind::Trim, Node::default(), ChildOf(menu))).id();
    let first = world.spawn((Field::Start, EditableText::new(""), ChildOf(row))).id();
    world.spawn((Field::End, EditableText::new(""), ChildOf(row)));
    let click = |app: &mut App, parent, action| {
        let binding = app.world().resource::<AnimationEditorState>().revision;
        app.world_mut().spawn((ClipButton { action, revision: binding }, EditorButtonClick::triggered(), ChildOf(parent)));
        app.update();
    };
    click(&mut app, controls, Action::Duplicate);
    assert!(app.world().resource::<AnimationEditorState>().pending.is_none());
    click(&mut app, menu, Action::Toggle);
    app.update();
    assert!(!app.world().resource::<AnimationEditorState>().mouse_owned, "菜单空闲时不得持有全局鼠标门");
    app.world_mut().spawn((Backdrop, EditorButtonClick::triggered()));
    app.update();
    assert!(!app.world().resource::<ClipManagement>().open());
    assert!(app.world().resource::<AnimationEditorState>().mouse_owned);
    click(&mut app, menu, Action::Toggle);
    assert_eq!(app.world().get::<Node>(controls).unwrap().display, Display::Flex);
    click(&mut app, controls, Action::Open(FormKind::Trim));
    assert_eq!(app.world().get::<Node>(controls).unwrap().display, Display::None);
    app.world_mut().get_mut::<EditableText>(first).unwrap().editor.set_text("5");
    app.world_mut().resource_mut::<SceneEditorNumericScrubMouseGuard>().advance(true, false, false);
    app.update();
    assert_eq!(app.world().resource::<ClipManagement>().form.as_ref().unwrap().first, first);
    app.world_mut().resource_mut::<SceneEditorNumericScrubMouseGuard>().advance(false, false, false);
    click(&mut app, row, Action::Confirm);
    assert!(!app.world().resource::<ClipManagement>().form.as_ref().unwrap().error.is_empty());
    click(&mut app, row, Action::Cancel);
    assert_eq!(app.world().get::<Node>(menu).unwrap().display, Display::None);
    assert!(app.world().resource::<ClipManagement>().form.is_none());
    let state = app.world().resource::<AnimationEditorState>();
    assert!(state.pending.is_none());
    assert!(!state.current().unwrap().dirty());
}
