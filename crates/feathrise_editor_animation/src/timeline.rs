//! GLB 动作会话与公共时间轴之间的数据适配，写入沿用原后台事务和文件历史。

use std::{path::PathBuf, sync::{Arc, Weak}};
use bevy::prelude::*;
use feathrise_editor_animation_model::{
    host::AnimationHost,
    media::{AssetPreviewState, AssetPreviewWorkspace},
    request::GlbTreeSelection,
};
use feathrise_editor_core::animation_timeline::{ChannelTreeRow, Viewport};
use feathrise_editor_ui::{
    animation_timeline::{channel_caption, panel::{Action, Command, Host, PanelInput, PanelKeys, PanelRow, PanelState, RowId}},
    localization::EditorLocale,
};
use super::{
    components::AnimationAction, context::AnimationContext, data::AnimationDocument,
    resources::{AnimationEditorState, PendingAction, Session}, types::KeySelection,
};

fn viewport(session: &Session) -> Viewport {
    Viewport { start: session.window_start, span: session.window_span,
        page: session.page, page_size: session.page_size }
}

fn apply_viewport(session: &mut Session, view: Viewport) {
    session.window_start = view.start;
    session.window_span = view.span;
    session.page = view.page;
    session.page_size = view.page_size;
}

/// 整体变速及其撤销保持播放头姿态、视区和活动键。旧框选以原秒值记录，重新落到活动键。
pub(super) fn rescale_view(session: &mut Session, from: f32, to: f32, fps: u32) {
    let ratio = f64::from(to) / f64::from(from);
    let scaled = |time: f32| (f64::from(time) * ratio) as f32;
    session.position = scaled(session.position).min(to);
    let mut view = viewport(session);
    view.start = scaled(view.start);
    view.span = scaled(view.span);
    view.sanitize(to, fps);
    apply_viewport(session, view);
    session.selected = session.channel.zip(session.key)
        .map(|(channel, key)| KeySelection::single(channel, session.document.clips[session.clip].channels[channel].keys[key].time))
        .unwrap_or_default();
}

/// 片段、源模型代或文档被替换后作废旧输入。选骨、定位与拖动不换代。
#[derive(Resource, Default)]
pub(super) struct InputBinding {
    path: PathBuf,
    document: Weak<AnimationDocument>,
    source_revision: u64,
    clip: usize,
    generation: u64,
    rows_at: Option<(u64, usize, usize, EditorLocale)>,
}

impl InputBinding {
    fn matches(&self, state: &AnimationEditorState, session: &Session) -> bool {
        state.source() == Some(self.path.as_path())
            && self.source_revision == state.source_revision()
            && self.clip == session.clip
            && self.document.ptr_eq(&Arc::downgrade(&session.document))
    }
}

/// 借用整条原始曲线作二分命中。弱引用让上一代大文档仍由原后台退役任务析构。
struct TrackKeys {
    document: Weak<AnimationDocument>,
    clip: usize,
    track: usize,
    selection: Arc<KeySelection>,
}

impl PanelKeys for TrackKeys {
    fn len(&self) -> usize {
        self.document.upgrade().map_or(0, |doc| doc.clips[self.clip].channels[self.track].keys.len())
    }

    fn time(&self, index: usize) -> f32 {
        self.document.upgrade().map_or(f32::NAN, |doc| doc.clips[self.clip].channels[self.track].keys[index].time)
    }

    fn selected(&self, index: usize) -> bool {
        self.selection.contains(self.track, self.time(index))
    }
}

const ACTIONS: &[Action] = {
    use Action::*;
    &[First, PreviousFrame, Play, NextFrame, Last, PlaybackMode, Fps, Speed, PreviousPage, NextPage,
        Fit, ZoomIn, ZoomOut, PreviousKey, NextKey, InsertKey, DeleteKeys, Copy, Paste, Undo, Redo]
};

/// 播放头、翻页和缩放由公共组件直接产生 Seek / SetViewport，GLB 仅翻译文档级命令。
fn domain_action(action: Action) -> Option<AnimationAction> {
    use AnimationAction as Glb;
    Some(match action {
        Action::Play => Glb::TogglePlayback, Action::PlaybackMode => Glb::ToggleLoop,
        Action::InsertKey => Glb::InsertKey, Action::DeleteKeys => Glb::DeleteKey,
        Action::Copy => Glb::CopyKeys, Action::Paste => Glb::PasteKeys,
        Action::Undo => Glb::Undo, Action::Redo => Glb::Redo,
        _ => return None,
    })
}

pub(super) fn panel_action(action: AnimationAction) -> Option<Action> {
    ACTIONS.iter().copied().find(|&common| domain_action(common) == Some(action))
}

/// 仅查询当前会话的能力，播放栏刷新不采样形态键数值或复制整份选区。
pub(super) fn enabled(action: Action, state: &AnimationEditorState, session: &Session, writing: bool) -> bool {
    if state.busy() { return false; }
    let author = writing && state.editable();
    match action {
        Action::Undo => author && (session.cursor > 0 || session.pose.is_some()),
        Action::Redo => author && session.cursor < session.history.len(),
        _ if session.document.clips.get(session.clip).is_none() => false,
        Action::PreviousPage => session.page > 0,
        Action::NextPage => session.page.saturating_add(session.page_size) < session.tree_len(),
        Action::PreviousKey | Action::NextKey => session.channel.is_some() && session.pose.is_none(),
        Action::InsertKey => author && session.channel.is_some() && session.pose.is_none(),
        Action::DeleteKeys => author && session.pose.is_none() && (!session.selected.0.is_empty() || session.key.is_some()),
        Action::Copy => !session.selected.0.is_empty() && (!state.in_place_rig_preview() || author),
        Action::Paste => author && session.pose.is_none() && state.clipboard.is_some(),
        Action::Play => session.pose.is_none() && session.metadata.durations[session.clip] > 0.0,
        Action::First | Action::PreviousFrame | Action::NextFrame | Action::Last => session.pose.is_none(),
        _ => true,
    }
}

pub(super) fn channel_name(path: &str, locale: EditorLocale) -> String {
    match path {
        "translation" => locale.text("animation.channel.position").into(),
        "rotation" => locale.text("animation.channel.rotation").into(),
        "scale" => locale.text("animation.channel.scale").into(),
        _ => locale.editor_label(&channel_caption(path)).into(),
    }
}

fn active_channel_labels(name: &str, path: &str, locale: EditorLocale) -> (String, String) {
    let channel = channel_name(path, locale);
    let title = format!("{name} / {channel}");
    // 形态键轨道插入的是权重关键帧，不能让按钮看起来像新建形态键。
    let value = if path == "weights" { locale.text("label.morph-weight").into() } else { channel };
    (title, locale.format("animation.channel.insert", &[("channel", value)]))
}

fn project_rows(session: &Session, locale: EditorLocale) -> Vec<PanelRow> {
    let selection = Arc::new(session.selected.clone());
    let document = Arc::downgrade(&session.document);
    let clip = &session.document.clips[session.clip];
    session.visible_tree_rows().into_iter().map(|row| match row {
        ChannelTreeRow::Group { node, expanded } => PanelRow {
            id: RowId::Group(node),
            selectable: true,
            label: session.document.nodes[node].name.clone(),
            expanded: session.metadata.channels_by_node[session.clip].contains_key(&node).then_some(expanded),
            selected: session.selected_node == Some(node),
            keys: None,
        },
        ChannelTreeRow::Channel(track) => PanelRow {
            id: RowId::Track(track),
            selectable: true,
            label: channel_name(&clip.channels[track].path, locale),
            expanded: None,
            selected: session.channel == Some(track),
            keys: Some(Arc::new(TrackKeys {
                document: document.clone(), clip: session.clip, track, selection: selection.clone(),
            })),
        },
    }).collect()
}

pub(super) fn prepare(
    context: AnimationContext, preview: Res<AssetPreviewState>, media: Res<AssetPreviewWorkspace>,
    host: Res<AnimationHost>, state: Res<AnimationEditorState>, mut binding: ResMut<InputBinding>,
    management: Option<Res<super::clip_management::ClipManagement>>,
    locale: Option<Res<EditorLocale>>, mut panels: Query<(&Host, &mut PanelState)>,
) {
    let Some((_, mut panel)) = panels.iter_mut().find(|(host, _)| **host == Host::Glb) else { return; };
    let session = state.current().filter(|s| state.visible() && !state.weight_rest_active()
        // 中央时间轴收起后撤销其输入身份，不能继续占用建模快捷键或鼠标。
        && (!media.active(host.tab) || state.timeline_shown())
        && s.clip < s.document.clips.len() && context.view_present(&preview, &media)
        && context.source_matches(&state, &preview, &media, host.asset_root()));
    let Some(session) = session else {
        panel.identity = None;
        panel.active_channel = None;
        panel.rows.clear();
        panel.row_count = 0;
        panel.controls.clear();
        binding.rows_at = None;
        return;
    };
    if panel.identity.is_none() || !binding.matches(&state, session) {
        binding.path = state.source().expect("已核对当前动作来源").into();
        binding.document = Arc::downgrade(&session.document);
        binding.clip = session.clip;
        binding.source_revision = state.source_revision();
        binding.generation = binding.generation.wrapping_add(1);
        binding.rows_at = None;
    }
    let locale = locale.as_deref().copied().unwrap_or_default();
    let rows_at = (state.revision, session.page, session.page_size, locale);
    if binding.rows_at != Some(rows_at) {
        panel.rows = project_rows(session, locale);
        // 插键写入所选通道，不根据树上当前可见的首行或姿势工具推断目标。
        panel.active_channel = session.channel.and_then(|i| session.document.clips[session.clip].channels.get(i))
            .map(|track| active_channel_labels(&session.document.nodes[track.node].name, &track.path, locale));
        binding.rows_at = Some(rows_at);
    }
    let allowed = context.window_accepts_input() && state.drag.is_none() && !state.pose_mouse_owned && !host.scene_dragging
        && !management.is_some_and(|management| management.open())
        && !host.geometry_owns_viewport
        && context.numeric.as_ref().is_none_or(|input| input.entity.is_none())
        && context.numeric_text.as_ref().is_none_or(|input| input.entity.is_none())
        && context.text.as_ref().is_none_or(|input| !input.block_shortcuts);
    let writing = state.editing_animation() && !host.weights_own_viewport;
    panel.identity = Some(binding.generation);
    panel.viewport = viewport(session);
    panel.row_count = session.tree_len();
    panel.fps = state.fps;
    panel.playing = state.playing;
    panel.speed = state.speed;
    panel.position = session.position;
    panel.duration = session.metadata.durations[session.clip];
    panel.looping = state.looping;
    panel.editable = allowed && writing && state.editable() && !state.busy();
    panel.can_seek = allowed && session.pose.is_none() && !state.busy();
    panel.can_start = allowed && !state.busy();
    panel.allow_shortcuts = allowed && !context.text_input_focused();
    panel.shared_document_commands = host.shared_document_commands;
    panel.controls.clear();
    panel.controls.extend(ACTIONS.iter().filter_map(|&action| {
        let available = enabled(action, &state, session, writing);
        let write = matches!(action, Action::InsertKey | Action::DeleteKeys | Action::Paste);
        ((!write || writing) && (action != Action::Copy || writing || available)).then_some((action, available))
    }));
}

pub(super) fn choose_row(state: &mut AnimationEditorState, row: RowId, disclosure: bool) {
    let tool = state.pose_tool;
    let Some(s) = state.current_mut() else { return; };
    match row {
        RowId::Group(node) if disclosure => s.toggle_group(node),
        RowId::Group(node) => {
            s.select_channel_row(node, None);
            s.select_tool_channel(tool);
        }
        RowId::Track(index) => {
            let Some(track) = s.document.clips[s.clip].channels.get(index) else { return; };
            s.select_channel_row(track.node, Some(index));
        }
    }
    state.changed();
}

fn pick_key(state: &mut AnimationEditorState, channel: usize, index: usize, time: f32, additive: bool) {
    let Some(session) = state.current_mut() else { return; };
    let Some(track) = session.document.clips[session.clip].channels.get(channel) else { return; };
    if track.keys.get(index).is_none_or(|key| key.time != time) { return; }
    if additive {
        session.selected.toggle(channel, time);
    } else if !session.selected.contains(channel, time) {
        session.selected = KeySelection::single(channel, time);
    }
    session.channel = Some(channel);
    session.selected_node = Some(track.node);
    session.key = Some(index);
    session.position = time;
    state.playing = false;
    state.changed();
}

pub(super) fn apply(
    binding: Res<InputBinding>, mut state: ResMut<AnimationEditorState>, mut tree: Option<ResMut<GlbTreeSelection>>,
    panels: Query<(&Host, &PanelState)>, mut events: MessageReader<PanelInput>,
) {
    if state.timeline_document_command.is_some() {
        state.timeline_document_command = None;
    }
    let Some((_, panel)) = panels.iter().find(|(host, _)| **host == Host::Glb) else {
        events.clear();
        state.timeline_held = false;
        return;
    };
    state.wheel_owned |= panel.wheel_owned;
    state.mouse_owned |= panel.mouse_owned;
    state.timeline_held = panel.held;
    for event in events.read().filter(|event| event.host == Host::Glb && Some(event.identity) == panel.identity) {
        if !state.current().is_some_and(|s| binding.matches(&state, s)) { continue; }
        if let Command::DocumentShortcut(action) = &event.command {
            // 仅把当前来源的按键交给顶栏的命令队列，由同一套规则判断保存与历史是否可用。
            if panel.shared_document_commands {
                state.timeline_document_command = Some((state.source_revision(), *action));
            }
            continue;
        }
        if let Command::SetViewport(viewport) = &event.command {
            // 视口高度变化同样更新真实页容量；布局不写入动画历史。
            if let Some(session) = state.current_mut() { apply_viewport(session, *viewport); }
            continue;
        }
        if state.busy() { continue; }
        let can_seek = panel.can_seek && state.current().is_some_and(|s| s.pose.is_none());
        let can_edit_keys = can_seek && panel.editable && state.editable();
        match &event.command {
            Command::SetFps(fps) if *fps > 0 => {
                state.fps = *fps;
                let session = state.current_mut().expect("已核对当前片段");
                let mut view = viewport(session);
                view.sanitize(session.metadata.durations[session.clip], *fps);
                apply_viewport(session, view);
                state.changed();
            }
            Command::SetSpeed(speed) if speed.is_finite() && *speed > 0.0 => state.speed = *speed,
            Command::Action(action @ (Action::PreviousKey | Action::NextKey)) if can_seek => {
                let session = state.current_mut().expect("已核对当前片段");
                let Some(channel) = session.channel else { continue; };
                let keys = &session.document.clips[session.clip].channels[channel].keys;
                let mut view = viewport(session);
                let hit = feathrise_editor_ui::animation_timeline::panel::step_to_key(
                    *action == Action::NextKey, session.position, &mut view, [(channel, keys.as_slice())], |key| key.time,
                );
                if let Some((channel, index, time)) = hit {
                    session.key = Some(index);
                    session.position = time;
                    session.selected = KeySelection::single(channel, time);
                    apply_viewport(session, view);
                    state.playing = false;
                    state.changed();
                }
            }
            Command::Action(action) => {
                if let Some(glb) = domain_action(*action)
                    && panel.enabled(*action)
                {
                    super::control::action(&mut state, glb);
                }
            }
            Command::SelectRow { row, disclosure, .. } => {
                choose_row(&mut state, *row, *disclosure);
                if !*disclosure && let Some(tree) = tree.as_deref_mut() { tree.inspect_animation_node(&state); }
            }
            Command::Seek(time) if can_seek => {
                state.seek(*time);
                state.playing = false;
            }
            Command::PickKey { row: RowId::Track(channel), index, time, additive } if can_edit_keys => {
                pick_key(&mut state, *channel, *index, *time, *additive);
                if let Some(tree) = tree.as_deref_mut() { tree.inspect_animation_node(&state); }
            }
            Command::SelectRange { rows, start, end, additive } if can_edit_keys => {
                let Some(session) = state.current_mut() else { continue; };
                if !*additive { session.selected.0.clear(); }
                for row in rows {
                    if let RowId::Track(channel) = row { session.selected.0.push((*channel, start.min(*end), start.max(*end))); }
                }
                state.playing = false;
                state.changed();
            }
            Command::MoveKeys(delta) if can_edit_keys && delta.is_finite() && *delta != 0.0 => {
                let session = state.current().expect("已核对当前动作");
                state.pending = Some(PendingAction::Command(super::editing::Command::Move {
                    clip: session.clip, selection: session.selected.clone(), delta: *delta,
                }));
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{move_pointer, pointer_button, set_track_hover};
    use bevy::ui::RelativeCursorPosition;
    use feathrise_editor_ui::animation_timeline::{self, panel};
    use bevy::input::mouse::{MouseScrollUnit, MouseWheel};
    fn fixture(row: Option<usize>) -> (App, Entity) {
        let (mut app, _, _) = super::super::editor_tests::app_context();
        app.init_resource::<ButtonInput<KeyCode>>()
            .init_resource::<InputBinding>()
            .add_plugins(animation_timeline::TimelineDockInputPlugin)
            .add_systems(Update, prepare.in_set(animation_timeline::TimelineViewInputSet::Prepare))
            .add_systems(Update, apply.in_set(animation_timeline::TimelineViewInputSet::Apply))
            .add_systems(PostUpdate, |panels: Query<&PanelState>, mut guard: ResMut<feathrise_editor_core::SceneEditorNumericScrubMouseGuard>| {
                guard.advance(panels.iter().any(|panel| panel.mouse_owned), false, false);
            });
        app.world_mut().spawn((Window { focused: true, ..default() }, bevy::window::PrimaryWindow));
        app.world_mut()
            .resource_mut::<AnimationEditorState>()
            .current_mut()
            .unwrap()
            .window_span = 2.0;
        app.world_mut().resource_mut::<AnimationEditorState>().current_mut().unwrap().page = 1;
        // 首键的可拾取部分位于节点内部，实际 UI 命中排除轨道边界线。
        let entity = crate::test_support::spawn_timeline_track(&mut app, row, Vec2::new(-0.499, 0.0));
        app.update(); // 首帧投影公共轨道的片段与行身份。
        (app, entity)
    }
    fn cursor(app: &mut App, entity: Entity, x: f32, y: f32) {
        move_pointer(app, entity, Vec2::new(x, y));
    }

    fn click(app: &mut App, lane: Entity, action: Action) {
        let root = app.world().get::<ChildOf>(lane).unwrap().parent();
        let entity = crate::test_support::action_button(app.world_mut(), root, action);
        app.update();
        app.world_mut().entity_mut(entity).insert(feathrise_editor_ui::EditorButtonClick::triggered());
        app.update();
        app.world_mut().despawn(entity);
    }

    fn window(app: &mut App) -> Entity {
        let world = app.world_mut();
        let mut query = world.query_filtered::<Entity, With<bevy::window::PrimaryWindow>>();
        query.single(world).unwrap()
    }

    fn over_channels(app: &mut App) {
        let world = app.world_mut();
        let mut query = world.query_filtered::<&mut RelativeCursorPosition, With<animation_timeline::Channels>>();
        query.single_mut(world).unwrap().cursor_over = true;
    }

    #[test]
    fn insert_label_follows_the_selected_channel_and_locale() {
        let (mut app, lane) = fixture(Some(0));
        let panel = app.world().get::<ChildOf>(lane).unwrap().parent();
        for (track, locale, target, insert) in [
            (0, EditorLocale::Chinese, "骨架 / 位置", "插入位置键"),
            (1, EditorLocale::Chinese, "骨骼 / 缩放", "插入缩放键"),
            (1, EditorLocale::English, "骨骼 / Scale", "Insert Scale Key"),
        ] {
            app.insert_resource(locale);
            choose_row(&mut app.world_mut().resource_mut::<AnimationEditorState>(), RowId::Track(track), false);
            app.update();
            let active = app.world().get::<PanelState>(panel).unwrap().active_channel.as_ref().unwrap();
            assert_eq!((active.0.as_str(), active.1.as_str()), (target, insert));
        }
        // 基础加载夹具的 weights 通道故意缺少网格，解析会跳过该通道。单独验证有效权重轨道的文案。
        assert_eq!(active_channel_labels("表情", "weights", EditorLocale::Chinese),
            ("表情 / 形态键".into(), "插入权重键".into()));
    }

    #[test]
    fn zoom_and_fit_buttons_apply_to_the_glb_viewport() {
        let (mut app, lane) = fixture(Some(0));
        click(&mut app, lane, Action::ZoomIn);
        assert!(app.world().resource::<AnimationEditorState>().current().unwrap().window_span < 2.0);
        click(&mut app, lane, Action::Fit);
        let state = app.world().resource::<AnimationEditorState>();
        assert_eq!((state.current().unwrap().window_start, state.current().unwrap().window_span), (0.0, 2.0));
    }

    #[test]
    fn frame_rate_and_speed_buttons_update_the_current_glb_session() {
        let (mut app, lane) = fixture(Some(0));
        click(&mut app, lane, Action::Fps);
        click(&mut app, lane, Action::Speed);
        let state = app.world().resource::<AnimationEditorState>();
        assert_eq!((state.fps, state.speed), (60, 2.0));
        assert!(!state.current().unwrap().dirty());
    }

    #[test]
    fn adjacent_key_buttons_follow_the_playhead_and_reveal_the_current_track() {
        let (mut app, lane) = fixture(Some(0));
        {
            let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
            let session = state.current_mut().unwrap();
            session.channel = Some(0);
            session.key = None;
            session.position = 0.25;
            session.window_span = 0.5;
        }
        click(&mut app, lane, Action::NextKey);
        let session = app.world().resource::<AnimationEditorState>().current().unwrap();
        assert_eq!((session.key, session.position), (Some(1), 2.0));
        assert!(session.selected.contains(0, 2.0) && session.window_start > 0.0);
        click(&mut app, lane, Action::PreviousKey);
        let session = app.world().resource::<AnimationEditorState>().current().unwrap();
        assert_eq!((session.key, session.position, session.window_start), (Some(0), 0.0, 0.0));
        assert!(session.selected.contains(0, 0.0) && !session.dirty());
    }

    #[test]
    fn wheel_moves_channel_rows_without_zoom_and_ctrl_wheel_still_zooms() {
        let (mut app, _) = fixture(Some(0));
        let window = window(&mut app);
        over_channels(&mut app);
        let wheel = |app: &mut App, y| {
            app.world_mut().resource_mut::<Messages<MouseWheel>>().write(MouseWheel {
                unit: MouseScrollUnit::Line, x: 0.0, y, window,
                phase: bevy::input::touch::TouchPhase::Moved,
            });
            app.update();
        };
        wheel(&mut app, -1.0);
        let session = app.world().resource::<AnimationEditorState>().current().unwrap();
        assert!(session.page > 1);
        assert_eq!((session.window_start, session.window_span), (0.0, 2.0));
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::ControlLeft);
        wheel(&mut app, 1.0);
        assert!(app.world().resource::<AnimationEditorState>().current().unwrap().window_span < 2.0);
    }

    #[test]
    fn horizontal_pan_can_reach_beyond_the_clip_and_fit_returns_to_it() {
        let (mut app, track) = fixture(None);
        let window = window(&mut app);
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::ShiftLeft);
        app.world_mut().resource_mut::<Messages<MouseWheel>>().write(MouseWheel {
            unit: MouseScrollUnit::Line, x: 0.0, y: -50.0, window,
            phase: bevy::input::touch::TouchPhase::Moved,
        });
        app.update();
        assert!((app.world().resource::<AnimationEditorState>().current().unwrap().window_start - 10.0).abs() < 1e-5);
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().release(KeyCode::ShiftLeft);
        cursor(&mut app, track, 0.0, 0.0);
        pointer_button(&mut app, track, true);
        app.update();
        assert!((app.world().resource::<AnimationEditorState>().position() - 11.0).abs() < 1e-5);
        pointer_button(&mut app, track, false);
        app.update();
        app.update();
        click(&mut app, track, Action::Fit);
        let state = app.world().resource::<AnimationEditorState>();
        assert_eq!((state.current().unwrap().window_start, state.current().unwrap().window_span), (0.0, 2.0));
    }

    #[test]
    fn middle_pan_keeps_capturing_multiple_frames_until_release() {
        let (mut app, track) = fixture(None);
        app.world_mut().resource_mut::<AnimationEditorState>().current_mut().unwrap().window_start = 1.0;
        cursor(&mut app, track, 0.0, 0.0);
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Middle);
        app.update();
        let revision = app.world().resource::<AnimationEditorState>().revision;
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().clear();
        for (x, expected) in [(-0.1, 1.2), (-0.25, 1.5), (-0.4, 1.8)] {
            cursor(&mut app, track, x, 0.0);
            app.update();
            let state = app.world().resource::<AnimationEditorState>();
            assert!(state.pending.is_none());
            assert_eq!(state.revision, revision);
            assert!((state.current().unwrap().window_start - expected).abs() < 1e-5);
        }
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().release(MouseButton::Middle);
        app.update();
        let state = app.world().resource::<AnimationEditorState>();
        assert!(!state.timeline_held && state.pending.is_none());
        assert!(!state.current().unwrap().dirty());
    }

    #[test]
    fn channel_name_column_accepts_zoom_and_horizontal_pan() {
        let (mut app, track) = fixture(Some(0));
        set_track_hover(&mut app, track, false);
        over_channels(&mut app);
        let window = window(&mut app);
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::ControlLeft);
        app.world_mut().resource_mut::<Messages<MouseWheel>>().write(MouseWheel {
            unit: MouseScrollUnit::Line, x: 0.0, y: 1.0, window,
            phase: bevy::input::touch::TouchPhase::Moved,
        });
        app.update();
        let before = viewport(app.world().resource::<AnimationEditorState>().current().unwrap());
        assert!(before.span < 2.0 && before.start > 0.0);
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().release(KeyCode::ControlLeft);
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::ShiftLeft);
        app.world_mut().resource_mut::<Messages<MouseWheel>>().write(MouseWheel {
            unit: MouseScrollUnit::Line, x: 0.0, y: -1.0, window,
            phase: bevy::input::touch::TouchPhase::Moved,
        });
        app.update();
        let after = viewport(app.world().resource::<AnimationEditorState>().current().unwrap());
        assert!(after.start > before.start);
        assert_eq!(after.span, before.span);
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().release(KeyCode::ShiftLeft);
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Home);
        app.update();
        let view = viewport(app.world().resource::<AnimationEditorState>().current().unwrap());
        assert_eq!((view.start, view.span), (0.0, 2.0));
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().release(KeyCode::Home);
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Middle);
        app.update();
        assert!(app.world().resource::<AnimationEditorState>().owns_mouse());
        cursor(&mut app, track, -0.75, 0.0);
        app.update();
        assert!(app.world().resource::<AnimationEditorState>().current().unwrap().window_start > 0.0);
    }

    #[test]
    fn paging_uses_the_actual_channel_viewport_height() {
        let (mut app, lane) = fixture(None);
        app.world_mut().resource_mut::<AnimationEditorState>().current_mut().unwrap().page = 0;
        click(&mut app, lane, Action::NextPage);
        assert_eq!(app.world().resource::<AnimationEditorState>().current().unwrap().page, 2);
        click(&mut app, lane, Action::PreviousPage);
        assert_eq!(app.world().resource::<AnimationEditorState>().current().unwrap().page, 0);
    }

    #[test]
    fn selecting_another_bones_key_updates_the_pose_target() {
        let (mut app, track) = fixture(Some(2));
        {
            let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
            let session = state.current_mut().unwrap();
            assert_eq!(session.visible_channels()[2], Some(1));
            session.selected_node = Some(0);
        }
        pointer_button(&mut app, track, true);
        app.update();
        let state = app.world().resource::<AnimationEditorState>();
        let session = state.current().unwrap();
        assert_eq!((session.selected_node, session.channel, session.key), (Some(1), Some(1), Some(0)));
        assert!(state.timeline_held);
        assert!(app.world().get::<panel::Lane>(track).is_some());
    }

    #[test]
    fn group_row_blank_space_starts_a_box_selection() {
        let (mut app, track) = fixture(Some(0));
        app.world_mut().resource_mut::<AnimationEditorState>().current_mut().unwrap().page = 0;
        app.update();
        pointer_button(&mut app, track, true);
        app.update();
        let state = app.world().resource::<AnimationEditorState>();
        assert!(state.timeline_held);
    }

    #[test]
    fn losing_window_focus_releases_the_gesture_and_keeps_the_current_clip_visible() {
        let (mut app, lane) = fixture(Some(0));
        let root = app.world().get::<ChildOf>(lane).unwrap().parent();
        let identity = app.world().get::<PanelState>(root).unwrap().identity;
        pointer_button(&mut app, lane, true);
        app.update();
        let window = window(&mut app);
        app.world_mut().get_mut::<Window>(window).unwrap().focused = false;
        app.update();
        let panel = app.world().get::<PanelState>(root).unwrap();
        assert!(identity.is_some() && panel.identity == identity && !panel.rows.is_empty());
        assert!(!panel.held && !panel.can_start);
        assert!(app.world().resource::<AnimationEditorState>().pending.is_none());
    }

    #[test]
    fn direct_read_only_clip_can_copy_an_existing_selection() {
        let (mut app, _) = fixture(Some(0));
        {
            let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
            state.exit_animation_edit();
            state.current_mut().unwrap().selected = KeySelection::single(0, 0.0);
        }
        let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        keys.press(KeyCode::ControlLeft);
        keys.press(KeyCode::KeyC);
        app.update();
        let state = app.world().resource::<AnimationEditorState>();
        assert!(matches!(state.pending, Some(PendingAction::Command(super::super::editing::Command::Copy { .. }))));
        assert!(!state.current().unwrap().dirty());
    }

    #[test]
    fn read_only_track_scrubs_and_consumes_edit_shortcuts() {
        let (mut app, track) = fixture(Some(0));
        app.world_mut().resource_mut::<AnimationEditorState>().exit_animation_edit();
        pointer_button(&mut app, track, true);
        app.update();
        assert!(app.world().resource::<AnimationEditorState>().timeline_held);
        cursor(&mut app, track, -0.25, 0.0);
        pointer_button(&mut app, track, false);
        app.update();
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Delete);
        app.update();
        let state = app.world().resource::<AnimationEditorState>();
        assert_eq!(state.position(), 0.5);
        assert!(state.pending.is_none() && !state.current().unwrap().dirty());
        // 时间轴占用的删除按键不能在只读时误传给场景。
        assert!(!app.world().resource::<ButtonInput<KeyCode>>().just_pressed(KeyCode::Delete));
    }

    #[test]
    fn exiting_edit_or_switching_to_weights_cancels_key_move_before_release() {
        for weights in [false, true] {
            let (mut app, track) = fixture(Some(0));
            pointer_button(&mut app, track, true);
            app.update();
            cursor(&mut app, track, -0.25, 0.0);
            app.update();
            assert!(app.world().resource::<AnimationEditorState>().timeline_held);
            if weights {
                app.world_mut().resource_mut::<AnimationHost>().weights_own_viewport = true;
            } else {
                app.world_mut().resource_mut::<AnimationEditorState>().exit_animation_edit();
            }
            pointer_button(&mut app, track, false);
            app.update();
            let state = app.world().resource::<AnimationEditorState>();
            assert!(!state.timeline_held && state.pending.is_none());
            assert!(!state.current().unwrap().dirty());
        }
    }

    #[test]
    fn real_drag_submits_once_on_release_and_escape_cancels() {
        let (mut app, track) = fixture(Some(0));
        pointer_button(&mut app, track, true);
        app.update();
        assert!(app.world().resource::<AnimationEditorState>().timeline_held);
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .clear();
        cursor(&mut app, track, -0.25, 0.);
        app.update();
        assert!(
            app.world()
                .resource::<AnimationEditorState>()
                .pending
                .is_none()
        );
        pointer_button(&mut app, track, false);
        app.update();
        assert!(
            matches!(app.world().resource::<AnimationEditorState>().pending,Some(PendingAction::Command(super::super::editing::Command::Move {delta,..})) if (delta-0.5).abs()<1e-5)
        );
        let (mut app, track) = fixture(Some(0));
        pointer_button(&mut app, track, true);
        app.update();
        cursor(&mut app, track, 0.2, 0.);
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::Escape);
        app.update();
        let state = app.world().resource::<AnimationEditorState>();
        assert!(!state.timeline_held);
        assert!(state.pending.is_none());
    }
    #[test]
    fn box_selection_and_scrub_are_distinct_and_shortcuts_require_hover() {
        let (mut app, track) = fixture(Some(0));
        cursor(&mut app, track, -0.4, 0.);
        pointer_button(&mut app, track, true);
        app.update();
        cursor(&mut app, track, 0.6, 0.);
        pointer_button(&mut app, track, false);
        app.update();
        let state = app.world().resource::<AnimationEditorState>();
        assert!(!state.current().unwrap().selected.0.is_empty());
        assert!(state.pending.is_none());
        assert_eq!(state.position(), 0.0);
        set_track_hover(&mut app, track, false);
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::Delete);
        app.update();
        assert!(
            app.world()
                .resource::<AnimationEditorState>()
                .pending
                .is_none()
        );
        let (mut app, track) = fixture(None);
        cursor(&mut app, track, 0., 0.);
        pointer_button(&mut app, track, true);
        app.update();
        assert_eq!(
            app.world().resource::<AnimationEditorState>().position(),
            1.0
        );
        app.world_mut()
            .resource_mut::<AnimationHost>()
            .open = false;
        app.update();
        assert!(!app.world().resource::<AnimationEditorState>().timeline_held);
    }
}
