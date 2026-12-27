//! 接在蒙皮形态键重开之后，使用原片段、可见关节和移动手柄验证姿势编辑、历史及 GLB 保存。

mod controls;

use super::{AnimationCommand as Action, AnimationEditorState, EditorAction, Run, SceneEditorActionButton,
    capture, click, click_animation, click_entity, evidence::sha256, key, skin, workflow_validation};
use crate::{standalone::{advance_pose_drag, joint_move_targets},
    ui::file_manager_validation::pointer_click};
use bevy::{input::keyboard::Key, input_focus::InputFocus, math::DVec2, prelude::*, text::EditableText,
    tasks::{IoTaskPool, Task, futures::check_ready}};
use feathrise_editor_animation_model::{data::AnimationDocument, preview::PreviewRuntime, types::PoseTool};
use feathrise_editor_animation::{AnimationNumericField as Field, AnimationNumericInput};
use feathrise_editor_animation_model::assembly::ClipFrameField;
use feathrise_editor_ui::{ActiveNumericInput, NumericInputDisabled, components::NumericInputEditState};
use serde_json::{Value, json};
use std::fs;

const HAND: usize = 8;
const MIRROR: usize = 5;
const FOOT: usize = 11;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Step {
    Clip, Open, Edit, Prepare, Select(usize), Pick(usize), Start, Next, Enable(usize), Drag(usize),
    Mirror, Mirrored, Lock, History(usize), Capture, Save, Readback,
    Path, Library, PoseName, TypeName, Store, Refresh, Inspect, Manage, Duplicate, Last, Apply,
    Copy, Copied, Pasted, UndoPaste, Applied, SaveClip, ReloadClip,
    Onion, EndGhost, StartGhost, Gap, Middle, Ghosts, Limit, Axis, Minimum, Key, VerifyKey,
    HideOnion, SaveLimit, ReadLimit, Rig(controls::Stage), Complete,
}

#[derive(Default)]
pub(super) struct Witness {
    click: Option<(DVec2, u8)>,
    drag: Option<(DVec2, DVec2, u8)>,
    cursor: usize,
    start: Vec3,
    hand: Vec3,
    foot: Vec3,
    displaced: Vec3,
    time: f32,
    before: Option<Task<Result<String, String>>>,
    hash: Option<String>,
    readback: Option<Task<Result<Value, String>>>,
    revision: u64,
    stored_hand: Vec3,
    before_apply: Vec3,
    path: Option<(Vec3, Vec3, usize)>,
    typing: Option<Entity>,
    end_ghost: [usize; 2],
    start_ghost: [usize; 2],
    inspector_x: f32,
    controls: controls::Witness,
}

/// 走原生数值框的点击、输入、确认流程。后续步骤再从会话与磁盘核对实际采用值。
fn number(world: &mut World, run: &mut Run, window: Entity, field: Field, value: &'static str) -> bool {
    let entity = world.query_filtered::<(Entity, &AnimationNumericInput, &ComputedNode, &InheritedVisibility),
        Without<NumericInputDisabled>>().iter(world)
        .find_map(|(id, f, area, vis)| (f.field == field && !area.is_empty() && vis.get()).then_some(id));
    input_number(world, run, window, entity, value)
}

pub(super) fn input_number(world: &mut World, run: &mut Run, window: Entity, entity: Option<Entity>, value: &str) -> bool {
    if let Some(entity) = run.kinematics.typing {
        if world.resource::<ActiveNumericInput>().entity != Some(entity) { return false; }
        let Some(edit) = world.get::<NumericInputEditState>(entity) else { return false; };
        if edit.buffer != value {
            key(world, window, KeyCode::Digit0, Key::Character(value.into()), Some(value));
            return false;
        }
        key(world, window, KeyCode::Enter, Key::Enter, None);
        run.kinematics.typing = None;
        return true;
    }
    if click_entity(world, run, window, entity) { run.kinematics.typing = entity; }
    false
}

fn joint(world: &World, node: usize) -> Option<Vec3> {
    let state = world.resource::<AnimationEditorState>();
    let pose = world.resource::<PreviewRuntime>().published_pose.as_ref()?;
    if state.busy() || !pose.can_start_edit(state) { return None; }
    Some(pose.world.get(node)?.transform_point3(Vec3::ZERO))
}

pub(super) fn advance(world: &mut World, run: &mut Run, window: Entity, step: Step) -> Result<Option<Step>, String> {
    // 发生等待时留下原控件与视口截图，便于区分布局、输入和后台发布阻塞。
    let waiting = "standalone-glb-pose-waiting.png";
    if !matches!(step, Step::Capture | Step::Inspect | Step::Rig(controls::Stage::Image
        | controls::Stage::ColliderImage | controls::Stage::Contact)) && run.stage_started.elapsed().as_secs() >= 4
        && !run.screenshots.contains_key(waiting) && !capture(world, run, waiting)? {
        return Ok(None);
    }
    let source = run.assets.join(skin::PATH);
    let state = world.resource::<AnimationEditorState>();
    let Some(session) = state.sessions.get(&source) else { return Ok(None); };
    let cursor = session.cursor;
    // 烘焙后的二次保存和独立重开都回到控制器所在的原片段，不能误开第一个片段或烘焙副本。
    let reopen = run.character_mode.as_deref() == Some("reopen");
    let after_bake = run.steps.contains_key("standalone_glb_rig_controls");
    let clip = usize::from(reopen || after_bake);
    let next = match step {
        // 重开保留作者历史时原时间轴可能仍然可见，此时属性栏不再提供「打开动作」按钮。
        Step::Clip | Step::Open if state.source() == Some(&source) && session.clip == clip
            && state.timeline_shown() && state.visible() => Step::Edit,
        Step::Clip | Step::Open => {
            let id = session.document.clips.get(clip).ok_or("缺少待验证的原片段")?.source_index;
            if step == Step::Clip {
                if !skin::select_clip(world, run, window, skin::PATH, id) { return Ok(None); }
                Step::Open
            } else {
                if !skin::open_clip(world, run, window, id) { return Ok(None); }
                Step::Edit
            }
        }
        Step::Edit => {
            if !state.visible() || state.source() != Some(&source) || session.clip != clip { return Ok(None); }
            if !state.editable() && !click_animation(world, run, window, Action::ToggleEditing) { return Ok(None); }
            Step::Prepare
        }
        Step::Prepare => {
            if !state.editable() || state.busy() { return Ok(None); }
            let action = if state.playing { Some(Action::TogglePlayback) }
                else if !session.show_skeleton_tools { Some(Action::ToggleSkeletonTools) }
                else if session.position != 0. { Some(Action::FirstFrame) }
                else if !state.auto_key { Some(Action::ToggleAutoKey) } else { None };
            if let Some(action) = action { click_animation(world, run, window, action); return Ok(None); }
            // 新进程从文件树打开原动作，等待同一套已发布姿势与绑定模型，不重跑制作步骤。
            if reopen { return Ok(Some(Step::Rig(controls::Stage::Reopen))); }
            if after_bake { return Ok(Some(Step::Rig(controls::Stage::ReturnToClip))); }
            let Some(start) = joint(world, HAND) else { return Ok(None); };
            run.kinematics.start = start;
            run.kinematics.cursor = cursor;
            Step::Select(HAND)
        }
        Step::Select(node) => {
            if !click_animation(world, run, window, Action::SelectPose) { return Ok(None); }
            Step::Pick(node)
        }
        Step::Pick(node) => {
            if state.pose_tool != PoseTool::Select { return Ok(None); }
            if session.selected_node != Some(node) || run.kinematics.click.is_some() {
                let Some((at, start, end)) = joint_move_targets(world, node) else { return Ok(None); };
                let Some(canvas) = crate::standalone::pose_canvas(world) else { return Ok(None); };
                // 夹具只有躯干和左臂有网格。原网格取景可能裁掉右手或脚掌，先滚轮退到全程可见。
                if run.kinematics.click.is_none() && [at, start, end].iter().any(|p| !canvas.contains(p.as_vec2())) {
                    super::author::zoom_viewport(world, window, -1.);
                    return Ok(None);
                }
                pointer_click(world, &mut run.kinematics.click, window, at, MouseButton::Left);
                return Ok(None);
            }
            match node {
                FOOT => Step::Start, MIRROR if session.clip == 1 => Step::Limit,
                MIRROR => Step::Path, _ => Step::Enable(node),
            }
        }
        Step::Start => {
            let Some(foot) = joint(world, FOOT) else { return Ok(None); };
            run.kinematics.foot = foot;
            if !click_animation(world, run, window, Action::LockFoot) { return Ok(None); }
            Step::Next
        }
        Step::Next => {
            if session.foot_start.as_ref().is_none_or(|a| a.node != FOOT || a.time != 0.)
                || !click_animation(world, run, window, Action::NextFrame) {
                return Ok(None);
            }
            Step::Enable(FOOT)
        }
        Step::Enable(node) => {
            if node == FOOT && session.position <= 0. { return Ok(None); }
            if !click_animation(world, run, window, Action::ToggleIk) { return Ok(None); }
            Step::Drag(node)
        }
        Step::Drag(node) => {
            if !session.ik_enabled || state.pose_tool != PoseTool::Move { return Ok(None); }
            if run.kinematics.drag.is_none() {
                let Some((_, start, end)) = joint_move_targets(world, node) else { return Ok(None); };
                run.kinematics.drag = Some((start, end, 0));
            }
            if !advance_pose_drag(world, &mut run.kinematics.drag)? { return Ok(None); }
            if node == FOOT { Step::Lock } else { Step::Mirror }
        }
        Step::Mirror => {
            let Some(hand) = joint(world, HAND).filter(|_| cursor == run.kinematics.cursor + 1) else { return Ok(None); };
            if hand.distance(run.kinematics.start) < 0.05 { return Err("移动手柄没有带动右手".into()); }
            run.kinematics.hand = hand;
            if !click_animation(world, run, window, Action::MirrorPose) { return Ok(None); }
            Step::Mirrored
        }
        Step::Mirrored => {
            let Some(hand) = joint(world, MIRROR).filter(|_| cursor == run.kinematics.cursor + 2) else { return Ok(None); };
            if hand.distance(run.kinematics.hand * Vec3::new(-1., 1., 1.)) > 1e-3 {
                return Err(format!("左右手镜像落点不符，右手 {:?}，镜像后左手 {hand:?}", run.kinematics.hand));
            }
            Step::Select(FOOT)
        }
        Step::Lock => {
            let Some(foot) = joint(world, FOOT).filter(|_| cursor == run.kinematics.cursor + 3) else { return Ok(None); };
            if foot.distance(run.kinematics.foot) < 0.05 { return Err("下一帧拖动未改变脚掌位置".into()); }
            run.kinematics.displaced = foot;
            run.kinematics.time = session.position;
            if !click_animation(world, run, window, Action::LockFoot) { return Ok(None); }
            Step::History(0)
        }
        Step::History(index) => {
            let count = if index == 1 { 3 } else { 4 };
            let Some(foot) = joint(world, FOOT).filter(|_| cursor == run.kinematics.cursor + count) else { return Ok(None); };
            let expected = if index == 1 { run.kinematics.displaced } else { run.kinematics.foot };
            if foot.distance(expected) > 1e-3 { return Err(format!("锁脚历史 {index} 位置错误 {foot:?}，预期 {expected:?}")); }
            if index == 2 { Step::Capture } else {
                let action = if index == 0 { EditorAction::Undo } else { EditorAction::Redo };
                if !click(world, run, window, |button: &SceneEditorActionButton| button.0 == action) { return Ok(None); }
                Step::History(index + 1)
            }
        }
        Step::Capture => {
            let before = run.kinematics.before.get_or_insert_with(|| IoTaskPool::get().spawn(async move {
                fs::read(&source).map(|bytes| sha256(&bytes)).map_err(|error| error.to_string())
            }));
            if run.kinematics.hash.is_none() {
                let Some(hash) = check_ready(before) else { return Ok(None); };
                run.kinematics.hash = Some(hash?);
            }
            if !capture(world, run, "standalone-glb-kinematics.png")? { return Ok(None); }
            Step::Save
        }
        Step::Save => {
            if !session.dirty() { return Err("锁脚后没有待保存的姿势".into()); }
            if !click(world, run, window, |button: &SceneEditorActionButton| button.0 == EditorAction::Save) { return Ok(None); }
            Step::Readback
        }
        Step::Readback => {
            let Some((_, receipt)) = state.project_save_receipt.as_ref().filter(|(path, _)| *path == source)
                else { return Ok(None); };
            receipt.as_ref().map_err(Clone::clone)?;
            if state.busy() || session.dirty() { return Ok(None); }
            let p = &mut run.kinematics;
            if p.readback.is_none() {
                let (time, hand, foot) = (p.time, p.hand, p.foot);
                p.readback = Some(IoTaskPool::get().spawn(async move {
                    let bytes = fs::read(&source).map_err(|error| error.to_string())?;
                    let document = AnimationDocument::load(&source)?;
                    let point = |at: f32, node: usize| workflow_validation::pose_world_at(&document, 0, at)?
                        .get(node).map(|m| m.transform_point3(Vec3::ZERO));
                    let left = point(0., MIRROR).ok_or("重载缺少左手")?;
                    let end = point(time, FOOT).ok_or("重载缺少脚掌")?;
                    if left.distance(hand * Vec3::new(-1., 1., 1.)) > 1e-3 || end.distance(foot) > 1e-3
                        || document.morph_weights(skin::NODE) != Some(&[0.5, 0.0][..]) {
                        return Err("GLB 重载的镜像手、锁脚或原形态权重错误".into());
                    }
                    Ok(json!({"source_after_sha256":sha256(&bytes),"left_hand":left.to_array(),"foot":end.to_array()}))
                }));
            }
            let Some(disk) = check_ready(p.readback.as_mut().unwrap()) else { return Ok(None); };
            run.steps.insert("standalone_glb_pose_tools".into(), json!({
                "path":skin::PATH, "source_before_sha256":p.hash, "hand_before":p.start.to_array(), "ik_right_hand":p.hand.to_array(),
                "foot_before":p.foot.to_array(), "foot_displaced":p.displaced.to_array(), "time":p.time,
                "history_commands":cursor - p.cursor, "save_receipt":receipt, "disk":disk?,
            }));
            p.readback = None;
            Step::Select(MIRROR)
        }
        Step::Path => {
            if !click_animation(world, run, window, Action::ToggleMotionPath) { return Ok(None); }
            Step::Library
        }
        Step::Library => {
            if !session.show_motion_path || !click_animation(world, run, window, Action::TogglePoseLibrary) {
                return Ok(None);
            }
            Step::PoseName
        }
        Step::PoseName => {
            // 原生文本框没有工具按钮的 UiInteraction；按实际布局点击，下一帧检查原生焦点。
            let Some(field) = workflow_validation::pose_name_input(world) else { return Ok(None); };
            let Some(layout) = world.get::<bevy::ui::UiGlobalTransform>(field) else { return Ok(None); };
            let at = layout.translation.as_dvec2();
            if !pointer_click(world, &mut run.kinematics.click, window, at, MouseButton::Left) { return Ok(None); }
            Step::TypeName
        }
        Step::TypeName => {
            let Some(input) = workflow_validation::pose_name_input(world) else { return Ok(None); };
            if world.resource::<InputFocus>().get() != Some(input) { return Ok(None); }
            for (code, name) in [(KeyCode::KeyP, "p"), (KeyCode::KeyO, "o"), (KeyCode::KeyS, "s"), (KeyCode::KeyE, "e")] {
                key(world, window, code, Key::Character(name.into()), Some(name));
            }
            Step::Store
        }
        Step::Store => {
            let Some(input) = workflow_validation::pose_name_input(world) else { return Ok(None); };
            if world.get::<EditableText>(input).is_none_or(|field| field.value().to_string() != "pose") { return Ok(None); }
            let Some(hand) = joint(world, MIRROR) else { return Ok(None); };
            run.kinematics.stored_hand = hand;
            if !click_animation(world, run, window, Action::SavePose) { return Ok(None); }
            Step::Refresh
        }
        Step::Refresh => {
            let Some((version, "pose")) = workflow_validation::pose_library_entry(world) else { return Ok(None); };
            run.kinematics.revision = version;
            if !click_animation(world, run, window, Action::RefreshPoses) { return Ok(None); }
            Step::Inspect
        }
        Step::Inspect => {
            let Some((version, "pose")) = workflow_validation::pose_library_entry(world) else { return Ok(None); };
            let Some(path) = workflow_validation::motion_path(world, MIRROR) else { return Ok(None); };
            if version <= run.kinematics.revision || path.2 < 3 || path.0.distance(path.1) < 0.01 { return Ok(None); }
            run.kinematics.path = Some(path);
            if !capture(world, run, "standalone-glb-pose-library.png")? { return Ok(None); }
            Step::Copy
        }
        Step::Copy => {
            if !click_animation(world, run, window, Action::CopyPose) { return Ok(None); }
            Step::Copied
        }
        Step::Copied => {
            let Some((_, records)) = workflow_validation::copied_pose(world) else { return Ok(None); };
            if cursor != run.kinematics.cursor + 4 || records == 0 { return Err("复制姿势意外更改历史或内容为空".into()); }
            run.steps.insert("standalone_glb_pose_clipboard".into(), json!({"records": records}));
            Step::Manage
        }
        Step::Manage | Step::Duplicate => {
            let button = if step == Step::Manage { workflow_validation::original_manage_button(world) }
                else { workflow_validation::original_duplicate_button(world) };
            if !click_entity(world, run, window, button) { return Ok(None); }
            if step == Step::Manage { Step::Duplicate } else { Step::Last }
        }
        Step::Last => {
            if state.busy() || session.clip != 1 || cursor != run.kinematics.cursor + 5 { return Ok(None); }
            if !click_animation(world, run, window, Action::LastFrame) { return Ok(None); }
            Step::Apply
        }
        Step::Apply => {
            if session.position < 0.99 || session.clip != 1 { return Ok(None); }
            let Some(hand) = joint(world, MIRROR) else { return Ok(None); };
            if hand.distance(run.kinematics.stored_hand) < 0.01 { return Err("姿势夹具末帧和保存姿势相同".into()); }
            run.kinematics.before_apply = hand;
            if !click_animation(world, run, window, Action::PastePose) { return Ok(None); }
            Step::Pasted
        }
        Step::Pasted => {
            let Some(hand) = joint(world, MIRROR).filter(|_| cursor == run.kinematics.cursor + 6) else { return Ok(None); };
            if hand.distance(run.kinematics.stored_hand) > 1e-4 { return Err("粘贴插帧与复制的左手姿势不符".into()); }
            run.steps["standalone_glb_pose_clipboard"]["pasted"] = json!(hand.to_array());
            if !click(world, run, window, |button: &SceneEditorActionButton| button.0 == EditorAction::Undo) { return Ok(None); }
            Step::UndoPaste
        }
        Step::UndoPaste => {
            let Some(hand) = joint(world, MIRROR).filter(|_| cursor == run.kinematics.cursor + 5) else { return Ok(None); };
            if hand.distance(run.kinematics.before_apply) > 1e-4 { return Err("撤销粘贴未还原副本末帧".into()); }
            run.steps["standalone_glb_pose_clipboard"]["undo"] = json!(hand.to_array());
            if !click_animation(world, run, window, Action::ApplyPose) { return Ok(None); }
            Step::Applied
        }
        Step::Applied => {
            let Some(hand) = joint(world, MIRROR).filter(|_| cursor == run.kinematics.cursor + 6) else { return Ok(None); };
            if hand.distance(run.kinematics.stored_hand) > 1e-4 { return Err("复制动作末帧应用姿势后位置不符".into()); }
            Step::SaveClip
        }
        Step::SaveClip => {
            if !click(world, run, window, |button: &SceneEditorActionButton| button.0 == EditorAction::Save) { return Ok(None); }
            Step::ReloadClip
        }
        Step::ReloadClip => {
            let Some((_, receipt)) = state.project_save_receipt.as_ref().filter(|(path, _)| *path == source)
                else { return Ok(None); };
            receipt.as_ref().map_err(Clone::clone)?;
            if state.busy() || session.dirty() { return Ok(None); }
            let p = &mut run.kinematics;
            let (first, last, points) = p.path.ok_or("缺少原始运动轨迹")?;
            if p.readback.is_none() {
                let expected = p.stored_hand;
                p.readback = Some(IoTaskPool::get().spawn(async move {
                    let bytes = fs::read(&source).map_err(|error| error.to_string())?;
                    let document = AnimationDocument::load(&source)?;
                    let point = |clip| workflow_validation::pose_world_at(&document, clip, 1.)?
                        .get(MIRROR).map(|m| m.transform_point3(Vec3::ZERO));
                    let before = point(0).ok_or("原动作缺失")?;
                    let applied = point(1).ok_or("复制的动作缺失")?;
                    if applied.distance(expected) > 1e-4 || before.distance(last) > 1e-4 {
                        return Err("姿势落盘后原动作轨迹或复制动作末帧不符".into());
                    }
                    Ok(json!({"source_after_sha256":sha256(&bytes),"original_last":before.to_array(),
                        "applied_last":applied.to_array(),"clips":document.clips.len()}))
                }));
            }
            let Some(disk) = check_ready(p.readback.as_mut().unwrap()) else { return Ok(None); };
            run.steps.insert("standalone_glb_pose_library".into(), json!({
                "path":skin::PATH,"pose":workflow_validation::pose_library_entry(world).map(|(_, name)| name),
                "first":first.to_array(),"last":last.to_array(),"path_points":points,
                "stored":p.stored_hand.to_array(),"before":p.before_apply.to_array(),
                "history_commands":cursor-p.cursor,"save_receipt":receipt,"disk":disk?,
            }));
            p.readback = None;
            Step::Onion
        }
        Step::Onion => {
            if !click_animation(world, run, window, Action::ToggleOnion) { return Ok(None); }
            Step::EndGhost
        }
        Step::EndGhost => {
            let Some(counts) = workflow_validation::onion_skin(world).filter(|c| c[0] > 0 && c[1] == 0) else { return Ok(None); };
            run.kinematics.end_ghost = counts;
            if !click_animation(world, run, window, Action::FirstFrame) { return Ok(None); }
            Step::StartGhost
        }
        Step::StartGhost => {
            let Some(counts) = workflow_validation::onion_skin(world).filter(|c| c[0] == 0 && c[1] > 0) else { return Ok(None); };
            run.kinematics.start_ghost = counts;
            Step::Gap
        }
        Step::Gap => {
            if !number(world, run, window, Field::OnionStep, "10") { return Ok(None); }
            Step::Middle
        }
        Step::Middle => {
            if session.onion_frames != 10 || !number(world, run, window, Field::Range(ClipFrameField::Frame), "10") { return Ok(None); }
            Step::Ghosts
        }
        Step::Ghosts => {
            let Some(counts) = workflow_validation::onion_skin(world).filter(|c| c[0] > 0 && c[1] > 0) else { return Ok(None); };
            if (session.position * state.fps as f32 - 10.).abs() > 1e-4 { return Ok(None); }
            run.steps.insert("standalone_glb_onion_skin".into(), json!({"start":run.kinematics.start_ghost,
                "end":run.kinematics.end_ghost,"middle":counts,"gap":session.onion_frames,"time":session.position}));
            if !capture(world, run, "standalone-glb-onion.png")? { return Ok(None); }
            Step::Select(MIRROR)
        }
        Step::Limit => {
            if !click_animation(world, run, window, Action::ToggleJointLimit) { return Ok(None); }
            Step::Axis
        }
        Step::Axis => {
            if !session.show_joint_limit || !click_animation(world, run, window, Action::HingeX) { return Ok(None); }
            Step::Minimum
        }
        Step::Minimum => {
            if state.busy() || cursor != run.kinematics.cursor + 7 || session.selected_node != Some(MIRROR)
                || !number(world, run, window, Field::MinAngle, "25") { return Ok(None); }
            Step::Key
        }
        Step::Key => {
            if state.busy() || cursor != run.kinematics.cursor + 8
                || session.document.joint_limit(MIRROR).is_none_or(|limit| limit.axis != 0 || limit.min != 25.) {
                return Ok(None);
            }
            if !click_animation(world, run, window, Action::KeyJointLimit) { return Ok(None); }
            Step::VerifyKey
        }
        Step::VerifyKey => {
            if state.busy() || cursor != run.kinematics.cursor + 9 { return Ok(None); }
            // 骨架发布与属性栏数值回显可能跨帧，截图须等九个真实字段都与当前左手姿势一致。
            let Some(local) = world.resource::<PreviewRuntime>().published_pose.as_ref()
                .filter(|pose| pose.can_start_edit(state)).and_then(|pose| pose.local.get(MIRROR)).copied()
                else { return Ok(None); };
            let Some(axes) = crate::ui::scene_source_glb::file_axes_for_validation(world, "mixamorig:LeftHand", Some(local))
                else { return Ok(None); };
            if (axes[3] - 25.).abs() > 0.01 { return Err(format!("左手 X 轴未受限到 25°，属性栏为 {}°", axes[3])); }
            run.kinematics.inspector_x = axes[3];
            if !capture(world, run, "standalone-glb-joint-limit.png")? { return Ok(None); }
            Step::HideOnion
        }
        Step::HideOnion => {
            if !click_animation(world, run, window, Action::ToggleOnion) { return Ok(None); }
            Step::SaveLimit
        }
        Step::SaveLimit => {
            if workflow_validation::onion_skin(world).is_some() || session.onion_frames != 0 { return Ok(None); }
            if !click(world, run, window, |button: &SceneEditorActionButton| button.0 == EditorAction::Save) { return Ok(None); }
            Step::ReadLimit
        }
        Step::ReadLimit => {
            let Some((_, receipt)) = state.project_save_receipt.as_ref().filter(|(path, _)| *path == source) else { return Ok(None); };
            receipt.as_ref().map_err(Clone::clone)?;
            if state.busy() || session.dirty() { return Ok(None); }
            let time = session.position;
            let readback = run.kinematics.readback.get_or_insert_with(|| IoTaskPool::get().spawn(async move {
                let document = AnimationDocument::load(&source)?;
                let limit = document.joint_limit(MIRROR).ok_or("重读 GLB 后缺少旋转限制")?;
                let track = document.clips[1].channels.iter().find(|c| c.node == MIRROR && c.path == "rotation")
                    .ok_or("限制插帧没有生成旋转通道")?;
                let sample = track.key_at(time).ok_or("限制插帧时间不符")?;
                let value = Quat::from_array(sample.value.as_slice().try_into().map_err(|_| "旋转键不是四元数")?);
                let expected = document.nodes[MIRROR].rest_transform().rotation * Quat::from_rotation_x(25_f32.to_radians());
                if limit.axis != 0 || limit.min != 25. || limit.max != 180. || value.dot(expected).abs() < 0.999999 {
                    return Err(format!("关节限制或旋转键与实际输入不符 {limit:?} {value:?}"));
                }
                Ok(json!({"source_after_sha256":sha256(&fs::read(source).map_err(|e|e.to_string())?),
                    "axis":limit.axis,"min":limit.min,"max":limit.max,"time":time,"rotation":value.to_array()}))
            }));
            let Some(disk) = check_ready(readback) else { return Ok(None); };
            run.steps.insert("standalone_glb_joint_limit".into(), json!({"disk":disk?,"save_receipt":receipt,
                "history_commands":cursor-run.kinematics.cursor,"onion_hidden":true,"inspector_x":run.kinematics.inspector_x}));
            run.kinematics.readback = None;
            if run.rig_controls { Step::Rig(controls::Stage::Open) } else { Step::Complete }
        }
        Step::Rig(stage) => return controls::advance(world, run, window, stage),
        Step::Complete => return Ok(None),
    };
    Ok(Some(next))
}
