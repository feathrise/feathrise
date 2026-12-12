//! 普通鼠标、键盘和精确输入都操作同一条场景时间线；插帧才提交作者历史。

use bevy::{clipboard::Clipboard, ui::{InteractionDisabled, RelativeCursorPosition}};
use feathrise_editor_core::EditorKeyBinding;
use feathrise_editor_ui::{
    ActiveNumericInput, EditorButtonClick, NumericInputCommitOutcome, NumericInputCommitted,
    NumericInputDisabled, NumericValue,
};
use super::*;
use std::sync::Arc;
use feathrise_editor_animation_model::types::KeySelection;
use feathrise_editor_ui::animation_timeline::panel::{Action, Command, Host, PanelInput, PanelState, step_to_key};

use crate::{
    authoring::{AuthoringRetirement, EditorCommand, scene_motion::{DEFAULT_SCENE_ANIMATION_NAME, SceneMotionPlayback, SceneMotionTiming}},
    components::SceneEditorViewport,
    resources::{EditorTextInputGuard, SceneEditorNumericScrubMouseGuard},
    ui::scene_context_menu::{SceneContextMenuState, SceneMenuAction, SceneObjectKey},
    viewport::SelectedPlacementViewportState,
};

#[derive(SystemParam)]
pub(super) struct TimelineInput<'w, 's> {
    keyboard: Option<ResMut<'w, ButtonInput<KeyCode>>>,
    text: Option<Res<'w, EditorTextInputGuard>>,
    numeric: Option<Res<'w, ActiveNumericInput>>,
    focus: TextFocus<'w, 's>,
    viewport: Query<'w, 's, &'static RelativeCursorPosition, With<SceneEditorViewport>>,
    panels: Query<'w, 's, (&'static Host, &'static PanelState)>,
    input: MessageReader<'w, 's, PanelInput>,
}

impl TimelineInput<'_, '_> {
    fn insert_in_viewport(&mut self) -> bool {
        if self.text.as_ref().is_some_and(|t| t.block_shortcuts) || self.numeric.as_ref().is_some_and(|n| n.entity.is_some())
            || self.focus.active() || !self.viewport.iter().any(RelativeCursorPosition::cursor_over) { return false; }
        let Some(keys) = self.keyboard.as_mut() else { return false; };
        let binding = EditorKeyBinding { key: KeyCode::KeyI, control: false, shift: false, alt: false };
        if !binding.just_pressed(keys) { return false; }
        keys.clear_just_pressed(KeyCode::KeyI);
        true
    }
}

fn select_single(state: &mut Workbench, placement: &str, channel: Channel, time: f32, retirement: &mut AuthoringRetirement) {
    let selection = [(placement.to_owned(), KeySelection::single(channel.index(), time))].into();
    retirement.push(std::mem::replace(&mut state.keys, Arc::new(selection)));
}

fn new_track(target: &Target, timing: SceneMotionTiming, collider: Option<crate::authoring::scene_motion::SceneMotionCollider>, supports_material: bool) -> SceneMotionTrack {
    SceneMotionTrack {
        placement_id: target.placement_id.clone(), duration_seconds: timing.duration_seconds, playback: timing.playback,
        position: Vec::new(), rotation: Vec::new(), scale: Vec::new(),
        material: default(), supports_material, collider,
    }
}

pub(super) fn input(
    context: Context,
    mut editor: ResMut<SceneEditorState>,
    mut session: ResMut<EditorAuthoringSession>,
    mut workbench: ResMut<Workbench>,
    mut retirement: ResMut<AuthoringRetirement>,
    mut edits: MessageReader<NumericInputCommitted>,
    mut tree_opens: MessageReader<OpenSceneAnimation>,
    menu: Res<SceneContextMenuState>,
    fields: Query<(&SceneMotionField, &controls::FieldTarget), Without<NumericInputDisabled>>,
    clicks: Query<(&SceneMotionButton, &EditorButtonClick), (Changed<EditorButtonClick>, Without<InteractionDisabled>)>,
    numeric_mouse: Res<SceneEditorNumericScrubMouseGuard>,
    bounds: Res<SelectedPlacementViewportState>,
    mut timeline: TimelineInput,
    mut names: name::NameInput,
    mut view: ResMut<tree::SceneTimeline>,
    (mut clipboard, files): (ResMut<Clipboard>, Option<Res<crate::ui::file_manager::FileWriteReservations>>),
) {
    let panel = timeline.panels.iter().find(|(host, _)| **host == Host::Scene).map(|(_, state)| state);
    workbench.wheel_owned = panel.is_some_and(|p| p.wheel_owned);
    if !context.can_edit(&editor, &session) {
        edits.clear();
        tree_opens.clear();
        timeline.input.clear();
        return;
    }
    let Some(scene) = context.scene(&editor, &session) else {
        edits.clear();
        tree_opens.clear();
        timeline.input.clear();
        return;
    };
    let draft = session.draft.as_ref().expect("已核对当前场景");
    use crate::ui::file_manager::BLENDER_FILE_BLOCKER;
    let write_blocked = files.as_ref().is_some_and(|files| files.blocks_main_scene(draft));
    let motion = &draft.motion;
    let can_click = !numeric_mouse.blocked();
    let click = can_click.then(|| clicks.iter().find_map(|(button, click)| click.is_clicked().then_some(*button))).flatten();
    let open_from_tree = tree_opens.read().find_map(|request| {
        if !can_click || !request.0.current(&editor, &session) { return None; }
        match &request.0.key {
            SceneObjectKey::MainSceneAnimation(id) => Some(id.as_str()),
            _ => None,
        }
    });
    use SceneMotionButton::*;
    let menu_action = menu.ready.as_ref().filter(|request| can_click
        && request.target.current(&editor, &session) && request.target.allows(request.action));
    let create = menu_action.is_some_and(|request| request.action == SceneMenuAction::NewSceneAnimation)
        || (click == Some(Add) && workbench.scene.as_ref() == Some(scene));
    let property_name = if can_click && !menu.owns_mouse()
        && !timeline.text.as_ref().is_some_and(|text| text.block_shortcuts)
    {
        names.read(&context, &editor, &session, timeline.keyboard.as_deref_mut(), timeline.focus.focus.as_deref_mut())
    } else { None };
    let rename = property_name.as_ref().map(|(id, name)| (id.as_str(), name.as_str())).or_else(|| {
        let request = menu_action.filter(|request| request.action == SceneMenuAction::Rename)?;
        let SceneObjectKey::MainSceneAnimation(id) = &request.target.key else { return None; };
        (request.name != request.target.name).then_some((id.as_str(), request.name.as_str()))
    });
    let duration_edit = if let Some(clip_id) = motion.active_clip_id()
        .filter(|id| workbench.scene.as_ref() == Some(scene) && workbench.clip_id.as_deref() == Some(*id))
    {
        let fps = f64::from(workbench.clock.fps);
        let before = motion.timing();
        let mut after = before;
        // 先处理失焦已提交的字段，再切换工作台；旧字段始终属于原片段。
        for edit in edits.read() {
            let Ok((field, binding)) = fields.get(edit.entity) else { continue; };
            if &binding.0 != scene || binding.1 != clip_id || edit.outcome != NumericInputCommitOutcome::Accepted
                || !edit.changed && !edit.edited
            { continue; }
            let NumericValue::F32(value) = edit.value else { continue; };
            if !value.is_finite() { continue; }
            match field {
                SceneMotionField::Frame => workbench.seek(f64::from(value).round() / fps, after.duration_seconds),
                SceneMotionField::EndFrame => {
                    if write_blocked {
                        editor.status = BLENDER_FILE_BLOCKER.into();
                        continue;
                    }
                    let duration = (f64::from(value.max(1.0)).round() / fps) as f32;
                    let last = motion.tracks().flat_map(|track| Channel::ALL.into_iter().filter_map(|channel| channel.keys(track).last()))
                        .map(|key| key.time).fold(0.0, f32::max);
                    if duration < last {
                        editor.status = "片段结束帧需包含最后一个关键帧".into();
                        continue;
                    }
                    after.duration_seconds = duration;
                    let seconds = workbench.seconds;
                    workbench.seek(seconds, duration);
                }
            }
        }
        (before != after).then(|| (clip_id.to_owned(), before, after))
    } else { edits.clear(); None };
    if let Some((clip_id, before, after)) = duration_edit {
        let session = &mut *session;
        session.draft.as_mut().expect("已核对当前场景").motion.set_timing(after);
        session.undo.push(EditorCommand::SceneMotionTimingChanged { clip_id, before, after });
        retirement.push(std::mem::take(&mut session.redo));
        session.mark_changed(&mut editor);
        editor.status = "场景动画已修改".into();
    }

    // 只拦写片段的操作，播放、查看、时间轴选区以及复制 ID 仍可用。
    let edits_clip = create || rename.is_some() || menu_action.is_some_and(|request|
        matches!(request.target.key, SceneObjectKey::MainSceneAnimation(_))
            && matches!(request.action, SceneMenuAction::Copy | SceneMenuAction::Delete));
    let edit = if write_blocked && edits_clip {
        Some(Err(BLENDER_FILE_BLOCKER.into()))
    } else if create {
        Some(session.new_scene_motion_clip(DEFAULT_SCENE_ANIMATION_NAME).map(|id| {
            let draft = session.draft.as_mut().expect("已核对当前场景");
            draft.motion.select_clip(&id);
            workbench.open(&draft.scene_id, Some(&id));
            "已新建场景动画"
        }))
    } else if let Some((id, name)) = rename {
        Some(session.rename_scene_motion_clip(id, name).map(|()| "已改动画名称"))
    } else if let Some(request) = menu_action
        && let SceneObjectKey::MainSceneAnimation(id) = &request.target.key
    {
        match request.action {
            SceneMenuAction::Copy => {
                let active = session.draft.as_ref().and_then(|draft| draft.motion.active_clip_id()).map(str::to_owned);
                Some(session.duplicate_scene_motion_clip(id).map(|_| {
                    // 复制只生成新片段，继续在当前工作台上编辑原片段。
                    if let Some(active) = active {
                        session.draft.as_mut().expect("已核对当前场景").motion.select_clip(&active);
                    }
                    "已复制场景动画"
                }))
            }
            SceneMenuAction::Delete => Some(session.remove_scene_motion_clip(id).map(|()| {
                if workbench.clip_id.as_deref() == Some(id.as_str()) { workbench.close(); }
                "已删除场景动画"
            })),
            _ => None,
        }
    } else { None };
    if let Some(result) = edit {
        match result {
            Ok(status) => {
                retirement.push(std::mem::take(&mut session.redo));
                session.mark_changed(&mut editor);
                editor.status = status.into();
            }
            Err(reason) => editor.status = reason,
        }
        return;
    }

    if click == Some(CopyId) {
        let draft = session.draft.as_ref().expect("已核对当前场景");
        // 属性栏复制当前树行的稳定 ID，与时间轴正在编辑的片段无关。
        if let Some(id) = context.browser.selected_scene_animation(&draft.scene_id)
            .filter(|id| draft.motion.clip_name_for(id).is_some())
        {
            editor.status = match clipboard.set_text(id) {
                Ok(()) => "已复制动画 ID".into(),
                Err(error) => format!("复制动画 ID 失败：{error}"),
            };
        }
        return;
    }
    if click == Some(Open) || open_from_tree.is_some() {
        let draft = session.draft.as_mut().expect("已核对当前场景");
        if draft.motion.available() {
            let id = open_from_tree.or_else(|| context.browser.selected_scene_animation(&draft.scene_id));
            if let Some(id) = id && !draft.motion.select_clip(id) { return; }
            workbench.open(&draft.scene_id, draft.motion.active_clip_id());
        } else {
            editor.status = "当前场景没有可写入动画的主场景 GLB".into();
        }
    }
    if click == Some(Close) { workbench.close(); }
    let Some(scene) = context.scene(&editor, &session).filter(|scene| workbench.scene.as_ref() == Some(*scene))
        else { return; };
    let selected = context.record(&editor, &session).map(|(_, record)| record);
    let motion = &session.draft.as_ref().expect("已核对当前场景").motion;
    let Some(clip_id) = motion.active_clip_id().filter(|id| workbench.clip_id.as_deref() == Some(*id)) else { return; };
    let target = selected.map(|record| Target::new(scene, record));
    workbench.target_for_selection(scene, target.clone(), context.browser.selection.as_ref());
    if let Some((id, channel, additive)) = view.pending_channel.as_ref()
        && target.as_ref().is_some_and(|target| target.placement_id == *id)
    {
        workbench.select_track(*channel, *additive);
        view.pending_channel = None;
    }
    let timing_before = motion.timing();
    let mut timing = timing_before;
    let duration = timing.duration_seconds;
    if click == Some(ResetPose) { workbench.draft = PoseDraft::default(); }
    if click == Some(ToggleAutoPlay) {
        if write_blocked { editor.status = BLENDER_FILE_BLOCKER.into(); }
        else { timing.auto_play = !timing.auto_play; }
    }
    let mut insert = can_click && !workbench.editing_keys() && timeline.insert_in_viewport();
    let current = target.as_ref().and_then(|t| motion.get(&t.placement_id));
    for event in timeline.input.read() {
        if !view.accepts(event, &session) { continue; }
        match &event.command {
            Command::SetViewport(viewport) => view.viewport = *viewport,
            Command::SetFps(fps) => {
                workbench.clock.fps = (*fps).max(1);
                view.viewport.sanitize(duration, workbench.clock.fps);
            }
            Command::SetSpeed(speed) => workbench.clock.speed = *speed,
            Command::SelectRow { .. } => {} // 正式对象选择在场景树派发前消费。
            _ if workbench.editing_keys() => {}
            Command::Seek(time) => workbench.seek(f64::from(*time), duration),
            Command::PickKey { row, index, time, additive } => {
                let Some((record, Some(channel))) = tree::record_for_row(&context, &session, *row) else { continue; };
                let Some(key) = motion.get(&record.id).and_then(|track| channel.keys(track).get(*index)) else { continue; };
                if key.time != *time { continue; }
                let chosen = workbench.keys.get(&record.id).is_some_and(|s| s.contains(channel.index(), key.time));
                if *additive {
                    let selection = Arc::make_mut(&mut workbench.keys);
                    let entry = selection.entry(record.id.clone()).or_default();
                    entry.toggle(channel.index(), key.time);
                    if entry.0.is_empty() { selection.remove(&record.id); }
                } else if !chosen {
                    select_single(&mut workbench, &record.id, channel, key.time, &mut retirement);
                }
                workbench.seek(f64::from(key.time), duration);
            }
            Command::SelectRange { rows, start, end, additive } => {
                if !additive { retirement.push(std::mem::take(&mut workbench.keys)); }
                let selection = Arc::make_mut(&mut workbench.keys);
                for row in rows {
                    let Some((record, Some(channel))) = tree::record_for_row(&context, &session, *row) else { continue; };
                    let Some(track) = motion.get(&record.id) else { continue; };
                    let keys = channel.keys(track);
                    let first = keys.partition_point(|key| key.time < *start);
                    if keys.get(first).is_some_and(|key| key.time <= *end) {
                        selection.entry(record.id.clone()).or_default().0.push((channel.index(), *start, *end));
                    }
                }
            }
            Command::MoveKeys(delta) if !workbench.playing && *delta != 0.0 => {
                if write_blocked { editor.status = BLENDER_FILE_BLOCKER.into(); }
                else { keys::start(&mut workbench, &session, keys::Operation::Move(*delta)); }
            }
            Command::PreviewMove(_) | Command::MoveKeys(_) | Command::DocumentShortcut(_) => {}
            Command::Action(action) => match action {
                Action::PlaybackMode | Action::InsertKey | Action::DeleteKeys | Action::Paste if write_blocked => {
                    editor.status = BLENDER_FILE_BLOCKER.into();
                }
                Action::Play => {
                    let seconds = workbench.seconds;
                    if workbench.playing {
                        let fps = f64::from(workbench.clock.fps);
                        workbench.seek((seconds * fps).round() / fps, duration);
                    }
                    else {
                        if seconds >= f64::from(duration) { workbench.seek(0.0, duration); }
                        workbench.draft = PoseDraft::default();
                        workbench.elapsed = workbench.seconds;
                        workbench.playing = true;
                    }
                }
                Action::PlaybackMode => {
                    timing.playback = match timing.playback { SceneMotionPlayback::Once => SceneMotionPlayback::Loop,
                        SceneMotionPlayback::Loop => SceneMotionPlayback::PingPong, SceneMotionPlayback::PingPong => SceneMotionPlayback::Once };
                    let seconds = workbench.seconds;
                    workbench.seek(seconds, duration);
                }
                Action::PreviousKey | Action::NextKey => {
                    if let Some(track) = current {
                        let channels = Channel::ALL.into_iter().filter(|c| workbench.keys_channel(*c))
                            .map(|c| (c, c.keys(track)));
                        if let Some((channel, _, time)) = step_to_key(*action == Action::NextKey, workbench.seconds as f32,
                            &mut view.viewport, channels, |key| key.time)
                        {
                            select_single(&mut workbench, &track.placement_id, channel, time, &mut retirement);
                            workbench.seek(f64::from(time), duration);
                        }
                    }
                }
                Action::InsertKey => insert = true,
                Action::Copy => keys::start(&mut workbench, &session, keys::Operation::Copy),
                Action::DeleteKeys => keys::start(&mut workbench, &session, keys::Operation::Delete),
                Action::Paste => {
                    if let Some(copy) = &workbench.clipboard && Arc::ptr_eq(&copy.source, &motion.source) {
                        let op = keys::Operation::Paste { keys: copy.keys.clone(), time: workbench.seconds as f32 };
                        keys::start(&mut workbench, &session, op);
                    }
                }
                Action::Undo => editor.undo_requested = true,
                Action::Redo => editor.redo_requested = true,
                _ => {}
            }
        }
    }
    if insert && write_blocked {
        editor.status = BLENDER_FILE_BLOCKER.into();
        insert = false;
    }
    if insert && !workbench.playing
        && let Some((target, record)) = target.as_ref().zip(selected)
        && workbench.has_keying_tracks(record)
        && let Some(pose) = workbench.pose_for(record, scene)
    {
        let values = Channel::ALL.map(|channel| {
            if workbench.keys_channel(channel) && channel.supported_by(record) { pose.channel_value(channel) } else { None }
        });
        // 仅材质关键帧可在网格尚未生成包围盒时写入，碰撞盒由首个变换键建立。
        let collider = if let Some(track) = current.filter(|track| track.has_transform_keys()) {
            track.collider
        } else if Channel::ALL.into_iter().zip(values).any(|(channel, value)| !channel.is_material() && value.is_some()) {
            let Some(collider) = preview::initial_collision(record, scene, &bounds) else { return; };
            collider
        } else {
            None
        };
        let op = keys::Operation::Insert {
            base: new_track(target, timing, collider, supports_material(record)), time: workbench.seconds as f32, values,
        };
        keys::start(&mut workbench, &session, op);
    }
    if timing != timing_before {
        let clip_id = clip_id.to_owned();
        session.draft.as_mut().unwrap().motion.set_timing(timing);
        session.undo.push(EditorCommand::SceneMotionTimingChanged { clip_id, before: timing_before, after: timing });
        retirement.push(std::mem::take(&mut session.redo));
        session.mark_changed(&mut editor);
        editor.status = "场景动画已修改".into();
    }
}
