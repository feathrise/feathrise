//! 只读实盘任务结果，点击原工作台的恢复/保留按钮。不能清空候选或代替实际采用。

use super::{prompt::Action, RecoveryPrompt, Session};
use bevy::prelude::*;
use serde_json::{Value, json};

pub use super::storage::stored_copies;

/// 模态关闭的释放帧仍归原按钮。两个保存专项都等真实输入门解除后再请求进入场景。
pub fn released(world: &mut World, button: &mut Option<Entity>) -> bool {
    if !world.resource::<RecoveryPrompt>().scanned || world.resource::<RecoveryPrompt>().captures_input() {
        return false;
    }
    if let Some(entity) = button.take() {
        crate::standalone::embedded_validation::release_pulse(world, entity);
        return false;
    }
    !world.resource::<feathrise_editor_core::EditorHostOverlay>().active
        && !world.resource::<feathrise_editor_core::EditorTextInputGuard>().block_shortcuts
        && !world.resource::<feathrise_editor_core::SceneEditorNumericScrubMouseGuard>().blocked()
}

pub fn adopted(world: &World, kind: &str) -> bool {
    world.resource::<Session>().adopted.iter().any(|doc| doc.kind == kind)
}

pub fn captured(world: &World) -> Result<Option<Value>, String> {
    let state = world.resource::<Session>();
    if !state.last_error.is_empty() { return Err(state.last_error.clone()); }
    if state.job.is_some() || !["scene", "glb", "text"].iter().all(|kind|
        state.owned.keys().any(|doc| doc.kind == *kind)) { return Ok(None); }
    Ok(Some(json!(state.owned.keys().collect::<Vec<_>>())))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct Checkpoint {
    pub revision: u64,
    pub captured: u64,
    pub current: bool,
    pub glb: u64,
    pub text: u64,
}

/// 只读本轮已完成的任务。作者修订与采集序号分属两条时间线，不能把“曾经写过”当成本次已写。
pub fn checkpoint(world: &World) -> Result<Option<Checkpoint>, String> {
    let state = world.resource::<Session>();
    if !state.last_error.is_empty() { return Err(state.last_error.clone()); }
    if state.job.is_some() { return Ok(None); }
    let one = |kind: &str| {
        let mut matches = state.owned.iter().filter(|(doc, _)| doc.kind == kind);
        let (_, entry) = matches.next().ok_or("连续编辑时缺少完整副本")?;
        if matches.next().is_some() { return Err("连续编辑时同一类型出现多份草稿"); }
        Ok(entry)
    };
    let &(ref record, revision) = one("scene")?;
    Ok(Some(Checkpoint { revision, captured: record.captured,
        current: crate::authoring::recovery::current_capture(world) == Some(revision),
        glb: one("glb")?.0.captured, text: one("text")?.0.captured }))
}

pub fn observe(world: &World) -> Option<Value> {
    let view = world.resource::<RecoveryPrompt>();
    view.scanned.then(|| json!({
        "recovered_batches":view.recovered, "open":view.captures_input(),
        "copies":view.rows.iter().map(|(r, ok)|json!({
            "kind":r.doc.kind, "key":r.doc.key, "available":ok
        })).collect::<Vec<_>>()
    }))
}

pub fn button(world: &mut World, restore: bool) -> Option<Entity> {
    let wanted = if restore { Action::Restore } else { Action::Later };
    world.query::<(Entity, &Action, &ComputedNode, &InheritedVisibility)>().iter(world)
        .find_map(|(entity, action, node, visibility)|
            (*action == wanted && visibility.get() && node.size().min_element() > 0.).then_some(entity))
}

pub fn press(world: &mut World, entity: Entity) {
    world.entity_mut(entity).insert(feathrise_editor_ui::EditorButtonClick::triggered());
}
