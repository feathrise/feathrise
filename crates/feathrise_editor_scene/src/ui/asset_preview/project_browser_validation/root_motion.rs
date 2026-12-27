//! 只驱动已归属的角色制作夹具。复用内容树、试播、时间轴和历史，不向动画状态写入结果。
use super::*;
use std::sync::Arc;
use workflow_validation as bridge;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Step {
    Select,
    Open,
    Begin,
    SeekStart,
    Start,
    SeekEnd,
    Moving,
    Switch(bool),
    Fixed,
    Restored,
    Bake,
}

fn control(world: &mut World, run: &mut Run, window: Entity, key: &str) -> bool {
    let button = bridge::composition_button(world, key);
    character::click_control(world, run, window, button)
}

/// 核对可见关节和试播曲线来自同一次发布。切版本后片段下标和播放头都不变，单看二者会读到上一版。
fn sample(world: &World, run: &Run, at: f32, moving: Option<bool>) -> Option<Value> {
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
            || !Arc::ptr_eq(&preview.snapshot.clip, motion.clip(moving))
            || !std::ptr::eq(
                pose.rig.trial_clip.as_ptr(),
                Arc::as_ptr(&preview.snapshot.clip),
            )
        {
            return None;
        }
        // 轨迹从当前相机图层取证。原地版仍应显示带运动的线，抵消视口根变换后再核对。
        let (start, end, count) = bridge::motion_path(world, 0)?;
        let inverse = pose.rig.root.inverse();
        frame["path"] = json!({"points":count,"start":inverse.transform_point3(start).to_array(),
            "end":inverse.transform_point3(end).to_array()});
        frame["name"] = json!(preview.snapshot.clip.name);
    } else {
        if editor.mix_preview().is_some() || session.clip != 1 || session.document.clips.len() != 2
        {
            return None;
        }
        frame["name"] = json!(session.document.clips[1].name);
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
    let cross = run.character_mode.as_deref() == Some("root-motion");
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
            let Some(frame) = sample(world, run, 0., (!reopen).then_some(true)) else {
                return Ok(None);
            };
            run.steps.insert("root_start".into(), frame);
            SeekEnd
        }
        Moving | Fixed | Restored => {
            let Some(frame) = sample(world, run, 1., (!reopen).then_some(step != Fixed)) else {
                return Ok(None);
            };
            if step == Restored {
                run.steps.insert("root_restored".into(), frame);
                Bake
            } else {
                let (key, file) = if reopen {
                    ("root_reopen", "reopen.png")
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
                if moving { "root-moving" } else { "root-fixed" },
            ) {
                return Ok(None);
            }
            if moving { Restored } else { Fixed }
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
