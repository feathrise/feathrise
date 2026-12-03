//! 通过原树行和右键菜单验收分支整理、多选、批量作者事务及整笔历史。

use super::{
    AuthoringBaseline, COMPANION, FAR, NESTED, PARENT, SceneEditorGltfBrowserList,
    branch_collapsed, click_control, key_state, mesh_point, pointer_context,
    request_screenshot, scene_row, screenshot_ready, window, window_event,
};
use crate::{
    authoring::{EditorAuthoringSession, EditorCommand},
    ui::{
        file_manager_validation::move_cursor,
        gltf_browser::{EditorGltfBrowserEntryKind, EditorGltfBrowserState},
        list_layout::SCENE_OBJECT_ROW_PITCH,
        scene_context_menu::{
            SceneMenuAction, visible_action_for_validation, visible_rename_controls_for_validation,
        },
    },
    viewport::multi_select::PlacementSelectionSet,
};
use bevy::{
    input::{
        ButtonState,
        keyboard::Key,
        mouse::{MouseScrollUnit, MouseWheel},
        touch::TouchPhase,
    },
    input_focus::InputFocus,
    prelude::*,
    text::EditableText,
    ui::RelativeCursorPosition,
    window::Ime,
};

pub(super) const SCREENSHOT: &str = "scene-tree-batch-menu.png";
const MEMBERS: [&str; 2] = [FAR, COMPANION];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::standalone::validation_fixture) enum Step {
    LocateFolder,
    Menu(SceneMenuAction, u8),
    CaptureMenu,
    MenuCaptured,
    Action(SceneMenuAction, u8),
    Released(SceneMenuAction, Entity),
    Branch(SceneMenuAction),
    ExpandedSibling,
    ReopenBranch(u8),
    ReopenedBranch,
    Pick(usize, u8),
    Picked(usize),
    Folder(u8),
    Changed(SceneMenuAction, u8),
    History { redo: bool, frame: u8 },
    HistoryApplied { redo: bool },
}

impl Step {
    pub(super) fn expects_edit(self) -> bool {
        matches!(
            self,
            Self::Released(_, _) | Self::Changed(_, _) | Self::History { frame: 2, .. } | Self::HistoryApplied { .. }
        )
    }
}

const PICKS: [(&str, Option<KeyCode>, usize); 5] = [
    (FAR, None, 1),
    (COMPANION, Some(KeyCode::ControlLeft), 2),
    (COMPANION, Some(KeyCode::ControlLeft), 1),
    // Ctrl 减选仍更新树锚点。明确重选首项，才能验证 Shift 跨过展开的子网格。
    (FAR, None, 1),
    (COMPANION, Some(KeyCode::ShiftLeft), 2),
];

pub(super) fn advance(
    world: &mut World,
    step: &mut Step,
    revision: &mut u64,
) -> Result<bool, String> {
    use SceneMenuAction::{
        BatchHide, BatchLock, BatchMoveFolder, BatchShow, BatchUnlock, CollapseDescendants, CollapseOtherBranches,
        ExpandDescendants,
    };

    *step = match *step {
        Step::LocateFolder => {
            if super::super::folder_row(world, PARENT).is_none() {
                scroll_to_parent(world)?;
                return Ok(false);
            }
            Step::Menu(ExpandDescendants, 0)
        }
        Step::Menu(action, frame) => {
            if frame == 0
                && matches!(
                    action,
                    BatchHide | BatchShow | BatchLock | BatchUnlock | BatchMoveFolder
                )
                && !selection_matches(world, 2)
            {
                return Ok(false);
            }
            let row = if action == ExpandDescendants {
                super::super::folder_row(world, PARENT)
            } else {
                scene_row(world, FAR, false)
            };
            let Some(row) = row else {
                return Ok(false);
            };
            // 展开完整 GLB 后槽位会换绑，使用和其他树菜单相同的悬停确认与实际右键。
            if let Some(next) = super::super::right_click_tree(world, Some(row), row, frame)? {
                Step::Menu(action, next)
            } else if action == BatchHide {
                Step::CaptureMenu
            } else {
                Step::Action(action, 0)
            }
        }
        Step::CaptureMenu => {
            let Some(button) = visible_action_for_validation(world, BatchHide) else {
                return Ok(false);
            };
            if !super::super::ui_visible(world, button) {
                return Ok(false);
            }
            if [ExpandDescendants, CollapseDescendants, CollapseOtherBranches]
                .into_iter()
                .any(|action| visible_action_for_validation(world, action).is_none())
            {
                return Err("已多选的 GLB 右键菜单应保留分支整理动作".into());
            }
            request_screenshot(world, SCREENSHOT)?;
            Step::MenuCaptured
        }
        Step::MenuCaptured => {
            if !screenshot_ready(world)? {
                return Ok(false);
            }
            Step::Action(BatchHide, 0)
        }
        Step::Action(action, frame) => {
            let Some(button) = visible_action_for_validation(world, action) else {
                return Ok(false);
            };
            if frame == 1 {
                let (window, point) = pointer_context(world, button)?;
                let cursor = world.get::<Window>(window).and_then(Window::physical_cursor_position);
                if cursor.map(Vec2::round) != Some(point.round().as_vec2())
                    || world.get::<feathrise_editor_ui::UiInteraction>(button) != Some(&feathrise_editor_ui::UiInteraction::Hovered)
                {
                    // 右键菜单依据可见项目重新布局，等待按钮真实采用 hover 后再按下。
                    move_cursor(world, window, point);
                    return Ok(false);
                }
            }
            click_control(world, button, frame)?;
            if frame < 2 { Step::Action(action, frame + 1) } else { Step::Released(action, button) }
        }
        Step::Released(action, button) => {
            // 松手后菜单可能已隐藏。读取原实体的正式点击回执才能继续验证作者事务。
            if !world.get::<feathrise_editor_ui::EditorButtonClick>(button).is_some_and(|click| click.is_clicked()) {
                return Err(format!("场景树菜单 {action:?} 未收到原按钮的完整按下与松开"));
            }
            if matches!(action, ExpandDescendants | CollapseDescendants | CollapseOtherBranches) {
                Step::Branch(action)
            } else if action == BatchMoveFolder {
                Step::Folder(0)
            } else {
                Step::Changed(action, 0)
            }
        }
        Step::Branch(CollapseDescendants) => {
            if branch_collapsed(world, FAR) != Ok(true) || branch_collapsed(world, COMPANION) != Ok(false)
                || !placement_descendant_depths(world).is_some_and(|mut depths| depths.next().is_none())
            {
                return Ok(false);
            }
            Step::ReopenBranch(0)
        }
        Step::Branch(action) => {
            let sibling_collapsed = action == CollapseOtherBranches;
            if [PARENT, NESTED, FAR]
                .into_iter()
                .any(|id| branch_collapsed(world, id).ok() != Some(false))
                || branch_collapsed(world, COMPANION).ok() != Some(sibling_collapsed)
                || (if sibling_collapsed { scene_row(world, FAR, false) } else { scene_row(world, FAR, true) }).is_none()
                || sibling_collapsed && world.resource::<EditorGltfBrowserState>().entries.iter().any(|entry|
                    matches!(entry.kind, EditorGltfBrowserEntryKind::FileContent(_))
                        && entry.selection.as_ref().is_some_and(|mesh| mesh.placement_id == COMPANION))
            {
                return Ok(false);
            }
            if sibling_collapsed {
                Step::Pick(0, 0)
            } else {
                Step::ExpandedSibling
            }
        }
        Step::ExpandedSibling => {
            // 两份 GLB 的完整内容可超过一屏，分别滚到各自真实子行，核对展开能访问两份模型。
            if scene_row(world, COMPANION, true).is_none() {
                return Ok(false);
            }
            if !placement_descendant_depths(world).is_some_and(|mut depths| depths.any(|depth| depth > 1)) {
                return Ok(false);
            }
            Step::Menu(CollapseDescendants, 0)
        }
        Step::ReopenBranch(frame) => {
            let Some(row) = scene_row(world, FAR, false) else { return Ok(false); };
            let arrow = super::super::row_arrow(world, row)?;
            click_control(world, arrow, frame)?.map_or(Step::ReopenedBranch, Step::ReopenBranch)
        }
        Step::ReopenedBranch => {
            if branch_collapsed(world, FAR) != Ok(false) || branch_collapsed(world, COMPANION) != Ok(false)
                || !placement_descendant_depths(world).is_some_and(|mut depths| depths.next() == Some(1)
                    && depths.all(|depth| depth == 1))
            {
                return Ok(false);
            }
            Step::Menu(CollapseOtherBranches, 0)
        }
        Step::Pick(index, frame) => {
            let (id, modifier, _) = PICKS[index];
            let Some(row) = scene_row(world, id, false) else {
                return Ok(false);
            };
            let Some(name) = super::super::row_name(world, row) else {
                return Ok(false);
            };
            if let Some(modifier) = modifier.filter(|_| matches!(frame, 0 | 3)) {
                let key = if modifier == KeyCode::ShiftLeft {
                    Key::Shift
                } else {
                    Key::Control
                };
                let state = if frame == 0 {
                    ButtonState::Pressed
                } else {
                    ButtonState::Released
                };
                let window = window(world)?;
                key_state(world, window, modifier, key, state);
            }
            click_control(world, name, frame)?
                .map_or(Step::Picked(index), |next| Step::Pick(index, next))
        }
        Step::Picked(index) => {
            if !selection_matches(world, PICKS[index].2) {
                return Ok(false);
            }
            if index + 1 == PICKS.len() {
                Step::Menu(BatchHide, 0)
            } else {
                Step::Pick(index + 1, 0)
            }
        }
        Step::Folder(frame) => {
            let Some((input, confirm)) = visible_rename_controls_for_validation(world) else {
                return Ok(false);
            };
            if frame == 0 {
                if world.resource::<InputFocus>().get() != Some(input) {
                    return Ok(false);
                }
                let window = window(world)?;
                window_event(
                    world,
                    Ime::Commit {
                        window,
                        value: PARENT.to_owned(),
                    },
                );
            } else {
                if world
                    .get::<EditableText>(input)
                    .is_none_or(|text| text.value().to_string() != PARENT)
                {
                    return Ok(false);
                }
                click_control(world, confirm, frame - 1)?;
            }
            if frame == 3 {
                Step::Changed(BatchMoveFolder, 0)
            } else {
                Step::Folder(frame + 1)
            }
        }
        Step::Changed(action, observed) => {
            let hidden = action == BatchHide;
            let locked = action == BatchLock;
            let group = if action == BatchMoveFolder {
                PARENT
            } else {
                NESTED
            };
            let metadata = members_match(world.resource::<EditorAuthoringSession>(), group, hidden, locked);
            let selection = selection_matches(world, 2);
            let visible = MEMBERS.map(|id| mesh_point(world, id).is_some());
            if !metadata || !selection || visible != [!hidden; 2] {
                if observed == 60 {
                    // 只记录一次未采用的状态，仍等正式命令与渲染传播；诊断帧数不限制验收时长。
                    let session = world.resource::<EditorAuthoringSession>();
                    let states: Vec<_> = session.draft.iter().flat_map(|draft| &draft.placements.placements)
                        .filter(|record| MEMBERS.contains(&record.id.as_str()))
                        .map(|record| (&record.id, &record.editor.group, record.editor.hidden, record.editor.locked)).collect();
                    warn!("场景树批量 {action:?} 后仍等待：作者 {states:?}，选集匹配 {selection}，实体可见 {visible:?}，修订 {revision} → {}，历史 {}",
                        session.revision, session.undo.len());
                }
                *step = Step::Changed(action, observed.saturating_add(1));
                return Ok(false);
            }
            verify_edit(world, revision, action, None)?;
            match action {
                BatchHide => Step::Menu(BatchShow, 0),
                BatchShow => Step::Menu(BatchLock, 0),
                BatchLock => Step::Menu(BatchUnlock, 0),
                BatchUnlock => Step::Menu(BatchMoveFolder, 0),
                BatchMoveFolder => Step::History {
                    redo: false,
                    frame: 0,
                },
                _ => unreachable!("只验证实际派发的批量菜单动作"),
            }
        }
        Step::History { redo, frame } => {
            let window = window(world)?;
            let (code, label) = if redo {
                (KeyCode::KeyY, "y")
            } else {
                (KeyCode::KeyZ, "z")
            };
            match frame {
                0 => key_state(
                    world,
                    window,
                    KeyCode::ControlLeft,
                    Key::Control,
                    ButtonState::Pressed,
                ),
                1 => key_state(
                    world,
                    window,
                    code,
                    Key::Character(label.into()),
                    ButtonState::Pressed,
                ),
                _ => {
                    key_state(
                        world,
                        window,
                        code,
                        Key::Character(label.into()),
                        ButtonState::Released,
                    );
                    key_state(
                        world,
                        window,
                        KeyCode::ControlLeft,
                        Key::Control,
                        ButtonState::Released,
                    );
                }
            }
            if frame == 2 {
                Step::HistoryApplied { redo }
            } else {
                Step::History {
                    redo,
                    frame: frame + 1,
                }
            }
        }
        Step::HistoryApplied { redo } => {
            let group = if redo { PARENT } else { NESTED };
            if !both_grouped(world.resource::<EditorAuthoringSession>(), group) {
                return Ok(false);
            }
            verify_edit(world, revision, BatchMoveFolder, Some(redo))?;
            if redo {
                return Ok(true);
            }
            Step::History {
                redo: true,
                frame: 0,
            }
        }
    };
    Ok(false)
}

/// 直接检查重新发布的真实树。已折叠子树只留摆放根，手动重开只显示直属资源行。
fn placement_descendant_depths(world: &World) -> Option<impl Iterator<Item = usize> + '_> {
    let rows = &world.resource::<EditorGltfBrowserState>().entries;
    let index = rows.iter().position(|entry| matches!(&entry.kind,
        EditorGltfBrowserEntryKind::Placement { placement_id, .. } if placement_id == FAR))?;
    let root = rows[index].depth;
    Some(rows[index + 1..].iter().take_while(move |entry| entry.depth > root).map(move |entry| entry.depth - root))
}

fn scroll_to_parent(world: &mut World) -> Result<(), String> {
    let browser = world.resource::<EditorGltfBrowserState>();
    let Some(index) = browser.entries.iter().position(|entry| {
        matches!(&entry.kind,
        EditorGltfBrowserEntryKind::Group { name, .. } if name == PARENT)
    }) else {
        return Ok(());
    };
    let Some(top) = crate::ui::gltf_browser::validation_entry_top(world, index) else { return Ok(()); };
    let Ok((list, scroll, layout, cursor)) = world
        .query_filtered::<(
            Entity,
            &ScrollPosition,
            &ComputedNode,
            &RelativeCursorPosition,
        ), With<SceneEditorGltfBrowserList>>()
        .single(world)
    else {
        return Ok(());
    };
    let over = cursor.cursor_over();
    let delta = top + 0.5 * SCENE_OBJECT_ROW_PITCH
        - scroll.y
        - layout.size().y * layout.inverse_scale_factor() * 0.5;
    let (window, point) = pointer_context(world, list)?;
    move_cursor(world, window, point);
    if over {
        window_event(
            world,
            MouseWheel {
                unit: MouseScrollUnit::Pixel,
                x: 0.0,
                y: -delta,
                window,
                phase: TouchPhase::Moved,
            },
        );
    }
    Ok(())
}

fn selection_matches(world: &World, count: usize) -> bool {
    let selection = world.resource::<PlacementSelectionSet>();
    selection.ready_for(world.resource::<EditorAuthoringSession>())
        && selection.members.len() == count
        && MEMBERS[..count].iter().all(|id| selection.contains(id))
}

pub(super) fn both_grouped(session: &EditorAuthoringSession, group: &str) -> bool {
    members_match(session, group, false, false)
}

fn members_match(
    session: &EditorAuthoringSession,
    group: &str,
    hidden: bool,
    locked: bool,
) -> bool {
    session.draft.as_ref().is_some_and(|draft| {
        MEMBERS.into_iter().all(|id| {
            draft.placements.placements.iter().any(|record| {
                record.id == id
                    && record.editor.group == group
                    && record.editor.hidden == hidden
                    && record.editor.locked == locked
            })
        })
    })
}

fn verify_edit(
    world: &mut World,
    revision: &mut u64,
    action: SceneMenuAction,
    redo: Option<bool>,
) -> Result<(), String> {
    let session = world.resource::<EditorAuthoringSession>();
    let baseline = *world.resource::<AuthoringBaseline>();
    let (undo, redo_count, stack) = match redo {
        Some(false) => (baseline.undo - 1, baseline.redo + 1, &session.redo),
        Some(true) => (baseline.undo + 1, baseline.redo - 1, &session.undo),
        None => (baseline.undo + 1, 0, &session.undo),
    };
    let expected = AuthoringBaseline {
        objects: baseline.objects.wrapping_add(1),
        undo,
        redo: redo_count,
        ..baseline
    };
    let current = AuthoringBaseline::capture(session);
    let correct_entry = stack
        .last()
        .map(EditorCommand::unscoped)
        .is_some_and(|command| {
            let EditorCommand::SceneObjectsChanged(change) = command else {
                return false;
            };
            change.folder.is_none()
                && change.changes.len() == MEMBERS.len()
                && MEMBERS.into_iter().all(|id| {
                    change.changes.iter().any(|entry| {
                        let mut expected = entry.before.as_ref().clone();
                        match action {
                            SceneMenuAction::BatchHide | SceneMenuAction::BatchShow => {
                                expected.hidden = action == SceneMenuAction::BatchHide
                            }
                            SceneMenuAction::BatchLock | SceneMenuAction::BatchUnlock => {
                                expected.locked = action == SceneMenuAction::BatchLock
                            }
                            SceneMenuAction::BatchMoveFolder => expected.group = PARENT.to_owned(),
                            _ => return false,
                        }
                        entry.id == id
                            && &expected != entry.before.as_ref()
                            && &expected == entry.after.as_ref()
                    })
                })
        });
    if session.revision != revision.wrapping_add(1) || current != expected || !correct_entry {
        return Err(format!(
            "批量 {action:?} 必须只采用两个夹具对象的一笔历史（重做状态 {redo:?}，{baseline:?} → {current:?}）"
        ));
    }
    *revision = session.revision;
    world.insert_resource(current);
    Ok(())
}
