//! 以公共数值框与窗口轮档验收全局滚轮步幅和回显。

use super::{FileList, FileManagerState, FileRow, Run, click, drag, key, move_cursor, reveal_rules_control, visible, window_event};
use crate::{components::SceneEditorSettingsButton, resources::SceneEditorSettingsState, types::EditorSettingsAction};
use crate::ui::editor_settings::WheelScrollField;
use bevy::{
    input::{ButtonState, keyboard::{Key, KeyboardInput}, mouse::{MouseScrollUnit, MouseWheel}, touch::TouchPhase},
    prelude::*,
    ui::RelativeCursorPosition,
};
use feathrise_editor_core::EditorSettings;
use feathrise_editor_ui::{ActiveNumericInput, ActiveNumericInputScrub, NumericInputDisabled, NumericInputValue};
use serde_json::{Value, json};

pub(super) fn list_notch(world: &mut World, run: &mut Run, window: Entity, id: u64, y: f32) -> bool {
    let Some(list) = visible(world, |list: &FileList| list.window == id) else { return false; };
    let Some(center) = world.get::<UiGlobalTransform>(list) else { return false; };
    let point = center.translation.as_dvec2();
    run.pointer = Some(point);
    move_cursor(world, window, point);
    // 轮档只发一次，等上一帧的原生命中先采用移动后的指针位置。
    if !world.get::<RelativeCursorPosition>(list).is_some_and(|cursor| cursor.cursor_over()) { return false; }
    window_event(world, MouseWheel { window, unit: MouseScrollUnit::Line, x: 0., y, phase: TouchPhase::Moved });
    true
}

pub(super) fn measure_list(
    world: &mut World, run: &mut Run, window: Entity, id: u64, rows: usize,
) -> Result<Option<Value>, String> {
    let browser = world.resource::<FileManagerState>().windows.iter().find(|browser| browser.id == id)
        .ok_or("滚轮验收期间原文件窗口已关闭")?;
    let first = browser.first;
    let first_row_ready = visible(world, |row: &FileRow| row.window == id && row.slot == 0 && row.index == Some(first)).is_some();
    match run.typed {
        0 => {
            if first != 0 { return Err(format!("滚轮测量应从列表顶部开始，实际首项为 {first}")); }
            if first_row_ready && list_notch(world, run, window, id, -1.) { run.typed = 1; }
        }
        1 if first != 0 => {
            if first != rows { return Err(format!("一档滚轮应移动 {rows} 行，实际移动 {first} 行")); }
            if first_row_ready && list_notch(world, run, window, id, 1.) { run.typed = 2; }
        }
        2 if first == 0 && first_row_ready => {
            run.pointer = None;
            return Ok(Some(json!({"window":id,"rows_per_notch":rows,"returned_first":first})));
        }
        _ => {}
    }
    Ok(None)
}

pub(super) fn open_settings(world: &mut World, run: &mut Run, window: Entity) -> bool {
    if world.resource::<SceneEditorSettingsState>().open { return true; }
    let title = visible(world, |button: &SceneEditorSettingsButton| button.0 == EditorSettingsAction::Open);
    click(world, &mut run.click, window, title);
    false
}

pub(super) fn field(world: &mut World, run: &mut Run, window: Entity) -> Option<Entity> {
    let field = visible(world, |_: &WheelScrollField| true)?;
    if world.get::<NumericInputDisabled>(field).is_some() { return None; }
    let mut point = None;
    let revealed = reveal_rules_control(world, window, field, &mut point);
    run.pointer = point.map(|position| position.as_dvec2());
    revealed.then_some(field)
}

pub(super) fn set_speed(world: &mut World, run: &mut Run, window: Entity, text: &str, expected: f32) -> bool {
    match run.typed {
        0 => {
            if open_settings(world, run, window) { run.typed = 1; }
        }
        1 => {
            let target = field(world, run, window);
            if click(world, &mut run.click, window, target) { run.typed = 2; }
        }
        2 if world.resource::<ActiveNumericInput>().entity.is_some_and(|entity| world.get::<WheelScrollField>(entity).is_some()) => {
            // 精确值经窗口字符消息进入公共数值框，随后由原提交系统写入个人偏好。
            for state in [ButtonState::Pressed, ButtonState::Released] {
                window_event(world, KeyboardInput { window, key_code: KeyCode::Digit2,
                    logical_key: Key::Character(text.into()), state, repeat: false,
                    text: state.is_pressed().then(|| text.into()) });
            }
            run.typed = 3;
        }
        3 => { key(world, window, KeyCode::Enter, Key::Enter); run.typed = 4; }
        4 if world.resource::<ActiveNumericInput>().entity.is_none()
            && world.resource::<EditorSettings>().wheel_scroll_multiplier == expected => {
            key(world, window, KeyCode::Escape, Key::Escape);
            run.typed = 5;
        }
        5 => return !world.resource::<SceneEditorSettingsState>().open,
        _ => {}
    }
    false
}

/// 用原窗口按下、移动和松手验证公共数值框；拖动期间个人偏好不得提前提交。
pub(super) fn drag_speed(world: &mut World, run: &mut Run, window: Entity) -> Result<Option<Value>, String> {
    match run.typed {
        0 => {
            if !world.get_resource::<crate::resources::SceneEditorState>().is_some_and(|editor| editor.open) { return Ok(None); }
            if open_settings(world, run, window) { run.typed = 1; }
        }
        1 => {
            let Some(field) = field(world, run, window) else { return Ok(None); };
            let Some(before) = displayed_speed(world, field) else { return Ok(None); };
            let origin = world.get::<UiGlobalTransform>(field).ok_or("滚轮数值框没有布局位置")?.translation.as_dvec2();
            let scale = world.get::<Window>(window).ok_or("验收窗口已关闭")?.scale_factor() as f64;
            run.steps.insert("wheel_scroll_drag".into(), json!({"before":before,"captured":false,"preview":null}));
            drag(world, &mut run.drag, window, Some(field), origin + bevy::math::DVec2::new(70.0 * scale, 0.0));
            run.typed = 2;
        }
        2 => {
            let Some((field, _, _, _)) = run.drag else { return Err("滚轮拖动验收丢失手势".into()); };
            let done = drag(world, &mut run.drag, window, None, bevy::math::DVec2::ZERO);
            let before = run.steps["wheel_scroll_drag"]["before"].as_f64().ok_or("缺少拖动初值")? as f32;
            let value = displayed_speed(world, field).ok_or("滚轮数值框已消失")?;
            let personal_value = world.resource::<EditorSettings>().wheel_scroll_multiplier;
            let active = world.resource::<ActiveNumericInputScrub>();
            if active.entity == Some(field) {
                run.steps["wheel_scroll_drag"]["captured"] = json!(true);
                if value != before { run.steps["wheel_scroll_drag"]["preview"] = json!(value); }
                if personal_value != before { return Err("松手前全局倍率被提前提交".into()); }
            }
            if done {
                let evidence = &mut run.steps["wheel_scroll_drag"];
                if evidence["captured"] != true || evidence["preview"].is_null() || value <= before || personal_value != value {
                    return Err(format!("滚轮拖动未生效：初值 {before}、控件 {value}、全局 {personal_value}、捕获 {}、预览 {}", evidence["captured"], evidence["preview"]));
                }
                evidence["after"] = json!(personal_value);
                return Ok(Some(evidence.clone()));
            }
        }
        _ => unreachable!(),
    }
    Ok(None)
}

pub(super) fn displayed_speed(world: &World, field: Entity) -> Option<f32> {
    world.get::<NumericInputValue>(field)?.0.as_f32()
}
