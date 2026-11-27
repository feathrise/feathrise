//! 点击状态直接请求共享播放器；弹框字段仅回写草稿，确定才生成一笔原文档修订。

use super::{super::*, *};
use crate::ui::file_manager::{
    FileManagerState, OpenAnimationPicker, PickedSceneGlb, ProjectMotionTarget,
};
use bevy::{input::mouse::AccumulatedMouseScroll, input_focus::InputFocus, text::EditableText};
use feathrise_editor_ui::EditorButtonClick;
use feathrise_scene::character_animation::{ClipRef, ConditionTest, ControllerStatus, Mask};

fn new_id(prefix: &str) -> String {
    format!("{prefix}-{}", bevy::asset::uuid::Uuid::new_v4().simple())
}

fn field(fields: &Query<(&Field, &EditableText)>, key: &Field) -> Result<String, String> {
    let (_, input) = fields.iter().find(|(field, _)| *field == key).ok_or("输入字段已失效")?;
    if input.is_composing() || !input.pending_edits.is_empty() || input.pending_paste.is_some() {
        return Err("请先确认输入内容".into());
    }
    Ok(input.value().to_string().trim().to_owned())
}

fn number(fields: &Query<(&Field, &EditableText)>, key: &Field) -> Result<f32, String> {
    let value = field(fields, key)?.parse::<f32>().map_err(|_| "请输入有效数字")?;
    value.is_finite().then_some(value).ok_or_else(|| "请输入有限数字".into())
}

fn capture(studio: &mut Studio, fields: &Query<(&Field, &EditableText)>) -> Result<(), String> {
    match studio.dialog.as_mut() {
        Some(Dialog::State(draft)) => draft.name = field(fields, &Field::Name)?,
        Some(Dialog::Rule(draft)) => {
            if draft.blend { draft.seconds = field(fields, &Field::Seconds)?; }
            for (index, condition) in draft.conditions.iter_mut().enumerate() {
                if let Condition::Parameter { test: ConditionTest::Greater(value) | ConditionTest::Less(value), .. } = condition {
                    *value = number(fields, &Field::Threshold(index))?;
                }
            }
        }
        Some(Dialog::Inputs(draft)) => {
            if let Some(definition) = &studio.definition {
                for parameter in &definition.parameters {
                    if matches!(parameter.default, Value::Float(_)) {
                        draft.values.insert(parameter.id.clone(), Value::Float(number(fields, &Field::TestValue(parameter.id.clone()))?));
                    }
                }
            }
        }
        _ => {}
    }
    Ok(())
}

fn show(studio: &mut Studio, key: &Identity, dialog: Dialog, focus: &mut InputFocus) {
    studio.dialog = Some(dialog);
    studio.dialog_key = Some(key.clone());
    studio.notice.clear();
    focus.clear();
    studio.redraw();
}

fn cancel_dialog(studio: &mut Studio, focus: &mut InputFocus) {
    studio.dialog = None;
    studio.dialog_key = None;
    studio.notice.clear();
    focus.clear();
    studio.redraw();
}

fn state_draft(kind: LayerKind) -> StateDraft {
    StateDraft { kind, id: new_id("state"), existing: false, name: String::new(),
        clip: None, looping: true, initial: false, mask: Mask::FullBody }
}

fn confirm_edit(studio: &mut Studio, docs: &DocumentState, edit: edit::Edit,
    selected: Option<(LayerKind, Selection)>) -> Result<(), String>
{
    start(studio, docs, Some(edit))?;
    studio.close_dialog_after_commit = true;
    studio.selection_after_commit = selected;
    studio.redraw();
    Ok(())
}

pub(in super::super) fn preview_controls(
    mut studio: ResMut<Studio>,
    documents: Res<DocumentState>,
    editor: Res<crate::resources::SceneEditorState>,
    manager: Option<Res<FileManagerState>>,
    settings: Option<Res<crate::resources::SceneEditorSettingsState>>,
    keys: Res<ButtonInput<KeyCode>>,
    scroll: Res<AccumulatedMouseScroll>,
    fields: Query<(&Field, &EditableText)>,
    mut focus: ResMut<InputFocus>,
    mut lists: Query<(&RelativeCursorPosition, &mut ScrollPosition, Option<&DialogBody>), With<ListScroll>>,
) {
    if !editor.open || editor.close_requested || editor.new_scene_dialog_open || active(&documents).is_none()
        || settings.is_some_and(|settings| settings.open)
        || manager.as_ref().is_some_and(|manager| manager.owns_mouse())
    { return; }
    if keys.just_pressed(KeyCode::Escape) && studio.dialog.is_some() && studio.job.is_none()
        && !fields.iter().any(|(_, text)| text.is_composing())
    {
        cancel_dialog(&mut studio, &mut focus);
        return;
    }
    if scroll.delta.y != 0.
        && let Some((_, mut position, _)) = lists.iter_mut().find(|(cursor, _, dialog)| {
            cursor.cursor_over() && (studio.dialog.is_none() || dialog.is_some())
        })
    {
        position.0.y = (position.0.y - scroll.delta.y * 28.).max(0.);
    }
}

pub(in super::super) fn input(
    mut studio: ResMut<Studio>,
    documents: Res<DocumentState>,
    editor: Res<crate::resources::SceneEditorState>,
    keys: Res<ButtonInput<KeyCode>>,
    mut focus: ResMut<InputFocus>,
    actions: Query<(&Action, &EditorButtonClick), Changed<EditorButtonClick>>,
    fields: Query<(&Field, &EditableText)>,
    mut manager: Option<ResMut<FileManagerState>>,
    mut open: Option<ResMut<Messages<OpenAnimationPicker>>>,
    request: Res<ControllerPreviewRequest>,
    assets: Res<Assets<ControllerAsset>>,
    statuses: Query<&ControllerStatus>,
) {
    let Some(key) = active(&documents) else { return; };
    if !editor.open || editor.close_requested || editor.new_scene_dialog_open
        || manager.as_ref().is_some_and(|manager| manager.owns_mouse()) || studio.clip_target.is_some()
    { return; }
    let Some((action, _)) = actions.iter().find(|(_, click)| click.is_clicked()) else { return; };
    let in_dialog = matches!(action, Action::Confirm | Action::Cancel | Action::ToggleLoop | Action::ToggleInitial
        | Action::Clip | Action::ClearClip | Action::TargetChoice(_)
        | Action::AddCondition | Action::RemoveCondition(_) | Action::ChooseCondition(_)
        | Action::ConditionState(..) | Action::ConditionTest(_) | Action::Blend(_) | Action::AfterEnd
        | Action::InputActivity(..) | Action::InputBool(_) | Action::InputFloat(_) | Action::InputTrigger(_));
    if studio.dialog.is_some() != in_dialog { return; }
    if studio.job.is_some() && !matches!(action, Action::State(..) | Action::Edge(..) | Action::Playback | Action::CancelRequest) {
        studio.notice = "请等待当前状态机操作完成".into();
        return;
    }
    let outcome = (|| -> Result<(), String> {
        use edit::Edit as E;
        if in_dialog && !matches!(action, Action::Cancel) { capture(&mut studio, &fields)?; }
        match action {
            Action::State(kind, id) => {
                let definition = studio.definition.as_deref().ok_or("状态已不存在")?;
                let state = definition.layers.iter().find(|layer| layer.kind == *kind)
                    .and_then(|layer| layer.states.iter().find(|state| state.id == *id)).ok_or("状态已不存在")?;
                let current = request.rig.and_then(|root| statuses.get(root).ok())
                    .and_then(|status| request.adopted_layer(&studio, status, &assets))
                    .filter(|layer| !layer.state.is_empty()).map(|layer| layer.state.as_str());
                let base = studio.rule_target.as_deref().or(current).or_else(|| {
                    definition.layers.iter().find(|layer| layer.kind == studio.preview_layer)
                        .map(|layer| layer.initial.as_str()).filter(|id| !id.is_empty())
                });
                if keys.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]) && base.is_some() {
                    // 组合点播只改动画采样，当前规则来源、待处理请求与底层时钟继续保留。
                    if studio.preview_layer == *kind && base == Some(id.as_str()) { return Ok(()); }
                    if state.clip.is_none() { return Err("请先为要叠加的状态绑定动画".into()); }
                    if let Some(index) = studio.preview_overlays.iter().position(|(layer, state)| layer == kind && state == id) {
                        studio.preview_overlays.remove(index);
                    } else {
                        studio.preview_overlays.push((*kind, id.clone()));
                    }
                    studio.playback_revision = studio.playback_revision.wrapping_add(1);
                } else {
                    if !studio.preview_overlays.is_empty() || studio.preview_layer != *kind {
                        studio.preview_overlays.clear();
                        studio.preview_layer = *kind;
                        studio.playback_revision = studio.playback_revision.wrapping_add(1);
                    }
                    studio.layer = *kind;
                    studio.select(Selection::State(id.clone()));
                    // 只发请求，不把选择伪装成已播放；重复点击同一目标不会重启正在进行的混合。
                    studio.set_rule_target(Some(id));
                    studio.redraw();
                }
                studio.set_playing(true);
                studio.notice.clear();
            }
            Action::Edge(kind, id) => {
                let from = studio.definition.as_ref().and_then(|def| def.layers.iter().find(|layer| layer.kind == *kind))
                    .and_then(|layer| layer.transitions.iter().find(|edge| edge.id == *id)).ok_or("规则已不存在")?.from.clone();
                studio.layer = *kind;
                studio.source = Some(from);
                studio.select(Selection::Edge(id.clone()));
            }
            Action::NewState => {
                let kind = studio.definition.as_ref().and_then(|def| def.layers.iter()
                    .find(|layer| layer.kind == studio.layer).or_else(|| def.layers.first()))
                    .map_or(LayerKind::Base, |layer| layer.kind);
                show(&mut studio, &key, Dialog::State(state_draft(kind)), &mut focus);
            }
            Action::EditState => {
                let state = studio.source_state().ok_or("请先选择状态")?;
                let draft = StateDraft { kind: studio.layer, id: state.id.clone(), existing: true,
                    name: state.name.clone(), clip: state.clip.clone(), looping: state.looping,
                    initial: studio.layer().is_some_and(|layer| layer.initial == state.id), mask: state.mask };
                show(&mut studio, &key, Dialog::State(draft), &mut focus);
            }
            Action::DeleteState => {
                let id = studio.source_state().ok_or("请先选择状态")?.id.clone();
                let kind = studio.layer;
                start(&mut studio, &documents, Some(E::RemoveState(kind, id)))?;
            }
            Action::NewRule | Action::EditRule => {
                let from = studio.source_state().ok_or("请先选择源状态")?.id.clone();
                let draft = if matches!(action, Action::EditRule) {
                    let Some(Selection::Edge(id)) = studio.selected.as_ref() else { return Err("请先选择规则".into()); };
                    let edge = studio.layer().and_then(|layer| layer.transitions.iter().find(|edge| &edge.id == id)).ok_or("规则已不存在")?;
                    RuleDraft { kind: studio.layer, id: edge.id.clone(), existing: true, from: edge.from.clone(),
                        conditions: edge.conditions.clone(), blend: edge.blend_seconds > 0., seconds: edge.blend_seconds.to_string(),
                        exit_on_finish: edge.exit_on_finish, choosing_condition: None }
                } else {
                    RuleDraft { kind: studio.layer, id: new_id("rule"), existing: false, from,
                        conditions: Vec::new(), blend: false, seconds: "0.15".into(), exit_on_finish: false, choosing_condition: None }
                };
                show(&mut studio, &key, Dialog::Rule(draft), &mut focus);
            }
            Action::DeleteRule => {
                let Some(Selection::Edge(id)) = studio.selected.as_ref() else { return Err("请先选择规则".into()); };
                let edit = E::RemoveEdge(studio.layer, id.clone());
                start(&mut studio, &documents, Some(edit))?;
            }
            Action::Target(kind, id) => {
                let edge = studio.definition.as_ref().and_then(|def| def.layers.iter().find(|layer| layer.kind == *kind))
                    .and_then(|layer| layer.transitions.iter().find(|edge| edge.id == *id)).ok_or("规则已不存在")?;
                let draft = TargetDraft { kind: *kind, edge: id.clone(), targets: edge.targets.clone() };
                let from = edge.from.clone();
                studio.layer = *kind;
                studio.source = Some(from);
                studio.select(Selection::Edge(id.clone()));
                show(&mut studio, &key, Dialog::Target(draft), &mut focus);
            }
            Action::TargetChoice(id) => {
                let Some(Dialog::Target(draft)) = studio.dialog.as_mut() else { return Err("目标选择已关闭".into()); };
                if let Some(index) = draft.targets.iter().position(|target| target == id) {
                    draft.targets.remove(index);
                } else {
                    draft.targets.push(id.clone());
                }
                studio.redraw();
            }
            Action::Cancel => cancel_dialog(&mut studio, &mut focus),
            Action::Confirm => {
                if studio.dialog_key.as_ref() != Some(&key) { return Err("文档已变更，请重新打开弹框".into()); }
                match studio.dialog.clone().ok_or("弹框已关闭")? {
                    Dialog::State(draft) => {
                        if draft.name.trim().is_empty() { return Err("请输入状态名称".into()); }
                        let selected = Some((draft.kind, Selection::State(draft.id.clone())));
                        confirm_edit(&mut studio, &documents, E::State(draft), selected)?;
                    }
                    Dialog::Rule(draft) => {
                        let selected = Some((draft.kind, Selection::Edge(draft.id.clone())));
                        confirm_edit(&mut studio, &documents, E::Rule(draft), selected)?;
                    }
                    Dialog::Target(draft) => confirm_edit(&mut studio, &documents,
                        E::Retarget(draft.kind, draft.edge, draft.targets), None)?,
                    Dialog::Inputs(mut draft) => {
                        // 输入只影响预览；不改文档、历史，也不取消尚在等待的请求。
                        if studio.values != draft.values || studio.activities != draft.activities {
                            studio.values = draft.values;
                            studio.activities = draft.activities;
                            studio.parameters_revision = studio.parameters_revision.wrapping_add(1);
                        }
                        studio.trigger = draft.trigger.take();
                        studio.dialog = None;
                        studio.dialog_key = None;
                        studio.notice.clear();
                        studio.redraw();
                    }
                }
                focus.clear();
            }
            Action::ToggleLoop => {
                if let Some(Dialog::State(draft)) = studio.dialog.as_mut() { draft.looping = !draft.looping; }
                studio.redraw();
            }
            Action::ToggleInitial => {
                if let Some(Dialog::State(draft)) = studio.dialog.as_mut() { draft.initial = !draft.initial; }
                studio.redraw();
            }
            Action::ClearClip => {
                if let Some(Dialog::State(draft)) = studio.dialog.as_mut() { draft.clip = None; }
                studio.redraw();
            }
            Action::Clip => {
                let Some(Dialog::State(draft)) = studio.dialog.as_ref() else { return Err("请先打开状态编辑".into()); };
                let id = draft.id.clone();
                let manager = manager.as_deref().ok_or("工程文件窗口未初始化")?;
                let target = ProjectMotionTarget { path: key.path.clone(), generation: key.generation,
                    tab: key.revision, asset_root: documents.root.clone() };
                open.as_deref_mut().ok_or("动画选择器未初始化")?.write(OpenAnimationPicker {
                    context: manager.service_context(), directory: documents.root.clone(), target: target.clone() });
                studio.clip_target = Some((id, target));
                studio.clip_picker_seen = false;
                studio.redraw();
            }
            Action::AddCondition => {
                if let Some(Dialog::Rule(draft)) = studio.dialog.as_mut() {
                    draft.conditions.push(Condition::State { layer: draft.kind, state: String::new(), active: false });
                    draft.choosing_condition = Some(draft.conditions.len() - 1);
                }
                studio.redraw();
            }
            Action::RemoveCondition(index) => {
                if let Some(Dialog::Rule(draft)) = studio.dialog.as_mut() {
                    if *index < draft.conditions.len() { draft.conditions.remove(*index); }
                    draft.choosing_condition = None;
                }
                studio.redraw();
            }
            Action::ChooseCondition(index) => {
                if let Some(Dialog::Rule(draft)) = studio.dialog.as_mut() {
                    draft.choosing_condition = (draft.choosing_condition != Some(*index)).then_some(*index);
                }
                studio.redraw();
            }
            Action::ConditionState(index, layer, id) => {
                if let Some(Dialog::Rule(draft)) = studio.dialog.as_mut() {
                    let condition = draft.conditions.get_mut(*index).ok_or("条件已不存在")?;
                    let active = match condition { Condition::State { active, .. } => *active, _ => false };
                    *condition = Condition::State { layer: *layer, state: id.clone(), active };
                    draft.choosing_condition = None;
                }
                studio.redraw();
            }
            Action::ConditionTest(index) => {
                if let Some(Dialog::Rule(draft)) = studio.dialog.as_mut() {
                    match draft.conditions.get_mut(*index).ok_or("条件已不存在")? {
                        Condition::State { active, .. } => *active = !*active,
                        Condition::Parameter { test, .. } => *test = match *test {
                            ConditionTest::Bool(value) => ConditionTest::Bool(!value),
                            ConditionTest::Greater(value) => ConditionTest::Less(value),
                            ConditionTest::Less(value) => ConditionTest::Greater(value),
                            ConditionTest::Triggered => ConditionTest::Triggered,
                        },
                    }
                }
                studio.redraw();
            }
            Action::Blend(blend) => {
                if let Some(Dialog::Rule(draft)) = studio.dialog.as_mut() {
                    draft.blend = *blend;
                    if *blend && draft.seconds.parse::<f32>().is_ok_and(|value| value == 0.) { draft.seconds = "0.15".into(); }
                }
                studio.redraw();
            }
            Action::AfterEnd => {
                if let Some(Dialog::Rule(draft)) = studio.dialog.as_mut() { draft.exit_on_finish = !draft.exit_on_finish; }
                studio.redraw();
            }
            Action::PreviewInputs => {
                let draft = PreviewInputs { values: studio.values.clone(), activities: studio.activities.clone(), trigger: None };
                show(&mut studio, &key, Dialog::Inputs(draft), &mut focus);
            }
            Action::InputActivity(kind, id) => {
                if let Some(Dialog::Inputs(draft)) = studio.dialog.as_mut() {
                    use std::collections::hash_map::Entry;
                    match draft.activities.entry((*kind, id.clone())) {
                        Entry::Vacant(value) => { value.insert(true); }
                        Entry::Occupied(mut value) if *value.get() => { value.insert(false); }
                        Entry::Occupied(value) => { value.remove(); }
                    }
                }
                studio.redraw();
            }
            Action::InputBool(id) => {
                let value = studio.values.get(id).copied().or_else(|| studio.definition.as_ref()?
                    .parameters.iter().find(|parameter| parameter.id == *id).map(|parameter| parameter.default));
                if let Some(Dialog::Inputs(draft)) = studio.dialog.as_mut() {
                    let current = draft.values.get(id).copied().or(value);
                    draft.values.insert(id.clone(), Value::Bool(!matches!(current, Some(Value::Bool(true)))));
                }
                studio.redraw();
            }
            Action::InputFloat(_) => { studio.redraw(); }
            Action::InputTrigger(id) => {
                if let Some(Dialog::Inputs(draft)) = studio.dialog.as_mut() { draft.trigger = Some(id.clone()); }
                studio.redraw();
            }
            Action::PickModel => {
                let manager = manager.as_deref_mut().ok_or("工程文件窗口未初始化")?;
                if let Some(id) = manager.open_glb_picker(documents.root.clone()) { studio.model_picker = Some((key.clone(), id)); }
            }
            Action::Playback => { let playing = !studio.playing; studio.set_playing(playing); }
            Action::Step => { studio.set_playing(false); studio.step = true; }
            Action::CancelRequest => {
                let current = request.rig.and_then(|root| statuses.get(root).ok())
                    .and_then(|status| request.adopted_layer(&studio, status, &assets)).map(|layer| layer.state.clone());
                studio.set_rule_target(current.as_deref());
                studio.notice.clear();
            }
        }
        Ok(())
    })();
    if let Err(error) = outcome { studio.notice = error; }
}

pub(in super::super) fn picks(
    mut studio: ResMut<Studio>,
    documents: Res<DocumentState>,
    manager: Option<ResMut<FileManagerState>>,
    mut clips: MessageReader<PickControllerClip>,
    mut models: Option<ResMut<Messages<PickedSceneGlb>>>,
    mut cursor: Local<bevy::ecs::message::MessageCursor<PickedSceneGlb>>,
) {
    let current = active(&documents);
    let Some(mut manager) = manager else { return; };
    let valid_clip = studio.clip_target.clone().filter(|(id, target)| {
        current.as_ref().is_some_and(|key| key.path == target.path && key.generation == target.generation && key.revision == target.tab)
            && matches!(studio.dialog.as_ref(), Some(Dialog::State(draft)) if draft.id == *id)
    });
    manager.close_stale_animation_picker(|target| !is_path(&target.path)
        || valid_clip.as_ref().is_some_and(|(_, current)| target == current));
    if let Some(clip) = clips.read().last()
        && let Some((_, target)) = valid_clip.as_ref().filter(|(_, target)| *target == clip.target)
    {
        manager.finish_animation_picker(target);
        studio.clip_target = None;
        studio.clip_picker_seen = false;
        if let Some(name) = &clip.name {
            if let Some(Dialog::State(draft)) = studio.dialog.as_mut() {
                draft.clip = Some(ClipRef { path: clip.path.clone(), name: name.clone() });
            }
            studio.notice.clear();
        } else { studio.notice = "所选动画没有唯一名称，请在 GLB 动画编辑器中命名后重选".into(); }
        studio.redraw();
    }
    if studio.clip_target.is_some() {
        if manager.windows.iter().any(|window| window.is_animation_picker()) { studio.clip_picker_seen = true; }
        else if studio.clip_picker_seen || valid_clip.is_none() {
            // 关闭或取消文件选择后恢复原状态草稿，不把选择器残留当作永久模态。
            studio.clip_target = None;
            studio.clip_picker_seen = false;
            studio.redraw();
        }
    }
    if let Some((key, window)) = studio.model_picker.clone() {
        let stale = current.as_ref() != Some(&key);
        if stale || !manager.glb_picker_open(window) {
            manager.close_glb_picker(window);
            studio.model_picker = None;
        } else if let Some(message) = models.as_deref_mut().and_then(|messages| cursor.read(messages)
            .find(|message| message.window == window))
        {
            manager.close_glb_picker(window);
            studio.model_picker = None;
            if let Err(error) = start(&mut studio, &documents, Some(edit::Edit::PreviewModel(message.path.clone()))) {
                studio.notice = error;
            }
        }
    } else if let Some(messages) = models.as_deref_mut() { cursor.read(messages).for_each(drop); }
}
