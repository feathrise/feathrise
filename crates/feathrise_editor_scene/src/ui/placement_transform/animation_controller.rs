//! 完整模型的控制器绑定，走场景记录的保存和撤销事务。

use bevy::{input_focus::{FocusCause, InputFocus}, prelude::*, text::{EditableText, FontSourceTemplate}};
use feathrise_editor_ui::{EditorButtonClick, InteractionButton, single_line_input};

use super::{PlacementTransformTarget, property_button, property_panel_layout, selected_target};
use crate::{
    authoring::{EditorAuthoringSession, EditorCommand},
    resources::SceneEditorState,
    ui::{gltf_browser::EditorGltfBrowserState, scene::FONT_PATH, theme},
};

#[derive(Component, Default, Clone, Copy)]
pub(crate) struct Panel;
#[derive(Component, Default, Clone, Copy)]
pub(crate) struct PathInput;
#[derive(Component, Default, Clone, Copy)]
pub(crate) struct DiagnosticText;
#[derive(Component, Default, Clone, Copy)]
pub(crate) enum Control {
    #[default]
    Focus,
    Apply,
    UseSelected,
    Open,
}

#[derive(Default)]
pub(crate) struct PanelState(Option<(Entity, PlacementTransformTarget)>);

pub(super) fn panel() -> impl Scene {
    bsn! { Panel ~{property_panel_layout()}
        Children [
            @crate::ui::context_help::section_header("动画控制器", "填写工程资产根下的控制器路径并应用。清空后应用可解除绑定，保存场景后运行时采用。")--
            InteractionButton Control::Focus
                Node { width: percent(100), height: px(25), padding: UiRect::horizontal(px(5)), align_items: AlignItems::Center, overflow: Overflow::clip_x() }
                BackgroundColor(theme::INPUT_BG)
                Children [
                    PathInput crate::ui::text_input::EditorTextInput
                    EditableText { allow_newlines: false }
                    TextLayout::no_wrap()
                    Node { width: percent(100), min_width: px(0), overflow: Overflow::clip_x() }
                    TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(11) }
                    TextColor(theme::TEXT_PRIMARY)
                ]--
            Node { width: percent(100), column_gap: px(4) }
                Children [
                    @property_button("使用选中的文件", Control::UseSelected, 0.0)--
                    @property_button("应用绑定", Control::Apply, 0.0)--
                    @property_button("打开状态图", Control::Open, 0.0)
                ]--
            DiagnosticText Text("")
                TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(11) }
                TextColor(theme::TEXT_MUTED)
        ]
    }
}

pub(crate) fn selected_controller_placement(world: &World) -> Option<&str> {
    let browser = world.get_resource::<EditorGltfBrowserState>()?;
    let session = world.get_resource::<EditorAuthoringSession>()?;
    let id = browser.selected_placement_id.as_deref()?;
    let index = browser.placement_record_index(id, session.placement_structure_revision)?;
    let record = session.draft.as_ref()?.placements.placements.get(index)?;
    (record.id == id && record.asset_target.animation_controller().is_some()).then_some(id)
}

pub(crate) fn edit(
    mut panels: Query<&mut Node, With<Panel>>,
    mut fields: Query<(Entity, &mut EditableText), With<PathInput>>,
    buttons: Query<(&Control, &EditorButtonClick), Changed<EditorButtonClick>>,
    mut focus: ResMut<InputFocus>,
    mut editor: ResMut<SceneEditorState>,
    mut session: ResMut<EditorAuthoringSession>,
    browser: Res<EditorGltfBrowserState>,
    mut open: MessageWriter<crate::OpenAnimationController>,
    diagnostic: Option<Res<crate::standalone::embedded_scene_tree::ProjectAnimationDiagnostic>>,
    files: Option<Res<crate::ui::file_manager::FileWriteReservations>>,
    mut diagnostic_text: Query<&mut Text, With<DiagnosticText>>,
    mut current: Local<PanelState>,
) {
    let Ok(mut panel) = panels.single_mut() else { return };
    let Ok((field, mut text)) = fields.single_mut() else { return };
    let target = selected_target(&browser, &session).filter(|target| {
        editor.open && !editor.new_scene_dialog_open && session.draft.as_ref().is_some_and(|draft| {
            let item = &draft.placements.placements[target.record_index];
            item.asset_target.is_scene0()
                && item.terrain_patch.is_none()
                && item.building_preset_id.is_none()
                && !item.asset_path.is_empty()
        })
    });
    let display = if target.is_some() { Display::Flex } else { Display::None };
    if panel.display != display { panel.display = display; }
    if let Ok(mut text) = diagnostic_text.single_mut() {
        let summary = diagnostic.as_deref().and_then(|state| state.0.as_ref())
            .filter(|value| target.as_ref().is_some_and(|t| t.placement_id == value.placement_id))
            .map_or("", |value| value.summary.as_str());
        if text.0 != summary { text.0 = summary.to_owned(); }
    }
    let next = target.map(|target| (field, target));
    if current.0 != next {
        if focus.get() == Some(field) { focus.clear(); }
        if let Some((_, target)) = next.as_ref() {
            let record = &session.draft.as_ref().unwrap().placements.placements[target.record_index];
            *text = single_line_input(record.asset_target.animation_controller().unwrap_or(""), usize::MAX);
        }
        current.0 = next;
        return; // 选择换代后不能把上一对象的释放消息写到新对象。
    }
    let Some((_, target)) = current.0.as_ref() else { return };
    let Some((&action, _)) = buttons.iter().find(|(_, click)| click.is_clicked()) else { return };
    if session.saving || editor.close_requested || text.is_composing() { return; }
    if matches!(action, Control::Apply | Control::UseSelected) && files.as_ref().is_some_and(|files| files.blocks_scene_placements(&session)) {
        editor.status = crate::ui::file_manager::BLENDER_FILE_BLOCKER.into();
        return;
    }
    let draft = session.draft.as_mut().unwrap();
    let record = &mut draft.placements.placements[target.record_index];
    match action {
        Control::Focus => focus.set(field, FocusCause::Navigated),
        Control::Open => {
            if let Some(path) = record.asset_target.animation_controller() {
                open.write(crate::OpenAnimationController { path: path.to_owned() });
            }
        }
        Control::Apply | Control::UseSelected => {
            let value = if matches!(action, Control::UseSelected) {
                let Some(path) = editor.selected_asset.as_ref().filter(|path| path.ends_with(".animation_controller.json")) else {
                    editor.status = "请先在工程文件列表选中动画控制器".into();
                    return;
                };
                path.clone()
            } else {
                text.value().to_string()
            };
            let value = value.trim();
            let mut after = record.clone();
            after.asset_target.set_animation_controller((!value.is_empty()).then(|| value.to_owned()));
            if let Err(error) = after.asset_target.validate() {
                editor.status = error;
                return;
            }
            if *record == after { return; }
            let before = std::mem::replace(record, after.clone());
            session.push_bounded_water_history(EditorCommand::PlacementChanged {
                record_index: target.record_index, before, after,
            });
            session.mark_changed(&mut editor);
            editor.status = "动画控制器绑定已修改，保存场景后生效".into();
        }
    }
}
