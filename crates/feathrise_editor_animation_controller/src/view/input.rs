//! 选中状态只查看规则，行内播放按钮才请求共享播放器；弹框确定才生成文档修订。

use super::{super::*, *};
use feathrise_editor_file_manager_model::{
    messages::{OpenAnimationPicker, PickedSceneGlb}, resources::FileManagerState, types::ProjectMotionTarget,
};
use bevy::{input::mouse::AccumulatedMouseScroll, input_focus::InputFocus, text::EditableText};
use feathrise_editor_ui::EditorButtonClick;
use feathrise_character::character_animation::{ClipRef, ConditionTest, ControllerStatus, Mask, StateGroup, GroupMember, GroupMask, GroupBlend};

pub(crate) fn new_id(prefix: &str) -> String {
    format!("{prefix}-{}", bevy::asset::uuid::Uuid::new_v4().simple())
}

type Fields<'a> = std::collections::HashMap<&'a Field, &'a EditableText>;

fn field(fields: &Fields, key: &Field) -> Result<String, String> {
    let input = fields.get(key).ok_or("输入字段已失效")?;
    if input.is_composing() || !input.pending_edits.is_empty() || input.pending_paste.is_some() {
        return Err("请先确认输入内容".into());
    }
    Ok(input.value().to_string().trim().to_owned())
}

fn number(fields: &Fields, key: &Field) -> Result<f32, String> {
    let value = field(fields, key)?.parse::<f32>().map_err(|_| "请输入有效数字")?;
    value.is_finite().then_some(value).ok_or_else(|| "请输入有限数字".into())
}

pub(super) fn capture(studio: &mut Studio, fields: &Query<(&Field, &EditableText)>) -> Result<(), String> {
    // 多方向走跑会在一个弹框中产生许多采样字段，每次操作只索引一次，避免逐框重扫。
    let fields = &fields.iter().collect::<Fields>();
    match studio.dialog.as_mut() {
        Some(Dialog::Group(draft)) => {
            // 确认已有规则应保留旧名称的首尾空格，也不能让旧参数 ID 改指另一个同名参数。
            let retained = |key: Field, old: &str| -> Result<String, String> {
                let typed = field(fields, &key)?;
                Ok(if typed == old.trim() { old.to_owned() } else { typed })
            };
            if let Some(graph) = draft.graph.active() {
                let name = retained(Field::GraphName, &graph.name)?;
                let factor = draft.graph.selected_node()
                    .filter(|node| matches!(node.op, feathrise_character::character_animation::BlendOp::Mix { .. }))
                    .map(|_| number(fields, &Field::GraphFactor)).transpose()?;
                draft.graph.capture(name, factor)?;
            }
            draft.name = retained(Field::Name, &draft.name)?;
            draft.upper_body_root = retained(Field::UpperBodyRoot, &draft.upper_body_root)?;
            if draft.mode != BlendMode::Fixed {
                draft.parameter = retained(Field::AxisParameter, &draft.parameter)?;
                draft.sync_group = retained(Field::SyncGroup, &draft.sync_group)?;
            }
            if draft.mode == BlendMode::Directional {
                draft.direction_parameter = retained(Field::DirectionParameter, &draft.direction_parameter)?;
            }
            for (index, member) in draft.members.iter_mut().enumerate() {
                if draft.mode == BlendMode::Fixed {
                    member.weight = field(fields, &Field::MemberWeight(index))?;
                } else {
                    member.threshold = field(fields, &Field::AxisThreshold(index))?;
                    member.left_foot = field(fields, &Field::LeftFoot(index))?;
                    member.right_foot = field(fields, &Field::RightFoot(index))?;
                    if draft.mode == BlendMode::Directional { member.degrees = field(fields, &Field::AxisDegrees(index))?; }
                }
                if matches!(member.member.mask, GroupMask::Custom { .. }) {
                    member.bones = retained(Field::MemberBones(index), &member.bones)?;
                }
            }
        }
        Some(Dialog::State(draft)) => {
            draft.name = field(fields, &Field::Name)?;
            draft.action_weight = field(fields, &Field::ActionWeight)?;
            draft.upper_body_root = field(fields, &Field::UpperBodyRoot)?;
        }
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

fn state_draft(kind: LayerKind, upper_body_root: String) -> StateDraft {
    StateDraft { kind, id: new_id("state"), existing: false, name: String::new(),
        clip: None, looping: true, initial: false, mask: Mask::FullBody, action_weight: "100".into(), upper_body_root }
}

fn member_draft(member: GroupMember, threshold: f32, degrees: f32,
    markers: Option<&feathrise_character::character_animation::FootMarkers>) -> GroupMemberDraft {
    let bones = match &member.mask { GroupMask::Custom { bones, .. } => bones.join("; "), _ => String::new() };
    GroupMemberDraft { weight: (member.weight * 100.).to_string(), threshold: threshold.to_string(), degrees: degrees.to_string(),
        left_foot: markers.map(|m| m.left.to_string()).unwrap_or_default(),
        right_foot: markers.map(|m| m.right.to_string()).unwrap_or_default(), bones, member }
}

fn group_draft(studio: &Studio, group: Option<&StateGroup>, additions: Vec<GroupMember>) -> Result<GroupDraft, String> {
    let doc = studio.definition.as_ref().ok_or("文档尚未载入")?;
    let axis = group.and_then(|group| group.blend_space.as_ref());
    let direction = axis.and_then(|space| space.direction.as_ref());
    let sync = axis.and_then(|space| space.sync.as_ref());
    // 避免为两轴建议同一参数，也不覆盖旧文档里已用作开关的 ID。
    let ids: HashSet<_> = doc.parameters.iter().map(|p| p.id.as_str()).collect();
    let suggest = |base: &str, other: &str| {
        let mut id = base.to_owned();
        let mut suffix = 2;
        while ids.contains(id.as_str()) || id == other { id = format!("{base}_{suffix}"); suffix += 1; }
        id
    };
    let parameter = axis.map(|space| space.parameter.clone()).or_else(|| doc.parameters.iter()
        .find(|p| matches!(p.default, Value::Float(_))).map(|p| p.id.clone())).unwrap_or_else(|| suggest("speed", ""));
    let direction_parameter = direction.map(|axis| axis.parameter.clone()).or_else(|| doc.parameters.iter()
        .find(|p| p.id == "direction" && p.id != parameter && matches!(p.default, Value::Float(_))).map(|p| p.id.clone()))
        .unwrap_or_else(|| suggest("direction", &parameter));
    let kind = group.map_or(studio.layer, |group| group.layer);
    let mut members = group.map_or_else(Vec::new, |group| group.members.clone());
    for member in &additions {
        if !members.iter().any(|existing| existing.layer == member.layer && existing.state == member.state) { members.push(member.clone()); }
    }
    // 追加到已有规则时保留原顺序与阈值，从原成员数开始给新成员分配尚未使用的值。
    let thresholds = axis.map_or(&[][..], |space| space.thresholds.as_slice());
    let used: HashSet<_> = thresholds.iter().map(|t| t.to_bits()).collect();
    let fresh = std::iter::successors(Some(thresholds.len() as f32), |t| Some((t + 1.).max(t.next_up())))
        .filter(|t| !used.contains(&t.to_bits()));
    Ok(GroupDraft { kind, id: group.map_or_else(|| new_id("group"), |group| group.id.clone()), existing: group.is_some(),
        graph: crate::graph::GraphDraft::new(doc, group),
        name: group.map_or_else(String::new, |group| group.name.clone()),
        upper_body_root: doc.upper_body_root.clone().unwrap_or_default(),
        mode: if direction.is_some() { BlendMode::Directional } else if axis.is_some() { BlendMode::Linear } else { BlendMode::Fixed },
        parameter, direction_parameter, sync_group: sync.map(|s| s.group.clone()).unwrap_or_default(),
        members: members.into_iter().zip(thresholds.iter().copied().chain(fresh)).enumerate()
            .map(|(i, (member, threshold))| member_draft(member, threshold,
                direction.and_then(|axis| axis.degrees.get(i)).copied().unwrap_or_default(),
                sync.and_then(|s| s.markers.get(i)).and_then(Option::as_ref))).collect(), additions })
}

fn new_mix(studio: &Studio) -> Result<GroupDraft, String> {
    let doc = studio.definition.as_ref().ok_or("文档尚未载入")?;
    let members = studio.selected_states.iter().filter_map(|(kind, id)| doc.state(*kind, id).map(|state| GroupMember {
        layer: *kind, state: id.clone(), mask: match state.mask.with_weight(100) {
            Mask::UpperBody => GroupMask::UpperBody, Mask::LowerBody => GroupMask::LowerBody, _ => GroupMask::FullBody },
        weight: f32::from(state.mask.weight()) / 100., blend: GroupBlend::Blend, looping: state.looping,
    })).collect::<Vec<_>>();
    if members.is_empty() { return Err("请先在状态列表多选需要混合的状态".into()); }
    group_draft(studio, None, members)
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

pub(super) fn accepts_input(editor: &DocumentContext, documents: &DocumentState,
    manager: Option<&FileManagerState>, settings: Option<&feathrise_editor_scene_model::workbench::SceneEditorSettingsState>) -> bool {
    editor.open && !editor.close_requested && !editor.new_scene_dialog_open && owns_active_document(documents)
        && !settings.is_some_and(|s| s.open) && !manager.is_some_and(FileManagerState::owns_mouse)
}

pub(in super::super) fn preview_controls(
    mut studio: ResMut<Studio>,
    documents: Res<DocumentState>,
    editor: Res<DocumentContext>,
    manager: Option<Res<FileManagerState>>,
    settings: Option<Res<feathrise_editor_scene_model::workbench::SceneEditorSettingsState>>,
    keys: Res<ButtonInput<KeyCode>>,
    scroll: Res<AccumulatedMouseScroll>,
    fields: Query<(&Field, &EditableText)>,
    mut focus: ResMut<InputFocus>,
    mut lists: Query<(&RelativeCursorPosition, &mut ScrollPosition, Option<&DialogBody>), With<ListScroll>>,
) {
    if !accepts_input(&editor, &documents, manager.as_deref(), settings.as_deref()) { return; }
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
    editor: Res<DocumentContext>,
    mut focus: ResMut<InputFocus>,
    actions: Query<(&Action, &EditorButtonClick), Changed<EditorButtonClick>>,
    fields: Query<(&Field, &EditableText)>,
    mut manager: Option<ResMut<FileManagerState>>,
    settings: Option<Res<feathrise_editor_scene_model::workbench::SceneEditorSettingsState>>,
    mut open: Option<ResMut<Messages<OpenAnimationPicker>>>,
    request: Res<Playback>,
    assets: Res<Assets<ControllerAsset>>,
    statuses: Query<&ControllerStatus>,
    keys: Res<ButtonInput<KeyCode>>,
) {
    if !accepts_input(&editor, &documents, manager.as_deref(), settings.as_deref()) || studio.clip_target.is_some() { return; }
    let Some((action, _)) = actions.iter().find(|(_, click)| click.is_clicked()) else { return; };
    let Some(key) = active(&documents).filter(|key| studio.key.as_ref() == Some(key)) else { return; };
    let in_dialog = matches!(action, Action::Confirm | Action::Cancel | Action::ToggleLoop | Action::ToggleInitial
        | Action::Clip | Action::ClearClip | Action::TargetChoice(_) | Action::StateMask(_)
        | Action::AddCondition | Action::RemoveCondition(_) | Action::ChooseCondition(_)
        | Action::ConditionState(..) | Action::ConditionTest(_) | Action::Blend(_) | Action::AfterEnd
        | Action::InputActivity(..) | Action::InputBool(_) | Action::InputFloat(_) | Action::InputTrigger(_));
    let in_dialog = in_dialog || matches!(action, Action::Graph(_) | Action::GroupDestination(_) | Action::MemberMask(..) | Action::MemberBlend(..)
        | Action::BlendSpace(_) | Action::DirectionalBlend | Action::AxisParameter(_) | Action::DirectionParameter(_)
        | Action::MemberLoop(_) | Action::MemberDescendants(_) | Action::MemberInvert(_) | Action::RemoveMember(_));
    if studio.dialog.is_some() != in_dialog { return; }
    if studio.job.is_some() && !matches!(action, Action::State(..) | Action::Edge(..) | Action::Playback
        | Action::LayerPlayback(..) | Action::CancelRequest | Action::RuleKind(_) | Action::TransitionFilter(_) | Action::MixFilter(_)) {
        studio.notice = "请等待当前状态机操作完成".into();
        return;
    }
    let outcome = (|| -> Result<(), String> {
        use edit::Edit as E;
        if in_dialog && !matches!(action, Action::Cancel) { capture(&mut studio, &fields)?; }
        match action {
            Action::State(kind, id) | Action::LayerPlayback(kind, id) => {
                let definition = studio.definition.clone().ok_or("状态已不存在")?;
                definition.state(*kind, id).ok_or("状态已不存在")?;
                if matches!(action, Action::State(..)) {
                    // 多选只属于作者选择；即使当前正在播放，也不能改变任何播放请求。
                    let multi = keys.pressed(KeyCode::ControlLeft) || keys.pressed(KeyCode::ControlRight);
                    let range = keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight);
                    if definition.state(*kind, id).is_some() && (multi || range) {
                        let item = (*kind, id.clone());
                        if range {
                            let states: Vec<_> = definition.layers.iter().flat_map(|layer| layer.states.iter().map(move |state| (layer.kind, state.id.clone()))).collect();
                            if let Some(start) = studio.selection_anchor.as_ref().and_then(|anchor| states.iter().position(|state| state == anchor))
                                && let Some(end) = states.iter().position(|state| state == &item) {
                                if !multi { studio.selected_states.clear(); }
                                for state in &states[start.min(end)..=start.max(end)] {
                                    if !studio.selected_states.contains(state) { studio.selected_states.push(state.clone()); }
                                }
                            } else { studio.selected_states = vec![item.clone()]; studio.selection_anchor = Some(item.clone()); }
                        } else {
                            if let Some(index) = studio.selected_states.iter().position(|state| state == &item) { studio.selected_states.remove(index); }
                            else { studio.selected_states.push(item.clone()); }
                            studio.selection_anchor = Some(item);
                        }
                        studio.layer = *kind;
                        studio.source = Some(id.clone());
                        studio.filter_state = Some((*kind, id.clone()));
                        studio.selected = Some(Selection::State(id.clone()));
                        studio.redraw();
                        return Ok(());
                    }
                    studio.layer = *kind;
                    studio.select(Selection::State(id.clone()));
                    studio.notice.clear();
                    return Ok(());
                }
                let adopted = request.rig.and_then(|root| statuses.get(root).ok())
                    .and_then(|status| request.adopted_status(&studio, status, &assets));
                let current = adopted.and_then(|status| status.layers.iter().find(|layer| layer.kind == *kind && layer.state == *id));
                let overlay = adopted.is_some_and(|status| status.overlays.iter().any(|item| item.kind == *kind && item.state == *id));
                if studio.preview_started && studio.playing && (overlay || (current.is_some() && !studio.layer_stopped(*kind))) {
                    if overlay {
                        studio.overlays.retain(|item| item != &(*kind, id.clone()));
                    } else {
                        // 停止主体时把仍在播放的成员提升为主体；清掉原层的淡化，保留成员自己的时间。
                        studio.restart_revision = studio.restart_revision.wrapping_add(1);
                        for layer in [LayerKind::Base, LayerKind::Action] { studio.set_layer_stopped(layer, true); }
                        if !studio.overlays.is_empty() {
                            let (kind, id) = studio.overlays.remove(0);
                            studio.preview_layer = kind;
                            studio.set_rule_target(Some(&id));
                            studio.set_layer_stopped(kind, false);
                        } else { studio.set_playing(false); }
                    }
                    studio.playback_revision = studio.playback_revision.wrapping_add(1);
                    studio.redraw();
                    return Ok(());
                }
                let add = keys.pressed(KeyCode::ControlLeft) || keys.pressed(KeyCode::ControlRight);
                if add && studio.preview_started && studio.playing {
                    let item = (*kind, id.clone());
                    if !studio.overlays.contains(&item) { studio.overlays.push(item); }
                    studio.playback_revision = studio.playback_revision.wrapping_add(1);
                    studio.layer = *kind;
                    studio.select(Selection::State(id.clone()));
                    studio.redraw();
                    return Ok(());
                }
                studio.layer = *kind;
                studio.select(Selection::State(id.clone()));
                studio.play_members(*kind, id, Vec::new());
            }
            Action::PlayMembers => {
                let doc = studio.definition.clone().ok_or("文档尚未载入")?;
                let (index, _) = studio.selected_mix().filter(|(_, g)| studio.mix_visible(g) && doc.can_play_members(g))
                    .ok_or("请先选择混合空间或混合图")?;
                let rule = &doc.groups[index];
                if rule.members.iter().any(|m| !doc.target_has_clip(m.layer, &m.state)) {
                    return Err("请先为所有采样状态选择动画片段".into());
                }
                let (first, rest) = rule.members.split_first().ok_or("混合空间缺少成员")?;
                if rest.is_empty() && doc.blend_graph(rule).is_some() {
                    // 单成员没有叠加列表，直接请求规则 ID 才能保留图的局部遮罩和加法通道。
                    studio.play_members(rule.layer, &rule.id, Vec::new());
                } else {
                    studio.play_members(first.layer, &first.state, rest.iter().map(|m| (m.layer, m.state.clone())).collect());
                }
            }
            Action::Edge(kind, id) => {
                let from = studio.definition.as_ref().and_then(|def| def.layers.iter().find(|layer| layer.kind == *kind))
                    .and_then(|layer| layer.transitions.iter().find(|edge| edge.id == *id)).ok_or("规则已不存在")?.from.clone();
                studio.layer = *kind;
                studio.source = Some(from);
                studio.select(Selection::Edge(id.clone()));
            }
            Action::RuleKind(kind) => { studio.rule_kind = *kind; studio.redraw(); }
            Action::TransitionFilter(filter) => { studio.transition_filter = *filter; studio.redraw(); }
            Action::MixFilter(filter) => { studio.mix_filter = *filter; studio.redraw(); }
            Action::Mix(kind, id) => {
                studio.rule_kind = RuleKind::Mixing;
                studio.select(Selection::Mix(*kind, id.clone()));
            }
            Action::MoveMix(up) => {
                let (_, rule) = studio.selected_mix().ok_or("请先选择混合规则")?;
                let edit = E::MoveGroup(rule.layer, rule.id.clone(), *up);
                start(&mut studio, &documents, Some(edit))?;
            }
            Action::NewState => {
                let kind = studio.definition.as_ref().and_then(|def| def.layers.iter()
                    .find(|layer| layer.kind == studio.filter_state.as_ref().map_or(studio.layer, |(kind, _)| *kind)).or_else(|| def.layers.first()))
                    .map_or(LayerKind::Base, |layer| layer.kind);
                let root = studio.definition.as_ref().and_then(|doc| doc.upper_body_root.clone()).unwrap_or_default();
                show(&mut studio, &key, Dialog::State(state_draft(kind, root)), &mut focus);
            }
            Action::EditState => {
                // 查看任意来源的规则后，状态管理仍作用于左侧当前状态，不能误编辑规则的来源。
                let (kind, state) = studio.author_state().ok_or("请先选择状态")?;
                let action_weight = state.mask.weight();
                let draft = StateDraft { kind, id: state.id.clone(), existing: true,
                    name: state.name.clone(), clip: state.clip.clone(), looping: state.looping,
                    initial: studio.definition.as_ref().is_some_and(|doc| doc.layers.iter().any(|layer| layer.kind == kind && layer.initial == state.id)), mask: state.mask,
                    action_weight: action_weight.to_string(),
                    upper_body_root: studio.definition.as_ref().and_then(|doc| doc.upper_body_root.clone()).unwrap_or_default() };
                show(&mut studio, &key, Dialog::State(draft), &mut focus);
            }
            Action::DeleteState => {
                let (kind, state) = studio.author_state().ok_or("请先选择状态")?;
                let id = state.id.clone();
                start(&mut studio, &documents, Some(E::RemoveState(kind, id)))?;
            }
            Action::AddToGroup => {
                let draft = new_mix(&studio)?;
                studio.rule_kind = RuleKind::Mixing;
                show(&mut studio, &key, Dialog::Group(draft), &mut focus);
            }
            Action::Graph(command) => {
                if studio.dialog_key.as_ref() != Some(&key) { return Err("文档已变更，请重新打开弹框".into()); }
                let Some(Dialog::Group(draft)) = studio.dialog.as_mut() else { return Err("混合规则弹框已关闭".into()); };
                draft.graph_action(command)?;
                studio.notice.clear();
                focus.clear();
            }
            Action::GroupDestination(target) => {
                let Some(Dialog::Group(draft)) = &studio.dialog else { return Ok(()); };
                // 重复选择当前目标不应重载磁盘值，保留刚刚录入的阈值和移除的成员。
                let group = if let Some((kind, id)) = target {
                    if draft.existing && draft.kind == *kind && draft.id == *id { return Ok(()); }
                    Some(studio.definition.as_ref().and_then(|doc| doc.group(*kind, id)).ok_or("混合规则已不存在")?)
                } else if draft.existing { None } else { return Ok(()); };
                if draft.graph.changed() {
                    return Err("当前混合图有未确认的修改，请先确定或取消再切换规则".into());
                }
                let additions = draft.additions.clone();
                studio.dialog = Some(Dialog::Group(group_draft(&studio, group, additions)?));
                studio.redraw();
            }
            Action::NewRule | Action::EditRule => {
                if studio.rule_kind == RuleKind::Mixing {
                    let draft = if matches!(action, Action::EditRule) {
                        let (_, rule) = studio.selected_mix().ok_or("请先选择混合规则")?;
                        group_draft(&studio, Some(rule), Vec::new())?
                    } else { new_mix(&studio)? };
                    show(&mut studio, &key, Dialog::Group(draft), &mut focus);
                    return Ok(());
                }
                let draft = if matches!(action, Action::EditRule) {
                    let Some(Selection::Edge(id)) = studio.selected.as_ref() else { return Err("请先选择规则".into()); };
                    let edge = studio.layer().and_then(|layer| layer.transitions.iter().find(|edge| &edge.id == id)).ok_or("规则已不存在")?;
                    RuleDraft { kind: studio.layer, id: edge.id.clone(), existing: true, from: edge.from.clone(),
                        conditions: edge.conditions.clone(), blend: edge.blend_seconds > 0., seconds: edge.blend_seconds.to_string(),
                        exit_on_finish: edge.exit_on_finish, choosing_condition: None }
                } else {
                    let (kind, state) = studio.author_state().ok_or("请先选择源状态")?;
                    RuleDraft { kind, id: new_id("rule"), existing: false, from: state.id.clone(),
                        conditions: Vec::new(), blend: false, seconds: "0.15".into(), exit_on_finish: false, choosing_condition: None }
                };
                show(&mut studio, &key, Dialog::Rule(draft), &mut focus);
            }
            Action::DeleteRule => {
                if studio.rule_kind == RuleKind::Mixing {
                    let (_, rule) = studio.selected_mix().ok_or("请先选择混合规则")?;
                    let edit = E::RemoveGroup(rule.layer, rule.id.clone());
                    start(&mut studio, &documents, Some(edit))?;
                    return Ok(());
                }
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
                draft.targets = vec![id.clone()];
                studio.redraw();
            }
            Action::Cancel => cancel_dialog(&mut studio, &mut focus),
            Action::Confirm => {
                if studio.dialog_key.as_ref() != Some(&key) { return Err("文档已变更，请重新打开弹框".into()); }
                match studio.dialog.clone().ok_or("弹框已关闭")? {
                    Dialog::Group(mut draft) => {
                        for member in &mut draft.members {
                            if draft.mode != BlendMode::Fixed {
                                // 采样空间只改变混合方式，旧权重在切回固定规则时仍有意义。
                                if member.member.blend == GroupBlend::Add {
                                    member.member.blend = GroupBlend::Blend;
                                    member.member.weight = 1.;
                                }
                            } else if member.weight != (member.member.weight * 100.).to_string() {
                                member.member.weight = member.weight.parse::<f32>().map_err(|_| "请输入有效的成员权重")? / 100.;
                            }
                            // 未改动的权重不做百分比往返，旧骨名中的分号也不能被布局操作拆开。
                            if let GroupMask::Custom { bones, .. } = &mut member.member.mask
                                && member.bones != bones.join("; ") {
                                *bones = member.bones.split([';', '；', '\n']).map(str::trim).filter(|bone| !bone.is_empty()).map(str::to_owned).collect();
                            }
                        }
                        let selected = Some((draft.kind, Selection::Mix(draft.kind, draft.id.clone())));
                        confirm_edit(&mut studio, &documents, E::Group(draft), selected)?;
                    }
                    Dialog::State(mut draft) => {
                        if draft.name.trim().is_empty() { return Err("请输入状态名称".into()); }
                        let action_percent = draft.action_weight.parse::<u8>().ok().filter(|value| *value <= 100)
                            .ok_or("动作权重必须是 0 到 100 的整数百分比")?;
                        draft.mask = draft.mask.with_weight(action_percent);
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
            Action::StateMask(mask) => {
                if let Some(Dialog::State(draft)) = studio.dialog.as_mut() {
                    draft.mask = *mask;
                }
                studio.redraw();
            }
            Action::ToggleLoop => {
                if let Some(Dialog::State(draft)) = studio.dialog.as_mut() { draft.looping = !draft.looping; }
                studio.redraw();
            }
            Action::ToggleInitial => {
                if let Some(Dialog::State(draft)) = studio.dialog.as_mut() { draft.initial = !draft.initial; }
                studio.redraw();
            }
            Action::BlendSpace(_) | Action::DirectionalBlend => {
                if let Some(Dialog::Group(draft)) = studio.dialog.as_mut() {
                    draft.mode = match action {
                        Action::BlendSpace(false) => BlendMode::Fixed,
                        Action::BlendSpace(true) => BlendMode::Linear,
                        _ => BlendMode::Directional,
                    };
                }
                studio.redraw();
            }
            Action::AxisParameter(id) | Action::DirectionParameter(id) => {
                if let Some(Dialog::Group(draft)) = studio.dialog.as_mut() {
                    if matches!(action, Action::AxisParameter(_)) { draft.parameter.clone_from(id); }
                    else { draft.direction_parameter.clone_from(id); }
                }
                studio.redraw();
            }
            Action::MemberMask(index, mask) => {
                if let Some(Dialog::Group(draft)) = studio.dialog.as_mut() && let Some(member) = draft.members.get_mut(*index) {
                    member.member.mask = mask.clone();
                }
                studio.redraw();
            }
            Action::MemberBlend(index, blend) => {
                if let Some(Dialog::Group(draft)) = studio.dialog.as_mut() && let Some(member) = draft.members.get_mut(*index) { member.member.blend = *blend; }
                studio.redraw();
            }
            Action::MemberLoop(index) | Action::MemberDescendants(index) | Action::MemberInvert(index) | Action::RemoveMember(index) => {
                if let Some(Dialog::Group(draft)) = studio.dialog.as_mut() && *index < draft.members.len() {
                    let member = &mut draft.members[*index].member;
                    match action {
                        Action::MemberLoop(_) => member.looping = !member.looping,
                        Action::MemberDescendants(_) => if let GroupMask::Custom { descendants, .. } = &mut member.mask { *descendants = !*descendants; },
                        Action::MemberInvert(_) => if let GroupMask::Custom { invert, .. } = &mut member.mask { *invert = !*invert; },
                        Action::RemoveMember(_) => { draft.members.remove(*index); },
                        _ => {}
                    }
                }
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
                // 取消后在同一文档修订重开选择器也要换票，旧回执不能改派给另一份状态草稿。
                let target = ProjectMotionTarget { path: key.path.clone(), generation: key.generation,
                    tab: studio.visual_revision, asset_root: documents.root.clone() };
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
            Action::Playback => {
                let playing = !studio.playing;
                if playing {
                    // 全局按钮也只启动上次目标；首次使用才采用一个显式入口。
                    if studio.preview_target().is_none() {
                        let (kind, id) = studio.definition.as_ref().and_then(|definition| definition.layers.iter()
                            .find(|layer| layer.states.iter().any(|state| state.id == layer.initial)).map(|layer| (layer.kind, layer.initial.clone())))
                            .ok_or("请先点击一个目标的播放按钮")?;
                        studio.preview_layer = kind;
                        studio.set_rule_target(Some(&id));
                    }
                    let target = studio.preview_layer;
                    studio.set_layer_stopped(target, false);
                    studio.set_layer_stopped(if target == LayerKind::Action { LayerKind::Base } else { LayerKind::Action }, true);
                    studio.preview_started = true;
                } else {
                    studio.playback_revision = studio.playback_revision.wrapping_add(1);
                    for kind in [LayerKind::Base, LayerKind::Action] { studio.set_layer_stopped(kind, true); }
                }
                studio.set_playing(playing);
            }
            Action::Step => { studio.preview_started = true; studio.set_playing(false); studio.step = true; studio.redraw(); }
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
    let Some(mut manager) = manager else { return; };
    // 没有待选目标时只需关闭遗留窗口，避免每帧为选择器复制当前文档路径。
    let current = (studio.clip_target.is_some() || studio.model_picker.is_some())
        .then(|| active(&documents)).flatten().filter(|key| Some(key) == studio.key.as_ref()
            && !documents.file_change_pending(&key.path) && !documents.is_loading(&key.path));
    let valid_clip = studio.clip_target.clone().filter(|(id, target)| {
        current.is_some() && current == studio.dialog_key && target.asset_root == documents.root
            && (!studio.clip_picker_seen || manager.windows.iter().any(|window| {
                window.animation_picker().is_some_and(|picker| picker.target == *target)
            }))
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
