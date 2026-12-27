//! 只驱动已归属的角色制作夹具。复用内容树、试播、时间轴和历史，不向动画状态写入结果。
use super::*;
use std::sync::Arc;
use workflow_validation as bridge;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Step {
    Select,
    Open,
    Begin,
    Closed,
    SeekStart,
    Start,
    SeekEnd,
    Moving,
    Switch(bool),
    Fixed,
    Restored,
    Locate,
    Marked,
    Bake,
}

pub(super) struct Readback {
    identity: std::sync::Weak<feathrise_editor_animation_model::data::Clip>,
    task: Task<Result<Value, String>>,
}

/// 只在接触试播首帧冻结已采用的候选，后台复量后再核对身份。切换版本不重新求解。
fn inspect(world: &World, run: &mut Run, case: Case) -> Result<bool, String> {
    use feathrise_editor_animation_model::retarget::contact::ContactRequest;
    let editor = world.resource::<AnimationEditorState>();
    let draft = editor.trial_draft().ok_or("缺少接触试播")?;
    let input = draft.motion.as_ref().ok_or("缺少试播输入")?;
    let preview = draft.preview.as_ref().ok_or("缺少试播回执")?;
    let motion = preview.motion.as_ref().ok_or("缺少接触候选")?;
    let view = motion.comparison.as_ref().ok_or("缺少接触报告")?;
    if let Some(readback) = run.contact_readback.as_mut() {
        if !std::ptr::eq(
            readback.identity.as_ptr(),
            Arc::as_ptr(&preview.snapshot.clip),
        ) {
            return Err("复量期间接触试播已换代".into());
        }
        let Some(result) = check_ready(&mut readback.task) else {
            return Ok(false);
        };
        run.contact_readback = None;
        run.steps.insert("contact_report".into(), result?);
        return Ok(true);
    }
    match input.contacts.as_ref() {
        Some(ContactRequest::Feet) if !case.sword() => {}
        Some(ContactRequest::Sword {
            path, grip_node: 1, ..
        }) if case.sword() && path == &run.assets.join(STATIC) => {}
        _ => return Err("接触方式、持握武器或主握把选择不符".into()),
    }
    if input.source != run.assets.join(HERO) || view.source_position != 0 {
        return Err("没有复制本工程的来源动作".into());
    }
    let source = editor
        .sessions
        .get(&input.source)
        .ok_or("来源标签已关闭")?
        .document
        .clone();
    let target = editor.current().ok_or("目标标签已关闭")?.document.clone();
    let before = motion.moving.clone();
    let view = view.clone();
    run.contact_readback = Some(Readback {
        identity: Arc::downgrade(&preview.snapshot.clip),
        task: bevy::tasks::AsyncComputeTaskPool::get().spawn(async move {
            contact::inspect(
                case,
                &source,
                &target,
                &before,
                &view.corrected,
                &view.report,
            )
        }),
    });
    Ok(false)
}

fn control(world: &mut World, run: &mut Run, window: Entity, key: &str) -> bool {
    let button = bridge::composition_button(world, key);
    character::click_control(world, run, window, button)
}

/// 核对可见关节和试播曲线来自同一次发布。切版本后片段下标和播放头都不变，单看二者会读到上一版。
fn sample(world: &mut World, run: &mut Run, window: Entity, step: Step, at: f32, moving: Option<bool>) -> Option<Value> {
    let editor = world.resource::<AnimationEditorState>();
    let session = editor.current()?;
    let (binding, front, pose, _) = embedded_frame(world, &run.assets, skin::PATH)?;
    if editor.busy()
        || editor.playing
        || session.dirty()
        || !session.document.bone_locked(0)
        || session.position != at
        || pose.time != at
        || pose.rig.error.is_some()
        || pose.rig.mix != moving.is_some()
    {
        return None;
    }
    let joint = binding.node(front, 0)?;
    let shown = world.get::<Transform>(joint)?;
    if !world.get::<InheritedVisibility>(joint)?.get()
        || !shown
            .to_matrix()
            .abs_diff_eq(pose.local.first()?.to_matrix(), 1e-5)
    {
        return None;
    }
    let mut frame = json!({"time":at,"position":shown.translation.to_array(),
        "forward":(shown.rotation * Vec3::Z).to_array()});
    if let Some(moving) = moving {
        let preview = editor.trial_draft()?.preview.as_ref()?;
        let motion = preview.motion.as_ref()?;
        if session.document.clips.len() != 1
            || motion.target_node != 0
            || !Arc::ptr_eq(&preview.snapshot.clip, motion.trial_clip(moving))
            || !std::ptr::eq(
                pose.rig.trial_clip.as_ptr(),
                Arc::as_ptr(&preview.snapshot.clip),
            )
        {
            return None;
        }
        if run.contact().is_some() {
            let reference = pose.rig.reference.as_deref()?;
            let source = &editor.sessions.get(&run.assets.join(HERO))?.document;
            if reference.time != at
                || reference.clip != 0
                || reference.rig.error.is_some()
                || !std::ptr::eq(reference.document.as_ptr(), Arc::as_ptr(source))
            {
                return None;
            }
            frame["missed"] = json!(pose.rig.missed);
        } else {
            // 轨迹从当前相机图层取证。原地版仍应显示带运动的线，抵消视口根变换后再核对。
            let (start, end, count) = bridge::motion_path(world, 0)?;
            let inverse = pose.rig.root.inverse();
            frame["path"] = json!({"points":count,"start":inverse.transform_point3(start).to_array(),
                "end":inverse.transform_point3(end).to_array()});
        }
        frame["name"] = json!(preview.snapshot.clip.name);
    } else {
        if editor.mix_preview().is_some() || session.clip != 1 || session.document.clips.len() != 2
        {
            return None;
        }
        frame["name"] = json!(session.document.clips[1].name);
    }
    if run.contact().is_some() || frame["name"].as_str()?.ends_with("-接触校正") {
        // 对照五个模型空间点的同时核对实例中的两腕与双脚，不能仅取后台曲线做证据。
        for node in [9, 6, 12, 15] {
            let entity = binding.node(front, node)?;
            if !world.get::<InheritedVisibility>(entity)?.get()
                || !world
                    .get::<Transform>(entity)?
                    .to_matrix()
                    .abs_diff_eq(pose.local.get(node)?.to_matrix(), 1e-5)
            {
                return None;
            }
        }
        frame["points"] = json!(contact::landmarks(&pose.world, pose.rig.root)?);
        // 首尾分别实点“查看全图”，切换修正前后和定位时共用末帧视角。重开也走同一按钮。
        if matches!(step, Step::Start | Step::Moving) {
            let key = format!("frame_{step:?}");
            if !run.steps.contains_key(&key) {
                let button = author::frame_button(world);
                if click_entity(world, run, window, button) { run.steps.insert(key, json!(true)); }
                return None;
            }
        }
        frame["screen_px"] = contact::screen(world, moving.is_some())?;
    }
    Some(frame)
}

pub(super) fn advance(
    world: &mut World,
    run: &mut Run,
    window: Entity,
    step: Step,
) -> Result<Option<Stage>, String> {
    use Step::*;
    let reopen = run.character_mode.as_deref() == Some("reopen");
    let case = run.contact();
    let cross = run.character_mode.as_deref() == Some("root-motion") || case.is_some();
    let next = match step {
        Select => {
            if !world
                .resource::<SceneEditorSidebarState>()
                .scene_tree_visible()
            {
                click(world, run, window, |tab: &SceneEditorSidebarTabButton| {
                    tab.0 == EditorSidebarTab::Navigator(EditorNavigatorTab::SceneTree)
                });
                return Ok(None);
            }
            let path = if reopen { skin::PATH } else { HERO };
            if !skin::select_clip(world, run, window, path, usize::from(reopen)) {
                return Ok(None);
            }
            Open
        }
        Open if reopen => {
            if !skin::open_clip(world, run, window, 1) {
                return Ok(None);
            }
            SeekStart
        }
        Open | Begin => {
            let source = step == Open;
            if !skin::clip_selected(world, run, if source { HERO } else { skin::PATH }, 0) {
                return Ok(None);
            }
            let action = if source {
                "copy"
            } else if let Some(case) = case {
                if case.sword() {
                    "contact-sword"
                } else {
                    "contact-feet"
                }
            } else if cross {
                "root-copied"
            } else {
                "root-selected"
            };
            if !control(world, run, window, action) {
                return Ok(None);
            }
            if source {
                return Ok(Some(Stage::SkinAuthor(skin::Stage::Assets)));
            }
            SeekStart
        }
        Closed => {
            let editor = world.resource::<AnimationEditorState>();
            if editor.busy() || editor.mix.is_some() { return Ok(None); }
            let session = editor.current().ok_or("取消后目标标签已关闭")?;
            if session.cursor != 0 || session.dirty() || session.document.clips.len() != 1 {
                return Err("关闭接触试播改变了原动作或历史".into());
            }
            run.steps.insert("contact_cancelled".into(), json!(true));
            Begin
        }
        SeekStart | SeekEnd => {
            let state = world.resource::<AnimationEditorState>();
            if state.busy()
                || state.mix_preview().is_none() != reopen
                || bridge::timeline_ruler(world).is_none()
            {
                return Ok(None);
            }
            let command = if step == SeekStart {
                AnimationCommand::FirstFrame
            } else {
                AnimationCommand::LastFrame
            };
            if !click_animation(world, run, window, command) {
                return Ok(None);
            }
            if step == SeekStart { Start } else { Moving }
        }
        Start => {
            let Some(frame) = sample(world, run, window, step, 0., (!reopen).then_some(true)) else {
                return Ok(None);
            };
            // 先关闭已显示的对照再重新试播，确认临时曲线不会进入历史。
            if case.is_some() && !run.steps.contains_key("contact_cancelled") {
                if !control(world, run, window, "root-close") { return Ok(None); }
                return Ok(Some(Stage::RootMotion(Closed)));
            }
            if let Some(case) = case
                && !inspect(world, run, case)?
            {
                return Ok(None);
            }
            run.steps.insert("root_start".into(), frame);
            SeekEnd
        }
        Moving | Fixed | Restored => {
            let end = world.resource::<AnimationEditorState>().playback_duration();
            let Some(frame) = sample(world, run, window, step, end, (!reopen).then_some(step != Fixed)) else {
                return Ok(None);
            };
            if step == Restored {
                run.steps.insert("root_restored".into(), frame);
                if case.is_some_and(Case::locate) {
                    Locate
                } else {
                    Bake
                }
            } else {
                let (key, file) = if reopen {
                    ("root_reopen", "reopen.png")
                } else if case.is_some() {
                    if step == Moving {
                        ("contact_after", "contact-after.png")
                    } else {
                        ("contact_before", "contact-before.png")
                    }
                } else if step == Moving {
                    ("root_moving", "root-moving.png")
                } else {
                    ("root_fixed", "root-fixed.png")
                };
                if !capture(world, run, file)? {
                    return Ok(None);
                }
                run.steps.insert(key.into(), frame);
                if reopen {
                    return Ok(Some(Stage::Complete));
                }
                if step == Moving {
                    Switch(false)
                } else if cross {
                    Switch(true)
                } else {
                    Bake
                }
            }
        }
        Switch(moving) => {
            if !control(
                world,
                run,
                window,
                match (case.is_some(), moving) {
                    (true, true) => "contact-after",
                    (true, false) => "contact-before",
                    (false, true) => "root-moving",
                    (false, false) => "root-fixed",
                },
            ) {
                return Ok(None);
            }
            if moving { Restored } else { Fixed }
        }
        Locate => {
            if !control(world, run, window, "contact-miss") {
                return Ok(None);
            }
            Marked
        }
        Marked => {
            // 从末帧点击定位应回到报告中的第一处，等待姿势、关节标记和可见红色轮廓一起到达。
            let first = &run.steps["contact_report"]["first"];
            let time = first["time"].as_f64().ok_or("缺少不可达秒值")? as f32;
            let node = first["node"].as_u64().ok_or("缺少不可达节点")?;
            let Some(frame) = sample(world, run, window, step, time, Some(true)) else {
                return Ok(None);
            };
            if frame["screen_px"]["colors"][1].as_u64().unwrap_or_default() == 0
                || !frame["missed"]
                    .as_array()
                    .is_some_and(|nodes| nodes.contains(&json!(node)))
                || !capture(world, run, "contact-miss.png")?
            {
                return Ok(None);
            }
            run.steps.insert("contact_miss".into(), frame);
            Bake
        }
        Bake => {
            if !control(world, run, window, "root-bake") {
                return Ok(None);
            }
            return Ok(Some(Stage::Character(character::Step::Edit)));
        }
    };
    Ok(Some(Stage::RootMotion(next)))
}
