//! 空气墙工具操作与属性事务，写入时复核当前场景和稳定墙 ID。
use super::super::{helpers::confirmed_path, path_history::commit_path_change};
use super::{PanelState, components::*};
use crate::authoring::{BoundaryEditState, EditorAuthoringSession, next_author_id};
use crate::resources::SceneEditorState;
use crate::ui::{sidebars::EditorRightSidebarTab, theme as colors};
use crate::viewport::LayerCandidateState;
use bevy::input_focus::InputFocus; // 使用官方输入焦点。
use bevy::prelude::*; // 系统与交互。
use bevy::text::EditableText; // 中文输入。
use feathrise_editor_ui::UiInteraction;
use feathrise_scene_content::{MAX_SCENE_BOUNDARY_PATHS, SceneBoundaryRole}; // 新版显式墙类型。

/// 共用不随场景重开复位的身份源；新建边沿无需遍历整个场景的墙对象。
fn new_wall_id(session: &mut EditorAuthoringSession) -> String {
    next_author_id(session, "wall")
}
#[allow(clippy::too_many_arguments)]
pub(super) fn actions(
    buttons: Query<(&feathrise_editor_ui::EditorButtonClick, &Action),
        (Changed<feathrise_editor_ui::EditorButtonClick>, Without<bevy::ui::InteractionDisabled>)>,
    names: Query<(Entity, &UiInteraction, &EditableText), With<WallName>>,
    mouse: Option<Res<ButtonInput<MouseButton>>>, // 点击字段外释放本面板焦点。
    mut focus: ResMut<InputFocus>,
    panel: Res<PanelState>,
    mut session: ResMut<EditorAuthoringSession>,
    mut editor: ResMut<SceneEditorState>, // 当前草稿。
    mut edit: ResMut<BoundaryEditState>,
    mut selection: super::super::placement::BoundaryView,
) {
    if !editor.open || editor.scene_transition_in_progress || editor.close_requested || editor.new_scene_dialog_open {
        return;
    }
    let inspecting = selection.sidebar.as_ref().is_none_or(|sidebar| sidebar.right == EditorRightSidebarTab::Scene);
    if mouse
        .as_ref()
        .is_some_and(|mouse| mouse.just_pressed(MouseButton::Left))
        && names
            .iter()
            .all(|(_, interaction, _)| *interaction != UiInteraction::Pressed)
        && focus.get().is_some_and(|entity| names.contains(entity))
    {
        focus.clear();
    } // 场景点击不被残留名称焦点吞掉。
    for (entity, interaction, _) in &names {
        if inspecting && *interaction == UiInteraction::Pressed {
            focus.set(entity, bevy::input_focus::FocusCause::Pressed);
        } // 官方输入系统拥有键盘。
    }
    for (interaction, action) in &buttons {
        let in_page = if action.is_tool() { selection.tool_page_visible() } else { inspecting };
        if !interaction.is_clicked() || !in_page {
            continue;
        }
        if !session.draft.as_ref().is_some_and(|draft| editor.selected_scene_id.as_ref() == Some(&draft.scene_id)) {
            continue; // 旧页面的鼠标释放不能写入正在切换的场景。
        }
        if focus.get().is_some_and(|entity| names.contains(entity)) {
            focus.clear();
        }
        let count = session.draft.as_ref().and_then(|draft| draft.boundaries.as_ref())
            .map_or(0, |doc| doc.paths.len());
        if session.saving {
            editor.status = "保存期间暂不修改空气墙".into();
            continue;
        } // 保存快照不可同时改变。
        if matches!(action, Action::Create) {
            selection.create(&mut editor, &mut session, &mut edit);
            continue;
        }
        if matches!(action, Action::Finish) {
            if super::super::helpers::placing(&editor, selection.mode.as_deref()) {
                selection.finish(&mut edit, &mut session, &mut editor);
            }
            continue;
        }
        let Some((index, path)) = selection.candidates.as_deref()
            .and_then(|selected| confirmed_path(&editor, &session, selected))
        else {
            editor.status = "请先选择空气墙".into();
            continue;
        };
        let map = session.draft.as_ref().unwrap().scene_id.clone();
        let before = path.clone();
        if matches!(action, Action::PlaceExisting) {
            if before.points.is_empty() && before.surface.is_none() {
                edit.sketch = Some(super::super::placement::BoundarySketch::new(
                    &session, before, true,
                ));
                selection.arm(&mut editor, edit.sketch.as_ref().unwrap());
            }
            continue;
        }
        if matches!(action, Action::Delete) {
            if let Err(error) = selection.delete_path(&mut session, &mut editor, index, before) {
                editor.status = error;
            }
            continue;
        }
        let mut after = before.clone(); // 参数修改不持有全图快照。
        let result = match action {
            Action::Copy => {
                if count >= MAX_SCENE_BOUNDARY_PATHS {
                    editor.status = "空气墙数量已达文件安全上限".into();
                    continue;
                }
                after.id = new_wall_id(&mut session);
                after.label = format!("{} 副本", before.label);
                after.role = SceneBoundaryRole::Internal; // 外框副本是独立内部围挡。
                let id = after.id.clone();
                let result = commit_path_change(
                    &mut session,
                    &mut editor,
                    count,
                    None,
                    Some(after),
                    "已复制为空气墙独立对象",
                );
                if result.is_ok() {
                    session.selected_boundary_path = Some((map.clone(), id.clone()));
                    selection.scroll_to_wall(&map, &id, count);
                    selection.confirm(&session, id, Some(count));
                }
                result
            }

            Action::Enabled => {
                after.enabled = !after.enabled;
                commit_path_change(
                    &mut session,
                    &mut editor,
                    index,
                    Some(before),
                    Some(after),
                    "已切换所选墙碰撞",
                )
            }
            Action::Visible => {
                after.visible = !after.visible;
                commit_path_change(
                    &mut session,
                    &mut editor,
                    index,
                    Some(before),
                    Some(after),
                    "已切换辅助线显示；碰撞设置不受影响",
                )
            }
            Action::ToggleClosed => {
                if before.surface.is_some() || before.role != SceneBoundaryRole::Internal || before.points.len() < 3 { continue; }
                after.closed = !before.closed;
                super::super::commit_geometry_change(&mut session, &mut editor, index, before, after, "已切换空气墙闭合")
            }
            Action::Rename => {
                if panel.name_target.as_ref() != Some(&(map, before.id.clone())) {
                    editor.status = "名称编辑目标已变化，请重新输入".into();
                    continue;
                }
                let Some((_, _, input)) = names.iter().next() else {
                    continue;
                };
                let value: String = input
                    .value()
                    .to_string()
                    .trim()
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(64)
                    .collect(); // 收口空白与控制字符。
                if value.is_empty() {
                    editor.status = "空气墙名称不能为空".into();
                    continue;
                }
                after.label = value;
                commit_path_change(
                    &mut session,
                    &mut editor,
                    index,
                    Some(before),
                    Some(after),
                    "已更新空气墙名称",
                )
            }
            _ => continue,
        };
        if let Err(error) = result {
            editor.status = error;
        } // 统一回显身份冲突。


    }
}

pub(super) fn sync(
    editor: Res<SceneEditorState>,
    session: Res<EditorAuthoringSession>,
    edit: Option<Res<BoundaryEditState>>,
    sidebar: Option<Res<crate::ui::sidebars::SceneEditorSidebarState>>,
    candidates: Option<Res<LayerCandidateState>>,
    mut panel: ResMut<PanelState>,
    mut focus: ResMut<InputFocus>,
    mut names: Query<(Entity, &mut EditableText, &mut BorderColor), With<WallName>>,
    mut buttons: Query<(&UiInteraction, &mut BackgroundColor), With<Action>>,
    mut controls: Query<(&WallControls, &mut Node)>,
) {
    let path = candidates.as_deref()
        .and_then(|selection| confirmed_path(&editor, &session, selection))
        .map(|(_, path)| path);
    let target = path.and(session.selected_boundary_path.as_ref());
    let target_changed = panel.name_target.as_ref() != target;
    let inspecting = sidebar.as_ref().is_none_or(|sidebar| sidebar.right == EditorRightSidebarTab::Scene);
    if (target_changed || !inspecting) && focus.get().is_some_and(|entity| names.contains(entity)) {
        focus.clear(); // 换墙或切页后，原名称输入不能继续截获键盘。
    }
    for (entity, mut input, mut border) in &mut names {
        let focused = focus.get() == Some(entity);
        if target_changed || (!focused && session.is_changed()) {
            let label = path.map_or("", |path| path.label.as_str());
            if input.value().to_string() != label {
                crate::ui::text_input::replace_single_line_value(&mut input, label, 64);
            }
        }
        border.set_if_neq(BorderColor::all(if focused { colors::INPUT_ACTIVE_BORDER } else { colors::INPUT_BORDER }));
    }
    if target_changed { panel.name_target = target.cloned(); }

    let sketch = edit.as_deref().and_then(|edit| edit.sketch.as_ref());
    for (controls, mut node) in &mut controls {
        let visible = match controls {
            WallControls::Create => sketch.is_none(),
            WallControls::Finish => sketch.is_some_and(|sketch| sketch.can_finish()),
            WallControls::PlaceExisting => sketch.is_none() && path.is_some_and(|path| path.points.is_empty() && path.surface.is_none()),
            WallControls::ToggleClosed => path.is_some_and(|path| path.surface.is_none() && path.role == SceneBoundaryRole::Internal && path.points.len() >= 3),
        };
        let display = if visible { Display::Flex } else { Display::None };
        if node.display != display { node.display = display; }
    }
    for (interaction, mut color) in &mut buttons {
        color.set_if_neq(BackgroundColor(match interaction {
            UiInteraction::None => colors::BUTTON_DEV_SMALL_NORMAL,
            UiInteraction::Hovered => colors::BUTTON_DEV_SMALL_HOVERED,
            UiInteraction::Pressed => colors::BUTTON_DEV_SMALL_PRESSED,
        }));
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests; // 真实面板回归。
