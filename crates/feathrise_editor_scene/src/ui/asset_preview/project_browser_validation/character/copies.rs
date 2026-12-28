//! 仅在本轮自建的多选动画夹具中运行。迟到取消、重试和保存都要走原始按钮与文档队列。

use super::*;
use crate::standalone::{glb_tree_validation, validation_fixture::key_state};
use feathrise_editor_animation_model::{
    assembly::AnimationSystems,
    data::{ContentItem, ContentKind},
    request::GlbTreeSelection,
    resources::{Edit, StructureOrigin},
};
use std::sync::atomic::Ordering;

const CLIPS: [&str; 5] = ["夹具动作", "右臂", "夹具动作 副本", "夹具动作 副本 2", "右臂 副本"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    Narrow, Anchor, PressShift, Range, Mixed, First, PressCtrl, Second, Start,
    Busy, Cancel, Cancelling, Cancelled, Retry, Result,
}

/// 小文件可能在首帧完成。只延后第一次复制的回执领取，后台仍正常退出，窗口仍可点击取消。
pub(in super::super) fn install(app: &mut App) {
    app.configure_sets(Update, AnimationSystems::Drive.run_if(|run: Res<Run>, state: Res<AnimationEditorState>| {
        !matches!(run.stage, Stage::Character(super::Step::Copies(Phase::Busy | Phase::Cancel | Phase::Cancelling)))
            || !matches!(state.local_edit, Some((StructureOrigin::ClipCopies, _)))
    }));
}

fn clip(id: usize) -> ContentItem { ContentItem { kind: ContentKind::Animation, id } }

/// 独立核实编辑器实际读取的曲线和事件。宿主另对磁盘上的完整 JSON 和 BIN 逐项比对。
pub(super) fn matches_clips(s: &Session, copied: bool) -> bool {
    let clips = &s.document.clips;
    let n = if copied { CLIPS.len() } else { 3 };
    if clips.len() != n || clips.iter().enumerate().any(|(i, c)| c.source_index != i || c.name != CLIPS[i]) {
        return false;
    }
    let events = &clips[0].events;
    events.len() == 2 && events[0].name == "挥臂" && events[0].start == 0.25 && events[0].end == Some(0.75)
        && events[0].params["side"] == "left" && events[1].name == "音效" && events[1].start == 0.25
        && events[1].end.is_none() && events[1].params == json!([1,2])
        && clips[0].channels.iter().any(|c| c.node == 49 && c.path == "weights")
        && [3, 4].into_iter().all(|id| clips[0].channels.iter().any(|c| c.node == id && c.path == "rotation"))
        && clips[1].channels.iter().any(|c| c.node == 6 && c.path == "rotation")
        && (!copied || (0..2).all(|i| clips[i].events == clips[3+i].events && clips[i].channels == clips[3+i].channels))
}

fn button_image(world: &mut World, run: &mut Run, window: Entity, action: &str, image: &str) -> Result<bool, String> {
    // 配合等待现场区分按钮尚未显示、文字尚未排版、滚动和 GPU 回读，避免把超时都归为选区错误。
    let waiting = |run: &mut Run, at: &str, detail: Value| {
        run.steps.insert("copies_button_waiting".into(), json!({"action":action,"at":at,"detail":detail}));
        Ok(false)
    };
    let Some(button) = bridge::composition_button(world, action) else { return waiting(run, "button", Value::Null); };
    let Some(panel) = inspector_scroll(world, button) else { return waiting(run, "inspector", json!(format!("{button:?}"))); };
    let Some(text) = world.get::<Children>(button).and_then(|children| children.iter().find(|&e| world.get::<Text>(e).is_some()))
        else { return waiting(run, "text", json!(format!("{button:?}"))); };
    let locale = *world.resource::<EditorLocale>();
    let label = &world.get::<Text>(text).unwrap().0;
    let key = match action {
        "duplicate-selected" => "animation.content.duplicate_selected",
        "cancel-duplicate" => "animation.content.duplicate_cancel",
        "retry-duplicate" => "animation.content.duplicate_retry",
        _ => return Err("未识别的动画副本按钮".into()),
    };
    let disabled = world.get::<InteractionDisabled>(button).is_some();
    if label != locale.text(key) || disabled { return waiting(run, "label", json!({"text":label,"disabled":disabled})); }
    let Some(bounds) = crate::ui::list_layout::glyph_bounds_from(world, text, 0) else {
        return waiting(run, "glyphs", json!({"text":label,"count":world.get::<TextLayoutInfo>(text).map(|l| l.glyphs.len())}));
    };
    let mut proof = json!({"text":label});
    let feedback = if action == "duplicate-selected" { None } else {
        let original = &world.resource::<AnimationEditorState>().status;
        let status = locale.editor_notice(original).into_owned();
        if locale == EditorLocale::English && &status == original { return Err("动画操作状态缺少英文".into()); }
        let mut parents = world.query::<&ChildOf>();
        let Some(message) = world.query::<(Entity, &Text, &InheritedVisibility)>().iter(world)
            .find_map(|(e,t,v)| (v.get() && t.0 == status && parents.query(world).iter_ancestors(e).any(|p| p == panel)).then_some(e))
            else { return waiting(run, "status", json!(status)); };
        let Some(rect) = crate::ui::list_layout::glyph_bounds_from(world, message, 0) else { return waiting(run, "status_glyphs", json!(status)); };
        proof["status"] = json!(status);
        proof["status_px"] = json!([rect.min.to_array(),rect.max.to_array()]);
        Some((message,rect))
    };
    // 中文笔画可能覆盖紧字形框的一半以上。亮字仍只量原字形，暗底只量同一按钮描边以内。
    let inner = world.get::<ComputedNode>(button).ok_or("动画副本按钮缺少排版")?.padding_box();
    let transform = world.get::<UiGlobalTransform>(button).ok_or("动画副本按钮缺少窗口位置")?.affine();
    let inner = Rect::from_corners(transform.transform_point2(inner.min), transform.transform_point2(inner.max));
    if !inner.contains(bounds.min) || !inner.contains(bounds.max) {
        return Err(format!("动画副本字形超出按钮内框 {bounds:?} / {inner:?}"));
    }
    let area = feedback.map_or(inner, |(_, rect)| inner.union(rect));
    let Some(view) = reveal_inspector_region(world, window, panel, text, area) else {
        return waiting(run, "scroll", json!({"area_px":[area.min.to_array(),area.max.to_array()],
            "clip":world.get::<bevy::ui::CalculatedClip>(text).is_some(),
            "scroll_y":world.get::<ScrollPosition>(panel).map(|p|p.y),
            "viewport_px":world.get::<ComputedNode>(panel).map(|node|node.size().to_array())}));
    };
    let Some(clip) = world.get::<bevy::ui::CalculatedClip>(text) else { return waiting(run, "clip", Value::Null); };
    // 坐标转无符号整数会截去负值。先核对排版时的物理窗口，再由截图任务复验回读帧。
    let size = world.get::<Window>(window).ok_or("动画副本验收窗口已关闭")?.physical_size().as_vec2();
    if area.min.cmplt(Vec2::ZERO).any() || area.max.cmpgt(size).any()
        || !clip.contains_point(inner.min) || !clip.contains_point(inner.max)
        || !clip.contains_point(bounds.min) || !clip.contains_point(bounds.max)
        || feedback.is_some_and(|(e, rect)| world.get::<bevy::ui::CalculatedClip>(e)
            .is_none_or(|clip| !clip.contains_point(rect.min) || !clip.contains_point(rect.max))) {
        return Err("窄栏中的动画复制按钮或操作状态被裁剪".into());
    }
    let width = world.resource::<SceneEditorLayoutState>().inspector_width;
    if width > EDITOR_INSPECTOR_MIN_WIDTH + 1.0 { return Err("动画副本验收未保持窄属性栏".into()); }
    let pixels = |r: Rect| URect::from_corners(r.min.ceil().as_uvec2(), r.max.floor().as_uvec2());
    let (glyphs, interior) = (pixels(bounds), pixels(inner));
    proof["inspector_width"] = json!(width);
    proof["bounds_px"] = json!([glyphs.min.to_array(),glyphs.max.to_array()]);
    proof["interior_px"] = json!([interior.min.to_array(),interior.max.to_array()]);
    proof["clip_px"] = json!([view.min.to_array(),view.max.to_array()]);
    if !capture_region(world, run, image, Some(evidence::Region::Button { glyphs, interior }))? {
        let at = if run.capture.is_some() { "readback" } else { "pixel_retry" };
        return waiting(run, at, proof);
    }
    run.steps.remove("copies_button_waiting");
    run.steps.insert(image.into(), proof);
    Ok(true)
}

pub(super) fn advance(world: &mut World, run: &mut Run, window: Entity, phase: Phase) -> Result<Option<Stage>, String> {
    use Phase::*;
    let source = run.assets.join(skin::PATH);
    if phase == Result && !gltf_tree::validation_tree_settled(world, &source) { return Ok(None); }
    let state = world.resource::<AnimationEditorState>();
    let Some(s) = state.sessions.get(&source) else { return Ok(None); };
    let pick = world.resource::<GlbTreeSelection>();
    if phase != Result && (!matches_clips(s, false) || s.dirty() || s.transfer_dirty()
        || s.cursor != 0 || !s.history.is_empty() || state.glb_publication_sequence != 0) {
        return Err("取消或重试前已有草稿或历史变化".into());
    }
    let next = match phase {
        Narrow => {
            if !narrow(world, run, window, EditorPane::Inspector) { return Ok(None); }
            Anchor
        }
        Anchor => {
            // 独立 GLB 的树省略场景容器，前三行动画之后是 Scene0 的骨架根。
            let root = ContentItem { kind: ContentKind::Node, id: 0 };
            if !glb_tree_validation::select_item(world, &mut run.object_pointer, root)? { return Ok(None); }
            PressShift
        }
        PressShift => {
            if !pick.contains(&source, ContentItem { kind:ContentKind::Node, id:0 }) { return Ok(None); }
            key_state(world, window, KeyCode::ShiftLeft, Key::Shift, ButtonState::Pressed);
            Range
        }
        Range | First | Second => {
            // 先反向跨类 Shift 选中整组，再反向 Ctrl 只选两段，验证追加顺序取自文件。
            let id = usize::from(phase == First);
            if !glb_tree_validation::select_item(world, &mut run.object_pointer, clip(id))? { return Ok(None); }
            if phase == Range { Mixed } else if phase == First { PressCtrl } else { Start }
        }
        Mixed => {
            if pick.projecting || pick.item != Some(clip(0)) { return Ok(None); }
            if world.resource::<ButtonInput<KeyCode>>().pressed(KeyCode::ShiftLeft) {
                key_state(world, window, KeyCode::ShiftLeft, Key::Shift, ButtonState::Released);
                return Ok(None);
            }
            if !pick.contains(&source, ContentItem { kind:ContentKind::Node, id:0 })
                || !(0..3).all(|id| pick.contains(&source, clip(id))) || pick.only_animations()
                || bridge::composition_button(world, "duplicate-selected").is_some() {
                return Err("跨类 Shift 选区丢失非动画行或仍可批量创建副本".into());
            }
            run.steps.insert("copies_mixed_rejected".into(), json!(true));
            First
        }
        PressCtrl => {
            if pick.single_item() != Some(clip(1)) { return Ok(None); }
            object_copy::control(world, window, ButtonState::Pressed);
            Second
        }
        Start | Retry => {
            if pick.visible_count() != Some(2) || !pick.only_animations() || !(0..2).all(|id| pick.contains(&source, clip(id)))
                || pick.contains(&source, clip(2)) { return Ok(None); }
            if world.resource::<ButtonInput<KeyCode>>().pressed(KeyCode::ControlLeft) {
                object_copy::control(world, window, ButtonState::Released);
                return Ok(None);
            }
            if phase == Start && !run.screenshots.contains_key("copies-start.png")
                && !button_image(world, run, window, "duplicate-selected", "copies-start.png")? { return Ok(None); }
            let button = bridge::composition_button(world, if phase == Start { "duplicate-selected" } else { "retry-duplicate" });
            if !click_control(world, run, window, button) { return Ok(None); }
            if phase == Start { Busy } else { Result }
        }
        Busy => {
            if !state.busy() || state.status != "正在为所选动画创建副本并核对源文件…"
                || !state.work.as_ref().is_some_and(|w| w.task.is_finished()) { return Ok(None); }
            // 必须是本次选区的真实完成任务。预先失效的令牌不能证明点击「取消」拦下了迟到结果。
            if state.local_edit != Some((StructureOrigin::ClipCopies, pick.revision)) || state.transfer_work.as_ref()
                .is_none_or(|work| work.target.path != source || work.cancel.load(Ordering::Acquire)) {
                return Err("动画副本任务在点击取消前已失效".into());
            }
            if bridge::composition_button(world, "duplicate-selected").is_some()
                || bridge::composition_button(world, "retry-duplicate").is_some() {
                return Err("动画复制忙碌时仍可重复发起".into());
            }
            if !button_image(world, run, window, "cancel-duplicate", "copies-busy.png")? { return Ok(None); }
            run.steps.insert("copies_finished_before_cancel".into(), json!(true));
            Cancel
        }
        Cancel => {
            let button = bridge::composition_button(world, "cancel-duplicate");
            if !click_control(world, run, window, button) { return Ok(None); }
            Cancelling
        }
        Cancelling => {
            if state.status != "正在取消创建动画副本…" || !state.transfer_work.as_ref()
                .is_some_and(|work| work.cancel.load(Ordering::Acquire)) { return Ok(None); }
            Cancelled
        }
        Cancelled => {
            if state.busy() || state.status != "已取消创建动画副本，草稿已保留" { return Ok(None); }
            if !run.steps.contains_key("copies_cancel") {
                if !skin::source_unchanged(run, "取消创建副本时源文件已变化")? { return Ok(None); }
                run.steps.insert("copies_cancel".into(), json!(s.cursor));
            }
            if !button_image(world, run, window, "retry-duplicate", "copies-retry.png")? { return Ok(None); }
            Retry
        }
        Result => {
            let reopen = run.character_mode.as_deref() == Some("reopen");
            if state.busy() || !matches_clips(s, true) || s.dirty() == reopen
                || world.resource::<AssetPreviewState>().displayed_model_document(&s.document).is_none() {
                return Ok(None);
            }
            if reopen {
                if s.cursor != 0 || !s.history.is_empty() || s.transfer_dirty() || state.glb_publication_sequence != 0 {
                    return Err("新进程继承了动画复制历史或重新发布了 GLB".into());
                }
                run.steps.insert("copies_reopened_history".into(), json!([s.cursor, s.history.len()]));
            } else {
                if s.cursor != 1 || !s.transfer_dirty()
                    || !matches!(s.history.as_slice(), [Edit::Structure { origin: StructureOrigin::ClipCopies, .. }]) {
                    return Err("批量创建动画副本未进入单笔结构历史".into());
                }
                if state.status != "已为所选动画创建副本，可撤销或保存" { return Ok(None); }
                run.steps.insert("copies_applied".into(), json!(state.status));
            }
            let Some(index) = gltf_tree::validation_file_index(world, &source) else { return Ok(None); };
            let mut proof = Vec::new();
            for c in &s.document.clips {
                let Some((_, row)) = index.source_clip(c.source_index) else { return Ok(None); };
                if row.index != c.source_index || row.name != c.name { return Ok(None); }
                proof.push(json!([row.index, row.name, c.events.len()]));
            }
            let Some((path, labels)) = gltf_tree::validation_rows(world) else { return Ok(None); };
            if path != skin::PATH || !labels.windows(2).any(|rows| rows[0] == CLIPS[3] && rows[1] == CLIPS[4]) {
                return Ok(None);
            }
            let (key, image) = if reopen { ("copies_reopened", "reopen.png") } else { ("copies_result", "copies-result.png") };
            if !capture(world, run, image)? { return Ok(None); }
            run.steps.insert(key.into(), Value::Array(proof));
            return Ok(Some(if reopen { Stage::Complete } else { Stage::Character(super::Step::Undo) }));
        }
    };
    Ok(Some(Stage::Character(super::Step::Copies(next))))
}
