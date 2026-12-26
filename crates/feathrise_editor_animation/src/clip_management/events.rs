//! 事件沿用动作管理的浮层、焦点保护和历史。终点留空表示单点，参数按 JSON 原类型保存。

use super::*;
use crate::{data::{AnimationDocument, AnimationEventMarker, validate_events}, resources::Edit};
use std::sync::{Arc, Weak};

#[derive(Component, Clone, Default)]
pub(crate) struct Tools;

pub(super) struct Fields {
    document: Weak<AnimationDocument>,
    pub(super) slot: Option<usize>,
    pub(super) start: Entity,
    pub(super) params: Entity,
}

pub(super) fn inputs() -> impl Scene {
    bsn! { Children [
        @field(Field::EventName)-- @field(Field::Start)-- @field(Field::End)--
        @caption("终点留空为单点", colors::TEXT_MUTED)-- @field(Field::EventParams)--
        Tools Node { display: Display::None, column_gap: px(4), flex_wrap: FlexWrap::Wrap }
        Children [@button(Action::StepEvent(false), "上一事件")--
            @button(Action::StepEvent(true), "下一事件")-- @button(Action::RemoveEvent, "删除事件")]
    ] }
}

const INPUTS: [Field; 4] = [Field::EventName, Field::Start, Field::End, Field::EventParams];

pub(super) fn open(
    target: ClipTarget, row: Entity, slot: Option<usize>, state: &mut AnimationEditorState,
    parents: &Query<&ChildOf>, fields: &mut Query<(Entity, &mut EditableText, &Field)>,
) -> Option<Form> {
    let ClipTarget::Model { id: Some(id), .. } = target else { return None; };
    let session = state.current()?;
    if session.document.clips.get(session.clip)?.source_index != id { return None; }
    let [Some(first), Some(start), Some(end), Some(params)] = INPUTS.map(|kind| {
        fields.iter().find(|(entity, _, field)| **field == kind && parents.iter_ancestors(*entity).any(|p| p == row))
            .map(|(id, ..)| id)
    }) else { return None; };
    let event = Fields { slot, start, params, document: Arc::downgrade(&session.document) };
    let form = Form { target, kind: FormKind::Event, row, first, end: Some(end), event: Some(event), error: String::new() };
    populate(&form, state, fields)?;
    Some(form)
}

fn populate(form: &Form, state: &mut AnimationEditorState, fields: &mut Query<(Entity, &mut EditableText, &Field)>) -> Option<()> {
    let event = form.event.as_ref()?;
    let session = state.current()?;
    let (name, time, stop, params) = if let Some(slot) = event.slot {
        let index = session.metadata.event_order[session.clip].get(slot)?.source;
        let item = session.document.clips[session.clip].events.get(index)?;
        (item.name.clone(), item.start, item.end, if item.params.is_null() { String::new() } else { item.params.to_string() })
    } else {
        ("事件".to_string(), session.position.min(session.metadata.durations[session.clip]), None, String::new())
    };
    for (id, value) in [(form.first, name), (event.start, time.to_string()),
        (form.end?, stop.map(|t| t.to_string()).unwrap_or_default()), (event.params, params)] {
        let (_, mut text, _) = fields.get_mut(id).ok()?;
        text.clear();
        text.editor.set_text(&value);
        if id == form.first { text.queue_edit(TextEdit::SelectAll); }
    }
    if event.slot.is_some() { state.seek(time); }
    Some(())
}

pub(super) fn step(form: &mut Form, next: bool, state: &mut AnimationEditorState, fields: &mut Query<(Entity, &mut EditableText, &Field)>) {
    let Some(session) = state.current() else { return; };
    let Some(slot) = form.event.as_mut().and_then(|event| event.slot.as_mut()) else { return; };
    let count = session.document.clips[session.clip].events.len();
    if count <= 1 { return; }
    *slot = (*slot + if next { 1 } else { count - 1 }) % count;
    form.error.clear();
    populate(form, state, fields);
}

impl Fields {
    pub(super) fn matches(&self, state: &AnimationEditorState) -> bool {
        state.current().is_some_and(|s| self.document.ptr_eq(&Arc::downgrade(&s.document)))
    }

    pub(super) fn apply(
        &self, state: &mut AnimationEditorState, fields: &Query<(Entity, &mut EditableText, &Field)>,
        name: &str, end: Option<&str>, delete: bool,
    ) -> Result<(), String> {
        let session = state.current().filter(|_| self.matches(state)).ok_or("动作已改变，请重新选择")?;
        let position = session.clip;
        let clip = &session.document.clips[position];
        let index = match self.slot {
            Some(slot) => session.metadata.event_order[position].get(slot).ok_or("动画事件已改变")?.source,
            None => clip.events.len(),
        };
        let before = clip.events.get(index).cloned();
        let after = if delete {
            if before.is_none() { return Err("请选择要删除的事件".into()); }
            None
        } else {
            let (_, start, _) = fields.get(self.start).map_err(|_| "事件起点输入已失效")?;
            let (_, params, _) = fields.get(self.params).map_err(|_| "事件参数输入已失效")?;
            if params.is_composing() || start.is_composing() { return Err("请先完成输入".into()); }
            let event = parse(name, &start.value().to_string(), end.unwrap_or_default(),
                &params.value().to_string(), session.metadata.durations[position])?;
            Some(event)
        };
        if before != after {
            state.pending = Some(PendingAction::Edit(Edit::Event { clip: position, id: clip.source_index, index, before, after }));
            state.changed();
        }
        Ok(())
    }
}

fn parse(name: &str, start: &str, end: &str, params: &str, duration: f32) -> Result<AnimationEventMarker, String> {
    let seconds = |s: &str| s.trim().parse::<f32>().map_err(|_| "请填写有效的秒数");
    let event = AnimationEventMarker {
        name: name.trim().into(), start: seconds(start)?,
        end: (!end.trim().is_empty()).then(|| seconds(end)).transpose()?,
        params: if params.trim().is_empty() { serde_json::Value::Null }
            else { serde_json::from_str(params).map_err(|e| format!("事件参数须为有效 JSON：{e}"))? },
    };
    validate_events(std::slice::from_ref(&event), duration)?;
    Ok(event)
}

#[cfg(feature = "validation")]
pub fn event_buttons(world: &mut World) -> [Option<Entity>; 3] {
    [Action::Toggle, Action::Open(FormKind::Event), Action::Confirm].map(|action| find_button(world, action))
}

#[cfg(feature = "validation")]
pub fn event_fields(world: &mut World) -> [Option<Entity>; 4] {
    let Some(form) = world.resource::<ClipManagement>().form.as_ref() else { return [None; 4] };
    let Some(event) = form.event.as_ref() else { return [None; 4] };
    [Some(form.first), Some(event.start), form.end, Some(event.params)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn animation_events_validate_json_point_and_range() {
        let point = parse("  脚步 ", "0", "", "", 1.).unwrap();
        assert_eq!(point.name, "脚步");
        assert_eq!(point.end, None);
        assert!(point.params.is_null());
        let range = parse("蓄力", "0.25", "1", r#"{"power":2}"#, 1.).unwrap();
        assert_eq!(range.params["power"], 2);
        assert!(parse("事件", "0.3", "0.2", "", 1.).is_err());
        assert!(parse("事件", "0.3", "", "{", 1.).is_err());
        assert!(parse("事件", "NaN", "", "true", 1.).is_err());
    }

    #[test]
    fn animation_events_form_submits_an_undoable_edit_and_reopens_the_original_slot() {
        let (mut app, _, _) = crate::editor_tests::app_context();
        app.init_resource::<ClipManagement>().add_systems(Update, (input, sync).chain());
        let world = app.world_mut();
        let menu = world.spawn((ClipMenu, Node::default())).id();
        let controls = world.spawn((MenuList, Node::default(), ChildOf(menu))).id();
        let row = world.spawn((FormKind::Event, Node::default(), ChildOf(menu))).id();
        let [name, _, end, params] = INPUTS.map(|field| world.spawn((field, EditableText::new(""), ChildOf(row))).id());
        let click = |app: &mut App, parent, action| {
            let revision = app.world().resource::<AnimationEditorState>().revision;
            app.world_mut().spawn((ClipButton { action, revision }, EditorButtonClick::triggered(), ChildOf(parent)));
            app.update();
        };
        click(&mut app, menu, Action::Toggle);
        click(&mut app, controls, Action::Open(FormKind::Event));
        app.world_mut().get_mut::<EditableText>(name).unwrap().editor.set_text("声音");
        app.world_mut().get_mut::<EditableText>(end).unwrap().editor.set_text("0.75");
        app.world_mut().get_mut::<EditableText>(params).unwrap().editor.set_text("17");
        click(&mut app, row, Action::Confirm);
        assert!(!app.world().resource::<ClipManagement>().open());
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        let Some(PendingAction::Edit(edit)) = state.pending.take() else { panic!("未提交事件") };
        let session = state.current_mut().unwrap();
        let mut doc = (*session.document).clone();
        edit.apply(&mut doc, true).unwrap();
        assert_eq!(doc.clips[0].events[0].name, "声音");
        assert_eq!(doc.clips[0].events[0].params, 17);
        edit.apply(&mut doc, false).unwrap();
        assert!(doc.clips[0].events.is_empty());
        edit.apply(&mut doc, true).unwrap();
        session.metadata = crate::resources::Metadata::new(&doc);
        session.document = Arc::new(doc);
        let mut management = ClipManagement::default();
        management.request_event(&state, 0);
        app.insert_resource(management);
        app.world_mut().resource_mut::<feathrise_editor_core::SceneEditorNumericScrubMouseGuard>().advance(true, false, false);
        app.update();
        assert!(!app.world().resource::<ClipManagement>().open());
        app.world_mut().resource_mut::<feathrise_editor_core::SceneEditorNumericScrubMouseGuard>().advance(false, false, false);
        app.update();
        assert_eq!(app.world().get::<EditableText>(end).unwrap().value().to_string(), "0.75");
        click(&mut app, row, Action::RemoveEvent);
        let state = app.world().resource::<AnimationEditorState>();
        assert!(matches!(state.pending, Some(PendingAction::Edit(Edit::Event { index: 0, after: None, .. }))));
    }
}
