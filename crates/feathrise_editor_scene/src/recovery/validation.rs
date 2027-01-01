//! 只读实盘任务结果，点击原工作台的恢复/保留按钮。不能清空候选或代替实际采用。

use super::{prompt::Action, RecoveryPrompt, Session};
use bevy::prelude::*;
use serde_json::{Value, json};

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
