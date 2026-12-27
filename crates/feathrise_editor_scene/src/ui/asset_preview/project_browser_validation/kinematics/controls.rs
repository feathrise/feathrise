//! 在原蒙皮夹具的左手限制插帧之后运行。控制器、手柄、约束、烘焙和保存均通过真实窗口控件。
use super::*;
use feathrise_editor_animation::{RigAction as Rig, RigField};
use feathrise_editor_animation_model::{data::{BodyCollider, RigConstraint, RigKind}, resources::BindingState};
use std::{path::Path, sync::Arc};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) enum Stage {
    Open, Create, Setup(usize), Drag, Add, Follow, Image,
    Collider(usize), Radius, AddSphere, ColliderImage, Spring(usize), Contact, UndoSpring,
    Bake, Save, Readback, ReturnToClip, SaveSpring, SavedSpring, Reopen,
}

#[derive(Default)]
pub(super) struct Witness {
    original: Option<Arc<AnimationDocument>>,
    cursor: usize,
    controller: usize,
    time: f32,
    start: Vec3,
    goal: Vec3,
    contact_radius: f32,
}

fn sphere(target: usize) -> BodyCollider {
    BodyCollider { start: target, end: None, radius: 0.125 }
}

fn expected(target: usize) -> RigConstraint {
    RigConstraint { node: MIRROR, target, weight: 1., enabled: true,
        kind: RigKind::Copy { translation: true, rotation: false, scale: false } }
}

fn spring(target: usize) -> RigConstraint {
    RigConstraint { kind: RigKind::Spring { stiffness: 100., damping: 16. }, ..expected(target) }
}

/// 实际发布的控制节点必须可选。对受控骨还核对模型实体，防止只有骨架线条跟随。
fn follows(world: &World, target: usize) -> Option<Vec3> {
    let hand = joint(world, MIRROR)?;
    let goal = joint(world, target)?;
    let preview = world.resource::<PreviewRuntime>();
    let pose = preview.published_pose.as_ref()?;
    let entity = world.resource::<BindingState>().node(preview.front, MIRROR)?;
    let local = world.get::<Transform>(entity)?;
    (hand.distance(goal) < 1e-4 && local.translation.abs_diff_eq(pose.local[MIRROR].translation, 1e-4))
        .then_some(pose.local[target].translation)
}

pub(super) fn advance(world: &mut World, run: &mut Run, window: Entity, stage: Stage) -> Result<Option<Step>, String> {
    let source = run.assets.join(skin::PATH);
    let state = world.resource::<AnimationEditorState>();
    let Some(session) = state.current().filter(|_| state.source() == Some(&source)) else { return Ok(None); };
    if state.busy() { return Ok(None); }
    let probe = &run.kinematics.controls;
    let (target, cursor) = (probe.controller, probe.cursor);
    let next = match stage {
        Stage::Open => {
            if !state.editable() || !state.auto_key || session.clip != 1 || session.selected_node != Some(MIRROR)
                || joint(world, MIRROR).is_none() { return Ok(None); }
            if !session.document.rig().controllers.is_empty() || !session.document.rig().constraints.is_empty()
                || !session.document.rig().colliders.is_empty() {
                return Err("控制器验收需要本轮未添加约束的蒙皮夹具".into());
            }
            run.kinematics.controls = Witness {
                original: Some(session.document.clone()), cursor: session.cursor,
                controller: session.document.nodes.len(), time: session.position, ..default()
            };
            if !click_animation(world, run, window, Action::Rig(Rig::Toggle)) { return Ok(None); }
            Stage::Create
        }
        Stage::Create => {
            if !session.rig_controls.open || joint(world, MIRROR).is_none()
                || workflow_validation::controller_name_input(world).is_none()
                || !click_animation(world, run, window, Action::Rig(Rig::Controller)) { return Ok(None); }
            Stage::Setup(0)
        }
        Stage::Setup(i) => {
            if session.cursor != cursor + 1 || session.selected_node != Some(target)
                || session.document.rig().controllers != [target] { return Ok(None); }
            let Some(start) = joint(world, target) else { return Ok(None); };
            if start.distance(joint(world, MIRROR).ok_or("创建控制器后左手丢失")?) > 1e-4
                || session.document.nodes[target].parent.is_some() {
                return Err("控制器初始位置与所选左手不一致，或不是独立的模型空间根".into());
            }
            run.kinematics.controls.start = start;
            // 默认双骨 IK，依次切到父子跟随与复制变换，只保留复制位置。
            const SETUP: [Action; 6] = [
                Action::Rig(Rig::SetTarget), Action::Rig(Rig::Kind), Action::Rig(Rig::Kind),
                Action::Rig(Rig::Rotation), Action::Rig(Rig::Scale), Action::MovePose,
            ];
            if !click_animation(world, run, window, SETUP[i]) { return Ok(None); }
            if i + 1 == SETUP.len() { Stage::Drag } else { Stage::Setup(i + 1) }
        }
        Stage::Drag => {
            if state.pose_tool != PoseTool::Move || session.selected_node != Some(target) { return Ok(None); }
            if run.kinematics.drag.is_none() {
                let Some((_, start, end)) = joint_move_targets(world, target) else { return Ok(None); };
                let Some(canvas) = crate::standalone::pose_canvas(world) else { return Ok(None); };
                if !canvas.contains(start.as_vec2()) || !canvas.contains(end.as_vec2()) {
                    super::super::author::zoom_viewport(world, window, -1.);
                    return Ok(None);
                }
                run.kinematics.drag = Some((start, end, 0));
            }
            if !advance_pose_drag(world, &mut run.kinematics.drag)? { return Ok(None); }
            Stage::Add
        }
        Stage::Add => {
            if session.cursor != cursor + 2 || session.clip != 1 { return Ok(None); }
            let Some(moved) = joint(world, target) else { return Ok(None); };
            if moved.distance(probe.start) < 0.05 || joint(world, MIRROR).is_none_or(|p| p.distance(probe.start) > 1e-4) {
                return Err("控制骨骼未独立移动，或尚未添加约束就改变了左手".into());
            }
            if !click_animation(world, run, window, Action::Rig(Rig::Add)) { return Ok(None); }
            Stage::Follow
        }
        Stage::Follow => {
            if session.cursor != cursor + 3 { return Ok(None); }
            if session.document.rig().constraints != [expected(target)] {
                return Err(format!("实际添加的约束与面板不符：{:?}", session.document.rig()));
            }
            let Some(goal) = follows(world, target) else { return Ok(None); };
            run.kinematics.controls.goal = goal;
            Stage::Image
        }
        Stage::Image => {
            if !capture(world, run, "standalone-glb-rig-controls.png")? { return Ok(None); }
            Stage::Collider(0)
        }
        Stage::Collider(i) => {
            if session.selected_node != Some(target) { return Err("碰撞体锚点应为当前独立控制器".into()); }
            let actions = [Rig::Colliders, Rig::SetNode];
            if !click_animation(world, run, window, Action::Rig(actions[i])) { return Ok(None); }
            if i == 0 { Stage::Collider(1) } else { Stage::Radius }
        }
        Stage::Radius => {
            if !session.rig_controls.editing_colliders || session.rig_controls.collider_draft.is_none()
                || !number(world, run, window, Field::Rig(RigField::Radius), "0.125") { return Ok(None); }
            Stage::AddSphere
        }
        Stage::AddSphere => {
            if session.rig_controls.collider_draft != Some(sphere(target))
                || !click_animation(world, run, window, Action::Rig(Rig::Add)) { return Ok(None); }
            Stage::ColliderImage
        }
        Stage::ColliderImage => {
            if session.cursor != cursor + 4 || session.document.rig().colliders != [sphere(target)]
                || !capture(world, run, "standalone-glb-rig-collider.png")? { return Ok(None); }
            Stage::Spring(0)
        }
        Stage::Spring(i) => {
            // 从现有的复制位置依次切至朝向、多节、扭转、弹簧，在原行应用。
            let actions = [Rig::Colliders, Rig::Kind, Rig::Kind, Rig::Kind, Rig::Kind, Rig::Apply];
            if !click_animation(world, run, window, Action::Rig(actions[i])) { return Ok(None); }
            if i + 1 < actions.len() { Stage::Spring(i + 1) }
            else if run.steps.contains_key("standalone_glb_rig_controls") { Stage::SaveSpring }
            else { Stage::Contact }
        }
        Stage::Contact | Stage::Reopen => {
            let reopen = stage == Stage::Reopen;
            if !reopen && session.cursor != cursor + 5 { return Ok(None); }
            let rig = session.document.rig();
            let [target] = rig.controllers.as_slice() else { return Err("控制器数量与保存时不符".into()); };
            let target = *target;
            if rig.constraints != [spring(target)] || rig.colliders != [sphere(target)] {
                return Err("弹簧参数或球体与表单不一致".into());
            }
            if reopen && !session.rig_controls.open {
                click_animation(world, run, window, Action::Rig(Rig::Toggle));
                return Ok(None);
            }
            // 目标与球心重合。检查同一帧的模型空间半径及实际模型实体，排除旧预览和仅画骨架。
            let (Some(hand), Some(center)) = (joint(world, MIRROR), joint(world, target)) else { return Ok(None); };
            let preview = world.resource::<PreviewRuntime>();
            let pose = preview.published_pose.as_ref().ok_or("缺少弹簧预览")?;
            let radius = pose.rig.root.inverse().transform_vector3(hand - center).length();
            let Some(entity) = world.resource::<BindingState>().node(preview.front, MIRROR) else { return Ok(None); };
            if !radius.is_finite() || (radius - sphere(target).radius).abs() > 1e-4 {
                return Err(format!("目标在球心时，手未被推出到球面，实际半径 {radius}"));
            }
            if !world.get::<Transform>(entity).is_some_and(|t|
                t.translation.abs_diff_eq(pose.local[MIRROR].translation, 1e-4)) { return Ok(None); }
            if reopen {
                if session.dirty() || !session.document.rig_is_baked(2) { return Err("重开时已有草稿或丢失烘焙标记".into()); }
                let disk = sha256(session.document.disk_bytes());
                let clip = session.clip;
                if !capture(world, run, "reopen.png")? { return Ok(None); }
                run.steps.insert("secondary_reopened".into(), json!({
                    "sha256":disk, "clip":clip, "controller":target, "contact_radius":radius, "pid":std::process::id()
                }));
                return Ok(Some(Step::Complete));
            }
            run.kinematics.controls.contact_radius = radius;
            if !capture(world, run, "standalone-glb-rig-contact.png")? { return Ok(None); }
            Stage::UndoSpring
        }
        Stage::UndoSpring => {
            if !click(world, run, window, |button: &SceneEditorActionButton| button.0 == EditorAction::Undo) {
                return Ok(None);
            }
            Stage::Bake
        }
        Stage::Bake => {
            // 撤销弹簧后保留碰撞体，原复制位置的烘焙和读盘基准继续生效。
            if session.cursor != cursor + 4 || session.document.rig().constraints != [expected(target)]
                || session.document.rig().colliders != [sphere(target)] || follows(world, target).is_none() {
                return Ok(None);
            }
            if !click_animation(world, run, window, Action::Rig(Rig::Bake)) { return Ok(None); }
            Stage::Save
        }
        Stage::Save => {
            if session.cursor != cursor + 5 || session.clip != 2 || !session.document.rig_is_baked(2) || !session.dirty() {
                return Ok(None);
            }
            if !click(world, run, window, |button: &SceneEditorActionButton| button.0 == EditorAction::Save) {
                return Ok(None);
            }
            Stage::Readback
        }
        Stage::Readback => {
            let Some((_, receipt)) = state.project_save_receipt.as_ref().filter(|(path, _)| *path == source)
                else { return Ok(None); };
            receipt.as_ref().map_err(Clone::clone)?;
            if session.dirty() { return Ok(None); }
            let (time, goal) = (probe.time, probe.goal);
            if run.kinematics.readback.is_none() {
                let original = probe.original.clone().ok_or("缺少创建控制器之前的原始文档")?;
                run.kinematics.readback = Some(IoTaskPool::get().spawn(async move {
                    verify(&source, &original, target, time, goal)
                }));
            }
            let Some(disk) = check_ready(run.kinematics.readback.as_mut().unwrap()) else { return Ok(None); };
            let before = &run.steps["standalone_glb_joint_limit"]["disk"]["source_after_sha256"];
            run.steps.insert("standalone_glb_rig_controls".into(), json!({
                "path":skin::PATH, "source_before_sha256":before, "history_commands":session.cursor - cursor,
                "controller":target, "driven":MIRROR, "time":time, "preview_goal":goal.to_array(),
                "contact_radius":probe.contact_radius, "save_receipt":receipt, "disk":disk?,
            }));
            // 先验证原复制位置的烘焙。再在原动作上保存弹簧，让独立重开检查的确是这次编辑。
            return Ok(Some(Step::Clip));
        }
        Stage::ReturnToClip => {
            let action = if !session.rig_controls.open { Some(Action::Rig(Rig::Toggle)) }
                else if session.rig_controls.editing_colliders { Some(Action::Rig(Rig::Colliders)) }
                else { None };
            if let Some(action) = action {
                click_animation(world, run, window, action);
                return Ok(None);
            }
            if !state.editable() || session.clip != 1 || session.document.rig().constraints != [expected(target)] {
                return Err("烘焙后没有回到原控制器动作".into());
            }
            Stage::Spring(1)
        }
        Stage::SaveSpring => {
            if !session.dirty() || session.document.rig().constraints != [spring(target)] { return Ok(None); }
            if !click(world, run, window, |button: &SceneEditorActionButton| button.0 == EditorAction::Save) {
                return Ok(None);
            }
            Stage::SavedSpring
        }
        Stage::SavedSpring => {
            let Some((_, receipt)) = state.project_save_receipt.as_ref().filter(|(path, _)| *path == source)
                else { return Ok(None); };
            receipt.as_ref().map_err(Clone::clone)?;
            if session.dirty() { return Ok(None); }
            run.steps.insert("secondary_saved".into(), json!({
                "save_receipt":receipt, "sha256":sha256(session.document.disk_bytes()), "clip":session.clip,
                "pid":std::process::id()
            }));
            return Ok(Some(Step::Complete));
        }
    };
    Ok(Some(Step::Rig(next)))
}

/// 直接读取标准动画通道，不执行约束。原片段仍保留未驱动的手部姿态，新片段的位移键独立复现预览。
fn verify(path: &Path, original: &AnimationDocument, target: usize, time: f32, goal: Vec3) -> Result<Value, String> {
    let doc = AnimationDocument::load(path)?;
    if doc.clips.len() != 3 || doc.rig_is_baked(0) || doc.rig_is_baked(1) || !doc.rig_is_baked(2)
        || doc.rig().controllers != [target] || doc.rig().constraints != [expected(target)]
        || doc.rig().colliders != [sphere(target)]
        || doc.nodes.get(target).is_none_or(|n| n.parent.is_some() || n.name != format!("Control_{target}"))
        || doc.joint_limit(MIRROR) != original.joint_limit(MIRROR)
        || doc.morph_weights(skin::NODE) != original.morph_weights(skin::NODE) {
        return Err("重载时控制骨、约束、片段、原关节限制或形态权重不符".into());
    }
    let point = |doc: &AnimationDocument, clip, node:usize| -> Result<Vec3, String> {
        workflow_validation::pose_world_at(doc, clip, time).and_then(|pose| pose.get(node).map(|m| m.w_axis.truncate()))
            .ok_or("重载动作缺少被检查的关节".into())
    };
    let hand = point(&doc, 1, MIRROR)?;
    let control = point(&doc, 1, target)?;
    let baked = point(&doc, 2, MIRROR)?;
    if hand.distance(point(original, 1, MIRROR)?) > 1e-4 || hand.distance(goal) < 0.05
        || control.distance(goal) > 1e-4 || baked.distance(goal) > 1e-4
        || point(original, 0, MIRROR)?.distance(point(&doc, 0, MIRROR)?) > 1e-4 {
        return Err(format!("原动作或烘焙结果与控制器预览不符，原手 {hand:?}，控制器 {control:?}，烘焙 {baked:?}，预览 {goal:?}"));
    }
    let track = |clip: usize, node| doc.clips[clip].channels.iter()
        .find(|c| c.node == node && c.path == "translation").ok_or("GLB 缺少实际位移轨道");
    let driven = track(2, MIRROR)?;
    if track(1,target)?.key_at(time).is_none() || driven.key_at(time).is_none() || driven.keys.len() < 3 {
        return Err("控制器插帧或烘焙后的标准位移关键帧缺失".into());
    }
    Ok(json!({"source_after_sha256":sha256(doc.disk_bytes()), "clips":doc.clips.len(),
        "controller":control.to_array(), "source_hand":hand.to_array(), "baked_hand":baked.to_array(),
        "name":doc.clips[2].name, "keys":driven.keys.len(), "colliders":doc.rig().colliders}))
}
