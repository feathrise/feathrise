//! 场景只投影动画数据和能力。唯一面板负责控件、输入绑定及数值回显。

use bevy::{prelude::*, text::FontSourceTemplate, ui::{FocusPolicy, InteractionDisabled}};
use feathrise_editor_ui::{
    ActiveNumericInput, ActiveNumericInputScrub, InteractionButton, UiInteraction,
    animation_timeline as timeline, colors, metrics,
};
use crate::{
    authoring::{EditorAuthoringSession, scene_motion::{SceneMotionPlayback, SceneMotionTrack}},
    resources::SceneEditorState,
    ui::scene::FONT_PATH,
};
use super::{Channel, Context, SceneMotionButton, Workbench, keys, overview, preview, tree};

use feathrise_editor_animation_model::{
    assembly::{SceneCurve, SceneCurveTrack, SceneTimelineHost}, types::AnimationView,
};
#[cfg(feature = "validation")]
pub(super) use feathrise_editor_animation_model::assembly::{AnimationDock as SceneTimelineDock, AnimationSplitter as SceneTimelineSplitter};
use feathrise_editor_ui::animation_timeline::panel::{Action, Host, PanelKeys, PanelRow, PanelState};
use std::sync::Arc;

#[derive(Component, Clone, Copy)]
enum Panel { Entry, CopyId, Options }
#[derive(Component, Clone, Copy, Default)]
struct AutoPlayCaption;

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

pub(in crate::ui) fn entry() -> impl Scene {
    bsn! {
        ~{Panel::Entry}
        @row()
        Node { display: Display::None, flex_shrink: 0.0 }
        Children [
            @button(SceneMotionButton::Open, "编辑场景动画")
            --
            ~{Panel::CopyId} @button(SceneMotionButton::CopyId, "复制动画 ID")--
            // 工程启动时的触发方式属于场景属性，不能挤掉公共面板的姿势和帧范围。
            ~{Panel::Options} @button_shell(SceneMotionButton::ToggleAutoPlay)
            Children [AutoPlayCaption @label("手动播放", colors::TEXT_PRIMARY)]
        ]
    }
}

fn row() -> impl Scene {
    bsn! {
        Node { width: percent(100), min_width: px(0), flex_wrap: FlexWrap::Wrap,
            column_gap: px(4), row_gap: px(3), align_items: AlignItems::Center }
    }
}

pub(super) fn install(app: &mut App) {
    app.add_systems(Update, (preview::apply, sync).chain()
        .after(crate::viewport::placement_move::handle_placement_move)
        // 接管同一个渲染根前，让场景时间轴先归还原姿态。
        .before(crate::ui::asset_preview::documents::cinematic::apply_preview)
        .in_set(crate::SceneEditorSystemSet::Presentation));
}

impl SceneCurveTrack for SceneMotionTrack {
    fn channel(&self, path: &str) -> Option<&feathrise_editor_animation_model::data::Channel> {
        self.curve(path)
    }

    fn sample_xyz(&self, path: &str, time: f32) -> [f32; 3] {
        let (position, _, scale) = self.sample(f64::from(time), [0.; 3], [0.; 3], [1.; 3]);
        if path == "translation" { position } else { scale }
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

fn pending_pose(state: &Workbench) -> &'static str {
    let transform = state.draft.position.is_some() || state.draft.rotation.is_some() || state.draft.scale.is_some();
    if !state.draft.material.is_empty() { return if transform { "变换与材质待插帧" } else { "材质待插帧" }; }
    if state.draft.scale.is_some() { return "变换待插帧"; }
    match (state.draft.position.is_some(), state.draft.rotation.is_some()) {
        (true, true) => "位置和旋转待插帧", (true, false) => "位置待插帧",
        (false, true) => "旋转待插帧", (false, false) => "",
    }
}

/// 数值输入跨帧，行、键或播放头变化即撤销还没松开的拖动。
#[derive(Default)]
pub(super) struct FieldBinding {
    target: Option<(u64, Option<usize>, Option<f32>, f32, bool)>,
    revision: u64,
}

pub(super) fn project(
    mut binding: Local<FieldBinding>,
    animation: Option<Res<feathrise_editor_animation_model::resources::AnimationEditorState>>,
    context: Context, editor: Res<SceneEditorState>, session: Res<EditorAuthoringSession>,
    mut workbench: ResMut<Workbench>, mut view: ResMut<tree::SceneTimeline>,
    focus: (Option<Res<ActiveNumericInput>>, Option<Res<ActiveNumericInputScrub>>, Option<Res<crate::resources::EditorTextInputGuard>>),
    text_focus: super::TextFocus, locale: Option<Res<feathrise_editor_ui::localization::EditorLocale>>,
    menu: Res<crate::ui::scene_context_menu::SceneContextMenuState>,
    mut host: ResMut<SceneTimelineHost>, mut retirement: ResMut<crate::authoring::AuthoringRetirement>, mut panels: Query<(&Host, &mut PanelState)>,
) {
    let scene = context.scene(&editor, &session).filter(|scene| workbench.scene.as_ref() == Some(*scene));
    let active = scene.and_then(|scene| {
        let motion = &session.draft.as_ref()?.motion;
        let clip = motion.active_clip_id()?;
        (workbench.clip_id.as_deref() == Some(clip)).then_some((scene, motion, clip))
    });
    let previous = host.open;
    host.open = scene.is_some();
    host.editable = host.open && context.can_edit(&editor, &session) && !menu.owns_mouse() && !workbench.editing_keys();
    host.identity = view.bind(active.map(|(scene, motion, clip)| (motion.source.clone(), scene.clone(), clip.to_owned(), session.revision)));
    host.command = None;
    host.can_reset = false;
    host.curve = None;
    host.path = None;
    host.editing = active.is_some() && workbench.editing;
    host.can_insert = false;
    host.can_interpolate = false;
    host.can_step = [false; 2];
    host.can_create = host.open && session.draft.as_ref().is_some_and(|draft| draft.motion.available());
    if !host.open && !previous { return; }
    let Some((_, mut panel)) = panels.iter_mut().find(|(host, _)| **host == Host::Animation) else { return; };
    if !host.open { *panel = PanelState::default(); return; }
    host.view = AnimationView {
        visible: true,
        clip_name: active.and_then(|(_, motion, _)| motion.clip_name()).unwrap_or("场景动画").to_owned(),
        ..default()
    };
    panel.identity = host.identity;
    panel.shared_document_commands = false;
    panel.active_channel = None;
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
    panel.can_seek = host.editable;
    panel.editable = host.editing && panel.can_seek && !workbench.playing;
    host.can_insert = selected.is_some_and(|(scene, record)| workbench.can_pose(scene, &record.id));
    host.can_reset = host.can_insert && !workbench.draft.is_empty();
    host.can_step = [false, true].map(|next| view.adjacent_node(&context, &editor, &session, next).is_some());
    host.view.clip_index = motion.active_clip_index().expect("已核对活动片段");
    host.view.clip_count = motion.clip_count();
    host.view.duration = timing.duration_seconds;
    host.view.position = workbench.seconds as f32;
    host.view.fps = workbench.clock.fps;
    host.view.editable = panel.editable;
    host.view.dirty = motion.dirty;
    host.view.busy = workbench.editing_keys();
    host.view.auto_key = animation.is_some_and(|state| state.auto_key);
    host.view.pose_dirty = host.can_reset;
    host.view.pose_bones = usize::from(host.can_reset);
    host.view.status = pending_pose(&workbench).to_owned();
    let focus_free = focus.0.as_ref().is_none_or(|s| s.entity.is_none()) && focus.1.as_ref().is_none_or(|s| s.entity.is_none())
        && focus.2.as_ref().is_none_or(|s| !s.block_shortcuts);
    panel.can_start = panel.can_seek && focus_free;
    panel.allow_shortcuts = focus_free && !text_focus.active() && !menu.owns_mouse();
    panel.position = workbench.seconds as f32;
    panel.duration = timing.duration_seconds;
    panel.playing = workbench.playing;
    panel.looping = timing.playback != SceneMotionPlayback::Once;
    let locale = locale.as_deref().copied().unwrap_or_default();
    if let Some((scene_id, record)) = selected {
        let paths = Channel::ALL.into_iter().filter(|&c| workbench.keys_channel(c) && c.supported_by(record)).map(Channel::path);
        panel.active_channel = timeline::active_channel_labels(overview::name(record), paths, locale);
        host.view.bone_name = overview::name(record).to_owned();
        if let Some(channel) = workbench.active_channel(record)
            && let Some(index) = context.browser.placement_record_index(&record.id, session.placement_structure_revision)
            && let timeline::panel::RowId::Track(row) = tree::row_id(index, Some(channel))
        {
            host.path = Some(channel.path());
            host.view.selected_channel = Some(row);
            let track = motion.shared_track(&record.id).filter(|track| !channel.keys(track).is_empty());
            host.can_interpolate = !channel.is_material() && track.is_some();
            host.view.interpolation = track.as_ref()
                .and_then(|track| track.curve(channel.path()))
                .map_or("LINEAR", |curve| curve.interpolation.as_str()).into();
            host.view.key_time = workbench.selected_key_time(record);
            if channel.is_material()
                && let Some(value) = workbench.pose_for(record, scene_id).and_then(|pose| pose.channel_value(channel))
            {
                let count = if channel == Channel::MaterialRoughness { 1 } else { 3 };
                host.view.key_values.extend_from_slice(&value[..count]);
            }
            if matches!(channel, Channel::Position | Channel::Scale)
                && let Some(track) = track
            {
                host.curve = Some(SceneCurve { row, path: channel.path(), key_time: host.view.key_time,
                    start: view.viewport.start, span: view.viewport.span, track });
            }
        }
    }
    let target = host.identity.map(|id| (id, host.view.selected_channel, host.view.key_time, host.view.position, host.editing));
    if binding.target != target {
        binding.target = target;
        binding.revision = binding.revision.wrapping_add(1);
    }
    host.view.binding = !binding.revision;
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
            |channel| timeline::channel_caption(channel.path(), locale).to_owned());
        let keys = binding.channel.zip(motion.shared_track(&binding.placement)).map(|(channel, track)|
            Arc::new(SceneKeys { track, channel, selection: workbench.keys.clone() }) as Arc<dyn PanelKeys>);
        panel.rows.push(PanelRow { id, label, nested: false, selected, selectable, expanded: binding.channel.is_none().then_some(binding.expanded), keys });
    }
    use Action::*;
    let edit = panel.editable;
    let can_insert = selected.is_some_and(|(scene, record)|
        workbench.can_pose(scene, &record.id) && workbench.has_keying_tracks(record));
    let chosen = !workbench.keys.is_empty();
    let paste = workbench.clipboard.as_ref().is_some_and(|c| Arc::ptr_eq(&c.source, &motion.source));
    let keyed = selected.and_then(|(_, record)| motion.get(&record.id)).is_some_and(|track|
        Channel::ALL.into_iter().any(|c| workbench.keys_channel(c) && !c.keys(track).is_empty()));
    panel.animation_controls(host.editing, |action| edit && match action {
        PreviousKey | NextKey => keyed,
        InsertKey => can_insert,
        DeleteKeys | Copy => chosen,
        Paste => paste,
        Undo => !session.undo.is_empty(),
        Redo => !session.redo.is_empty(),
        _ => false,
    });
}

fn sync(
    mut commands: Commands, editor: Res<SceneEditorState>, session: Res<EditorAuthoringSession>, context: Context, state: Res<Workbench>,
    mut panels: Query<(&mut Node, &Panel)>, mut captions: Query<&mut Text, With<AutoPlayCaption>>,
    mut buttons: Query<(Entity, &SceneMotionButton, Has<InteractionDisabled>, &UiInteraction, &mut BackgroundColor), With<InteractionButton>>,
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
    let editing = opened && state.editing && context.can_edit(&editor, &session) && !state.editing_keys();
    for (mut node, panel) in &mut panels {
        let visible = match panel { Panel::Entry => show_entry, Panel::CopyId => selected_clip.is_some(),
            Panel::Options => created && selected_clip.is_none_or(|id| Some(id) == active_clip) };
        node.display = if visible { Display::Flex } else { Display::None };
    }
    use SceneMotionButton::*;
    for (entity, button, disabled, interaction, mut background) in &mut buttons {
        let enabled = match *button {
            Open => show_entry && context.can_edit(&editor, &session)
                && (!opened || !state.editing || selected_clip.is_some_and(|id| Some(id) != state.clip_id.as_deref())),
            CopyId => selected_clip.is_some() && context.can_edit(&editor, &session),
            ToggleAutoPlay => editing && created,
            #[cfg(feature = "validation")] _ => false,
        };
        if enabled == disabled {
            if enabled { commands.entity(entity).remove::<InteractionDisabled>(); }
            else { commands.entity(entity).insert(InteractionDisabled); }
        }
        let selected = matches!(*button, ToggleAutoPlay) && timing.auto_play;
        let color = match *button {
            ToggleAutoPlay => timeline::control_background(enabled, *interaction, selected),
            _ if !enabled => colors::SLOT_BG_DISABLED,
            _ if *interaction == UiInteraction::Pressed => colors::SELECT_BG_PRESSED,
            _ if *interaction == UiInteraction::Hovered => colors::SELECT_BG_HOVER,
            _ => colors::SLOT_BG,
        };
        if background.0 != color { background.0 = color; }
    }
    for mut text in &mut captions {
        let value = if timing.auto_play { "自动播放" } else { "手动播放" };
        if text.0 != value { value.clone_into(&mut text.0); }
    }
}
