//! 通过窗口鼠标框选跨轨关键帧、整组选中拖动，再用时间轴快捷键撤销。
use super::*;
use std::sync::Arc;
use crate::authoring::scene_motion::SceneMotionTrack;
use shared::panel::{Host, Lane, PanelInput, PanelState, RowButton};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Step {
    #[default] AimBox, PressBox, StretchBox, ReleaseBox, CheckBox,
    AimKey, PressKey, DragKey, ReleaseKey, CheckEdit, Control, Undo, ReleaseUndo, RestoreFrame, Finished,
}

#[derive(Debug, Default)]
pub(super) struct Check {
    step: Step,
    destination: DVec2,
    original: Option<Arc<SceneMotionTrack>>,
    undo_len: usize,
    redo_len: usize,
    pointer: MessageCursor<PointerInput>,
    commands: MessageCursor<PanelInput>,
    observed: Option<Step>,
    trace: Vec<Value>,
}

fn lane_point(world: &mut World, channel: Channel, time: f32) -> Option<(Entity, DVec2)> {
    let scroller = visible::<shared::Channels>(world)?;
    let (caption, _) = crate::ui::scene_motion::tree::row_for_validation(world, PLATFORM, Some(channel))?;
    if !inside_scroller(world, caption, scroller) { return None; }
    let button = *world.get::<RowButton>(caption)?;
    let panel = world.query::<(&Host, &PanelState)>().iter(world).find(|(host, _)| **host == Host::Animation)?.1;
    let row = panel.rows.get(button.slot)?;
    if panel.row_count != PLATFORM_ROWS || !panel.editable || !row.selectable || Some(row.id) != button.row { return None; }
    let view = panel.viewport;
    world.query::<(Entity, &Host, &Lane, &UiGlobalTransform, &ComputedNode, &InheritedVisibility)>().iter(world)
        .find_map(|(entity, host, lane, transform, node, visible)| {
            (*host == Host::Animation && lane.0 == Some(button.slot) && visible.get() && !node.is_empty()).then(|| {
                let offset = ((time - view.start) / view.span - 0.5) * node.size().x;
                (entity, (transform.translation + Vec2::X * offset).as_dvec2())
            })
        })
}

fn pointer_hits_lane(In((window_id, lane)): In<(Entity, Entity)>, windows: Query<&Window>,
    parents: Query<&ChildOf>, hit: feathrise_editor_ui::UiPointerHit) -> bool {
    let Ok(window) = windows.get(window_id) else { return false; };
    let Some(position) = window.cursor_position() else { return false; };
    let target = bevy::camera::RenderTarget::Window(bevy::window::WindowRef::Entity(window_id))
        .normalize(Some(window_id)).unwrap();
    let cursor = bevy::picking::pointer::Location { target, position };
    hit.target_at(&cursor, |entity| entity == lane || parents.iter_ancestors(entity).any(|parent| parent == lane)).is_some()
}

fn current(world: &World) -> Option<Arc<SceneMotionTrack>> {
    world.get_resource::<EditorAuthoringSession>()?.draft.as_ref()?.motion.shared_track(PLATFORM)
}

fn selected(world: &World, time: f32) -> bool {
    world.resource::<Workbench>().keys.get(PLATFORM).is_some_and(|selection|
        selection.contains(Channel::Position.index(), time) && selection.contains(Channel::Rotation.index(), time))
}

impl Check {
    fn observe(&mut self, world: &mut World) {
        if self.observed == Some(self.step) || self.step == Step::AimBox { return; }
        self.observed = Some(self.step);
        let events: Vec<_> = self.pointer.read(world.resource::<Messages<PointerInput>>())
            .filter(|event| event.pointer_id == PointerId::Mouse)
            .map(|event| json!([format!("{:?}", event.action), event.location.position.to_array()])).collect();
        let commands: Vec<_> = self.commands.read(world.resource::<Messages<PanelInput>>())
            .filter(|input| input.host == Host::Animation).map(|input| format!("{:?}", input.command)).collect();
        let panel = world.query::<(&Host, &PanelState)>().iter(world).find(|(host, _)| **host == Host::Animation)
            .map(|(_, state)| json!({"identity":state.identity,"page":state.viewport.page,"held":state.held,
                "can_start":state.can_start,"editable":state.editable,"rows":state.rows.iter()
                    .map(|row| format!("{:?}",row.id)).collect::<Vec<_>>()}));
        self.trace.push(json!({"step":format!("{:?}",self.step),"logical_pointer":events,"commands":commands,"panel":panel}));
    }

    pub(super) fn advance(&mut self, world: &mut World, window: Entity) -> Result<bool, String> {
        use self::Step::*;
        let cursor = |world: &mut World, position| crate::ui::file_manager_validation::move_cursor(world, window, position);
        self.observe(world);
        match self.step {
            AimBox => {
                // 切回电梯后等未插帧模型从通道树移除，且行池绑定到电梯的完整通道。
                if world.resource::<SceneTimeline>().len() != PLATFORM_ROWS || world.resource::<crate::resources::SceneEditorNumericScrubMouseGuard>().blocked() { return Ok(false); }
                let Some((_, point)) = lane_point(world, Channel::Position, 0.25) else { return Ok(false); };
                let Some((_, end)) = lane_point(world, Channel::Rotation, 0.75) else { return Ok(false); };
                self.pointer.clear(world.resource::<Messages<PointerInput>>());
                self.commands.clear(world.resource::<Messages<PanelInput>>());
                self.trace.push(json!({"physical_box":[point.to_array(),end.to_array()]}));
                self.original = current(world);
                self.undo_len = world.resource::<EditorAuthoringSession>().undo.len();
                self.redo_len = world.resource::<EditorAuthoringSession>().redo.len();
                cursor(world, point); self.step = PressBox;
            }
            PressBox => {
                let Some((lane, point)) = lane_point(world, Channel::Position, 0.25) else { return Ok(false); };
                if !world.run_system_cached_with(pointer_hits_lane, (window, lane)).map_err(|error| error.to_string())? {
                    return Err(format!("框选起点没有命中当前可见位置轨道 {lane:?}，目标物理坐标 {point:?}，窗口光标 {:?}", world.get::<Window>(window).and_then(Window::physical_cursor_position)));
                }
                mouse(world, window, ButtonState::Pressed); self.step = StretchBox;
            }
            StretchBox => {
                let Some((_, point)) = lane_point(world, Channel::Rotation, 0.75) else { return Ok(false); };
                self.destination = point;
                cursor(world, point); self.step = ReleaseBox;
            }
            ReleaseBox | ReleaseKey => {
                if !cursor_arrived(world, window, self.destination) { return Ok(false); }
                mouse(world, window, ButtonState::Released);
                self.step = if self.step == ReleaseBox { CheckBox } else { CheckEdit };
            }
            CheckBox => {
                if !selected(world, 0.5) {
                    return Err(format!("窗口框选结束后两条轨道未同时选中第 15 帧，选区 {:?}", world.resource::<Workbench>().keys.get(PLATFORM)));
                }
                if world.resource::<EditorAuthoringSession>().undo.len() != self.undo_len { return Err("框选关键帧不应写入作者历史".into()); }
                self.step = AimKey;
            }
            AimKey => {
                if world.resource::<crate::resources::SceneEditorNumericScrubMouseGuard>().blocked() { return Ok(false); }
                let Some((_, point)) = lane_point(world, Channel::Position, 0.5) else { return Ok(false); };
                cursor(world, point); self.step = PressKey;
            }
            PressKey => { mouse(world, window, ButtonState::Pressed); self.step = DragKey; }
            DragKey => {
                let Some((_, point)) = lane_point(world, Channel::Position, 1.0) else { return Ok(false); };
                self.destination = point;
                cursor(world, point); self.step = ReleaseKey;
            }
            CheckEdit => {
                let Some(track) = current(world) else { return Ok(false); };
                if world.resource::<EditorAuthoringSession>().undo.len() == self.undo_len { return Ok(false); }
                let mut expected = self.original.as_deref().ok_or("缺少拖动前场景轨道")?.clone();
                for keys in [&mut expected.position, &mut expected.rotation] {
                    let key = keys.iter_mut().find(|key| key.time == 0.5).ok_or("夹具缺少第 15 帧")?;
                    key.time = 1.0;
                }
                if *track != expected || !selected(world, 1.0) || selected(world, 0.5)
                    || world.resource::<EditorAuthoringSession>().undo.len() != self.undo_len + 1
                { return Err("跨轨拖动没有整组移到第 30 帧并生成一笔历史".into()); }
                self.step = Control;
            }
            Control => {
                crate::standalone::validation_fixture::key_state(world, window, KeyCode::ControlLeft, Key::Control, ButtonState::Pressed);
                self.step = Undo;
            }
            Undo => {
                crate::standalone::validation_fixture::key_state(world, window, KeyCode::KeyZ, Key::Character("z".into()), ButtonState::Pressed);
                self.step = ReleaseUndo;
            }
            ReleaseUndo => {
                crate::standalone::validation_fixture::key_state(world, window, KeyCode::KeyZ, Key::Character("z".into()), ButtonState::Released);
                crate::standalone::validation_fixture::key_state(world, window, KeyCode::ControlLeft, Key::Control, ButtonState::Released);
                self.step = RestoreFrame;
            }
            RestoreFrame => {
                let Some(track) = current(world) else { return Ok(false); };
                let session = world.resource::<EditorAuthoringSession>();
                if session.undo.len() != self.undo_len { return Ok(false); }
                if session.redo.len() != 1 || !Arc::ptr_eq(&track, self.original.as_ref().unwrap()) {
                    return Err("一次撤销没有恢复拖动前的场景轨道".into());
                }
                if commit(world, SceneMotionField::Frame, PEAK_FRAME) { self.step = Finished; }
            }
            Finished => return Ok(at_frame(world, PEAK_FRAME)),
        }
        Ok(false)
    }

    pub(super) fn report(&self) -> Value {
        json!({"selection": ["translation", "rotation"], "from_frame": 15, "to_frame": 30,
            "undo_before": self.undo_len, "undo_after_move": self.undo_len + 1, "undo_after_undo": self.undo_len,
            "redo_before": self.redo_len, "original_tracks_restored": true, "window_gestures":self.trace})
    }
}
