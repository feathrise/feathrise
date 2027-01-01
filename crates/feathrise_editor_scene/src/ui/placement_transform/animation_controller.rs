//! 完整模型的控制器绑定，走场景记录的保存和撤销事务。

use bevy::{input_focus::{FocusCause, InputFocus}, prelude::*, text::{EditableText, FontSourceTemplate}};
use feathrise_editor_documents_model::session::{DocumentStage, DocumentState, animation_controller::is_path};
use feathrise_editor_ui::{EditorButtonClick, InteractionButton, replace_single_line_value};

use super::{PlacementTransformTarget, property_button, property_panel_layout, selected_target};
use crate::{
    OpenAnimationController, SceneEditorSystemSet,
    authoring::{EditorAuthoringSession, EditorCommand},
    resources::SceneEditorState,
    ui::{gltf_browser::EditorGltfBrowserState, scene::FONT_PATH, theme},
};

/// 场景摆放与领域插件发送同一打开请求，文件会话仍由中央标签统一载入。
pub(crate) fn install(app: &mut App) {
    app.add_message::<OpenAnimationController>()
        .add_systems(Update, open.before(DocumentStage::Selection).in_set(SceneEditorSystemSet::Tasks));
}

fn open(
    mut requests: MessageReader<OpenAnimationController>,
    mut documents: ResMut<DocumentState>,
    mut workspace: ResMut<feathrise_editor_core::PresetWorkspaceState>,
    mut editor: ResMut<SceneEditorState>,
) {
    let Some(request) = requests.read().last() else { return; };
    if !editor.open || editor.close_requested { return; }
    let path = &request.path;
    if !is_path(path) || path.contains(['\\', ':'])
        || std::path::Path::new(path).components().any(|part| !matches!(part, std::path::Component::Normal(_)))
    {
        editor.status = "动画控制器需要当前工程内的 .animation_controller.json 相对路径".into();
        return;
    }
    match documents.expand(path.clone(), &mut workspace) {
        Ok(()) => editor.selected_asset = Some(path.clone()),
        Err(error) => editor.status = error,
    }
}

#[test]
fn controller_open_requests_keep_the_current_tab_on_invalid_paths_and_exit() {
    use feathrise_editor_core::{PresetWorkspaceState, PresetWorkspaceTab};

    let mut app = App::new();
    app.init_resource::<DocumentState>()
        .init_resource::<PresetWorkspaceState>()
        .insert_resource(SceneEditorState { open: true, ..default() });
    install(&mut app);
    let request = |app: &mut App, path: &str| {
        app.world_mut().write_message(OpenAnimationController { path: path.into() });
        app.update();
    };
    let path = "角色/主角.animation_controller.json";
    request(&mut app, path);
    let tab = app.world().resource::<DocumentState>().active_tab_id().unwrap();
    assert_eq!(app.world().resource::<PresetWorkspaceState>().active_tab, PresetWorkspaceTab::Document);
    request(&mut app, path);
    request(&mut app, "../越界.animation_controller.json");
    request(&mut app, "角色/普通.json");
    app.world_mut().resource_mut::<SceneEditorState>().close_requested = true;
    request(&mut app, "角色/其他.animation_controller.json");
    let documents = app.world().resource::<DocumentState>();
    assert_eq!(documents.tab_count(), 1);
    assert_eq!(documents.active_tab_id(), Some(tab));
    assert_eq!(documents.expanded.as_ref().unwrap().path, path);
    assert_eq!(app.world().resource::<SceneEditorState>().selected_asset.as_deref(), Some(path));
}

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
    panels: Query<&Node, With<Panel>>,
    mut fields: Query<(Entity, &mut EditableText), With<PathInput>>,
    buttons: Query<(&Control, &EditorButtonClick), Changed<EditorButtonClick>>,
    mut focus: ResMut<InputFocus>,
    mut editor: ResMut<SceneEditorState>,
    mut session: ResMut<EditorAuthoringSession>,
    browser: Res<EditorGltfBrowserState>,
    mut open: MessageWriter<OpenAnimationController>,
    diagnostic: Option<Res<feathrise_editor_scene_model::embedded::overlays::ProjectAnimationDiagnostic>>,
    files: Option<Res<crate::ui::file_manager::FileWriteReservations>>,
    mut diagnostic_text: Query<&mut Text, With<DiagnosticText>>,
    mut current: Local<PanelState>,
) {
    let Ok(panel) = panels.single() else { return };
    let Ok((field, mut text)) = fields.single_mut() else { return };
    // 绑定只在普通摆放属性中出现。切换文档或进入帧属性后，不能沿用后台场景保留的选区。
    let target = selected_target(&browser, &session)
        .filter(|_| editor.open && !editor.new_scene_dialog_open && panel.display != Display::None);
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
            // 切换摆放或修订只换路径，沿用输入框已同步的字体和排版状态。
            replace_single_line_value(&mut text, record.asset_target.animation_controller().unwrap_or(""), usize::MAX);
        }
        current.0 = next;
        return; // 选择换代后不能把上一对象的释放消息写到新对象。
    }
    let Some((_, target)) = current.0.as_ref() else { return };
    let Some((&action, _)) = buttons.iter().find(|(_, click)| click.is_clicked()) else { return };
    if session.saving || editor.close_requested || text.is_composing() { return; }
    if matches!(action, Control::Apply | Control::UseSelected) && files.as_ref().is_some_and(|files| session.placement_file_locked(files)) {
        editor.status = crate::ui::file_manager::BLENDER_FILE_BLOCKER.into();
        return;
    }
    let draft = session.draft.as_mut().unwrap();
    let record = &mut draft.placements.placements[target.record_index];
    match action {
        Control::Focus => focus.set(field, FocusCause::Navigated),
        Control::Open => {
            if let Some(path) = record.asset_target.animation_controller() {
                open.write(OpenAnimationController { path: path.to_owned() });
            }
        }
        Control::Apply | Control::UseSelected => {
            let value = if matches!(action, Control::UseSelected) {
                let Some(path) = editor.selected_asset.as_ref().filter(|path| is_path(path)) else {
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
