//! 场景动画使用公共时间轴，当前帧的变换与材质由对象属性栏编辑。

use bevy::{prelude::*, text::{FontSourceTemplate, FontWeight}, ui::{FocusPolicy, InteractionDisabled}};
use feathrise_editor_ui::{
    ActiveNumericInput, ActiveNumericInputScrub, InteractionButton, NumericInputDisabled, NumericInputScrubConfig,
    NumericInputSetValue, NumericInputSpec, NumericInputValue, NumericScrubFieldOptions, NumericScrubFieldStyle,
    NumericValue, UiInteraction, animation_timeline as timeline, colors, metrics,
};
use feathrise_scene_content::SceneId;
use crate::{
    authoring::{EditorAuthoringSession, scene_motion::{SceneMotionPlayback, SceneMotionTrack}},
    resources::SceneEditorState,
    ui::{scene::FONT_PATH, tooltips::{EditorTooltipTarget, TooltipAction}},
};
use super::{Channel, Context, SceneMotionButton, SceneMotionField, Workbench, keys, overview, preview, tree};

use feathrise_editor_ui::animation_timeline::{
    icons::{Icon, icon},
    panel::{self, Action, Host, PanelKeys, PanelRow, PanelState},
};
use std::sync::Arc;

#[derive(Component, Clone, Copy)]
enum Panel { Entry, CopyId, Workbench, Create, Options }
#[derive(Component, Clone, Copy)]
enum Caption { Subject, AutoPlay, Pending }
#[derive(Component, Clone, Copy)]
struct Slot(SceneMotionField);
#[derive(Component, Clone, Copy, Default)] pub(super) struct SceneTimelineDock;
#[derive(Component, Clone, Copy, Default)] pub(super) struct SceneTimelineSplitter;
#[derive(Component)]
pub(super) struct FieldTarget(pub(super) SceneId, pub(super) String);

impl SceneMotionField {
    fn label(self) -> &'static str {
        use SceneMotionField::*;
        match self {
            Frame => "当前帧",
            EndFrame => "结束帧",
        }
    }

    fn value(self, state: &Workbench, duration: f32) -> f32 {
        let seconds = match self { Self::Frame => state.seconds, Self::EndFrame => f64::from(duration) };
        (seconds * f64::from(state.clock.fps)).round() as f32
    }
}

fn label(text: &str, tone: Color) -> impl Scene {
    bsn! {
        Text(text)
        TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)),
            font_size: px(metrics::FONT_CONTROL) }
        TextColor(tone) ~{FocusPolicy::Pass}
    }
}

fn button_shell(action: SceneMotionButton) -> impl Scene {
    bsn! {
        InteractionButton ~{action}
        Node { height: px(26), padding: UiRect::horizontal(px(6)), flex_shrink: 0.0,
            align_items: AlignItems::Center, justify_content: JustifyContent::Center,
            border: px(1), border_radius: BorderRadius::all(px(2)) }
        BackgroundColor(colors::SLOT_BG) BorderColor::all(colors::COPPER_BORDER_WEAK)
    }
}

fn button(action: SceneMotionButton, text: &str) -> impl Scene {
    bsn! { @button_shell(action) Children [@label(text, colors::TEXT_PRIMARY)] }
}

fn dock_button(action: SceneMotionButton, icon: bool, content: impl Scene) -> impl Scene {
    bsn! {
        InteractionButton ~{action} ~{timeline::control_node(icon)}
        BackgroundColor(timeline::CONTROL_BG) BorderColor::all(timeline::GRID)
        Children [@content]
    }
}

pub(in crate::ui) fn entry() -> impl Scene {
    bsn! {
        ~{Panel::Entry}
        @row()
        Node { display: Display::None, flex_shrink: 0.0 }
        Children [
            @button(SceneMotionButton::Open, "编辑场景动画")
            --
            ~{Panel::CopyId} @button(SceneMotionButton::CopyId, "复制动画 ID")
        ]
    }
}

fn slot(field: SceneMotionField) -> impl Scene {
    bsn! { ~{Slot(field)}
        Node { flex_grow: 1.0, flex_basis: px(99), min_width: px(0), height: px(timeline::CONTROL_HEIGHT) }
    }
}

fn row() -> impl Scene {
    bsn! {
        Node { width: percent(100), min_width: px(0), flex_wrap: FlexWrap::Wrap,
            column_gap: px(4), row_gap: px(3), align_items: AlignItems::Center }
    }
}

pub(in crate::ui) fn workbench() -> impl Scene {
    use SceneMotionButton::*;
    // 长片名在可用宽度内显示，窄窗口换行时操作组仍靠右。
    let header = bsn! {
        @row() Node { flex_shrink: 0.0, row_gap: px(4) }
        Children [
            ~{Caption::Subject} @label("场景动画", timeline::TEXT)
                TextFont { font_size: px(metrics::FONT_BODY), weight: FontWeight::BOLD }
                TextLayout::no_wrap()
                Node { flex_grow: 1.0, flex_basis: px(82), min_width: px(0), overflow: Overflow::clip_x() }--
            Node { align_items: AlignItems::Center, justify_content: JustifyContent::FlexEnd,
                flex_wrap: FlexWrap::Wrap, row_gap: px(4), column_gap: px(4), min_width: px(0),
                max_width: percent(100), margin: UiRect::left(Val::Auto) }
            Children [
                // 提示与右侧按钮共用换行区域，避免待插帧文字竖排挤占通道。
                ~{Panel::Options} ~{Caption::Pending} @label("", timeline::ACCENT)
                    Node { flex_shrink: 0.0 } TextLayout::no_wrap()--
                ~{Panel::Create} @dock_button(Add, false, label("新建动画", timeline::TEXT))--
                ~{Panel::Options} @dock_button(ResetPose, false, label("还原当前帧", timeline::TEXT))--
                @dock_button(Close, true, icon(Icon::Close, timeline::TEXT))
                    ~{EditorTooltipTarget(TooltipAction::TimelineControl("关闭动画"))}
            ]
        ]
    };
    let auto_play = bsn! { ~{Caption::AutoPlay} @label("手动播放", timeline::TEXT) };
    let tools = bsn! {
        ~{Panel::Options} @row() Node { flex_shrink: 0.0, column_gap: px(9), row_gap: px(5) }
        Children [
            @dock_button(ToggleAutoPlay, false, auto_play)--
            @slot(SceneMotionField::Frame)-- @slot(SceneMotionField::EndFrame)
        ]
    };
    let shared = panel::panel(Host::Scene, header, tools, ());
    bsn! {
        ~{Panel::Workbench} SceneTimelineDock @timeline::dock() Children [
            SceneTimelineSplitter @timeline::dock_splitter()-- @timeline::dock_body() Children [@shared]
        ]
    }
}

pub(super) fn install(app: &mut App) {
    app.add_systems(Update, (spawn_fields, preview::apply, sync).chain()
        .after(crate::viewport::placement_move::handle_placement_move)
        // 接管同一个渲染根前，让场景时间轴先归还原姿态。
        .before(crate::ui::asset_preview::documents::cinematic::apply_preview)
        .in_set(crate::SceneEditorSystemSet::Presentation));
}

fn spawn_fields(mut commands: Commands, assets: Res<AssetServer>, slots: Query<(Entity, &Slot), Added<Slot>>) {
    for (slot, &Slot(field)) in &slots {
        let minimum = if field == SceneMotionField::EndFrame { 1.0 } else { 0.0 };
        let spec = NumericInputSpec::f32(0).with_step(NumericValue::F32(1.0)).with_step_buttons(false)
            .with_live_update(false).with_replace_on_first_key(true).with_min(NumericValue::F32(minimum));
        let options = NumericScrubFieldOptions::new(
            field.label(), "", NumericValue::F32(0.0), spec,
            NumericInputScrubConfig::linear(4.0, 1.0, minimum, f32::MAX / 2.0, 1.0),
        ).with_style(NumericScrubFieldStyle {
            width: 99.0, height: timeline::CONTROL_HEIGHT, border_radius: 3.0, column_gap: 3.0,
            label_font_size: metrics::FONT_CONTROL, value_font_size: metrics::FONT_CONTROL,
            ..default()
        });
        let font = feathrise_editor_core::editor_font(&assets, FONT_PATH);
        commands.entity(slot).with_children(|slot| {
            let root = timeline::spawn_frame_scrub_field(slot, field, font, options);
            slot.commands().entity(root).insert(NumericInputDisabled)
                .entry::<Node>().and_modify(|mut node| {
                    node.width = percent(100);
                    node.min_width = px(0);
                });
        });
    }
}

/// 面板在可见区二分关键帧时间；适配器只借用不可变轨道和选区快照。
struct SceneKeys { track: Arc<SceneMotionTrack>, channel: Channel, selection: keys::Selection }

impl PanelKeys for SceneKeys {
    fn len(&self) -> usize { self.channel.keys(&self.track).len() }
    fn time(&self, index: usize) -> f32 { self.channel.keys(&self.track)[index].time }
    fn selected(&self, index: usize) -> bool {
        self.selection.get(&self.track.placement_id).is_some_and(|s| s.contains(self.channel.index(), self.time(index)))
    }
}

pub(super) fn project(
    context: Context, editor: Res<SceneEditorState>, session: Res<EditorAuthoringSession>,
    mut workbench: ResMut<Workbench>, mut view: ResMut<tree::SceneTimeline>,
    focus: (Option<Res<ActiveNumericInput>>, Option<Res<ActiveNumericInputScrub>>, Option<Res<crate::resources::EditorTextInputGuard>>),
    text_focus: super::TextFocus,
    menu: Res<crate::ui::scene_context_menu::SceneContextMenuState>,
    mut retirement: ResMut<crate::authoring::AuthoringRetirement>, mut panels: Query<(&Host, &mut PanelState)>,
) {
    let Some((_, mut panel)) = panels.iter_mut().find(|(host, _)| **host == Host::Scene) else { return; };
    let active = context.scene(&editor, &session).and_then(|scene| {
        let motion = &session.draft.as_ref()?.motion;
        let clip = motion.active_clip_id()?;
        (workbench.scene.as_ref() == Some(scene) && workbench.clip_id.as_deref() == Some(clip)).then_some((scene, motion, clip))
    });
    panel.identity = view.bind(active.map(|(scene, motion, clip)| (motion.source.clone(), scene.clone(), clip.to_owned(), session.revision)));
    panel.rows.clear();
    panel.controls.clear();
    panel.row_count = 0;
    let Some((_, motion, _)) = active else { panel.can_seek = false; panel.editable = false; panel.can_start = false; return; };
    if workbench.selection_revision != Some(session.revision) {
        // 撤销、重做或外部编辑会使旧区间对应不同键，不能把旧选择投射到新作者快照。
        retirement.push(std::mem::take(&mut workbench.keys));
        workbench.selection_revision = Some(session.revision);
    }
    let selected = context.record(&editor, &session);
    let timing = motion.timing();
    panel.can_seek = context.can_edit(&editor, &session) && !menu.owns_mouse() && !workbench.editing_keys();
    panel.editable = panel.can_seek && !workbench.playing;
    let focus_free = focus.0.as_ref().is_none_or(|s| s.entity.is_none()) && focus.1.as_ref().is_none_or(|s| s.entity.is_none())
        && focus.2.as_ref().is_none_or(|s| !s.block_shortcuts);
    panel.can_start = panel.can_seek && focus_free;
    panel.allow_shortcuts = focus_free && !text_focus.active() && !menu.owns_mouse();
    panel.position = workbench.seconds as f32;
    panel.duration = timing.duration_seconds;
    panel.playing = workbench.playing;
    panel.playback_mode = match timing.playback { SceneMotionPlayback::Once => "单次", SceneMotionPlayback::Loop => "循环", SceneMotionPlayback::PingPong => "往返" };
    panel.fps = workbench.clock.fps;
    panel.speed = workbench.clock.speed;
    panel.viewport = view.viewport;
    panel.row_count = view.len();
    for binding in view.bindings() {
        let id = binding.id(&context, &session);
        let record = context.placement(&session, &binding.placement);
        let selectable = record.is_some_and(|record| Context::can_target(record)
            && binding.channel.is_none_or(|channel| channel.supported_by(record)));
        let selected = selected.is_some_and(|(_, current)| current.id == binding.placement)
            && binding.channel.is_none_or(|c| workbench.keys_channel(c));
        let label = binding.channel.map_or_else(|| record.map_or(binding.placement.as_str(), overview::name).to_owned(),
            |channel| timeline::channel_caption(channel.path()));
        let keys = binding.channel.zip(motion.shared_track(&binding.placement)).map(|(channel, track)|
            Arc::new(SceneKeys { track, channel, selection: workbench.keys.clone() }) as Arc<dyn PanelKeys>);
        panel.rows.push(PanelRow { id, label, selected, selectable, expanded: binding.channel.is_none().then_some(binding.expanded), keys });
    }
    use Action::*;
    let seek = panel.can_seek;
    let edit = panel.editable;
    let can_insert = selected.is_some_and(|(scene, record)|
        workbench.can_pose(scene, &record.id) && workbench.has_keying_tracks(record));
    let chosen = !workbench.keys.is_empty();
    let paste = workbench.clipboard.as_ref().is_some_and(|c| Arc::ptr_eq(&c.source, &motion.source));
    let keyed = selected.and_then(|(_, record)| motion.get(&record.id)).is_some_and(|track|
        Channel::ALL.into_iter().any(|c| workbench.keys_channel(c) && !c.keys(track).is_empty()));
    panel.controls.extend([(First, seek), (PreviousFrame, seek), (Play, seek), (NextFrame, seek), (Last, seek), (PlaybackMode, seek), (Fps, seek), (Speed, seek),
        (PreviousPage, seek), (NextPage, seek), (Fit, seek), (ZoomIn, seek), (ZoomOut, seek), (PreviousKey, edit && keyed),
        (NextKey, edit && keyed), (InsertKey, edit && can_insert), (DeleteKeys, edit && chosen), (Copy, edit && chosen), (Paste, edit && paste),
        (Undo, edit && !session.undo.is_empty()), (Redo, edit && !session.redo.is_empty())]);
}

fn sync(
    mut commands: Commands, editor: Res<SceneEditorState>, session: Res<EditorAuthoringSession>, context: Context, state: Res<Workbench>,
    dock: Res<feathrise_editor_core::animation_timeline::DockLayout>,
    parent: Query<&ComputedNode, With<crate::ui::vegetation_preset_editor::PresetWorkspaceScenePage>>,
    mut panels: Query<(&mut Node, &Panel)>, mut captions: Query<(&mut Text, &Caption)>,
    mut buttons: Query<(Entity, &SceneMotionButton, Has<InteractionDisabled>, &UiInteraction, &mut BackgroundColor), With<InteractionButton>>,
    fields: Query<(Entity, &SceneMotionField, &NumericInputValue, Has<NumericInputDisabled>, Option<&FieldTarget>)>,
    active: Res<ActiveNumericInput>, scrub: Res<ActiveNumericInputScrub>, mut values: MessageWriter<NumericInputSetValue>,
) {
    let scene = context.scene(&editor, &session);
    let selected = context.record(&editor, &session);
    let selected_clip = scene.and_then(|scene| context.browser.selected_scene_animation(scene))
        .filter(|id| session.draft.as_ref().is_some_and(|draft| draft.motion.clip_name_for(id).is_some()));
    let show_entry = selected.is_some() || selected_clip.is_some()
        || scene.is_some_and(|scene| context.browser.is_main_glb_selected(scene));
    let opened = state.scene.as_ref().zip(scene).is_some_and(|(a, b)| a == b);
    let motion = session.draft.as_ref().map(|draft| &draft.motion);
    let active_clip = motion.and_then(|motion| motion.active_clip_id());
    let created = opened && active_clip.is_some() && state.clip_id.as_deref() == active_clip;
    let timing = motion.map(|motion| motion.timing()).unwrap_or_default();
    let duration = timing.duration_seconds;
    let editing = opened && context.can_edit(&editor, &session) && !state.editing_keys();
    let can_pose = editing && selected.is_some_and(|(scene, record)| state.can_pose(scene, &record.id));
    let can_add = editing && motion.is_some_and(|motion| motion.available()) && !created;
    let dirty_transform = state.draft.position.is_some() || state.draft.rotation.is_some() || state.draft.scale.is_some();
    let dirty_material = !state.draft.material.is_empty();
    let dirty_pose = dirty_transform || dirty_material;
    for (mut node, panel) in &mut panels {
        if matches!(panel, Panel::Workbench) && let Ok(parent) = parent.single() { node.height = px(dock.height(parent.size().y * parent.inverse_scale_factor())); }
        let visible = match panel { Panel::Entry => show_entry, Panel::CopyId => selected_clip.is_some(), Panel::Workbench => opened, Panel::Create => opened && !created, Panel::Options => created };
        node.display = if visible { Display::Flex } else { Display::None };
    }
    use SceneMotionButton::*;
    for (entity, button, disabled, interaction, mut background) in &mut buttons {
        let enabled = match *button {
            Open => show_entry && context.can_edit(&editor, &session)
                && (!opened || selected_clip.is_some_and(|id| Some(id) != state.clip_id.as_deref())),
            CopyId => selected_clip.is_some() && context.can_edit(&editor, &session),
            Close => editing, Add => can_add, ResetPose => can_pose && dirty_pose, ToggleAutoPlay => editing && created,
            #[cfg(feature = "validation")] _ => false,
        };
        if enabled == disabled {
            if enabled { commands.entity(entity).remove::<InteractionDisabled>(); }
            else { commands.entity(entity).insert(InteractionDisabled); }
        }
        let selected = matches!(*button, ToggleAutoPlay) && timing.auto_play;
        let color = match *button {
            Add | ResetPose | Close | ToggleAutoPlay => timeline::control_background(enabled, *interaction, selected),
            _ if !enabled => colors::SLOT_BG_DISABLED,
            _ if *interaction == UiInteraction::Pressed => colors::SELECT_BG_PRESSED,
            _ if *interaction == UiInteraction::Hovered => colors::SELECT_BG_HOVER,
            _ => colors::SLOT_BG,
        };
        if background.0 != color { background.0 = color; }
    }
    for (entity, field, current, disabled, binding) in &fields {
        let enabled = editing && created;
        if enabled == disabled {
            if enabled { commands.entity(entity).remove::<NumericInputDisabled>(); }
            else { commands.entity(entity).insert(NumericInputDisabled); }
        }
        // 数值输入异步提交时，前一个片段的字段禁止落到新片段。
        let bound = scene.zip(active_clip).filter(|_| enabled);
        let rebound = binding.map(|binding| (&binding.0, binding.1.as_str())) != bound;
        if rebound {
            if let Some((scene, id)) = bound { commands.entity(entity).insert(FieldTarget(scene.clone(), id.to_owned())); }
            else { commands.entity(entity).remove::<FieldTarget>(); }
        } else if active.entity == Some(entity) || scrub.entity == Some(entity) { continue; }
        let value = field.value(&state, duration);
        if rebound || current.0.as_f32() != Some(value) {
            values.write(NumericInputSetValue { entity, value: NumericValue::F32(value), cancel_edit: true });
        }
    }
    let clip_name = motion.and_then(|motion| motion.clip_name()).unwrap_or("场景动画");
    for (mut text, caption) in &mut captions {
        let value = match caption {
            Caption::Subject => clip_name.to_owned(),
            Caption::AutoPlay => if timing.auto_play { "自动播放" } else { "手动播放" }.into(),
            Caption::Pending if dirty_material && dirty_transform => "变换与材质待插帧".into(),
            Caption::Pending if dirty_material => "材质待插帧".into(),
            Caption::Pending if state.draft.scale.is_some() => "变换待插帧".into(),
            Caption::Pending => match (state.draft.position.is_some(), state.draft.rotation.is_some()) {
                (true, true) => "位置和旋转待插帧", (true, false) => "位置待插帧",
                (false, true) => "旋转待插帧", (false, false) => "",
            }.into(),
        };
        if text.0 != value { text.0 = value; }
    }
}
