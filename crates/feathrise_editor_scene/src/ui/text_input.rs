//! 官方文本输入的公共身份与快捷键保护；文字编辑完全交给 Bevy EditableText。

use bevy::prelude::*; // 注册系统与读取主窗口输入消息。
#[cfg(debug_assertions)]
use bevy::window::Ime; // 只观察事件种类，绝不复制或提交输入法文本。

pub(crate) fn install(app: &mut App) {
    // 空工作台和普通工程共用一套候选消息读取器。
    if !app.is_plugin_added::<feathrise_editor_input::EditorInputPlugin>() {
        app.add_plugins(feathrise_editor_input::EditorInputPlugin);
    }
    app.init_resource::<crate::resources::NewSceneForm>()
        .init_resource::<crate::resources::EditorStaticTextInputState>() // 静态字段首次初始化身份。
        .add_message::<feathrise_editor_ui::NumericInputSetValue>() // 独立F12安装时仍可请求公共数值框释放旧焦点。
        .add_systems(
            Update,
            (
                bevy::text::apply_text_edits.run_if(editor_text_runtime_ready),
                super::static_text_input::read_values,
            )
                .chain()
                .before(crate::SceneEditorSystemSet::Input),
        ) // 先用官方系统应用同帧队列，再让业务读取；避免最后一个字符或粘贴因保存/切页丢失。
        .add_systems(
            Update,
            super::static_text_input::sync_focus
                .after(crate::SceneEditorSystemSet::Presentation)
                .before(super::ime::sync_scene_editor_ime),
        ) // 业务焦点收口后再更新窗口输入法。
        .add_systems(
            Update,
            style_fields
                .after(crate::SceneEditorSystemSet::Presentation)
                .before(super::static_text_input::sync_focus),
        ); // 新建字段同帧补齐统一官方光标与选区。

    #[cfg(debug_assertions)]
    app.add_message::<bevy::input::keyboard::KeyboardInput>()
        .add_systems(Last, diagnose_new_scene_name_input); // 实机复现时只记录事件数量与焦点，不记录场景名称或输入内容。
} // 完成公共调度注册。

#[cfg(debug_assertions)]
#[allow(clippy::too_many_arguments)] // 同一条短日志对齐焦点、窗口事件、控件排版和业务写回。
fn diagnose_new_scene_name_input(
    editor: Res<crate::resources::SceneEditorState>,
    form: Res<crate::resources::NewSceneForm>,
    focus: Res<bevy::input_focus::InputFocus>,
    numeric: Res<feathrise_editor_ui::ActiveNumericInput>,
    names: Query<
        (
            Entity,
            &bevy::text::EditableText,
            &bevy::ui::ComputedNode,
            &bevy::text::TextLayoutInfo,
        ),
        With<crate::components::NewSceneNameText>,
    >,
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
    mut keyboard: MessageReader<bevy::input::keyboard::KeyboardInput>,
    mut ime: MessageReader<Ime>,
    mut previous: Local<
        Option<(
            Option<Entity>,
            crate::types::NewSceneInputField,
            Option<Entity>,
            usize,
            usize,
            bool,
            bool,
        )>,
    >,
) {
    let mut pressed = 0_u32;
    let mut with_text = 0_u32;
    for event in keyboard.read() {
        if event.state.is_pressed() {
            pressed += 1;
            with_text += u32::from(event.text.as_ref().is_some_and(|text| !text.is_empty()));
        }
    }
    let mut preedit = 0_u32;
    let mut commit = 0_u32;
    for event in ime.read() {
        preedit += u32::from(matches!(event, Ime::Preedit { .. }));
        commit += u32::from(matches!(event, Ime::Commit { .. }));
    }
    if !editor.open || !editor.new_scene_dialog_open {
        *previous = None;
        return;
    }
    let name = names.single().ok();
    let value_chars = name.as_ref().map_or(0, |(_, text, _, _)| {
        text.value().to_string().chars().count()
    });
    let caret_height = name
        .as_ref()
        .and_then(|(_, _, _, layout)| layout.cursor.map(|(_, rect)| rect.height()))
        .unwrap_or(0.0);
    let name_focused = name
        .as_ref()
        .is_some_and(|(entity, _, _, _)| focus.get() == Some(*entity));
    let window_focused = windows.single().is_ok_and(|window| window.focused);
    let signature = (
        focus.get(),
        form.input_field,
        numeric.entity,
        value_chars,
        form.name.chars().count(),
        window_focused,
        caret_height > 0.0,
    );
    if previous.as_ref() == Some(&signature) && pressed == 0 && preedit == 0 && commit == 0 {
        return;
    }
    *previous = Some(signature);
    info!(
        "[NEW_SCENE_INPUT] focus_name={} field={:?} keys={}/{} ime={}/{} text_chars={} model_chars={} numeric={} node_h={:.1} caret_h={:.1} window_focus={}",
        name_focused,
        form.input_field,
        pressed,
        with_text,
        preedit,
        commit,
        value_chars,
        form.name.chars().count(),
        numeric.entity.is_some(),
        name.as_ref().map_or(0.0, |(_, _, node, _)| node.size().y),
        caret_height,
        window_focused,
    ); // 若值已经增长而界面仍空，排查渲染；若 keys=0，排查 Winit/窗口焦点。
}

pub(crate) use feathrise_editor_input::text::style_fields;

fn editor_text_runtime_ready(
    editor: Res<crate::resources::SceneEditorState>,
    fonts: Option<Res<bevy::text::FontCx>>,
    layout: Option<Res<bevy::text::LayoutCx>>,
    clipboard: Option<Res<bevy::clipboard::Clipboard>>,
) -> bool {
    // 纯业务测试没有完整字体运行时，不能执行布局驱动。
    editor.open && fonts.is_some() && layout.is_some() && clipboard.is_some() // 正式F12仅把官方编辑应用提前到业务输入前，PostUpdate仍负责正常绘制与候选位置。
} // 不创建第二套编辑算法，也不影响F12关闭时的主菜单输入。

pub(crate) use crate::components::EditorTextInput; // 保留各字段共享的组件导入路径。
pub(crate) use crate::resources::EditorTextInputGuard; // 资源声明集中在资源层。

#[cfg(test)]
pub(crate) use feathrise_editor_input::text::collect_ime_guard;

pub(crate) use feathrise_editor_ui::single_line_input;

pub(crate) use feathrise_editor_ui::replace_single_line_value;

#[cfg(test)] // 验证生产调度中的队列应用、中文过滤和业务读取顺序。
mod tests {
    // 不启动游戏、不访问系统剪贴板内容。
    use super::*; // 使用正式安装入口和字段配置。
    use crate::components::NewSceneNameText; // 正式场景名称输入实体。
    use crate::resources::{NewSceneForm, SceneBrowserState, SceneEditorState}; // 场景名称与弹框数据。
    use bevy::text::{EditableText, EditableTextFilter, FontCx, LayoutCx, TextEdit}; // 测试真实官方编辑队列。

    #[test] // 最后一个字与业务确认同帧时不能读取上一帧旧值。
    fn official_queued_text_and_completed_paste_reach_business_before_input() {
        let mut app = App::new(); // 无窗口ECS文本测试。
        app.insert_resource(SceneEditorState {
            open: true,
            new_scene_dialog_open: true,
            ..default()
        });
        app.insert_resource(NewSceneForm {
            name: "开封".to_owned(),
            ..default()
        }); // 模拟已打开新场景表单。
        app.init_resource::<SceneBrowserState>()
            .init_resource::<feathrise_editor_ui::ActiveNumericInput>()
            .init_resource::<feathrise_editor_core::PresetWorkspaceState>(); // 固定业务绑定资源。
        app.init_resource::<FontCx>()
            .init_resource::<LayoutCx>()
            .init_resource::<bevy::clipboard::Clipboard>(); // 只准备官方编辑后端，不读写剪贴板。
        install(&mut app); // 必须使用生产系统链验证先应用、后读取。
        let input = app
            .world_mut()
            .spawn((
                single_line_input("", 48),
                EditorTextInput,
                NewSceneNameText,
                EditableTextFilter::new(|c| !c.is_control()),
            ))
            .id(); // 正式单行过滤与长度配置。
        app.update(); // 首帧建立可见字段会话并恢复开封初值。
        let editor_tick = app.world().resource_ref::<SceneEditorState>().last_changed();
        app.world_mut()
            .get_mut::<EditableText>(input)
            .unwrap()
            .queue_edit(TextEdit::Insert("城郊".into())); // 同帧普通Unicode末字。
        app.update(); // 官方先处理队列，业务随后读取完整值。
        assert_eq!(
            app.world().resource::<NewSceneForm>().name,
            "开封城郊"
        ); // 不遗漏最后一个字，也不让控制字符进入名称。
        app.world_mut()
            .get_mut::<EditableText>(input)
            .unwrap()
            .pending_paste = Some(bevy::clipboard::ClipboardRead::Ready(Ok("河道".to_owned()))); // 注入已完成读取，避免接触用户真实剪贴板。
        app.update(); // 官方正常消费完成的粘贴票据。
        assert_eq!(
            app.world().resource::<NewSceneForm>().name,
            "开封城郊河道"
        ); // 粘贴与普通文字同样在业务提交前可见。
        let notes = app.world_mut()
            .spawn((EditableText::default(), EditorTextInput, crate::components::NewSceneNotesText))
            .id();
        app.world_mut().resource_mut::<bevy::input_focus::InputFocus>()
            .set(notes, bevy::input_focus::FocusCause::Navigated);
        app.update();
        app.world_mut().get_mut::<EditableText>(notes).unwrap()
            .queue_edit(TextEdit::Insert("北门".into()));
        app.update();
        assert_eq!(app.world().resource::<NewSceneForm>().notes, "北门");
        assert_eq!(app.world().resource::<NewSceneForm>().name, "开封城郊河道");
        // 输入只更新表单，其他依赖编辑器会话的界面无需跟随每个字符刷新。
        assert_eq!(app.world().resource_ref::<SceneEditorState>().last_changed(), editor_tick);
        let form_tick = app.world().resource_ref::<NewSceneForm>().last_changed();
        app.update();
        assert_eq!(app.world().resource_ref::<NewSceneForm>().last_changed(), form_tick);
    } // 正式调度与粘贴顺序回归完成。
} // 所有测试均不创建原生窗口。
