//! 场景资料模态仅编辑名称和备注；几何参数与LOD统一由所选网格属性负责。

use feathrise_editor_core::{EditorSettings, editor_scroll_delta};
use feathrise_editor_ui::{EditorTextScrollArea, UiInteraction};
use crate::components::{
    NewSceneConfirmText, NewSceneDialog, NewSceneDialogBodyScroll, NewSceneDialogHint, NewSceneDialogTitle, NewSceneNotesText,
    NewSceneStatusText, SceneEditorActionButton,
};
use crate::resources::{NewSceneForm, SceneCreationTask, SceneEditorState};
use crate::types::EditorAction;
use crate::ui::theme as colors;
use bevy::input::mouse::MouseWheel;
use bevy::prelude::*;
use bevy::ui::RelativeCursorPosition;

mod components;
pub(crate) mod copy;
mod scene;
mod systems;
use super::systems::{EditableTextScroll, scroll_editable_texts};

#[cfg(test)]
mod layout_tests;
#[cfg(test)]
mod workbench_tests;

pub(crate) fn install(app: &mut App) {
    app.add_systems(
        Update,
        systems::scroll_feedback.in_set(crate::SceneEditorSystemSet::Presentation),
    );
}

/// 按钮和 Escape 共用撤销逻辑。后台复制取消完成前仍需显示清理进度。
pub(super) fn cancel(
    editor: &mut SceneEditorState,
    form: &mut NewSceneForm,
    creation: &mut SceneCreationTask,
    windows: &mut Query<&mut Window, With<bevy::window::PrimaryWindow>>,
) {
    if form.copy_target.is_some() {
        copy::cancel(editor, form, creation);
    } else {
        if creation.cancel_pending_after_save() {
            editor.save_requested = false;
        }
        form.close(editor);
    }
    if !editor.new_scene_dialog_open {
        super::actions::set_ime_enabled(windows, false);
    }
}

pub(super) fn new_scene_dialog() -> impl Scene {
    bsn! {
        NewSceneDialog
        UiInteraction::default()
        Node {
            display: Display::None,
            position_type: PositionType::Absolute,
            left: px(0), top: px(0), width: percent(100), height: percent(100),
            flex_direction: FlexDirection::Column, align_items: AlignItems::Center,
            justify_content: JustifyContent::Center, padding: UiRect::all(px(8)),
        }
        GlobalZIndex(430)
        BackgroundColor(colors::SCENE_OVERLAY_BG)
        Children [@scene::panel()]
    }
}

/// 多行备注和独立错误反馈优先接管轮输入，正文保留底部操作的位置。
pub(crate) fn scroll_new_scene_dialog_body(
    editor: Res<SceneEditorState>,
    input: Option<Res<EditorSettings>>,
    mut was_open: Local<bool>,
    mut wheels: MessageReader<MouseWheel>,
    feedback: Query<&RelativeCursorPosition, With<components::DialogFeedbackScroll>>,
    mut notes: Query<EditableTextScroll, With<NewSceneNotesText>>,
    text_scroll_areas: Query<&RelativeCursorPosition, With<EditorTextScrollArea>>,
    mut bodies: Query<
        (&RelativeCursorPosition, &ComputedNode, &mut ScrollPosition),
        With<NewSceneDialogBodyScroll>,
    >,
) {
    let visible = editor.open && editor.new_scene_dialog_open;
    let opening = visible && !*was_open;
    *was_open = visible;
    let delta: f32 = wheels
        .read()
        .map(|wheel| editor_scroll_delta(input.as_deref(), wheel.unit, wheel.y, 24.0))
        .sum();
    if !visible {
        return;
    }
    let feedback_hovered = feedback.iter().any(RelativeCursorPosition::cursor_over);
    let scroll_body = !opening && !feedback_hovered && delta != 0.0
        && !scroll_editable_texts(&mut notes, &text_scroll_areas, delta);
    for (cursor, computed, mut scroll) in &mut bodies {
        let maximum = ((computed.content_size().y - computed.size().y)
            * computed.inverse_scale_factor())
        .max(0.0);
        if opening {
            scroll.y = 0.0;
        } else if scroll_body && cursor.cursor_over() {
            scroll.y = (scroll.y + delta).clamp(0.0, maximum);
        } else {
            scroll.y = scroll.y.clamp(0.0, maximum);
        }
    }
}

/// 名称、备注与确认动作是场景资料唯一作者入口，不读取地形类型或LOD快照。
pub(crate) fn sync_new_scene_dialog_status(
    editor: Res<SceneEditorState>,
    form: Res<NewSceneForm>,
    creation: Option<Res<SceneCreationTask>>,
    locale: Option<Res<feathrise_editor_ui::localization::EditorLocale>>,
    mut controls: Query<(
        &mut Node,
        Option<&mut SceneEditorActionButton>,
        Has<components::SceneNotesFields>,
        Has<components::CopySavedVersionAction>,
    ), Or<(
        With<components::SceneNotesFields>,
        With<components::CopySavedVersionAction>,
        With<components::SceneDialogPrimaryAction>,
    )>>,
    mut texts: Query<
        (
            &mut Text,
            Has<NewSceneDialogTitle>,
            Has<NewSceneDialogHint>,
            Has<NewSceneConfirmText>,
        ),
        Or<(
            With<NewSceneDialogTitle>,
            With<NewSceneDialogHint>,
            With<NewSceneConfirmText>,
            With<NewSceneStatusText>,
        )>,
    >,
) {
    if !editor.new_scene_dialog_open { return; }
    if !editor.is_changed()
        && !form.is_changed()
        && !(form.copy_target.is_some() && creation.as_ref().is_some_and(|task| task.is_changed()))
        && !locale.as_ref().is_some_and(|locale| locale.is_changed())
    {
        return;
    }
    let editing = form.edit_target.is_some();
    let copying = form.copy_target.as_ref();
    let busy = copying.is_some() && creation.as_ref().is_some_and(|task| task.busy());
    for (mut node, action, notes, saved_version) in &mut controls {
        let shown = if notes {
            copying.is_none()
        } else if saved_version {
            copying.is_some_and(|copy| copy.dirty) && !busy
        } else {
            if let Some(mut action) = action {
                let wanted = if copying.is_some() { EditorAction::ConfirmSceneCopy } else { EditorAction::ConfirmNewScene };
                if action.0 != wanted { action.0 = wanted; }
            }
            !busy
        };
        let display = if shown { Display::Flex } else { Display::None };
        if node.display != display { node.display = display; }
    }
    let locale = locale.as_deref().copied().unwrap_or_default();
    let source_hint = copying.map(|copy| format!("源场景“{}”", copy.display_name));
    for (mut text, title, hint, confirm) in &mut texts {
        let value = if title {
            if copying.is_some() {
                "复制为新场景"
            } else if editing {
                "编辑场景资料"
            } else {
                "新建场景"
            }
        } else if hint {
            if let Some(source) = source_hint.as_deref() {
                source
            } else if editing {
                "名称和备注在此保存；从左侧场景树选中网格后，在右侧属性编辑尺寸、表示参数和显示/碰撞LOD。"
            } else {
                "Tab切换名称和备注；创建后在“网格”页添加网格并设置尺寸与LOD。"
            }
        } else if confirm {
            if let Some(copy) = copying {
                if copy.dirty { "保存并复制" } else { "复制" }
            } else if editing {
                "保存资料"
            } else {
                "创建空白场景"
            }
        } else {
            &editor.status
        };
        let value = locale.editor_notice(value);
        if text.as_str() != value.as_ref() {
            text.0 = value.into_owned();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resources::{EditorStaticTextInputState, SceneBrowserState};
    use feathrise_editor_core::PresetWorkspaceState;
    use bevy::input_focus::InputFocus;
    use feathrise_editor_ui::{ActiveNumericInput, ActiveNumericInputScrub, NumericInputSetValue};

    pub(super) fn app() -> App {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            AssetPlugin {
                file_path: concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets").into(),
                watch_for_changes_override: Some(false),
                ..default()
            },
            bevy::scene::ScenePlugin,
        ))
        .init_asset::<Font>()
        .insert_resource(SceneEditorState {
            open: true,
            new_scene_dialog_open: true,
            ..default()
        })
        .init_resource::<SceneBrowserState>()
        .init_resource::<PresetWorkspaceState>()
        .init_resource::<ActiveNumericInput>()
        .init_resource::<ActiveNumericInputScrub>()
        .init_resource::<InputFocus>()
        .init_resource::<EditorStaticTextInputState>()
        .add_message::<NumericInputSetValue>()
        .add_message::<MouseWheel>()
        .add_systems(Startup, new_scene_dialog.spawn())
        .add_systems(Update, sync_new_scene_dialog_status);
        install(&mut app);
        crate::ui::text_input::install(&mut app);
        app
    }
}
