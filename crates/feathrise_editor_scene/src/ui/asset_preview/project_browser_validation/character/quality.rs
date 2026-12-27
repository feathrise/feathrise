//! 通过原动作管理入口验收诊断与缩放修复。只认前台蒙皮容器实际显示的姿势。
use super::*;
use animation::QualityAction as Op;
use feathrise_editor_animation_model::{
    data::{ContentItem, ContentKind}, request::GlbTreeSelection, resources::{QualityKind, QualityReport},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    Manage, Scan, Report(usize), ReadOnly(usize), Located, Preview(bool), Shown(bool), Cancel, Restored, Confirm,
}

// 同一条定位命令依次查看锁定的手掌、单显之外的头和脚，最后回到可修复的左臂。
const PROTECTED: [usize; 3] = [5, 2, 11];

pub(super) fn is_fixture(s: &Session) -> bool {
    s.document.clips.get(1).is_some_and(|c| c.name == "异常步态")
}

/// 记录实际曲线采样，供撤销、重做和第二个进程比较。落盘全量通道由宿主单独核对。
pub(super) fn probe(s: &Session) -> Result<Value, String> {
    let mut values = Vec::new();
    for clip in s.document.clips.iter().skip(1) {
        let track = clip.channels.iter().find(|t| t.node == 3 && t.path == "scale")
            .ok_or("动作检查夹具丢失左臂缩放轨")?;
        values.push(json!({"clip":clip.name, "scale":track.sample(0.25)}));
    }
    Ok(Value::Array(values))
}

/// 正常 Walk 包含异号同姿和连续转身。修复副本应只比异常片段少一个缩放问题。
fn verify_report(report: &QualityReport, reopen: bool) -> Result<usize, String> {
    use QualityKind::*;
    let clips = if reopen { 3 } else { 2 };
    let issues = if reopen { 7 } else { 4 };
    if report.clips != clips || !report.loops || !report.gait_skipped.is_empty() || report.items.len() != issues {
        return Err(format!("动作检查遗漏步态或误报正常对照：{report:?}"));
    }
    for clip in 1..clips {
        let found = |node, time, kind: fn(QualityKind) -> bool| report.items.iter().any(|item|
            item.clip == clip && item.node == node && item.time == time
                && item.repair_key.is_none() && kind(item.kind));
        if !found(5, 0.5, |k| matches!(k, Rotation { degrees } if (degrees - 170.).abs() < 0.01))
            || !found(2, 1., |k| matches!(k, TranslationSeam { meters } if (meters - 0.08).abs() < 0.001))
            || !found(11, 0.25, |k| matches!(k, Slip { meters } if (meters - 0.08).abs() < 0.002)) {
            return Err(format!("动作检查的骨骼、时间或测量值错误：{report:?}"));
        }
    }
    report.items.iter().position(|item| item.clip == 1 && item.node == 3 && item.time == 0.25
        && item.repair_key == Some(1) && matches!(item.kind, Scale { axis: 0, value: 0.03125 }))
        .ok_or_else(|| format!("未找到左臂可修复的单轴异常：{report:?}"))
}

fn located(world: &World, state: &AnimationEditorState, s: &Session, node: usize) -> bool {
    let Some(report) = state.quality.as_ref().filter(|r| r.matches(state)) else { return false };
    let Some(item) = report.items.get(report.index) else { return false };
    let tree = world.resource::<GlbTreeSelection>();
    item.clip == 1 && item.node == node && s.clip == item.clip && s.selected_node == Some(node)
        && !state.playing && s.position == item.time
        && (s.window_start..=s.window_start + s.window_span).contains(&s.position)
        && item.channel.is_none_or(|row| s.channel == Some(row))
        && tree.path.as_deref() == state.source()
        && tree.item == Some(ContentItem { kind: ContentKind::Node, id: node })
}

fn displayed(world: &World, run: &Run, preview: bool) -> Option<Transform> {
    let (binding, front, pose, _) = skin::embedded_frame(world, &run.assets, skin::PATH)?;
    let joint = binding.node(front, 3)?;
    let local = *pose.local.get(3)?;
    let expected = Vec3::new(if preview { 1. } else { 0.03125 }, 1.25, 1.);
    (pose.time == 0.25 && pose.draft.is_some() == preview
        && local.scale == expected && world.get::<Transform>(joint)?.scale.abs_diff_eq(expected, 1e-5)
        && world.get::<InheritedVisibility>(joint)?.get()).then_some(local)
}

pub(super) fn advance(world: &mut World, run: &mut Run, window: Entity, phase: Phase) -> Result<Option<Stage>, String> {
    use Phase::*;
    let state = world.resource::<AnimationEditorState>();
    // 试看期间主动冻结常规写入，仍需让验收读取实际姿势、取消或确认。
    let Some(s) = state.current().filter(|_| state.editing_animation() && !state.busy()) else { return Ok(None) };
    let reopen = run.character_mode.as_deref() == Some("reopen");
    let clips = if reopen { 3 } else { 2 };
    if s.dirty() || s.cursor != 0 || s.pose.is_some() || !is_fixture(s) || s.document.clips.len() != clips {
        return Err("扫描、定位或预览改动了原文档或编辑历史".into());
    }
    let doc = &s.document;
    if doc.bone_solo() != Some(0) || !doc.bone_visible(3) || doc.bone_locked(3)
        || !doc.bone_visible(5) || !doc.bone_locked(5) || doc.bone_visible(2) || doc.bone_visible(11) {
        return Err("动作检查夹具的单显、重叠集合锁或可见性不符".into());
    }
    let click_op = |world: &mut World, run: &mut Run, op| {
        let entity = visible(world, |b: &AnimationButton| b.action == AnimationAction::Quality(op));
        click_control(world, run, window, entity)
    };
    let next = match phase {
        Manage => {
            if state.playing {
                click_animation(world, run, window, AnimationCommand::TogglePlayback);
                return Ok(None);
            }
            let button = bridge::original_manage_button(world);
            if !click_control(world, run, window, button) { return Ok(None); }
            Scan
        }
        Scan => {
            if s.clip != 0 { return Err("启动检查前应选中正常 Walk".into()); }
            let button = animation::quality_menu_button(world);
            if !click_control(world, run, window, button) { return Ok(None); }
            Report(0)
        }
        Report(step) => {
            let Some(report) = state.quality.as_ref().filter(|r| r.matches(state)) else { return Ok(None) };
            if (step == 0 && s.clip != 0) || state.quality_preview.is_some() {
                return Err("只读检查擅自切换片段或开启预览".into());
            }
            let scale = verify_report(report, reopen)?;
            let target = if !reopen && let Some(&node) = PROTECTED.get(step) {
                report.items.iter().position(|item| item.clip == 1 && item.node == node)
                    .ok_or("缺少受保护关节的定位项")?
            } else { scale };
            if report.index != target {
                let op = if report.index < target { Op::Next } else { Op::Previous };
                click_op(world, run, op);
                return Ok(None);
            }
            let item = report.items[target];
            let evidence = json!({
                "issues":report.items.len(), "clip":item.clip, "node":item.node,
                "frame":item.time * report.fps as f32, "seconds":item.time,
                "solo":doc.bone_solo(), "hand_locked":doc.bone_locked(5),
            });
            if !click_op(world, run, Op::Locate) { return Ok(None); }
            if target == scale {
                run.steps.insert("quality_report".into(), evidence);
                Located
            } else {
                ReadOnly(step)
            }
        }
        ReadOnly(step) => {
            let node = PROTECTED[step];
            if !located(world, state, s, node) { return Ok(None); }
            if state.quality_preview.is_some() { return Err("定位受保护关节时开启了修复".into()); }
            run.steps.insert(format!("quality_located_{node}"), json!({
                "clip":s.clip, "node":node, "seconds":s.position, "visible":doc.bone_visible(node),
                "locked":doc.bone_locked(node), "cursor":s.cursor,
            }));
            Report(step + 1)
        }
        Located | Restored | Shown(_) => {
            let preview = matches!(phase, Shown(_));
            if !located(world, state, s, 3) || s.position != 0.25
                || !s.channel.and_then(|i| s.document.clips[1].channels.get(i))
                    .is_some_and(|c| c.node == 3 && c.path == "scale")
                || state.quality_preview.as_ref().map(|p| p.published) != preview.then_some(true) { return Ok(None); }
            let Some(local) = displayed(world, run, preview) else { return Ok(None) };
            let samples = probe(s)?;
            if samples[0]["scale"] != json!([0.03125, 1.25, 1.]) {
                return Err("预览写入了源动作".into());
            }
            // 前台骨架先于右栏和时间轴发布。核对真实九轴，再等控件绘制这一帧，避免截到上个节点或预览前的数值。
            let Some(axes) = crate::ui::scene_source_glb::file_axes_for_validation(world, "mixamorig:LeftArm", Some(local))
                else { return Ok(None) };
            if phase == Shown(true) {
                if !skin::source_unchanged(run, "预览或取消动作修复时改写了源文件")? { return Ok(None); }
                return Ok(Some(Stage::Character(Step::Quality(Confirm))));
            }
            let file = match phase {
                Located if reopen => "reopen.png",
                Located => "quality-report.png",
                Restored => "quality-cancel.png",
                _ => "quality-preview.png",
            };
            let key = format!("axes_{file}");
            if !run.steps.contains_key(&key) {
                run.steps.insert(key, json!({"scale":local.scale.to_array(), "fields":&axes[6..]}));
                return Ok(None);
            }
            if !capture(world, run, file)? { return Ok(None); }
            if reopen {
                run.steps.insert("quality_reopened".into(), samples);
                return Ok(Some(Stage::Complete));
            }
            match phase {
                Located => {
                    run.steps.insert("quality_before".into(), samples);
                    Preview(false)
                }
                Restored => Preview(true),
                _ => Cancel,
            }
        }
        Preview(again) => {
            if !click_op(world, run, Op::Preview) { return Ok(None); }
            Shown(again)
        }
        Cancel => {
            if !click_op(world, run, Op::Cancel) { return Ok(None); }
            Restored
        }
        Confirm => {
            if !click_op(world, run, Op::Confirm) { return Ok(None); }
            return Ok(Some(Stage::Character(Step::Undo)));
        }
    };
    Ok(Some(Stage::Character(Step::Quality(next))))
}
