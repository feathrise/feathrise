//! 同窗切换场景与模型，核对编辑态实际可见的整组控件，并在场景上验证姿势、插帧与撤销。

use super::*;
use crate::{authoring::scene_motion::SceneMotionTrack, standalone::validation_fixture::ui_visible};
use feathrise_editor_animation::{
    AnimationAction as Action, AnimationButton, AnimationNumericField as Field, AnimationNumericInput,
};
use feathrise_editor_animation_model::{assembly::SceneTimelineHost, resources::AnimationEditorState};
use feathrise_editor_ui::EditorChecked;
use std::{collections::BTreeMap, sync::Arc};

const SCENE_EDIT: &str = "scene-panel-editing.png";
const GLB_EDIT: &str = "glb-panel-editing.png";
const SCENE_CURVE: &str = "scene-panel-curve.png";

#[derive(Debug, Default)]
pub(super) struct Check {
    step: Step,
    controls: BTreeMap<String, Entity>,
    original: Option<Arc<SceneMotionTrack>>,
    x: f32,
    undo: usize,
}

#[derive(Debug, Default, Clone, Copy)]
enum Step {
    #[default] Position, Capture, AwaitScene, Leave, Reenter, Manual, Insert, UndoManual,
    Enable, Auto, UndoAuto, Disable, Interpolate, StepKeys, UndoCubic, UndoStep, Restored,
    EnterGlb, Compare, AwaitGlb, ExitGlb, Preview,
    PickCurve, OpenCurve, Curve, AwaitCurve, ExitCurve, ReturnEdit, Finished,
}

fn track(world: &World) -> Option<Arc<SceneMotionTrack>> {
    world.resource::<EditorAuthoringSession>().draft.as_ref()?.motion.shared_track(PLATFORM)
}

fn peak_x(track: &SceneMotionTrack) -> Option<f32> {
    track.position.iter().find(|key| key.time == MATERIAL_KEY_TIME).map(|key| key.value[0])
}

/// 切换编辑的点击在本帧时间轴输入准备之后处理。等待公共操作栏发布同一模式，再读取实体与可见性。
fn projected(world: &mut World, editing: bool) -> bool {
    use shared::panel::{Action, Host, PanelState};
    world.query::<(&Host, &PanelState)>().iter(world).any(|(host, panel)| {
        *host == Host::Animation && panel.identity.is_some()
            && panel.controls.iter().any(|(action, _)| *action == Action::InsertKey) == editing
    })
}

/// 包含灰显项。当前目标不能改插值或没有待还原姿势时，控件仍应在同一个位置。
fn controls(world: &mut World) -> Result<BTreeMap<String, Entity>, String> {
    use Action::*;
    use shared::panel::Action as Timeline;
    let panel = widgets(world)?[0];
    let mut ids = BTreeMap::new();
    let mut record = |world: &World, name: String, ids_for_role: &mut dyn Iterator<Item = Entity>| -> Result<(), String> {
        let id = ids_for_role.next().ok_or_else(|| format!("动画控件 {name} 缺失"))?;
        if ids_for_role.next().is_some() { return Err(format!("存在重复的动画控件 {name}")); }
        if !under(world, id, panel) || !ui_visible(world, id) {
            return Err(format!("动画控件 {name} 不在面板可见范围内，实体 {id:?}"));
        }
        ids.insert(name, id);
        Ok(())
    };
    let mut buttons = world.query::<(Entity, &AnimationButton)>();
    for action in [ToggleEditing, PreviousBone, NextBone, ToggleAutoKey, InsertPose, PreviousClip,
        NextClip, ResetPose, CycleInterpolation, CloseTimeline]
    {
        record(world, format!("{action:?}"), &mut buttons.iter(world)
            .filter_map(|(id, button)| (button.action == action).then_some(id)))?;
    }
    let mut fields = world.query::<(Entity, &AnimationNumericInput)>();
    for field in [Field::Range(SceneMotionField::Frame), Field::Range(SceneMotionField::EndFrame), Field::Frame,
        Field::Value(0), Field::Value(1), Field::Value(2)]
    {
        record(world, format!("{field:?}"), &mut fields.iter(world)
            .filter_map(|(id, input)| (input.field == field).then_some(id)))?;
    }
    let mut operations = world.query::<(Entity, &shared::panel::Button, &shared::panel::Host)>();
    for &action in Timeline::ANIMATION {
        if matches!(action, Timeline::Undo | Timeline::Redo) { continue; }
        record(world, format!("{action:?}"), &mut operations.iter(world).filter_map(|(id, button, host)|
            (*host == shared::panel::Host::Animation && button.0 == action).then_some(id)))?;
    }
    let curve = animation_bridge::curve_control(world, false);
    record(world, "Curve".into(), &mut curve.into_iter())?;
    Ok(ids)
}

impl Check {
    fn id(&self, key: impl std::fmt::Debug) -> Entity {
        self.controls[&format!("{key:?}")]
    }

    fn press(&self, world: &mut World, run: &mut Run, action: Action) -> Result<bool, String> {
        let id = self.id(action);
        if !click_pending(run) && (!ui_visible(world, id) || world.get::<InteractionDisabled>(id).is_some()) {
            return Ok(false);
        }
        click(world, run, Some(id))
    }

    fn compare(&self, world: &mut World) -> Result<(), String> {
        let current = controls(world)?;
        if current != self.controls {
            return Err(format!("切换文档或编辑状态后替换了动画控件：{:?} -> {current:?}", self.controls));
        }
        Ok(())
    }

    fn check_preview(&self, world: &World) -> Result<(), String> {
        for id in [self.id(Action::InsertPose), self.id(Action::ToggleAutoKey), self.id(Field::Value(0)),
            self.id(shared::panel::Action::InsertKey)]
        {
            if ui_visible(world, id) && world.get::<InteractionDisabled>(id).is_none()
                && world.get::<NumericInputDisabled>(id).is_none()
            {
                return Err(format!("只读预览仍允许使用写入控件 {id:?}"));
            }
        }
        Ok(())
    }

    /// 只经原数值控件的提交契约和真实按钮操作。两次试写都要先看到业务回执，再各撤销一次。
    pub(super) fn advance(&mut self, world: &mut World, run: &mut Run) -> Result<bool, String> {
        use self::Step::*;
        let undo = world.resource::<EditorAuthoringSession>().undo.len();
        match self.step {
            Position => if click_button(world, run, SceneMotionButton::SelectPosition)? { self.step = Capture; },
            Capture => {
                // 场景输入之后，等下一次正式面板投影绑定到位置轨，避免把之前的粗糙度框当作 X。
                if key_tracks(world) != (true, false) || !at_frame(world, PEAK_FRAME)
                    || world.resource::<SceneTimelineHost>().path != Some(Channel::Position.path()) { return Ok(false); }
                self.original = track(world);
                self.x = peak_x(self.original.as_deref().ok_or("缺少电梯轨道")?).ok_or("缺少电梯峰值位置键")?;
                self.undo = undo;
                self.controls = controls(world)?;
                // 数字组件比通道标签晚一轮消费 SetValue。截图前核实实际显示的坐标，避免截到前一轨的粗糙度。
                let position = preview_transform(world).ok_or("缺少电梯预览")?.translation();
                if position.to_array().into_iter().enumerate().any(|(axis, expected)| {
                    world.get::<NumericInputValue>(self.id(Field::Value(axis))).and_then(|n| n.0.as_f32())
                        .is_none_or(|value| (value - expected).abs() > 0.0001)
                }) { return Ok(false); }
                request_screenshot(world, run.directory.join(SCENE_EDIT));
                self.step = AwaitScene;
            }
            AwaitScene => if let Some(result) = screenshot_result(world) { result?; self.step = Leave; },
            Leave => if self.press(world, run, Action::ToggleEditing)? { self.step = Reenter; },
            Reenter => if !world.resource::<SceneTimelineHost>().editing && projected(world, false) {
                self.check_preview(world)?;
                if self.press(world, run, Action::ToggleEditing)? { self.step = Manual; }
            },
            Manual | Auto => {
                let auto = matches!(self.step, Auto);
                let state = world.resource::<SceneTimelineHost>();
                if !state.editing || state.view.auto_key != auto
                    || world.get::<EditorChecked>(self.id(Action::ToggleAutoKey)).is_none_or(|check| check.0 != auto)
                { return Ok(false); }
                self.compare(world)?;
                let x = self.id(Field::Value(0));
                if world.get::<NumericInputDisabled>(x).is_some()
                    || world.get::<NumericInputValue>(x).and_then(|value| value.0.as_f32())
                        .is_none_or(|value| (value - self.x).abs() > 0.00001) { return Ok(false); }
                if commit_numeric(world, Some(x), self.x + if auto { 2.0 } else { 1.0 }) {
                    self.step = if auto { UndoAuto } else { Insert };
                }
            }
            Insert => {
                if undo != self.undo || track(world) != self.original { return Err("关闭自动插帧后，姿势尚未确认就覆盖了关键帧".into()); }
                if preview_transform(world).is_some_and(|t| (t.translation().x - self.x - 1.0).abs() < 0.001)
                    && self.press(world, run, Action::InsertPose)? { self.step = UndoManual; }
            }
            UndoManual | UndoAuto => {
                let auto = matches!(self.step, UndoAuto);
                if !click_pending(run) {
                    if undo == self.undo { return Ok(false); }
                    let expected = self.x + if auto { 2.0 } else { 1.0 };
                    if undo != self.undo + 1 || track(world).as_deref().and_then(peak_x) != Some(expected) {
                        return Err(format!("位置写入结果或撤销次数错误，自动插帧={auto}，目标 X={expected}"));
                    }
                }
                let button = action_button(world, EditorAction::Undo);
                if click(world, run, button)? { self.step = if auto { Disable } else { Enable }; }
            }
            Enable | Disable => {
                if undo != self.undo { return Ok(false); }
                if track(world) != self.original { return Err("一次撤销未还原完整电梯轨道".into()); }
                if self.press(world, run, Action::ToggleAutoKey)? {
                    self.step = if matches!(self.step, Enable) { Auto } else { Interpolate };
                }
            }
            Interpolate => if !world.resource::<AnimationEditorState>().auto_key && self.press(world, run, Action::CycleInterpolation)? {
                self.step = StepKeys;
            },
            StepKeys | UndoCubic | UndoStep => {
                // 每次以实际轨道采样器和作者历史为准，按钮文字单独变化不能证明插值写入。
                let (expected, count) = if matches!(self.step, UndoCubic) { ("CUBICSPLINE", 2) } else { ("STEP", 1) };
                if undo != self.undo + count { return Ok(false); }
                let track = track(world).ok_or("切换插值后场景轨道丢失")?;
                let mode = track.curve("translation").map(|curve| curve.interpolation.as_str());
                if mode != Some(expected) { return Err(format!("场景位置轨插值应为 {expected}，实际为 {mode:?}")); }
                if world.resource::<SceneTimelineHost>().view.interpolation != expected { return Ok(false); }
                if matches!(self.step, StepKeys) {
                    if self.press(world, run, Action::CycleInterpolation)? { self.step = UndoCubic; }
                } else {
                    let button = action_button(world, EditorAction::Undo);
                    if click(world, run, button)? {
                        self.step = if matches!(self.step, UndoCubic) { UndoStep } else { Restored };
                    }
                }
            }
            Restored => if undo == self.undo && world.resource::<SceneTimelineHost>().view.interpolation == "LINEAR"
                && at_frame(world, PEAK_FRAME) && at_peak(world, true)
            {
                if track(world) != self.original { return Err("撤销两次插值修改未还原完整电梯轨道".into()); }
                self.step = EnterGlb;
                return Ok(true);
            },
            EnterGlb => if self.press(world, run, Action::ToggleEditing)? { self.step = Compare; },
            Compare => {
                if !world.resource::<AnimationEditorState>().editing_animation() || !projected(world, true) { return Ok(false); }
                self.compare(world)?;
                if world.resource::<AnimationEditorState>().auto_key
                    || world.get::<EditorChecked>(self.id(Action::ToggleAutoKey)).is_none_or(|check| check.0) {
                    return Err("切换模型后没有保留场景时间轴的自动插帧设置".into());
                }
                request_screenshot(world, run.directory.join(GLB_EDIT));
                self.step = AwaitGlb;
            }
            AwaitGlb => if let Some(result) = screenshot_result(world) { result?; self.step = ExitGlb; },
            ExitGlb => if self.press(world, run, Action::ToggleEditing)? { self.step = Preview; },
            Preview => if !world.resource::<AnimationEditorState>().editing_animation() && projected(world, false) {
                self.check_preview(world)?;
                self.step = PickCurve;
                return Ok(true);
            }
            // 在已拉高的面板上实际展开曲线。工具行可能随图表滚动，固定标题上的退出编辑始终可达。
            PickCurve => if click_button(world, run, SceneMotionButton::SelectPosition)? { self.step = OpenCurve; },
            OpenCurve => {
                let toggle = self.controls["Curve"];
                if world.resource::<SceneTimelineHost>().path == Some(Channel::Position.path())
                    && world.get::<InteractionDisabled>(toggle).is_none() && click(world, run, Some(toggle))?
                { self.step = Curve; }
            }
            Curve => if animation_bridge::curve_graph(world).is_some() {
                request_screenshot(world, run.directory.join(SCENE_CURVE));
                self.step = AwaitCurve;
            },
            AwaitCurve => if let Some(result) = screenshot_result(world) { result?; self.step = ExitCurve; },
            ExitCurve => if self.press(world, run, Action::ToggleEditing)? { self.step = ReturnEdit; },
            ReturnEdit => if !world.resource::<SceneTimelineHost>().editing && animation_bridge::curve_graph(world).is_none()
                && self.press(world, run, Action::ToggleEditing)? { self.step = Finished; },
            Finished => if world.resource::<SceneTimelineHost>().editing {
                self.compare(world)?;
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(super) fn report(&self) -> Value {
        let ids: BTreeMap<_, _> = self.controls.iter().map(|(role, entity)| (role, entity.to_bits())).collect();
        json!({"visible_edit_controls":ids,"same_entities":true,"screenshots":[SCENE_EDIT,GLB_EDIT],
            "preview_writes_blocked":true,"position_x":[self.x,self.x+1.0,self.x,self.x+2.0,self.x],
            "interpolation_with_undo":["LINEAR","STEP","CUBICSPLINE","STEP","LINEAR"],
            "manual_insert_and_auto_key_undone":true,"numeric_input":"NumericInputCommitted","scene_curve":SCENE_CURVE})
    }
}
