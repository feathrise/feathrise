//! 图面只在命中后捕获拖动。拖动过程只更新显示位置，松手确认一笔历史。

use super::{super::*, *};
use crate::ui::file_manager::{
    FileManagerState, OpenAnimationPicker, PickedSceneGlb, ProjectMotionTarget,
};
use bevy::{
    input::mouse::{AccumulatedMouseMotion, AccumulatedMouseScroll},
    input_focus::InputFocus,
};
use feathrise_editor_ui::EditorButtonClick;

fn new_id(prefix: &str) -> String {
    format!("{prefix}_{}", bevy::asset::uuid::Uuid::new_v4().simple())
}

fn submit(studio: &mut Studio, docs: &DocumentState, edit: edit::Edit) {
    if let Err(error) = start(studio, docs, Some(edit)) {
        studio.notice = error;
    }
}

fn link(studio: &mut Studio, docs: &DocumentState, from: String, to: String) {
    if from == to { return; }
    let id = new_id("transition");
    let layer = studio.layer;
    submit(studio, docs, edit::Edit::Connect(layer, id.clone(), from, to));
    studio.select(Selection::Edge(id));
}

fn logical_position(canvas: &ComputedNode, cursor: Vec2) -> Vec2 {
    (cursor + Vec2::splat(0.5)) * canvas.size() * canvas.inverse_scale_factor()
}

pub(in super::super) fn gestures(
    mut studio: ResMut<Studio>,
    documents: Res<DocumentState>,
    editor: Res<crate::resources::SceneEditorState>,
    manager: Option<Res<FileManagerState>>,
    settings: Option<Res<crate::resources::SceneEditorSettingsState>>,
    mouse: Res<ButtonInput<MouseButton>>,
    keys: Res<ButtonInput<KeyCode>>,
    motion: Res<AccumulatedMouseMotion>,
    scroll: Res<AccumulatedMouseScroll>,
    graph: Query<(&ComputedNode, &RelativeCursorPosition), With<Canvas>>,
    nodes: Query<(&GraphNode, &RelativeCursorPosition, &UiInteraction)>,
    ports: Query<(&Action, &UiInteraction)>,
    sliders: Query<(&RelativeCursorPosition, &UiInteraction), With<SpeedSlider>>,
    mut inspectors: Query<(&RelativeCursorPosition, &mut ScrollPosition), With<Inspector>>,
) {
    if !editor.open || editor.close_requested || editor.new_scene_dialog_open
        || active(&documents).is_none()
        || settings.is_some_and(|settings| settings.open)
        || manager.as_ref().is_some_and(|manager| manager.owns_mouse())
        || keys.just_pressed(KeyCode::Escape)
    {
        studio.gesture = None;
        studio.connection = None;
        return;
    }
    let Ok((canvas, cursor)) = graph.single() else { return; };
    let over = cursor.cursor_over();
    let point = cursor.normalized.map(|position| logical_position(canvas, position));
    if !over && scroll.delta.y != 0.
        && let Ok((cursor, mut position)) = inspectors.single_mut()
        && cursor.cursor_over()
    {
        position.0.y = (position.0.y - scroll.delta.y * 28.).max(0.);
    }
    if mouse.pressed(MouseButton::Left)
        && let Ok((position, UiInteraction::Pressed)) = sliders.single()
        && let Some(cursor) = position.normalized
    {
        let speed = (cursor.x + 0.5).clamp(0., 1.) * 8.;
        studio.set_preview_value("speed", Value::Float(speed));
        return;
    }
    if over && studio.gesture.is_none() && scroll.delta.y != 0.0 {
        let next = (studio.zoom * (scroll.delta.y * 0.12).exp()).clamp(0.45, 2.2);
        if let Some(point) = point {
            studio.origin = point - (point - studio.origin) * (next / studio.zoom);
        }
        studio.zoom = next;
    }
    if over && mouse.just_pressed(MouseButton::Middle) {
        studio.gesture = Some(Gesture::Panning);
    }
    if over && mouse.just_pressed(MouseButton::Left) {
        if let Some(&Action::Port(ref from)) = ports.iter()
            .find(|(action, input)| matches!(action, Action::Port(_)) && **input == UiInteraction::Pressed)
            .map(|(action, _)| action)
        {
            studio.gesture = Some(Gesture::Wire { from: from.clone(), at: point.unwrap_or_default() });
        } else if let Some((node, _, _)) = nodes.iter().find(|(_, pos, i)| pos.cursor_over() && **i == UiInteraction::Pressed)
            && let Some(state) = studio.layer().and_then(|l| l.states.iter().find(|state| state.id == node.0))
        {
            let at = Vec2::from_array(state.position);
            studio.gesture = Some(Gesture::Moving { id: state.id.clone(), initial: at, at });
        }
    }
    let Some(gesture) = studio.gesture.take() else { return; };
    let movement = if mouse.just_pressed(MouseButton::Left) || mouse.just_pressed(MouseButton::Middle) {
        Vec2::ZERO // 按下帧的累计移动发生在手势捕获之前。
    } else { motion.delta * canvas.inverse_scale_factor() };
    studio.gesture = match gesture {
        Gesture::Panning if mouse.pressed(MouseButton::Middle) => {
            studio.origin += movement;
            Some(Gesture::Panning)
        }
        Gesture::Moving { id, initial, at } if mouse.pressed(MouseButton::Left) => {
            let at = at + movement / studio.zoom;
            Some(Gesture::Moving { id, initial, at })
        }
        Gesture::Moving { id, initial, at } => {
            if mouse.just_released(MouseButton::Left) && at.distance_squared(initial) > 1. {
                let layer = studio.layer;
                submit(&mut studio, &documents, edit::Edit::Position(layer, id, at.to_array()));
            }
            None
        }
        Gesture::Wire { from, at } if mouse.pressed(MouseButton::Left) => {
            Some(Gesture::Wire { from, at: point.unwrap_or(at + movement) })
        }
        Gesture::Wire { from, .. } if mouse.just_released(MouseButton::Left) && over => {
            let target = nodes.iter().find(|(node, pos, _)| node.0 != from && pos.cursor_over())
                .map(|(node, _, _)| node.0.clone());
            if let Some(target) = target {
                studio.connection = None;
                link(&mut studio, &documents, from, target);
            } else {
                studio.connection = Some(from);
            }
            None
        }
        _ => None,
    };
}

fn field(fields: &Query<(&Field, &EditableText)>, key: &Field) -> Result<String, String> {
    let (_, input) = fields.iter().find(|(field, _)| *field == key).ok_or("输入字段已失效")?;
    if input.is_composing() || !input.pending_edits.is_empty() || input.pending_paste.is_some() {
        return Err("请先确认输入内容".into());
    }
    Ok(input.value().to_string().trim().to_owned())
}

fn number(fields: &Query<(&Field, &EditableText)>, key: &Field) -> Result<f32, String> {
    let value: f32 = field(fields, key)?.parse().map_err(|_| "请输入有效数字")?;
    value.is_finite().then_some(value).ok_or_else(|| "请输入有限数字".into())
}

pub(in super::super) fn input(
    mut studio: ResMut<Studio>,
    mut documents: ResMut<DocumentState>,
    editor: Res<crate::resources::SceneEditorState>,
    mut focus: ResMut<InputFocus>,
    actions: Query<(&Action, &EditorButtonClick), Changed<EditorButtonClick>>,
    fields: Query<(&Field, &EditableText)>,
    graph: Query<&ComputedNode, With<Canvas>>,
    mut manager: Option<ResMut<FileManagerState>>,
    mut open: Option<ResMut<Messages<OpenAnimationPicker>>>,
) {
    let Some(key) = active(&documents) else { return; };
    if !editor.open || editor.close_requested { return; }
    let Some(action) = actions.iter().filter(|(_, click)| click.is_clicked()).map(|(a, _)| a)
        .find(|a| matches!(a, Action::Port(_))).or_else(|| {
            actions.iter().find(|(_, click)| click.is_clicked()).map(|(a, _)| a)
        }) else { return; };
    let outcome = (|| -> Result<Option<edit::Edit>, String> {
        use edit::{ConditionEdit as CE, Edit as E};
        let kind = studio.layer;
        let selected = studio.selected.clone();
        let state = || {
            let Some(Selection::State(id)) = selected.as_ref() else { return Err("请先选择一个状态"); };
            studio.layer().and_then(|l| l.states.iter().find(|state| &state.id == id)).ok_or("状态已不存在")
        };
        let edge = || {
            let Some(Selection::Edge(id)) = selected.as_ref() else { return Err("请先选择一条过渡"); };
            studio.layer().and_then(|l| l.transitions.iter().find(|edge| &edge.id == id)).ok_or("过渡已不存在")
        };
        let parameter = || {
            let Some(Selection::Parameter(id)) = selected.as_ref() else { return Err("请先选择一个参数"); };
            studio.definition.as_ref().and_then(|d| d.parameters.iter().find(|p| &p.id == id)).ok_or("参数已不存在")
        };
        let edit = match action {
            Action::State(id) => {
                if let Some(from) = studio.connection.take().filter(|from| from != id) {
                    link(&mut studio, &documents, from, id.clone());
                } else { studio.select(Selection::State(id.clone())); }
                return Ok(None);
            }
            Action::Port(from) => {
                if studio.layer().is_some_and(|layer| layer.states.iter().any(|s| &s.id == from)) {
                    studio.connection = Some(from.clone());
                }
                return Ok(None);
            }
            Action::Edge(id) => { studio.select(Selection::Edge(id.clone())); return Ok(None); }
            Action::Parameter(id) => { studio.select(Selection::Parameter(id.clone())); return Ok(None); }
            Action::Layer(layer) => {
                if !studio.definition.as_ref().is_some_and(|doc| doc.layers.iter().any(|l| l.kind == *layer)) {
                    return Err("控制器尚未配置这个播放层".into());
                }
                studio.layer = *layer;
                studio.selected = None;
                studio.connection = None;
                studio.redraw();
                return Ok(None);
            }
            Action::Fit => {
                let view = graph.single().map_err(|_| "状态图尚未布局")?;
                let view = view.size() * view.inverse_scale_factor();
                let layer = studio.layer().ok_or("没有可显示的状态")?;
                let (min, max) = layer.states.iter().map(|state| Vec2::from_array(state.position))
                    .fold((Vec2::splat(f32::INFINITY), Vec2::splat(f32::NEG_INFINITY)), |(min, max), p| (min.min(p), max.max(p)));
                if min.is_finite() && max.is_finite() {
                    let size = max - min + CARD;
                    studio.zoom = ((view - Vec2::splat(24.)).max(Vec2::ONE) / size).min_element().clamp(0.45, 1.);
                    studio.origin = (view - size * studio.zoom) * 0.5 - min * studio.zoom;
                }
                return Ok(None);
            }
            Action::Save => {
                if studio.job.as_ref().is_some_and(|job| job.editing) {
                    return Err("请等待当前编辑完成再保存".into());
                }
                documents.request_save();
                studio.notice.clear();
                return Ok(None);
            }
            Action::Reload => {
                documents.reload_document(&key.path, false);
                studio.notice.clear();
                return Ok(None);
            }
            Action::Undo | Action::Redo => {
                if studio.job.is_some() { return Err("请等待当前编辑完成".into()); }
                if let Some(doc) = documents.current_mut() {
                    doc.travel(matches!(action, Action::Redo));
                }
                return Ok(None);
            }
            Action::Source => {
                if studio.job.as_ref().is_some_and(|job| job.editing) {
                    return Err("请等待当前编辑完成".into());
                }
                if let Some(doc) = documents.current_mut() { doc.mode = ViewMode::Edit; }
                return Ok(None);
            }
            Action::PickModel => {
                let manager = manager.as_deref_mut().ok_or("工程文件窗口未初始化")?;
                if let Some(id) = manager.open_glb_picker(documents.root.clone()) {
                    studio.model_picker = Some((key.clone(), id));
                }
                return Ok(None);
            }
            Action::Clip => {
                let id = state()?.id.clone();
                let manager = manager.as_deref().ok_or("工程文件窗口未初始化")?;
                let target = ProjectMotionTarget { path: key.path.clone(), generation: key.generation,
                    tab: studio.visual_revision, asset_root: documents.root.clone() };
                if let Some(open) = open.as_deref_mut() {
                    open.write(OpenAnimationPicker { context: manager.service_context(), directory: documents.root.clone(), target: target.clone() });
                    studio.clip_target = Some((id, target));
                }
                return Ok(None);
            }
            Action::Template => E::Template,
            Action::NewState => {
                let id = new_id("state");
                let layer = studio.layer().ok_or("没有可编辑的状态层")?;
                // 按实际节点坐标另起一行，模板或手动挪动过的旧节点都给新卡片留出间距。
                let (left, bottom) = layer.states.iter().fold(
                    (f32::INFINITY, f32::NEG_INFINITY),
                    |(left, bottom), state| (left.min(state.position[0]), bottom.max(state.position[1] + CARD.y)),
                );
                let position = Vec2::new(left, bottom + 24.);
                start(&mut studio, &documents, Some(E::AddState(kind, id.clone(), position.to_array())))?;
                studio.select(Selection::State(id));
                if let Ok(canvas) = graph.single() {
                    let size = canvas.size() * canvas.inverse_scale_factor();
                    if size.is_finite() && size.min_element() > 0. {
                        let margin = Vec2::splat(12.);
                        let zoom = studio.zoom;
                        let screen = studio.origin + position * zoom;
                        let visible = screen.clamp(margin, (size - CARD * zoom - margin).max(margin));
                        studio.origin += visible - screen; // 新行出界时只平移到刚好能看见。
                    }
                }
                return Ok(None);
            }
            Action::DeleteState => E::RemoveState(kind, state()?.id.clone()),
            Action::Initial => E::Initial(kind, state()?.id.clone()),
            Action::StateSettings => {
                let state = state()?;
                E::State(kind, state.id.clone(), field(&fields, &Field::Name)?.into(), state.looping, state.mask)
            }
            Action::ToggleLoop => {
                let state = state()?;
                E::State(kind, state.id.clone(), state.name.clone(), !state.looping, state.mask)
            }
            Action::ToggleMask => {
                let state = state()?;
                let mask = match state.mask { Mask::FullBody => Mask::UpperBody, Mask::UpperBody => Mask::FullBody };
                E::State(kind, state.id.clone(), state.name.clone(), state.looping, mask)
            }
            Action::ClearClip => E::Clip(kind, state()?.id.clone(), None),
            Action::EdgeSettings => {
                let edge = edge()?;
                let mut thresholds = Vec::new();
                for (i, condition) in edge.conditions.iter().enumerate() {
                    if matches!(condition.test, ConditionTest::Greater(_) | ConditionTest::Less(_)) {
                        thresholds.push((i, number(&fields, &Field::Threshold(i))?));
                    }
                }
                E::Edge(kind, edge.id.clone(), number(&fields, &Field::Seconds)?, edge.exit_on_finish, thresholds)
            }
            Action::EdgeExit => {
                let edge = edge()?;
                E::Edge(kind, edge.id.clone(), edge.blend_seconds, !edge.exit_on_finish, Vec::new())
            }
            Action::DeleteEdge => E::RemoveEdge(kind, edge()?.id.clone()),
            Action::Priority(earlier) => E::Priority(kind, edge()?.id.clone(), *earlier),
            Action::AddCondition => E::Condition(kind, edge()?.id.clone(), CE::Add),
            Action::RemoveCondition(i) => E::Condition(kind, edge()?.id.clone(), CE::Remove(*i)),
            Action::ConditionParameter(i) => E::Condition(kind, edge()?.id.clone(), CE::NextParameter(*i)),
            Action::ConditionTest(i) => E::Condition(kind, edge()?.id.clone(), CE::NextTest(*i)),
            Action::AddParameter => {
                let id = new_id("parameter");
                studio.select(Selection::Parameter(id.clone()));
                E::AddParameter(id)
            }
            Action::ParameterKind => {
                let p = parameter()?;
                let value = match p.default {
                    Value::Bool(_) => Value::Float(0.),
                    Value::Float(_) => Value::Trigger,
                    Value::Trigger => Value::Bool(false),
                };
                E::Parameter(p.id.clone(), p.name.clone(), value)
            }
            Action::ParameterSettings => {
                let p = parameter()?;
                let value = match p.default {
                    Value::Float(_) => Value::Float(number(&fields, &Field::InitialValue)?),
                    Value::Bool(_) => Value::Bool(field(&fields, &Field::InitialValue)?.parse().map_err(|_| "请输入 true 或 false")?),
                    Value::Trigger => Value::Trigger,
                };
                E::Parameter(p.id.clone(), field(&fields, &Field::Name)?.into(), value)
            }
            Action::DeleteParameter => E::RemoveParameter(parameter()?.id.clone()),
            Action::UpperBody => E::UpperBody(field(&fields, &Field::UpperBody)?.into()),
            Action::Playback => { studio.playing = !studio.playing; return Ok(None); }
            Action::Step => { studio.playing = false; studio.step = true; return Ok(None); }
            Action::TestBool(id) => {
                let value = studio.values.get(id).or_else(|| studio.definition.as_ref()?.parameters.iter()
                    .find(|p| &p.id == id).map(|p| &p.default));
                let next = !matches!(value, Some(Value::Bool(true)));
                studio.set_preview_value(id, Value::Bool(next));
                return Ok(None);
            }
            Action::TestFloat(id) => {
                studio.set_preview_value(id, Value::Float(number(&fields, &Field::TestValue(id.clone()))?));
                return Ok(None);
            }
            Action::TestTrigger(id) => { studio.trigger = Some(id.clone()); return Ok(None); }
        };
        focus.clear();
        Ok(Some(edit))
    })();
    match outcome {
        Ok(Some(edit)) => submit(&mut studio, &documents, edit),
        Err(error) => studio.notice = error,
        Ok(None) => {}
    }
}

pub(in super::super) fn picks(
    mut studio: ResMut<Studio>,
    documents: Res<DocumentState>,
    manager: Option<ResMut<FileManagerState>>,
    mut clips: MessageReader<PickControllerClip>,
    mut models: Option<ResMut<Messages<PickedSceneGlb>>>,
    mut cursor: Local<bevy::ecs::message::MessageCursor<PickedSceneGlb>>,
) {
    let active = active(&documents);
    let Some(mut manager) = manager else { return; };
    let valid_clip = studio.clip_target.as_ref().filter(|(_, target)| {
        active.as_ref().is_some_and(|key| key.path == target.path && key.generation == target.generation)
            && studio.visual_revision == target.tab
    });
    manager.close_stale_animation_picker(|target| !is_path(&target.path)
        || valid_clip.is_some_and(|(_, current)| target == current));
    if let Some(clip) = clips.read().last()
        && let Some((id, target)) = valid_clip.filter(|(_, target)| *target == clip.target)
    {
        manager.finish_animation_picker(target);
        let id = id.clone();
        let layer = studio.layer;
        studio.clip_target = None;
        if let Some(name) = &clip.name {
            submit(&mut studio, &documents, edit::Edit::Clip(layer, id,
                Some(feathrise_scene::character_animation::ClipRef { path: clip.path.clone(), name: name.clone() })));
        } else {
            studio.notice = "所选片段无名称或名称重复，请在 GLB 动画编辑器命名后重选".into();
        }
    }
    if let Some((key, window)) = studio.model_picker.as_ref() {
        let (window, stale) = (*window, active.as_ref() != Some(key));
        if stale || !manager.glb_picker_open(window) {
            manager.close_glb_picker(window);
            studio.model_picker = None;
        } else if let Some(message) = models.as_deref_mut().and_then(|messages| cursor.read(messages)
            .find(|message| message.window == window))
        {
            manager.close_glb_picker(window);
            studio.model_picker = None;
            submit(&mut studio, &documents, edit::Edit::PreviewModel(message.path.clone()));
        }
    } else if let Some(messages) = models.as_deref_mut() {
        cursor.read(messages).for_each(drop);
    }
}
