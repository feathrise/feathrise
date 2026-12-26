//! 普通鼠标、键盘和精确输入都操作同一条场景时间线；插帧才提交作者历史。

use crate::ui::scene_context_menu::SceneObjectAccess;
use bevy::{clipboard::Clipboard, ui::{InteractionDisabled, RelativeCursorPosition}};
use feathrise_editor_core::{EditorKeyBinding, EditorShortcutAction, animation_timeline::Viewport};
use feathrise_editor_ui::{ActiveNumericInput, ActiveNumericInputScrub, EditorButtonClick};
use super::*;
use std::sync::Arc;
use feathrise_editor_animation_model::{assembly::{ClipFrameField, SceneClipCommand, SceneTimelineHost}, resources::AnimationEditorState, types::KeySelection};
use feathrise_editor_ui::animation_timeline::panel::{self, Action, Command, Host, PanelState, RowId};
use feathrise_editor_ui::animation_timeline::panel::TimelineDocument;

use crate::{
    authoring::{AuthoringRetirement, EditorCommand, scene_motion::{DEFAULT_SCENE_ANIMATION_NAME, SceneMotionTiming}},
    components::SceneEditorViewport,
    resources::{EditorTextInputGuard, SceneEditorNumericScrubMouseGuard},
    ui::scene_context_menu::{SceneContextMenuState, SceneMenuAction, SceneObjectKey},
    viewport::SelectedPlacementViewportState,
};

#[derive(SystemParam)]
pub(super) struct TimelineInput<'w, 's> {
    worker: Res<'w, keys::KeyWorker>,
    keyboard: Option<ResMut<'w, ButtonInput<KeyCode>>>,
    key_events: Option<Res<'w, bevy::ecs::message::Messages<bevy::input::keyboard::KeyboardInput>>>,
    text: Option<Res<'w, EditorTextInputGuard>>,
    numeric: Option<Res<'w, ActiveNumericInput>>,
    scrub: Option<Res<'w, ActiveNumericInputScrub>>,
    focus: TextFocus<'w, 's>,
    viewport: Query<'w, 's, &'static RelativeCursorPosition, With<SceneEditorViewport>>,
    panels: Query<'w, 's, (&'static Host, &'static PanelState)>,
    scene: Option<ResMut<'w, SceneTimelineHost>>,
    animation: Option<ResMut<'w, AnimationEditorState>>,
}

impl TimelineInput<'_, '_> {
    fn insert_in_viewport(&mut self) -> bool {
        if self.text.as_ref().is_some_and(|t| t.block_shortcuts) || self.numeric.as_ref().is_some_and(|n| n.entity.is_some())
            || self.focus.active() || !self.viewport.iter().any(RelativeCursorPosition::cursor_over) { return false; }
        let Some(keys) = self.keyboard.as_mut() else { return false; };
        let binding = EditorKeyBinding { key: KeyCode::KeyI, control: false, shift: false, alt: false };
        if !binding.just_pressed(keys, self.key_events.as_deref()) { return false; }
        keys.clear_just_pressed(KeyCode::KeyI);
        true
    }
}

/// 摆放轨道保留对象索引和碰撞盒约束。播放、选区、跳键和快捷键由公共时间轴执行。
struct SceneTimeline<'a, 'w> {
    worker: &'a keys::KeyWorker,
    context: &'a Context<'w>,
    session: &'a EditorAuthoringSession,
    editor: &'a mut SceneEditorState,
    workbench: &'a mut Workbench,
    view: &'a mut tree::SceneTimeline,
    animation: Option<&'a mut AnimationEditorState>,
    retirement: &'a mut AuthoringRetirement,
    timing: &'a mut SceneMotionTiming,
    bounds: &'a SelectedPlacementViewportState,
    current: Option<&'a SceneMotionTrack>,
    write_blocked: bool,
}

impl SceneTimeline<'_, '_> {
    fn blocked(&mut self) -> bool {
        if self.write_blocked { self.editor.status = crate::ui::file_manager::BLENDER_FILE_BLOCKER.into(); }
        self.write_blocked
    }

    /// 公共动画面板已核对按钮与数值框绑定。这里仅把操作落到活动摆放和场景历史。
    fn apply_clip_command(&mut self, command: &SceneClipCommand) {
        use SceneClipCommand::*;
        if self.busy() { return; }
        match *command {
            ToggleEditing if !self.workbench.draft.is_empty() => self.editor.status = "请先插入或还原临时姿势".into(),
            ToggleEditing => {
                self.workbench.playing = false;
                self.workbench.editing = !self.workbench.editing;
                self.workbench.preview_mode = None;
                self.workbench.elapsed = self.workbench.seconds;
            }
            Frame(ClipFrameField::Frame, value) if value.is_finite() => {
                let seconds = f64::from(value).round() / f64::from(self.workbench.clock.fps);
                self.workbench.seek(seconds, self.timing.duration_seconds);
            }
            _ if !self.editable() => {}
            ToggleAutoKey => {
                if let Some(state) = self.animation.as_deref_mut() { state.toggle_auto_key(); }
                self.workbench.draft.auto_insert = false;
            }
            ResetPose => self.workbench.draft = PoseDraft::default(),
            _ if self.blocked() => {}
            Frame(ClipFrameField::EndFrame, value) if value.is_finite() => {
                let duration = value.max(1.0).round() / self.workbench.clock.fps as f32;
                // 延长片段不会越过原有尾键，只有缩短才需要核对每个通道末尾。
                let motion = &self.session.draft.as_ref().expect("已核对当前场景").motion;
                if duration < self.timing.duration_seconds && motion.tracks().any(|track| Channel::ALL.into_iter()
                    .any(|channel| channel.keys(track).last().is_some_and(|key| key.time > duration))) {
                    self.editor.status = "片段结束帧需包含最后一个关键帧".into();
                    return;
                }
                self.timing.duration_seconds = duration;
                self.workbench.seek(self.workbench.seconds, duration);
            }
            SetKeyFrame(frame) if frame.is_finite() => self.set_key_frame(frame),
            SetMaterial(axis, value) if value.is_finite() => self.set_material(axis, value),
            Trim { start, end } if self.workbench.draft.is_empty() => {
                let source = self.session.draft.as_ref().expect("已核对当前场景").motion.clone();
                keys::start(self.worker, self.workbench, self.session, keys::Operation::Trim { source, start, end });
            }
            ScaleDuration(to) if self.workbench.draft.is_empty() => {
                keys::start(self.worker, self.workbench, self.session, keys::Operation::ScaleDuration(to));
            }
            KeyBatch(tool) if self.workbench.draft.is_empty() => {
                keys::start(self.worker, self.workbench, self.session, keys::Operation::KeyBatch(tool));
            }
            CycleInterpolation | SetCurveKey { .. } if self.workbench.draft.is_empty() => {
                let Some((_, record)) = self.context.record(self.editor, self.session) else { return; };
                let Some(channel) = self.workbench.active_channel(record).filter(|channel| !channel.is_material()) else { return; };
                if self.current.is_none_or(|track| channel.keys(track).is_empty()) { return; }
                let edit = if let SetCurveKey { time, ref key } = *command {
                    if self.workbench.selected_key_time(record) != Some(time) { return; }
                    Some((time, key.clone()))
                } else { None };
                let op = keys::Operation::Curve { placement: record.id.clone(), channel, edit };
                keys::start(self.worker, self.workbench, self.session, op);
            }
            InsertPose => self.insert(true),
            _ => {}
        }
    }

    /// 材质颜色在时间轴使用 0 到 1 的通道值。变换只接收属性栏和视口的姿势修改。
    fn set_material(&mut self, axis: usize, value: f32) {
        let Some((scene, record)) = self.context.record(self.editor, self.session) else { return; };
        let id = &record.id;
        let valid = match self.workbench.active_channel(record) {
            Some(Channel::MaterialColor) if axis < 3 => {
                let Some(mut color) = self.workbench.pose_for(record, scene).and_then(|p| p.color()) else { return; };
                color[axis] = value;
                self.workbench.set_material_color(scene, id, color)
            }
            Some(Channel::MaterialRoughness) if axis == 0 => self.workbench.set_material_roughness(scene, id, value),
            _ => return,
        };
        if !valid { self.editor.status = "数值超出当前属性的有效范围".into(); }
    }

    fn set_key_frame(&mut self, frame: f32) {
        let Some((_, record)) = self.context.record(self.editor, self.session) else { return; };
        let Some(previous) = self.workbench.selected_key_time(record) else { return; };
        let time = frame / self.workbench.clock.fps as f32;
        if time != previous && self.workbench.draft.is_empty() {
            keys::start(self.worker, self.workbench, self.session, keys::Operation::SetTime(time));
        }
    }

    fn insert(&mut self, whole_pose: bool) {
        let Some((scene, record)) = self.context.record(self.editor, self.session) else { return; };
        if !self.workbench.can_pose(scene, &record.id) { return; }
        let Some(pose) = self.workbench.pose_for(record, scene) else { return; };
        // 插姿势提交整组变动，无草稿时抓取当前变换；普通插键仅记录勾选的通道。
        let values = if whole_pose && !self.workbench.draft.is_empty() {
            self.workbench.draft.values()
        } else {
            Channel::ALL.map(|channel| {
                let keyed = self.workbench.keying_tracks.rows.captures(channel.index(), whole_pose, !channel.is_material());
                if keyed && channel.supported_by(record) { pose.channel_value(channel) } else { None }
            })
        };
        if values.iter().all(Option::is_none) { return; }
        // 仅材质关键帧可在网格尚未生成包围盒时写入，碰撞盒由首个变换键建立。
        let collider = if let Some(track) = self.current.filter(|track| track.has_transform_keys()) {
            track.collider
        } else if Channel::ALL.into_iter().zip(values).any(|(channel, value)| !channel.is_material() && value.is_some()) {
            let Some(collider) = preview::initial_collision(record, scene, self.bounds) else { return; };
            collider
        } else {
            None
        };
        let op = keys::Operation::Insert {
            base: new_track(&Target::new(scene, record), *self.timing, collider, supports_material(record)),
            time: self.workbench.seconds as f32, values,
        };
        keys::start(self.worker, self.workbench, self.session, op);
    }
}

impl panel::TimelineDocument for SceneTimeline<'_, '_> {
    type Key = SceneMotionKey;
    fn busy(&self) -> bool { self.workbench.editing_keys() }
    fn editable(&self) -> bool { self.workbench.editing && !self.workbench.playing }

    fn playback(&self) -> panel::Playback {
        panel::Playback { position: self.workbench.seconds, duration: self.timing.duration_seconds,
            playing: self.workbench.playing, fps: self.workbench.clock.fps }
    }

    fn set_playhead(&mut self, seconds: f64, playing: bool) {
        self.workbench.seek(seconds, self.timing.duration_seconds);
        if playing { self.workbench.draft = PoseDraft::default(); }
        self.workbench.playing = playing;
    }

    fn viewport(&self) -> Viewport { self.view.viewport }
    fn set_viewport(&mut self, viewport: Viewport, fps: Option<u32>) {
        self.view.viewport = viewport;
        if let Some(fps) = fps { self.workbench.clock.fps = fps; }
    }
    fn set_speed(&mut self, speed: f32) { self.workbench.clock.speed = speed; }
    fn set_groups_expanded(&mut self, expanded: bool) {
        // 场景索引只保存当前动作，切换时连同本地开合状态一起换代。
        self.view.state.set_all_expanded(0, expanded);
    }

    fn active_tracks(&self) -> impl Iterator<Item = (RowId, &[Self::Key])> {
        let target = self.current.and_then(|track| self.context.browser
            .placement_record_index(&track.placement_id, self.session.placement_structure_revision)
            .map(|index| (index, track)));
        Channel::ALL.into_iter().filter_map(move |channel| {
            let (index, track) = target?;
            self.workbench.keys_channel(channel).then(|| (tree::row_id(index, Some(channel)), channel.keys(track)))
        })
    }
    fn time(key: &Self::Key) -> f32 { key.time }

    fn clear_selection(&mut self) { self.retirement.push(std::mem::take(&mut self.workbench.keys)); }
    fn update_selection(&mut self, track: usize, update: impl FnOnce(&mut KeySelection, usize)) {
        let Some((record, Some(channel))) = tree::record_for_row(self.context, self.session, RowId::Track(track)) else { return; };
        let selection = Arc::make_mut(&mut self.workbench.keys);
        let entry = selection.entry(record.id.clone()).or_default();
        update(entry, channel.index());
        if entry.0.is_empty() { selection.remove(&record.id); }
    }

    fn select_row(&mut self, row: RowId, disclosure: bool, additive: bool) {
        if disclosure {
            if let Some(binding) = self.view.bindings().into_iter()
                .find(|b| b.channel.is_none() && tree::binding_id(b, self.context, self.session) == row)
            {
                self.view.toggle(binding.node);
            }
        } else if let Some((record, Some(channel))) = tree::record_for_row(self.context, self.session, row)
            && self.context.record(self.editor, self.session).is_some_and(|(_, current)| current.id == record.id)
        {
            self.workbench.select_track(channel, additive);
        }
    }

    fn selection_changed(&mut self, key: Option<(usize, usize)>) {
        if let Some((track, _)) = key {
            let tracks = &mut self.workbench.keying_tracks;
            tracks.rows.focus(&mut tracks.primary, Some(track % Channel::COUNT));
        }
    }

    fn move_keys(&mut self, delta: f32) {
        if !self.blocked() { keys::start(self.worker, self.workbench, self.session, keys::Operation::Move(delta)); }
    }

    fn shortcut(&mut self, action: EditorShortcutAction) {
        if action != EditorShortcutAction::Save && (self.busy() || !self.editable()) { return; }
        if let Some(scene) = self.workbench.scene.as_ref() {
            self.workbench.document_command = Some((scene.clone(), self.session.revision, action));
        }
    }

    fn edit(&mut self, action: Action) {
        if !self.workbench.editing && !matches!(action, Action::Copy | Action::PlaybackMode) { return; }
        match action {
            Action::PlaybackMode if !self.workbench.editing => {
                self.workbench.preview_mode = Some(self.workbench.preview_mode.unwrap_or(self.timing.playback).next());
                self.workbench.elapsed = self.workbench.seconds;
            }
            Action::PlaybackMode | Action::InsertKey | Action::DeleteKeys | Action::Paste if self.blocked() => {}
            Action::PlaybackMode => {
                self.timing.playback = self.timing.playback.next();
                self.workbench.seek(self.workbench.seconds, self.timing.duration_seconds);
            }
            Action::InsertKey => self.insert(false),
            Action::Copy => keys::start(self.worker, self.workbench, self.session, keys::Operation::Copy),
            Action::DeleteKeys => keys::start(self.worker, self.workbench, self.session, keys::Operation::Delete),
            Action::Paste => {
                let motion = &self.session.draft.as_ref().expect("已核对当前场景").motion;
                if let Some(copy) = &self.workbench.clipboard && Arc::ptr_eq(&copy.source, &motion.source) {
                    let op = keys::Operation::Paste { keys: copy.keys.clone(), time: self.workbench.seconds as f32 };
                    keys::start(self.worker, self.workbench, self.session, op);
                }
            }
            Action::Undo => self.shortcut(EditorShortcutAction::Undo),
            Action::Redo => self.shortcut(EditorShortcutAction::Redo),
            _ => {}
        }
    }
}

fn new_track(target: &Target, timing: SceneMotionTiming, collider: Option<crate::authoring::scene_motion::SceneMotionCollider>, supports_material: bool) -> SceneMotionTrack {
    SceneMotionTrack {
        placement_id: target.placement_id.clone(), duration_seconds: timing.duration_seconds, playback: timing.playback,
        position: Vec::new(), rotation: Vec::new(), scale: Vec::new(),
        material: default(), curves: Default::default(), supports_material, collider,
    }
}

pub(super) fn input(
    context: Context,
    mut editor: ResMut<SceneEditorState>,
    mut session: ResMut<EditorAuthoringSession>,
    mut workbench: ResMut<Workbench>,
    mut retirement: ResMut<AuthoringRetirement>,
    mut tree_opens: MessageReader<OpenSceneAnimation>,
    menu: Res<SceneContextMenuState>,
    clicks: Query<(&SceneMotionButton, &EditorButtonClick), (Changed<EditorButtonClick>, Without<InteractionDisabled>)>,
    numeric_mouse: Res<SceneEditorNumericScrubMouseGuard>,
    bounds: Res<SelectedPlacementViewportState>,
    mut timeline: TimelineInput,
    mut names: name::NameInput,
    mut view: ResMut<tree::SceneTimeline>,
    (mut clipboard, files): (ResMut<Clipboard>, Option<Res<crate::ui::file_manager::FileWriteReservations>>),
) {
    workbench.document_command = None;
    let panel = timeline.panels.iter().find(|(host, _)| **host == Host::Animation).map(|(_, state)| state);
    let host = timeline.scene.as_deref_mut().filter(|scene| scene.open && panel.is_some_and(|p| p.identity == scene.identity));
    let command = host.and_then(|scene| {
        let command = scene.command.take()?;
        if matches!(command, SceneClipCommand::SetMaterial(..) | SceneClipCommand::SetKeyFrame(_)
            | SceneClipCommand::CycleInterpolation | SceneClipCommand::SetCurveKey { .. }) {
            // 失焦与点选另一行可能同帧发生。控件核对的是投影时的目标，这里再核对已生效的场景选区。
            let row = scene.view.selected_channel?;
            let (record, channel) = tree::record_for_row(&context, &session, RowId::Track(row))?;
            if context.record(&editor, &session)?.1.id != record.id || workbench.active_channel(record) != channel {
                return None;
            }
        }
        Some(command)
    });
    if !context.can_edit(&editor, &session) {
        tree_opens.clear();
        return;
    }
    let Some(scene) = context.scene(&editor, &session) else {
        tree_opens.clear();
        return;
    };
    let draft = session.draft.as_ref().expect("已核对当前场景");
    use crate::ui::file_manager::BLENDER_FILE_BLOCKER;
    let write_blocked = files.as_ref().is_some_and(|files| draft.placement_file_locked(files));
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
    if matches!(command, Some(SceneClipCommand::Close)) { workbench.close(); return; }
    let active_id = command.as_ref().and_then(|_| motion.active_clip_id())
        .filter(|id| workbench.clip_id.as_deref() == Some(*id)).map(str::to_owned);
    let active_id = active_id.as_deref();
    let clip_edit = menu_action.and_then(|request| match &request.target.key {
        SceneObjectKey::MainSceneAnimation(id) => Some((id.as_str(), request.action)),
        _ => None,
    }).or_else(|| match command.as_ref() {
        Some(SceneClipCommand::Duplicate) => Some((active_id?, SceneMenuAction::Copy)),
        Some(SceneClipCommand::Delete) => Some((active_id?, SceneMenuAction::Delete)),
        _ => None,
    });
    let create = menu_action.is_some_and(|request| request.action == SceneMenuAction::NewSceneAnimation)
        || (matches!(command, Some(SceneClipCommand::Create)) && workbench.scene.as_ref() == Some(scene) && motion.available());
    let property_name = if can_click && !menu.owns_mouse()
        && !timeline.text.as_ref().is_some_and(|text| text.block_shortcuts)
    {
        names.read(&context, &editor, &session, timeline.keyboard.as_deref_mut(), timeline.focus.focus.as_deref_mut())
    } else { None };
    let rename = property_name.as_ref().map(|(id, name)| (id.as_str(), name.as_str())).or_else(|| {
        if let Some(SceneClipCommand::Rename(name)) = &command { return Some((active_id?, name.as_str())); }
        let request = menu_action.filter(|request| request.action == SceneMenuAction::Rename)?;
        let SceneObjectKey::MainSceneAnimation(id) = &request.target.key else { return None; };
        (request.name != request.target.name).then_some((id.as_str(), request.name.as_str()))
    });
    // 只拦写片段的操作，播放、查看、时间轴选区以及复制 ID 仍可用。
    let edits_clip = create || rename.is_some() || clip_edit.is_some_and(|(_, action)|
        matches!(action, SceneMenuAction::Copy | SceneMenuAction::Delete));
    let edit = if write_blocked && edits_clip {
        Some(Err(BLENDER_FILE_BLOCKER.into()))
    } else if create {
        Some(session.new_scene_motion_clip(DEFAULT_SCENE_ANIMATION_NAME).map(|id| {
            let draft = session.draft.as_mut().expect("已核对当前场景");
            draft.motion.select_clip(&id);
            workbench.open(&draft.scene_id, Some(&id), false);
            "已新建场景动画"
        }))
    } else if let Some((id, name)) = rename {
        Some(session.rename_scene_motion_clip(id, name).map(|()| "已改动画名称"))
    } else if let Some((id, action)) = clip_edit {
        match action {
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
                if workbench.clip_id.as_deref() == Some(id) { workbench.close(); }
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
    let adjacent = match command {
        Some(SceneClipCommand::Select(index)) if active_id.is_some() => Some(index),
        _ => None,
    };
    if click == Some(Open) || open_from_tree.is_some() || adjacent.is_some() {
        // 树行和「打开时间轴」不能在退出写入时丢掉当前帧尚未插入的姿势。
        if workbench.editing_keys() { return; }
        if !workbench.draft.is_empty() {
            editor.status = "请先插入或还原临时姿势".into();
            return;
        }
        let draft = session.draft.as_mut().expect("已核对当前场景");
        if draft.motion.available() {
            if let Some(index) = adjacent {
                if !draft.motion.select_clip_at(index) { return; }
            } else if let Some(id) = open_from_tree.or_else(|| context.browser.selected_scene_animation(&draft.scene_id))
                && !draft.motion.select_clip(id) { return; }
            workbench.open(&draft.scene_id, draft.motion.active_clip_id(), click == Some(Open));
        } else {
            editor.status = "当前场景没有可写入动画的主场景 GLB".into();
        }
    }
    let Some(scene) = context.scene(&editor, &session).filter(|scene| workbench.scene.as_ref() == Some(*scene))
        else { return; };
    let selected = context.record(&editor, &session).map(|(_, record)| record);
    let motion = &session.draft.as_ref().expect("已核对当前场景").motion;
    let Some(clip_id) = motion.active_clip_id().filter(|id| workbench.clip_id.as_deref() == Some(*id)) else { return; };
    let target = selected.map(|record| Target::new(scene, record));
    workbench.target_for_selection(scene, target.clone(), context.browser.selection.as_ref());
    let timing_before = motion.timing();
    // 撤销或重做时长变更后，原播放头可能已越过恢复的片段末尾。
    if workbench.seconds > f64::from(timing_before.duration_seconds) {
        workbench.seek(f64::from(timing_before.duration_seconds), timing_before.duration_seconds);
    }
    let mut timing = timing_before;
    if click == Some(ToggleAutoPlay) && workbench.editing {
        if write_blocked { editor.status = BLENDER_FILE_BLOCKER.into(); }
        else { timing.auto_play = !timing.auto_play; }
    }
    let insert = can_click && workbench.editing && !workbench.editing_keys() && timeline.insert_in_viewport();
    let panel = timeline.panels.iter().find(|(host, _)| **host == Host::Animation).map(|(_, state)| state);
    let mut document = SceneTimeline {
        worker: &timeline.worker,
        context: &context, session: &session, editor: &mut editor, workbench: &mut workbench,
        animation: timeline.animation.as_deref_mut(), view: &mut view, retirement: &mut retirement, timing: &mut timing, bounds: &bounds,
        current: target.as_ref().and_then(|t| motion.get(&t.placement_id)), write_blocked,
    };
    if let Some(command) = command.as_ref().filter(|_| active_id == Some(clip_id)) {
        document.apply_clip_command(command);
    }
    // 手柄只在释放时写草稿。属性栏拖数值则连续预览，等捕获结束后整组只记一笔历史。
    if document.workbench.draft.auto_insert && !document.busy() && document.editable()
        && timeline.scrub.as_ref().is_none_or(|scrub| scrub.entity.is_none())
    {
        document.workbench.draft.auto_insert = false;
        if document.animation.as_ref().is_some_and(|state| state.auto_key)
            && !document.workbench.draft.is_empty() && !document.blocked() { document.insert(true); }
    }
    if let Some(panel) = panel.filter(|p| tree::accepts(document.view, p, &session)) { panel.apply(&mut document); }
    if insert { panel::apply_command(&mut document, panel, &Command::Action(Action::InsertKey)); }
    if timing != timing_before {
        let clip_id = clip_id.to_owned();
        session.draft.as_mut().unwrap().motion.set_timing(timing);
        session.undo.push(EditorCommand::SceneMotionTimingChanged { clip_id, before: timing_before, after: timing });
        retirement.push(std::mem::take(&mut session.redo));
        session.mark_changed(&mut editor);
        editor.status = "场景动画已修改".into();
    }
}
