//! 在生成并保存过动作的人形上实点集合面板。复用手动关节、顶栏历史与重开后的逐段播放验收。
use super::*;
use crate::{standalone::validation_fixture::key_state, ui::file_manager_validation::{pointer_click, pointer_drag}};
use bevy::{input::keyboard::Key, input_focus::InputFocus, text::{EditableText, TextEdit}};
use feathrise_editor_animation_model::data::AnimationDocument;
use feathrise_editor_glb_model::rigging::types::{COLLECTION_COLORS, CollectionAction as Action, ManualText};

// 原生人形夹具的 skin 槽。面板按槽切换，集合和动画通道按 GLB 节点号引用，不能混用。
const ARM: usize = 9;
const THIGH: usize = 60;
const NAMES: [&str; 4] = ["躯干", "身体", "武器", "衣摆"];

#[derive(Clone, Copy, Debug)]
pub(super) enum Step {
    Open, FocusName(usize), Type(usize, Entity), Submit(usize, Entity),
    Shift, NextJoint, Release, AddBody, Remove, Restore, Change, Select, Tint, Picture, PickArm, AddArm, Lock,
    Rest, PickHip, AimLocked, DragLocked(DVec2, u8), Return, Deselect, Hide(DVec2), Hidden(DVec2),
    Miss(DVec2), CheckMiss, PreviousJoint, AddThigh, Delete, Undo, Redo, Recover, Body,
    Skirt, ShowSkirt, CheckSkirt, ClearSkirt, Back, Batch, Solo, Verify, Close,
}

fn dot(world: &mut World, slot: usize) -> Option<(DVec2, Color)> {
    world.query::<(&RigLandmarkDot, &Node, &ComputedNode, &UiGlobalTransform, &BackgroundColor)>()
        .iter(world).find_map(|(dot, node, size, position, color)| {
            (dot.0 == slot && node.display != Display::None && size.size().min_element() > 1.)
                .then_some((position.translation.as_dvec2(), color.0))
        })
}

/// 窗口内只从实际会话取证。外层另读 GLB，避免把内存状态当作落盘结果。
pub(super) fn evidence(doc: &AnimationDocument) -> Result<Value, String> {
    let joints = doc.skin_preview_topology();
    let groups = doc.bone_collections();
    if joints.len() != 65 || groups.len() != 3 || doc.bone_solo() != Some(0)
        || groups[0].nodes.as_ref() != [joints[0].node, joints[1].node] || groups[0].color != COLLECTION_COLORS[1]
        || groups[1].nodes.as_ref() != [joints[ARM].node] || groups[2].nodes.as_ref() != [joints[THIGH].node]
        || groups.iter().enumerate().any(|(i, g)| g.name != NAMES[i + 1] || g.visible != (i != 1) || g.locked != (i == 1))
        || joints.iter().enumerate().any(|(i, j)| doc.bone_visible(j.node) != (i < 2) || doc.bone_locked(j.node) != (i == ARM))
    {
        return Err("身体、武器或衣摆集合的成员、颜色、锁定或单显范围不符".into());
    }
    Ok(json!({"groups":groups, "solo":doc.bone_solo()}))
}

pub(super) fn advance(world: &mut World, run: &mut Run, window: Entity, step: Step)
    -> Result<Option<Phase>, String> {
    use Step::*;
    capture_waiting(world, run, "collections-wait.png");
    let Some((doc, tool)) = structure::manual_document(world) else { return Ok(None); };
    let joints = doc.skin_preview_topology();
    if joints.len() != 65 { return Err("集合操作增删了原骨骼".into()); }
    let [hip, spine, arm, thigh] = [0, 1, ARM, THIGH].map(|i| joints[i].node);
    let groups = doc.bone_collections();
    let (slot, group, panel) = (tool.slot, tool.collection, tool.collections_open);
    let active_dot = tool.selected();
    let body_selected = tool.selected_nodes() == [hip, spine];
    let current = groups.get(group);
    let members = current.map(|g| g.nodes.as_ref()).unwrap_or_default();
    let manual = |world: &mut World, run: &mut Run, a| click(world, run, window, RigAction::Manual(a));
    let action = |world: &mut World, run: &mut Run, a| click_matching(world, run, window, |b: &Action| *b == a);
    let history = |world: &mut World, run: &mut Run, a| click_matching(world, run, window, |b: &SceneEditorActionButton| b.0 == a);
    let pick = |world: &mut World, run: &mut Run, slot| dot(world, slot)
        .is_some_and(|(p, _)| pointer_click(world, &mut run.pointer, window, p, MouseButton::Left));
    let next = match step {
        Open if manual(world, run, ManualAction::Collections) => if run.reopen { Batch } else { FocusName(0) },
        // 第二次填名是把“躯干”改成“身体”，只有其他三次提交才会增加组数。
        FocusName(i) if panel && groups.len() == [0, 1, 1, 2][i] && (i != 1 || groups[0].name == NAMES[0]) => {
            let Some(id) = visible_button::<ManualText, ()>(world, |field| *field == ManualText::Collection) else { return Ok(None); };
            let Some(at) = world.get::<UiGlobalTransform>(id).map(|layout| layout.translation.as_dvec2()) else { return Ok(None); };
            if !pointer_click(world, &mut run.pointer, window, at, MouseButton::Left) { return Ok(None); }
            Type(i, id)
        }
        Type(i, id) if world.resource::<InputFocus>().get() == Some(id) => {
            let mut field = world.get_mut::<EditableText>(id).ok_or("集合名称框已失效")?;
            field.queue_edit(TextEdit::SelectAll);
            field.queue_edit(TextEdit::Insert(NAMES[i].into()));
            Submit(i, id)
        }
        Submit(i, id) if world.get::<EditableText>(id).is_some_and(|f| f.value() == NAMES[i])
            && action(world, run, if i == 1 { Action::Rename } else { Action::Create }) =>
            [FocusName(1), Shift, AddArm, AddThigh][i],
        Shift if slot == 0 && current.is_some_and(|g| g.name == NAMES[1]) && members.is_empty() => {
            key_state(world, window, KeyCode::ShiftLeft, Key::Shift, ButtonState::Pressed);
            NextJoint
        }
        NextJoint if manual(world, run, ManualAction::Next) => Release,
        Release if slot == 1 && body_selected => {
            key_state(world, window, KeyCode::ShiftLeft, Key::Shift, ButtonState::Released);
            AddBody
        }
        AddBody if action(world, run, Action::Add) => Remove,
        Remove if members == [hip, spine] && action(world, run, Action::Remove) => Restore,
        Restore if members.is_empty() && action(world, run, Action::Add) => Change,
        Change if members == [hip, spine] && manual(world, run, ManualAction::Next) => Select,
        Select if slot == 2 && !body_selected && action(world, run, Action::Select) => Tint,
        Tint if body_selected && action(world, run, Action::Color(1)) => Picture,
        Picture if doc.bone_color(hip) == Some(COLLECTION_COLORS[1]) => {
            let [r, g, b] = COLLECTION_COLORS[1];
            if ![0, 1].iter().all(|&i| dot(world, i).is_some_and(|(_, c)| c == Color::srgb_u8(r, g, b)))
                || !capture(world, run, "collections-color.png", None)? { return Ok(None); }
            PickArm
        }
        PickArm if pick(world, run, ARM) => FocusName(2),
        AddArm if slot == ARM && group == 1 && members.is_empty() && action(world, run, Action::Add) => Lock,
        Lock if members == [arm] && action(world, run, Action::Locked) => Rest,
        // 集合页本身只选不拖。切回静置页并先换选，才能证明拖锁定点能选中、不能移动。
        Rest if doc.bone_locked(arm) && manual(world, run, ManualAction::RestPanel) => PickHip,
        PickHip if !panel && pick(world, run, 0) => AimLocked,
        AimLocked if slot == 0 => {
            let Some((at, _)) = dot(world, ARM) else { return Ok(None); };
            DragLocked(at, 0)
        }
        DragLocked(at, mut frame) => {
            if world.resource::<RiggingState>().drag.is_some() { return Err("锁定点仍开启了静置拖动".into()); }
            if pointer_drag(world, window, at, at + DVec2::new(24., 12.), &mut frame) { Return } else { DragLocked(at, frame) }
        }
        Return if slot == ARM && manual(world, run, ManualAction::Collections) => Deselect,
        Deselect if panel && group == 1 => {
            let Some((at, _)) = dot(world, ARM) else { return Ok(None); };
            if !pick(world, run, 0) { return Ok(None); }
            Hide(at)
        }
        Hide(at) if slot == 0 && action(world, run, Action::Visible) => Hidden(at),
        Hidden(at) if !doc.bone_visible(arm) && doc.bone_visible(hip) && dot(world, ARM).is_none()
            && capture(world, run, "collections-hidden.png", None)? => Miss(at),
        // 仍点击刚才命中的同一个屏幕点，检查隐藏动作同时撤出了可见标记和拾取。
        Miss(at) if pointer_click(world, &mut run.pointer, window, at, MouseButton::Left) => CheckMiss,
        CheckMiss if slot == 0 && manual(world, run, ManualAction::Previous) => PreviousJoint,
        PreviousJoint if slot == THIGH => FocusName(3),
        PreviousJoint if slot > THIGH && manual(world, run, ManualAction::Previous) => PreviousJoint,
        AddThigh if group == 2 && members.is_empty() && action(world, run, Action::Add) => Delete,
        Delete if members == [thigh] && action(world, run, Action::Delete) => Undo,
        Undo if groups.len() == 2 && history(world, run, EditorAction::Undo) => Redo,
        Redo if groups.len() == 3 && groups[2].nodes.as_ref() == [thigh] && history(world, run, EditorAction::Redo) => Recover,
        Recover if groups.len() == 2 && history(world, run, EditorAction::Undo) => Body,
        Body if groups.len() == 3 && group != 0 && action(world, run, Action::Previous) => Body,
        Body if groups.len() == 3 && group == 0 && action(world, run, Action::Select) => Skirt,
        // 先选第一页的身体，再单显末页的衣摆。单显需跟随成员翻页，不能只改显示标志后留下空视口。
        Skirt if body_selected && slot == 0 && action(world, run, Action::Previous) => ShowSkirt,
        ShowSkirt if group == 2 && slot == 0 && members == [thigh] && action(world, run, Action::Solo) => CheckSkirt,
        CheckSkirt if doc.bone_solo() == Some(2) && slot == THIGH && doc.bone_visible(thigh) && !doc.bone_visible(hip)
            && dot(world, active_dot).is_some() && dot(world, 0).is_none()
            && capture(world, run, "collections-skirt.png", None)? => ClearSkirt,
        ClearSkirt if action(world, run, Action::Solo) => Back,
        Back if doc.bone_solo().is_none() && doc.bone_visible(hip) && !doc.bone_visible(arm)
            && action(world, run, Action::Next) => Batch,
        Batch if panel && group == 0 && action(world, run, Action::Select) => if run.reopen { Verify } else { Solo },
        Solo if body_selected && action(world, run, Action::Solo) => Verify,
        Verify if body_selected && doc.bone_solo() == Some(0)
            && dot(world, 0).is_some() && dot(world, 1).is_some() && dot(world, 2).is_none() =>
        {
            evidence(&doc)?;
            if !run.reopen { return Ok(Some(Phase::SaveJoint)); }
            if !capture(world, run, "collections-reopen.png", None)? { return Ok(None); }
            Close
        }
        Close if manual(world, run, ManualAction::Close) => return Ok(Some(Phase::Generate(humanoid::Step::Clip(0)))),
        _ => return Ok(None),
    };
    Ok(Some(Phase::Collections(next)))
}
