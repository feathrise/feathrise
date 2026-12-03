//! 连续时间轴的鼠标捕获与快捷键；手势只预览，释放时提交一次后台事务。

use feathrise_editor_ui::{UiInteraction, animation_timeline};
use feathrise_editor_animation_model::{host::AnimationHost, media::{AssetPreviewWorkspace, AssetPreviewState}};
use feathrise_editor_animation_model::request::GlbTreeSelection;
use super::{components::*, context::AnimationContext, editing::Command, resources::*, types::*};
use bevy::{
    prelude::*,
    ui::RelativeCursorPosition,
};
use feathrise_editor_core::{EditorKeyBinding, EditorKeyBindings, EditorSettings, EditorShortcutAction,
    animation_timeline::{ROW_HEIGHT, Viewport, viewport_capacity}};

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

/// 宿主只映射会话字段，滚动、缩放和平移算法与场景时间轴共用。
pub(super) fn navigate(state: &mut AnimationEditorState, change: impl FnOnce(&mut Viewport, f32, u32)) {
    let fps = state.fps;
    if let Some(session) = state.current_mut() {
        let duration = session.metadata.durations.get(session.clip).copied().unwrap_or(0.0);
        let mut view = viewport(session);
        change(&mut view, duration, fps);
        apply_viewport(session, view);
    }
    state.changed();
}

pub(super) fn zoom(state: &mut AnimationEditorState, lines: f32, anchor: f32) {
    navigate(state, |view, duration, fps| view.zoom(duration, fps, lines, anchor));
}

/// GLB 来源和片段稳定时，滚动与平移不会因视区重绘改变捕获身份。
#[derive(Resource, Default)]
pub(super) struct InputBinding {
    identity: Option<(std::path::PathBuf, usize, u64)>,
    generation: u64,
}

fn input_identity(state: &AnimationEditorState) -> Option<(std::path::PathBuf, usize, u64)> {
    Some((state.source()?.to_owned(), state.current()?.clip, state.source_revision()))
}

pub(super) fn prepare_view_input(
    context: AnimationContext, preview: Res<AssetPreviewState>, media: Res<AssetPreviewWorkspace>,
    documents: Res<AnimationHost>, state: Res<AnimationEditorState>, mut binding: ResMut<InputBinding>,
    mut targets: Query<&mut animation_timeline::TimelineViewInput, With<AnimationChannels>>,
) {
    let Ok(mut target) = targets.single_mut() else { return; };
    let available = state.visible() && !state.weight_rest_active() && context.available(&preview, &media)
        && context.source_matches(&state, &preview, &media, documents.asset_root());
    let identity = available.then(|| input_identity(&state)).flatten();
    if binding.identity != identity {
        binding.identity = identity;
        binding.generation = binding.generation.wrapping_add(1);
    }
    target.identity = binding.generation;
    target.available = binding.identity.is_some();
    let can_receive_input = state.gesture.is_none() && state.drag.is_none()
        && !state.pose_mouse_owned && !context.host.scene_dragging
        && context.numeric.as_ref().is_none_or(|value| value.entity.is_none())
        && context.numeric_text.as_ref().is_none_or(|value| value.entity.is_none())
        && context.text.as_ref().is_none_or(|value| !value.block_shortcuts);
    target.can_start = can_receive_input && !state.busy();
    // 等待后台操作时保留时间轴快捷键归属，文字和数值输入仍可先使用按键。
    target.allow_shortcuts = can_receive_input && !context.text_input_focused();
    if let Some(session) = state.current() {
        target.duration = session.metadata.durations.get(session.clip).copied().unwrap_or(0.0);
        target.fps = state.fps;
        target.rows = session.tree_len();
        target.viewport = viewport(session);
    }
}

/// 只接收仍属于当前 GLB/片段的公共输入结果，关键帧事务继续由作者会话处理。
pub(super) fn apply_view_input(
    binding: Res<InputBinding>, mut state: ResMut<AnimationEditorState>,
    targets: Query<&animation_timeline::TimelineViewInput, With<AnimationChannels>>,
) {
    let Ok(target) = targets.single() else { return; };
    if !target.available || target.identity != binding.generation || binding.identity != input_identity(&state) { return; }
    state.wheel_owned |= target.wheel_owned;
    state.mouse_owned |= target.mouse_owned;
    if target.changed && !state.busy() {
        if let Some(session) = state.current_mut() { apply_viewport(session, target.viewport); }
        if !target.panning && !target.mouse_owned { state.changed(); }
    }
    if target.pan_finished { state.changed(); }
}

/// 空白占位高度提供真实滚动范围，行池只随可见高度增减，不随整份动画增长。
pub(super) fn sync_channels(
    mut commands: Commands,
    mut state: ResMut<AnimationEditorState>,
    curve: Option<Res<super::curve_editor::CurveEditor>>,
    mut viewport: Query<(&ComputedNode, &mut ScrollPosition, &mut animation_timeline::TimelineViewInput), With<AnimationChannels>>,
    mut layout: Query<(&mut Node, Has<AnimationChannelContent>, Has<AnimationChannelFooter>), Or<(With<AnimationChannelContent>, With<AnimationChannelRows>, With<AnimationChannelFooter>)>>,
    row_host: Query<Entity, With<AnimationChannelRows>>,
    rows: Query<(Entity, &AnimationRow)>,
) {
    let footer_height = if curve.as_ref().is_some_and(|curve| curve.open_for(&state)) { 160.0 } else { 52.0 };
    let Ok((computed, mut scroll, mut input)) = viewport.single_mut() else { return; };
    if computed.size().y <= 0.0 { return; }
    let Some(session) = state.current_mut() else { return; };
    let height = computed.size().y * computed.inverse_scale_factor();
    let visible = viewport_capacity(height);
    let count = session.tree_len();
    let page = session.page.min(count.saturating_sub(visible));
    let changed = page != session.page || visible != session.page_size;
    session.page = page;
    session.page_size = visible;
    if let Ok(host) = row_host.single() {
        let required = visible.min(count.max(1));
        let allocated = rows.iter().map(|(_, row)| row.0 + 1).max().unwrap_or(0);
        for (entity, row) in &rows {
            if row.0 >= required { commands.entity(entity).despawn(); }
        }
        for slot in allocated..required {
            commands.spawn_scene(super::scene::channel(slot)).insert(ChildOf(host));
        }
    }
    let top = input.project_rows(&mut scroll, page);
    // 保留不足一行的余量，末页不会被 Bevy 的滚动边界挤回半行。
    let padding = (height - visible as f32 * ROW_HEIGHT).max(0.0);
    for (mut node, content, footer) in &mut layout {
        if content {
            let height = px(count as f32 * ROW_HEIGHT + padding);
            if node.height != height { node.height = height; }
        } else if footer {
            if node.height != px(footer_height) { node.height = px(footer_height); }
        } else if node.top != px(top) {
            node.top = px(top);
        }
    }
    if changed { state.changed(); }
}

pub(super) fn input(
    context: AnimationContext,
    preview: Res<AssetPreviewState>,
    media: Res<AssetPreviewWorkspace>,
    documents: Res<AnimationHost>,
    mouse: Res<ButtonInput<MouseButton>>,
    mut keyboard: Option<ResMut<ButtonInput<KeyCode>>>,
    settings: Option<Res<EditorSettings>>,
    mut state: ResMut<AnimationEditorState>,
    mut tree: Option<ResMut<GlbTreeSelection>>,
    channels: Query<(&ComputedNode, &RelativeCursorPosition), With<AnimationChannels>>,
    tracks: Query<(
        Entity,
        &AnimationTrack,
        &ComputedNode,
        &RelativeCursorPosition,
        &UiInteraction,
    )>,
) {
    if state.timeline_document_command.is_some() {
        state.timeline_document_command = None;
    }
    let available = state.visible()
        && !state.weight_rest_active()
        && context.available(&preview, &media)
        && context.source_matches(&state, &preview, &media, documents.asset_root());
    let pressed = |key| keyboard.as_ref().is_some_and(|keys| keys.pressed(key));
    let just = |key| keyboard.as_ref().is_some_and(|keys| keys.just_pressed(key));
    let ctrl = pressed(KeyCode::ControlLeft) || pressed(KeyCode::ControlRight);
    if !available || just(KeyCode::Escape) {
        state.mouse_owned |= state.gesture.take().is_some();
        return;
    }
    let editable = state.editable() && !context.host.weights_own_viewport;
    let busy = state.busy();
    if busy {
        state.mouse_owned |= state.gesture.take().is_some();
    }
    if let Some(mut gesture) = state.gesture.take() {
        state.mouse_owned = true;
        // 退出编辑或权重工具接管时撤回已开始的编辑手势，松手不能再修改关键帧。
        if gesture.binding != state.revision || state.source() != Some(gesture.source.as_path())
            || (!editable && matches!(gesture.kind, TimelineGestureKind::Move { .. } | TimelineGestureKind::Box { .. }))
        {
            return;
        }
        let Ok((_, _, node, cursor, _)) = tracks.get(gesture.entity) else {
            return;
        };
        if let Some(at) = cursor.normalized {
            let s = state.current().unwrap();
            let time = animation_timeline::cursor_time(s.window_start, s.window_span, at.x).max(0.0);
            let delta = ((at.x - gesture.cursor.x) * s.window_span * state.fps as f32).round()
                / state.fps as f32;
            match &mut gesture.kind {
                TimelineGestureKind::Scrub => {
                    let fps = state.fps as f32;
                    state.seek((time * fps).round() / fps);
                }
                TimelineGestureKind::Move { delta: value, .. } => {
                    // 四像素以内视为点击抖动，避免长动作缩小时轻点就移动一帧。
                    *value = if ((at.x - gesture.cursor.x) * node.size().x).abs() < 4.0 {
                        0.0
                    } else {
                        delta
                    };
                }
                TimelineGestureKind::Box {
                    end_row, end_time, ..
                } => {
                    *end_time = time;
                    *end_row = ((gesture.row as f32
                        + (at.y - gesture.cursor.y) * node.size().y
                            / (24.0 / node.inverse_scale_factor()))
                    .round() as isize)
                        .clamp(0, s.page_size.saturating_sub(1) as isize)
                        as usize;
                }
            }
        }
        if mouse.pressed(gesture.button) {
            state.gesture = Some(gesture);
            return;
        }
        match gesture.kind {
            TimelineGestureKind::Move { selection, delta } if delta != 0.0 => {
                let clip = state.active_clip();
                state.pending = Some(PendingAction::Command(Command::Move {
                    clip,
                    selection,
                    delta,
                }));
            }
            TimelineGestureKind::Box {
                mut additive,
                end_row,
                end_time,
            } => {
                if let Some(s) = state.current_mut() {
                    for (row, channel) in s.visible_channels().into_iter().enumerate() {
                        if row >= gesture.row.min(end_row) && row <= gesture.row.max(end_row) {
                            if let Some(channel) = channel {
                                additive.0.push((channel, gesture.time.min(end_time), gesture.time.max(end_time)));
                            }
                        }
                    }
                    s.selected = additive;
                }
            }
            _ => {}
        }
        state.changed();
        return;
    }
    if context.guard.blocked()
        || context.numeric.as_ref().is_some_and(|s| s.entity.is_some())
        || context
            .numeric_text
            .as_ref()
            .is_some_and(|s| s.entity.is_some())
        || context.text.as_ref().is_some_and(|s| s.block_shortcuts)
        || context.host.scene_dragging
    {
        return;
    }
    let channel_view = channels.iter().find(|(node, cursor)| node.size().min_element() > 0.0 && cursor.cursor_over());
    let hovered = tracks.iter().find(|(_, track, node, cursor, interaction)| {
        track.binding == state.revision
            && node.size().min_element() > 0.0
            && cursor.cursor_over()
            && **interaction != UiInteraction::None
    });
    // 名称列也属于时间轴；快捷键仍不抢其他面板或文字焦点。
    if hovered.is_none() && channel_view.is_none() { return; }
    // 只消费已声明的完整和弦，Alt/Super及多余修饰键仍归原焦点所有；鼠标点击仍可自然切焦。
    let shortcut = (!context.text_input_focused()).then(|| keyboard.as_ref()).flatten().and_then(|keys| {
        use EditorShortcutAction::{Redo, Save, Undo};
        let defaults = EditorKeyBindings::default();
        let bindings = settings.as_ref().map_or(&defaults, |settings| &settings.editor_keybindings);
        for (shortcut, action) in [(Save, AnimationAction::Save), (Undo, AnimationAction::Undo), (Redo, AnimationAction::Redo)] {
            if shortcut == Save && !context.host.shared_document_commands { continue; }
            if let Some(binding) = bindings.get(shortcut).filter(|binding| binding.just_pressed(keys)) {
                return Some((binding.key, action));
            }
        }
        // 继续识别时间轴原有的重做键，同时让显式配置优先。
        let redo = EditorKeyBinding { key: KeyCode::KeyZ, control: true, shift: true, alt: false };
        if redo.just_pressed(keys) && bindings.get(Redo) == defaults.get(Redo)
            && EditorShortcutAction::ALL.into_iter().all(|action| bindings.get(action) != Some(redo))
        {
            return Some((redo.key, AnimationAction::Redo));
        }
        [
            (KeyCode::KeyC, true, false, AnimationAction::CopyKeys),
            (KeyCode::KeyV, true, false, AnimationAction::PasteKeys),
            (KeyCode::Delete, false, false, AnimationAction::DeleteKey),
            (KeyCode::Space, false, false, AnimationAction::TogglePlayback),
        ].into_iter().find_map(|(key, control, shift, action)| {
            EditorKeyBinding { key, control, shift, alt: false }.just_pressed(keys).then_some((key, action))
        })
    });
    if let Some((key, action)) = shortcut {
        // 同屏场景稍后仍读取键盘；时间轴受理后消费该边沿，空历史或只读拒绝也不能转成场景命令。
        if let Some(keys) = keyboard.as_mut() {
            keys.clear_just_pressed(key);
        }
        if context.host.shared_document_commands {
            let command = match action {
                AnimationAction::Save => Some(EditorShortcutAction::Save),
                AnimationAction::Undo => Some(EditorShortcutAction::Undo),
                AnimationAction::Redo => Some(EditorShortcutAction::Redo),
                _ => None,
            };
            if let Some(command) = command {
                state.timeline_document_command = Some((state.source_revision(), command));
                return;
            }
        }
        if !busy && (editable || matches!(
            action, AnimationAction::TogglePlayback | AnimationAction::FitTimeline | AnimationAction::CopyKeys
        )) {
            super::control::action(&mut state, action);
        }
        return;
    }
    if busy {
        return;
    } // 后台工作中只保留悬停的输入归属，不定位、滚动或启动第二个作者事务。
    let Some((entity, track, node, cursor, _)) = hovered else { return; };
    let Some(at) = cursor.normalized else {
        return;
    };
    if !mouse.just_pressed(MouseButton::Left) { return; }
    let button = MouseButton::Left;
    if [MouseButton::Left, MouseButton::Right, MouseButton::Middle]
        .into_iter()
        .any(|other| other != button && (mouse.pressed(other) || mouse.just_released(other)))
    {
        return;
    }
    let s = state.current().unwrap();
    if s.pose.is_some() && button == MouseButton::Left {
        state.status = "请先插入或还原临时姿势".into();
        return;
    }
    let time = animation_timeline::cursor_time(s.window_start, s.window_span, at.x).max(0.0);
    let mut kind = TimelineGestureKind::Scrub;
    if let Some(row) = track.row.filter(|_| editable) {
        let hit = s.visible_channels().get(row).copied().flatten().and_then(|channel| {
            let keys = &s.document.clips[s.clip].channels[channel].keys;
            animation_timeline::nearest_key(keys, time, 8.0 / node.size().x * s.window_span, |key| key.time)
                .map(|index| (channel, index))
        });
        if let Some((channel, index)) = hit {
            let keys = &s.document.clips[s.clip].channels[channel].keys;
            let key_time = keys[index].time;
            let s = state.current_mut().unwrap();
            if ctrl {
                s.selected.toggle(channel, key_time);
            } else if !s.selected.contains(channel, key_time) {
                s.selected = KeySelection::single(channel, key_time);
            }
            s.channel = Some(channel);
            // 通道树同时显示多个骨骼，选中关键帧时姿势工具也要指向同一骨骼。
            s.selected_node = Some(s.document.clips[s.clip].channels[channel].node);
            s.key = Some(index);
            if s.pose.is_none() {
                s.position = key_time;
            }
            kind = TimelineGestureKind::Move {
                selection: s.selected.clone(),
                delta: 0.0,
            };
            if let Some(tree) = tree.as_deref_mut() {
                tree.inspect_animation_node(&state);
            }
        } else {
            kind = TimelineGestureKind::Box {
                additive: if ctrl {
                    s.selected.clone()
                } else {
                    KeySelection::default()
                },
                end_row: row,
                end_time: time,
            };
        }
    } else {
        let fps = state.fps as f32;
        state.seek((time * fps).round() / fps);
    }
    state.playing = false;
    state.mouse_owned = true;
    state.gesture = Some(TimelineGesture {
        entity,
        source: state.source().expect("已核对时间轴来源").to_owned(),
        binding: state.revision,
        cursor: at,
        time,
        row: track.row.unwrap_or(0),
        button,
        kind,
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::input::mouse::{MouseScrollUnit, MouseWheel};
    fn fixture(row: Option<usize>) -> (App, Entity) {
        let (mut app, _, _) = super::super::editor_tests::app_context();
        app.init_resource::<ButtonInput<KeyCode>>()
            .init_resource::<InputBinding>()
            .add_plugins(animation_timeline::TimelineDockInputPlugin)
            .add_systems(Update, prepare_view_input.in_set(animation_timeline::TimelineViewInputSet::Prepare))
            .add_systems(Update, apply_view_input.in_set(animation_timeline::TimelineViewInputSet::Apply))
            .add_systems(Update, input.after(animation_timeline::TimelineViewInputSet::Apply))
            ;
        app.world_mut().spawn((Window { focused: true, ..default() }, bevy::window::PrimaryWindow));
        app.world_mut()
            .resource_mut::<AnimationEditorState>()
            .current_mut()
            .unwrap()
            .window_span = 2.0;
        app.world_mut().resource_mut::<AnimationEditorState>().current_mut().unwrap().page = 1;
        let entity = crate::test_support::spawn_timeline_track(app.world_mut(), row, Vec2::new(-0.5, 0.0));
        (app, entity)
    }
    fn cursor(app: &mut App, entity: Entity, x: f32, y: f32) {
        app.world_mut()
            .get_mut::<RelativeCursorPosition>(entity)
            .unwrap()
            .normalized = Some(Vec2::new(x, y));
    }

    fn refresh_track_binding(app: &mut App, track: Entity) {
        let revision = app.world().resource::<AnimationEditorState>().revision;
        app.world_mut().get_mut::<AnimationTrack>(track).unwrap().binding = revision;
    }

    fn window(app: &mut App) -> Entity {
        let world = app.world_mut();
        let mut query = world.query_filtered::<Entity, With<bevy::window::PrimaryWindow>>();
        query.single(world).unwrap()
    }

    fn over_channels(app: &mut App) {
        let world = app.world_mut();
        let mut query = world.query_filtered::<&mut RelativeCursorPosition, With<AnimationChannels>>();
        query.single_mut(world).unwrap().cursor_over = true;
    }

    #[test]
    fn repeated_zoom_is_bounded_by_clip_and_fit_recovers_from_nonfinite_view() {
        let (mut app, _) = fixture(Some(0));
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        for _ in 0..200 {
            zoom(&mut state, -1.0, 0.5);
        }
        let session = state.current().unwrap();
        assert_eq!((session.window_start, session.window_span), (0.0, 2.0));
        for _ in 0..200 { zoom(&mut state, 1.0, 0.5); }
        assert!((state.current().unwrap().window_span - 2.0 / 30.0).abs() < 1e-6);
        super::super::control::action(&mut state, AnimationAction::FitTimeline);
        assert_eq!((state.current().unwrap().window_start, state.current().unwrap().window_span), (0.0, 2.0));
        let session = state.current_mut().unwrap();
        session.window_start = f32::INFINITY;
        session.window_span = f32::NAN;
        zoom(&mut state, f32::NAN, 0.5);
        assert_eq!((state.current().unwrap().window_start, state.current().unwrap().window_span), (0.0, 2.0));
        zoom(&mut state, f32::MAX, 0.5);
        assert!(state.current().unwrap().window_start.is_finite());
        assert!(state.current().unwrap().window_span.is_finite());
    }

    #[test]
    fn wheel_moves_channel_rows_without_zoom_and_ctrl_wheel_still_zooms() {
        let (mut app, track) = fixture(Some(0));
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
        refresh_track_binding(&mut app, track);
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
        refresh_track_binding(&mut app, track);
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().release(KeyCode::ShiftLeft);
        cursor(&mut app, track, 0.0, 0.0);
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
        app.update();
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        assert!((state.position() - 11.0).abs() < 1e-5);
        super::super::control::action(&mut state, AnimationAction::FitTimeline);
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
            assert!(state.gesture.is_none()); // 中键由公共控制器持有，不创建关键帧手势。
            assert_eq!(state.revision, revision);
            assert!((state.current().unwrap().window_start - expected).abs() < 1e-5);
        }
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().release(MouseButton::Middle);
        app.update();
        let state = app.world().resource::<AnimationEditorState>();
        assert!(state.gesture.is_none() && state.pending.is_none());
        assert!(!state.current().unwrap().dirty());
    }

    #[test]
    fn channel_name_column_accepts_zoom_and_horizontal_pan() {
        let (mut app, track) = fixture(Some(0));
        app.world_mut().get_mut::<RelativeCursorPosition>(track).unwrap().cursor_over = false;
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
        refresh_track_binding(&mut app, track);
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Middle);
        app.update();
        assert!(app.world().resource::<AnimationEditorState>().owns_mouse());
        cursor(&mut app, track, -0.75, 0.0);
        app.update();
        assert!(app.world().resource::<AnimationEditorState>().current().unwrap().window_start > 0.0);
    }

    #[test]
    fn paging_uses_the_actual_channel_viewport_height() {
        let (mut app, _) = fixture(None);
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        let session = state.current_mut().unwrap();
        session.page = 0;
        session.page_size = 2;
        assert!(session.tree_len() > 2);
        super::super::control::action(&mut state, AnimationAction::NextChannelPage);
        assert_eq!(state.current().unwrap().page, 2);
        super::super::control::action(&mut state, AnimationAction::PreviousChannelPage);
        assert_eq!(state.current().unwrap().page, 0);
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
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
        app.update();
        let state = app.world().resource::<AnimationEditorState>();
        let session = state.current().unwrap();
        assert_eq!((session.selected_node, session.channel, session.key), (Some(1), Some(1), Some(0)));
        assert!(matches!(state.gesture.as_ref().map(|g| &g.kind), Some(TimelineGestureKind::Move { .. })));
        assert!(app.world().get::<AnimationTrack>(track).is_some());
    }

    #[test]
    fn group_row_blank_space_starts_a_box_selection() {
        let (mut app, _) = fixture(Some(0));
        app.world_mut().resource_mut::<AnimationEditorState>().current_mut().unwrap().page = 0;
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
        app.update();
        let state = app.world().resource::<AnimationEditorState>();
        assert!(matches!(state.gesture.as_ref().map(|g| &g.kind), Some(TimelineGestureKind::Box { .. })));
    }

    #[test]
    fn read_only_track_scrubs_and_consumes_edit_shortcuts() {
        let (mut app, track) = fixture(Some(0));
        app.world_mut().resource_mut::<AnimationEditorState>().exit_animation_edit();
        refresh_track_binding(&mut app, track);
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
        app.update();
        assert!(matches!(
            app.world().resource::<AnimationEditorState>().gesture.as_ref().map(|gesture| &gesture.kind),
            Some(TimelineGestureKind::Scrub)
        ));
        cursor(&mut app, track, -0.25, 0.0);
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().release(MouseButton::Left);
        app.update();
        refresh_track_binding(&mut app, track);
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
            app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
            app.update();
            cursor(&mut app, track, -0.25, 0.0);
            app.update();
            assert!(matches!(
                app.world().resource::<AnimationEditorState>().gesture.as_ref().map(|gesture| &gesture.kind),
                Some(TimelineGestureKind::Move { delta, .. }) if *delta == 0.5
            ));
            if weights {
                app.world_mut().resource_mut::<AnimationHost>().weights_own_viewport = true;
            } else {
                app.world_mut().resource_mut::<AnimationEditorState>().exit_animation_edit();
            }
            app.world_mut().resource_mut::<ButtonInput<MouseButton>>().release(MouseButton::Left);
            app.update();
            let state = app.world().resource::<AnimationEditorState>();
            assert!(state.gesture.is_none() && state.pending.is_none());
            assert!(!state.current().unwrap().dirty());
        }
    }

    #[test]
    fn real_drag_submits_once_on_release_and_escape_cancels() {
        let (mut app, track) = fixture(Some(0));
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Left);
        app.update();
        assert!(matches!(
            app.world()
                .resource::<AnimationEditorState>()
                .gesture
                .as_ref()
                .unwrap()
                .kind,
            TimelineGestureKind::Move { .. }
        ));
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
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .release(MouseButton::Left);
        app.update();
        assert!(
            matches!(app.world().resource::<AnimationEditorState>().pending,Some(PendingAction::Command(Command::Move {delta,..})) if (delta-0.5).abs()<1e-5)
        );
        let (mut app, track) = fixture(Some(0));
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Left);
        app.update();
        cursor(&mut app, track, 0.2, 0.);
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::Escape);
        app.update();
        let state = app.world().resource::<AnimationEditorState>();
        assert!(state.gesture.is_none());
        assert!(state.pending.is_none());
    }
    #[test]
    fn box_selection_and_scrub_are_distinct_and_shortcuts_require_hover() {
        let (mut app, track) = fixture(Some(0));
        cursor(&mut app, track, -0.4, 0.);
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Left);
        app.update();
        cursor(&mut app, track, 0.6, 0.);
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .release(MouseButton::Left);
        app.update();
        let state = app.world().resource::<AnimationEditorState>();
        assert!(!state.current().unwrap().selected.0.is_empty());
        assert!(state.pending.is_none());
        assert_eq!(state.position(), 0.0);
        app.world_mut()
            .get_mut::<RelativeCursorPosition>(track)
            .unwrap()
            .cursor_over = false;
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
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Left);
        app.update();
        assert_eq!(
            app.world().resource::<AnimationEditorState>().position(),
            1.0
        );
        app.world_mut()
            .resource_mut::<AnimationHost>()
            .open = false;
        app.update();
        assert!(
            app.world()
                .resource::<AnimationEditorState>()
                .gesture
                .is_none()
        );
    }
}
