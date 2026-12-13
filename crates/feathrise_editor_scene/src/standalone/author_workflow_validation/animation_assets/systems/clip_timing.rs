//! 在原编辑窗口输入秒数。每次确认、撤销与重做都核对历史游标和两条实际曲线。

use super::*;
use bevy::{math::DVec2, text::EditableText};
use crate::ui::file_manager_validation::{replace_validation_field, reveal_rules_control};
use crate::types::EditorAction::{Redo, Save, Undo};

#[derive(Clone, Copy, Debug)]
enum Step {
    Manage,
    Button(&'static str),
    Field(&'static str, &'static str),
    Screenshot(&'static str),
    Command(EditorAction),
    Check(usize, Option<f32>),
    Saved,
}

const STEPS: &[Step] = &[
    // 确认和取消都会收起浮层，每次操作都从当前时间轴的“动作管理”进入。
    Step::Manage, Step::Button("裁剪动画"), Step::Button("取消"), Step::Check(0, None),
    Step::Manage, Step::Button("裁剪动画"), Step::Field("起点（秒）", "0.25"), Step::Field("终点（秒）", "0.75"),
    Step::Screenshot("animation-clip-trim.png"), Step::Button("确定"), Step::Check(1, Some(0.5)),
    Step::Command(Undo), Step::Check(0, None), Step::Command(Redo), Step::Check(1, Some(0.5)),
    Step::Manage, Step::Button("缩放时长"), Step::Field("目标时长（秒）", "1.5"), Step::Screenshot("animation-clip-scale.png"),
    Step::Button("确定"), Step::Check(2, Some(1.5)), Step::Command(Undo), Step::Check(1, Some(0.5)),
    Step::Command(Redo), Step::Check(2, Some(1.5)), Step::Command(Save), Step::Saved,
];

#[derive(Resource, Default)]
struct Check {
    index: usize,
    started: Option<Instant>,
    field_click: Option<(Entity, bool)>,
    pointer: Option<(DVec2, u8)>,
    field_step: u8,
    scroll: Option<Vec2>,
    capturing: bool,
    history: Vec<Value>,
}

pub(super) fn diagnostic(world: &World) -> String {
    format!("当前步骤 {:?}", world.get_resource::<Check>().and_then(|check| STEPS.get(check.index)))
}

fn inspect(author: &AnimationEditorState, cursor: usize, trimmed_duration: Option<f32>) -> Result<Option<Value>, String> {
    let Some(session) = author.current() else { return Ok(None); };
    if author.busy() || session.cursor != cursor { return Ok(None); }
    let clips = &session.document.clips;
    if clips.len() != 1 + usize::from(trimmed_duration.is_some()) {
        return Err(format!("历史游标 {cursor} 的片段数错误：{}", clips.len()));
    }
    let mut samples = Vec::new();
    for (index, clip) in clips.iter().enumerate() {
        let (name, duration, values) = if index == 0 {
            ("中性平移动画", 1.0, [0.0, 0.1])
        } else {
            ("中性平移动画-裁剪", trimmed_duration.unwrap(), [0.025, 0.075])
        };
        // 无键的材质行只提供首次插帧入口，不计入本夹具的实际轨道。
        let mut keyed = clip.channels.iter().filter(|c| !c.is_material() || !c.keys.is_empty());
        let Some(channel) = keyed.next().filter(|_| keyed.next().is_none()) else { return Err(format!("{name}的通道数量错误")); };
        if clip.name != name || channel.path != "translation" || channel.keys.len() != 2 {
            return Err(format!("时间编辑意外改动了动作名称、通道或关键帧数：{}", clip.name));
        }
        for ((key, time), y) in channel.keys.iter().zip([0.0, duration]).zip(values) {
            if (key.time - time).abs() > 1e-5 || key.value.len() != 3
                || !Vec3::from_slice(&key.value).abs_diff_eq(Vec3::Y * y, 1e-5)
            {
                return Err(format!("{name}关键帧不符：实际 {:?}，期望时间 {time} 和 Y={y}", key));
            }
        }
        samples.push(json!({"name":clip.name,"duration":duration,"endpoint_values":values}));
    }
    Ok(Some(json!({"cursor":session.cursor,"dirty":session.dirty(),"active_clip":session.clip,"clips":samples})))
}

fn named_button(world: &mut World, label: &str) -> Option<Entity> {
    world.query::<(Entity, &Text)>().iter(world).find_map(|(entity, text)| {
        if text.as_str() != label { return None; }
        let button = world.get::<ChildOf>(entity)?.parent();
        (world.get::<feathrise_editor_ui::InteractionButton>(button).is_some()
            && world.get::<bevy::ui::InteractionDisabled>(button).is_none()
            && world.get::<InheritedVisibility>(button).is_none_or(|visibility| visibility.get())
            && world.get::<ComputedNode>(button).is_some_and(|node| !node.is_empty())).then_some(button)
    })
}

fn click_control(world: &mut World, check: &mut Check, window: Entity, entity: Option<Entity>) -> bool {
    let point = if let Some((point, _)) = check.pointer { point } else {
        let Some(entity) = entity else { return false; };
        if !reveal_rules_control(world, window, entity, &mut check.scroll) { return false; }
        let Some(transform) = world.get::<UiGlobalTransform>(entity) else { return false; };
        let point = transform.translation.as_dvec2();
        // 切入编辑、展开表单都会重排时间轴；先等原按钮公开命中再按下。
        crate::ui::file_manager_validation::move_cursor(world, window, point);
        if world.get::<feathrise_editor_ui::UiInteraction>(entity) != Some(&feathrise_editor_ui::UiInteraction::Hovered) {
            return false;
        }
        point
    };
    if let Some(id) = entity {
        eprintln!("时间编辑窗口 {:?}：{id:?}，指针 {:?}，命中 {:?}，点击 {:?}，绑定版本 {}",
            STEPS[check.index], check.pointer.map(|p| p.1), world.get::<feathrise_editor_ui::UiInteraction>(id),
            world.get::<feathrise_editor_ui::EditorButtonClick>(id), world.resource::<AnimationEditorState>().revision);
    }
    pointer_click(world, &mut check.pointer, window, point, MouseButton::Left)
}

pub(super) fn advance(world: &mut World, paths: &Paths, reopen: bool) -> Result<Option<Value>, String> {
    let author = world.resource::<AnimationEditorState>();
    if author.source() != Some(paths.assets.join(ANIMATION).as_path()) || author.busy() { return Ok(None); }
    if reopen {
        let Some(snapshot) = inspect(author, 0, Some(1.5))? else { return Ok(None); };
        if author.current().is_none_or(|session| session.dirty() || !session.history.is_empty()) {
            return Err("重开后的动画会话有残留历史或脏数据".into());
        }
        return Ok(Some(json!({"reopened":snapshot})));
    }
    if !author.editable() { return Ok(None); }
    world.init_resource::<Check>();
    world.resource_scope(|world, mut check: Mut<Check>| {
        let check = &mut *check;
        if check.started.get_or_insert_with(Instant::now).elapsed() > Duration::from_secs(20) {
            return Err(format!("时间编辑步骤未受理：{:?}，输入进度 {}；{}", STEPS[check.index], check.field_step, bridge::diagnostic(world)));
        }
        let window = world.query_filtered::<Entity, With<PrimaryWindow>>().single(world).map_err(|e| e.to_string())?;
        let done = match STEPS[check.index] {
            Step::Manage => {
                let button = bridge::original_manage_button(world);
                click_control(world, check, window, button)
            }
            Step::Button(label) => {
                let button = named_button(world, label);
                click_control(world, check, window, button)
            }
            Step::Command(command) => {
                let button = crate::standalone::scene_format_validation::action_button(world, command);
                click_control(world, check, window, button)
            }
            Step::Field(name, value) => {
                let input = world.query_filtered::<(Entity, &Name), With<EditableText>>().iter(world)
                    .find_map(|(entity, n)| (n.as_str() == name
                        && world.get::<ComputedNode>(entity).is_some_and(|node| !node.is_empty())).then_some(entity));
                let Some(input) = input else { return Ok(None); };
                reveal_rules_control(world, window, input, &mut check.scroll)
                    && replace_validation_field(world, &mut check.field_click, &mut check.field_step, window, input, value)
            }
            Step::Screenshot(file) => {
                if !check.capturing { capture_mode(world, file)?; check.capturing = true; }
                mode_captured(world)?
            }
            Step::Check(cursor, duration) => {
                let Some(snapshot) = inspect(world.resource(), cursor, duration)? else { return Ok(None); };
                check.history.push(snapshot);
                true
            }
            Step::Saved => {
                let Some(probe) = bridge::animation_probe(world, &paths.assets.join(ANIMATION), None)? else { return Ok(None); };
                if let Some(Err(error)) = probe.save_receipt { return Err(error); }
                if probe.dirty || probe.save_receipt.is_none() { return Ok(None); }
                return Ok(Some(json!({"history":check.history,"saved_cursor":probe.saved_cursor,"save_receipt":probe.save_receipt})));
            }
        };
        if done { check.index += 1; check.field_step = 0; check.capturing = false; check.started = None; }
        Ok(None)
    })
}
