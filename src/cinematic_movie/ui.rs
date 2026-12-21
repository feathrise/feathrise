//! 宣传片对话框用当前场景填初值，普通导出确认文件、场景和画质即可。
mod task;
pub(super) use task::refresh_task;

use super::*;
use bevy::{
    input::mouse::{MouseScrollUnit, MouseWheel},
    input_focus::{InputFocus, tab_navigation::TabIndex},
    text::EditableText,
    ui::{FocusPolicy, RelativeCursorPosition},
    window::{PrimaryWindow, RawHandleWrapper},
};
use feathrise_editor_scene::workbench::WorkbenchHeader;
use feathrise_editor_ui::{EditorButtonClick, InteractionButton, UiInteraction, colors as c};
use std::collections::BTreeMap;

#[derive(Component)]
pub(super) struct Panel;
#[derive(Component)]
pub(super) struct Body;
#[derive(Component)]
pub(crate) struct MovieLogHost;
#[derive(Component)]
pub(super) struct Status;
#[derive(Component, Clone, Copy)]
pub(super) enum Section {
    Settings,
    Advanced,
    Task,
    Log,
    Latest,
    Meter,
    Choices,
    Output,
}
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    Options,
    BrowseOutput,
    Export,
    Replace,
    Close,
    Back,
    Retry,
    RevealOutput,
    Logs,
}
#[derive(Component)]
pub(super) struct ButtonLabel(Action);
#[derive(Component, Default)]
pub(super) struct ChoiceRow(Option<MovieChoicePrompt>);
#[derive(Component)]
pub(super) struct ChoiceButton {
    key: String,
    id: String,
}
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Field {
    File,
    Size,
    Fps,
    Hold,
    Scene,
    Instance,
    Choices,
    Sound,
    Encoder,
}

fn label(font: &Handle<Font>, value: &str) -> impl Bundle {
    (
        Text::new(value),
        TextFont {
            font: font.clone().into(),
            font_size: 13.0.into(),
            ..default()
        },
        TextColor(c::TEXT_PRIMARY),
        Pickable::IGNORE,
    )
}
pub(super) fn open(
    mut commands: Commands,
    mut requests: MessageReader<OpenCinematicExport>,
    mut state: ResMut<MoviePanel>,
    picker: NonSend<MovieOutputPicker>,
    header: Query<Entity, With<WorkbenchHeader>>,
    mut existing: Query<&mut Node, With<Panel>>,
    mut entries: Query<(&Field, &mut EditableText)>,
    mut scroll: Query<&mut ScrollPosition, With<Body>>,
    assets: Res<AssetServer>,
) {
    let Some(request) = requests.read().last().cloned() else {
        return;
    };
    // 另存为只属于打开它的表单，等待原生窗口关闭后才接纳其他演出。
    if state.running.is_some() || picker.0.is_some() {
        return;
    }
    let Ok(header) = header.single() else { return };
    let output = crate::project::display_path(&state.project.root.join(movie_filename(&request.name)));
    let font = feathrise_editor_core::editor_font(&assets, feathrise_editor_core::FONT_PATH);
    let scene = request.scene.clone().unwrap_or_default();
    state.document = Some(request);
    state.task = None;
    state.advanced = false;
    state.replace = false;
    state.logs_open = false;
    state.form_error.clear();
    // 共享终端会临时挂在此面板下。关窗只隐藏外壳，日志路由可以把同一个终端安全移回工作台。
    if let Ok(mut panel) = existing.single_mut() {
        panel.display = Display::Flex;
        for (field, mut entry) in &mut entries {
            entry.clear();
            entry.editor.set_text(field.initial(&output, &scene));
        }
        if let Ok(mut scroll) = scroll.single_mut() {
            scroll.y = 0.;
        }
        return;
    }
    let backdrop = Node {
        position_type: PositionType::Absolute,
        left: px(0),
        top: px(0),
        width: Val::Vw(100.),
        height: Val::Vh(100.),
        justify_content: JustifyContent::Center,
        align_items: AlignItems::Center,
        ..default()
    };
    let panel = Node {
        width: Val::Vw(92.),
        max_width: px(680),
        max_height: Val::Vh(92.),
        ..feathrise_editor_ui::dialog_panel_node()
    };
    commands.entity(header).with_children(|header| {
        header
            .spawn((
                Panel,
                Name::new("CinematicExportDialog"),
                GlobalZIndex(4480),
                FocusPolicy::Block,
                UiInteraction::None,
                backdrop,
                BackgroundColor(c::DIALOG_BACKDROP),
            ))
            .with_children(|overlay| {
                overlay
                    .spawn((
                        panel,
                        BackgroundColor(c::DIALOG_BG),
                        BorderColor::all(c::DIALOG_BORDER),
                        FocusPolicy::Block,
                    ))
                    .with_children(|panel| export_form(panel, &font, &output, &scene));
            });
    });
}

fn export_form(panel: &mut ChildSpawnerCommands, font: &Handle<Font>, output: &str, scene: &str) {
    panel
        .spawn((
            Node { justify_content: JustifyContent::SpaceBetween, ..feathrise_editor_ui::dialog_header_node() },
            BackgroundColor(c::DIALOG_HEADER_BG),
            BorderColor::all(c::DIALOG_BORDER),
        ))
        .with_children(|header| {
            header.spawn(label(font, "导出宣传片 · H.264 MP4"));
            task::elapsed(header, font);
        });
    let fields = [
        (Field::File, "输出文件"),
        (Field::Scene, "场景 ID（可留空）"),
        (Field::Size, "画面尺寸"),
        (Field::Fps, "每秒帧数"),
    ];
    let advanced = [
        (Field::Hold, "每句对白停留（秒）"),
        (Field::Instance, "子场景实例（可选）"),
        (Field::Sound, "配乐文件（可选）"),
        (Field::Encoder, "FFmpeg 路径（可选）"),
        (Field::Choices, "Yarn 分支 JSON"),
    ];
    // 设置和任务共用一个正文滚动容器。短窗里的阶段详情与日志不会挤出标题或底栏。
    panel
        .spawn((
            Body, feathrise_editor_ui::EditorScrollArea,
            RelativeCursorPosition::default(),
            ScrollPosition::default(),
            Node {
                max_height: Val::Vh(70.),
                min_height: px(0),
                overflow: Overflow::scroll_y(),
                ..feathrise_editor_ui::dialog_body_node()
            },
        ))
        .with_children(|body| {
            body.spawn((Section::Settings, column(Display::Flex, 8.))).with_children(|settings| {
                for (index, (field, title)) in fields.into_iter().enumerate() {
                    field_row(settings, font, index, field, title, field.initial(output, scene));
                }
                settings.spawn((Section::Advanced, column(Display::None, 8.))).with_children(|group| {
                    for (index, (field, title)) in advanced.into_iter().enumerate() {
                        field_row(group, font, fields.len() + index, field, title, field.initial(output, scene));
                    }
                });
                settings.spawn((
                    Status,
                    Name::new("CinematicExportStatus"),
                    label(font, ""),
                    TextLayout::linebreak(bevy::text::LineBreak::WordOrCharacter),
                    Node { flex_shrink: 0., ..default() },
                ));
            });
            task::mount(body, font);
        });
    panel
        .spawn((
            feathrise_editor_ui::dialog_footer_node(),
            BorderColor::all(c::DIALOG_BORDER),
        ))
        .with_children(|row| {
            task::footer_note(row, font);
            for (action, name, title) in [
                (Action::Options, "CinematicExportOptions", "高级设置"),
                (Action::Replace, "CinematicExportReplace", "允许覆盖：关"),
                (Action::Close, "CinematicExportClose", "关闭 (Esc)"),
                (Action::Export, "CinematicExportStart", "导出 MP4"),
                (Action::Back, "CinematicExportBack", "返回设置"),
                (Action::Retry, "CinematicExportRetry", "重新导出"),
                (Action::RevealOutput, "CinematicExportRevealOutput", "在文件夹中显示"),
            ] {
                button(row, font, action, name, title);
            }
        });
}

fn column(display: Display, gap: f32) -> Node {
    Node {
        display,
        width: percent(100),
        min_width: px(0),
        flex_direction: FlexDirection::Column,
        flex_shrink: 0.,
        row_gap: px(gap),
        ..default()
    }
}

fn button(
    parent: &mut ChildSpawnerCommands,
    font: &Handle<Font>,
    action: Action,
    name: &'static str,
    title: &str,
) {
    let style = feathrise_editor_ui::dialog_button_style(matches!(action, Action::Export | Action::Retry | Action::RevealOutput));
    parent.spawn((
        action,
        Name::new(name),
        InteractionButton,
        style.node,
        style.colors,
        BackgroundColor(style.colors.normal),
        BorderColor::all(c::DIALOG_BORDER),
    )).with_child((ButtonLabel(action), label(font, title)));
}

impl Field {
    fn initial<'a>(self, output: &'a str, scene: &'a str) -> &'a str {
        match self {
            Self::File => output,
            Self::Scene => scene,
            Self::Size => "1920x1080",
            Self::Fps => "30",
            Self::Hold => "2",
            Self::Choices => "{}",
            _ => "",
        }
    }
}

fn field_row(
    p: &mut ChildSpawnerCommands,
    font: &Handle<Font>,
    index: usize,
    field: Field,
    title: &str,
    value: &str,
) {
    p.spawn(Node {
        align_items: AlignItems::Center,
        column_gap: px(8),
        min_height: px(29),
        flex_shrink: 0.,
        ..default()
    })
    .with_children(|row| {
        row.spawn((
            label(font, title),
            Node {
                width: px(168),
                flex_shrink: 0.,
                ..default()
            },
        ));
        let input = Node {
            flex_grow: 1.,
            flex_basis: px(0),
            height: px(29),
            min_width: px(0),
            padding: UiRect::axes(px(6), px(4)),
            overflow: Overflow::clip_x(),
            border: UiRect::all(px(1)),
            ..default()
        };
        row.spawn((
            field,
            Name::new(format!("CinematicExport{field:?}")),
            feathrise_editor_core::EditorTextInput,
            EditableText {
                allow_newlines: false,
                ..EditableText::new(value)
            },
            TabIndex(index as i32),
            input,
            TextFont {
                font: font.clone().into(),
                font_size: 13.0.into(),
                ..default()
            },
            TextColor(c::TEXT_PRIMARY),
            TextLayout::no_wrap(),
            BackgroundColor(c::INPUT_BG),
            BorderColor::all(c::COPPER_BORDER_WEAK),
        ));
        if field == Field::File {
            button(row, font, Action::BrowseOutput, "CinematicExportBrowseOutput", "浏览…");
        }
    });
}

pub(super) fn actions(
    mut state: ResMut<MoviePanel>,
    mut picker: NonSendMut<MovieOutputPicker>,
    windows: Query<&RawHandleWrapper, With<PrimaryWindow>>,
    buttons: Query<(&Action, &EditorButtonClick), Changed<EditorButtonClick>>,
    fields: Query<(Entity, &Field, &EditableText)>,
    mut panels: Query<&mut Node, With<Panel>>,
    channel: Option<Res<ProjectLogChannel>>,
    mut keys: ResMut<ButtonInput<KeyCode>>,
    mut focus: ResMut<InputFocus>,
    mut overlay: Option<ResMut<feathrise_editor_core::EditorHostOverlay>>,
    mut guard: Option<ResMut<feathrise_editor_core::EditorTextInputGuard>>,
) {
    if state.document.is_none() {
        return;
    }
    let action = if keys.just_pressed(KeyCode::Escape) {
        Some(Action::Close)
    } else {
        buttons
            .iter()
            .find_map(|(action, click)| click.is_clicked().then_some(*action))
    };
    // 官方字段已接收本帧文字。直到关闭释放帧结束前，快捷键和鼠标仍由当前浮层持有。
    if let Some(overlay) = &mut overlay {
        overlay.active = true;
    }
    if let Some(guard) = &mut guard {
        guard.block_shortcuts = true;
    }
    let edges: Vec<_> = keys
        .get_just_pressed()
        .chain(keys.get_just_released())
        .copied()
        .collect();
    for key in edges {
        keys.clear_just_pressed(key);
        keys.clear_just_released(key);
    }
    let Some(action) = action else { return };
    if let Some(dialog) = &picker.0 {
        if action == Action::Close { dialog.cancel(); }
        return;
    }
    if state.task.is_none() && fields.iter().any(|(_, _, t)| {
        t.is_composing() || t.pending_paste.is_some() || !t.pending_edits.is_empty()
    }) {
        state.form_error = "请先完成当前输入。".into();
        return;
    }
    if action == Action::Logs && state.task.is_some() {
        state.logs_open = !state.logs_open;
        return;
    }
    if let Some(job) = &mut state.running {
        if action == Action::Close {
            job.cancel_requested = true;
            job.control.cancel();
        }
        return;
    }
    if focus.get().is_some_and(|id| fields.contains(id)) {
        focus.clear();
    }
    match action {
        Action::Close => {
            for mut panel in &mut panels {
                panel.display = Display::None;
            }
            state.document = None;
            state.task = None;
        }
        Action::Options if state.task.is_none() => state.advanced = !state.advanced,
        Action::BrowseOutput if state.task.is_none() => {
            let owner = windows.single().ok().and_then(crate::workspace_window::primary_hwnd).unwrap_or(0);
            let raw = fields.iter().find(|(_, field, _)| **field == Field::File)
                .map(|(_, _, field)| field.value().to_string()).unwrap_or_default();
            let path = state.project.root.join(if raw.trim().is_empty() {
                movie_filename(&state.document.as_ref().unwrap().name)
            } else {
                PathBuf::from(raw.trim())
            });
            let initial = PathBuf::from(crate::project::display_path(&path));
            match FolderPicker::start_movie_save(owner, initial) {
                Ok(dialog) => {
                    picker.0 = Some(dialog);
                    state.form_error.clear();
                }
                Err(error) => state.form_error = error,
            }
        }
        Action::Replace if state.task.is_none() => state.replace = !state.replace,
        Action::Export if state.task.is_none() => {
            let values = fields
                .iter()
                .map(|(_, &k, v)| (k, v.value().to_string()))
                .collect();
            match options(&state, &values) {
                Ok(v) => launch(&mut state, v, channel.as_deref()),
                Err(error) => state.form_error = error,
            }
        }
        Action::Back => {
            state.task = None;
            state.logs_open = false;
        }
        Action::Retry => {
            if let Some(task) = &state.task
                && matches!(task.outcome(), Some(Finished::Failed(_) | Finished::Cancelled))
            {
                let options = task.options.clone();
                launch(&mut state, options, channel.as_deref());
            }
        }
        Action::RevealOutput => {
            if let Some(task) = &mut state.task
                && task.revealing.is_none()
                && let Some(Finished::Export(ExportResult::Written { path, .. })) = task.outcome()
            {
                // 采用发布回执的实际路径，将文件检查和系统窗口启动交给后台。
                let path = path.clone();
                task.reveal_error = None;
                task.revealing = Some(IoTaskPool::get().spawn(async move {
                    feathrise_editor_external_files::system_file_browser::reveal_file(&path)
                }));
            }
        }
        _ => {}
    }
}

pub(super) fn poll_picker(
    mut state: ResMut<MoviePanel>,
    mut picker: NonSendMut<MovieOutputPicker>,
    mut fields: Query<(&Field, &mut EditableText)>,
) {
    let Some(result) = picker.0.as_mut().and_then(FolderPicker::poll) else { return; };
    picker.0 = None;
    state.set_changed();
    if state.document.is_none() || state.task.is_some() {
        return;
    }
    match result {
        Ok(Some(path)) => {
            // 系统对话框只回填路径。导出、扩展名检查和覆盖仍走原有提交流程。
            let mut path = PathBuf::from(path);
            if path.extension().is_none() { path.set_extension("mp4"); }
            if let Some((_, mut entry)) = fields.iter_mut().find(|(field, _)| **field == Field::File) {
                entry.clear();
                entry.editor.set_text(&crate::project::display_path(&path));
            }
        }
        Ok(None) => {}
        Err(error) => state.form_error = error,
    }
}

fn movie_filename(title: &str) -> PathBuf {
    // 演出标题可含路径分隔符等字符，转换后只生成工程目录下的一个文件名。
    let title = title.replace(|c: char| c.is_control() || r#"\/<>:"|?*"#.contains(c), "_");
    let title = title.trim_matches(|c: char| c == '.' || c.is_whitespace());
    if PathBuf::from(title).extension().is_some_and(|ext| ext.eq_ignore_ascii_case("mp4")) {
        return title.into();
    }
    let title = if title.is_empty() { "宣传片" } else { title };
    format!("{title}.mp4").into()
}

pub(super) fn scroll(
    state: Res<MoviePanel>,
    mut wheel: MessageReader<MouseWheel>,
    mut bodies: Query<(&RelativeCursorPosition, &ComputedNode, &mut ScrollPosition), With<Body>>,
    log_host: Query<&RelativeCursorPosition, With<MovieLogHost>>,
) {
    let (lines, pixels) = wheel.read().filter(|wheel| wheel.y.is_finite()).fold(
        (0., 0.),
        |(lines, pixels), wheel| match wheel.unit {
            MouseScrollUnit::Line => (lines + wheel.y, pixels),
            MouseScrollUnit::Pixel => (lines, pixels + wheel.y),
        },
    );
    if state.document.is_none() || (lines == 0. && pixels == 0.)
        || (state.shows_log() && log_host.single().is_ok_and(|cursor| cursor.cursor_over()))
    {
        return;
    }
    if let Ok((cursor, node, mut scroll)) = bodies.single_mut()
        && cursor.cursor_over()
    {
        let scale = node.inverse_scale_factor();
        let max = ((node.content_size().y - node.size().y) * scale).max(0.);
        scroll.y = (scroll.y - lines * 24. - pixels * scale).clamp(0., max);
    }
}
fn options(state: &MoviePanel, fields: &BTreeMap<Field, String>) -> Result<Options, String> {
    let asset = state.document.as_ref().ok_or("没有打开演出")?;
    let value = |f| fields.get(&f).map_or("", |s| s.trim());
    let opt = |f| {
        let s = value(f);
        (!s.is_empty()).then(|| s.to_owned())
    };
    let (w, h) = value(Field::Size)
        .split_once(['x', 'X', '×'])
        .ok_or("画面尺寸示例为 1920x1080")?;
    let settings = MovieSettings {
        width: w.trim().parse().map_err(|_| "宽度无效")?,
        height: h.trim().parse().map_err(|_| "高度无效")?,
        fps: value(Field::Fps).parse().map_err(|_| "帧率无效")?,
        seconds_per_line: value(Field::Hold).parse().map_err(|_| "对白时长无效")?,
        instance: opt(Field::Instance),
        choices: serde_json::from_str(opt(Field::Choices).as_deref().unwrap_or("{}"))
            .map_err(|e| format!("Yarn 分支 JSON：{e}"))?,
    };
    settings.validate()?;
    if value(Field::File).is_empty() {
        return Err("请填写输出 MP4 文件路径".into());
    }
    Ok(Options {
        asset: asset.asset_path.clone(),
        root: asset.asset_root.clone(),
        output: value(Field::File).into(),
        scene: opt(Field::Scene),
        settings,
        ffmpeg: opt(Field::Encoder).map(Into::into),
        sound: opt(Field::Sound).map(|p| state.project.root.join(p)),
        replace: state.replace,
    })
}

/// 直接展示当前 Yarn 程序开放的按钮。选择稳定行 ID 后继续同一导出配置，先前选择仍保留。
pub(super) fn choice_buttons(
    mut commands: Commands,
    state: Res<MoviePanel>,
    mut rows: Query<(Entity, &mut ChoiceRow)>,
    assets: Res<AssetServer>,
) {
    if !state.is_changed() {
        return;
    }
    let choice = state.task.as_ref().and_then(MovieTask::choice);
    for (row, mut rendered) in &mut rows {
        if rendered.0.as_ref() == choice {
            continue;
        }
        rendered.0 = choice.cloned();
        commands.entity(row).despawn_children();
        if let Some(prompt) = choice {
            let font =
                feathrise_editor_core::editor_font(&assets, feathrise_editor_core::FONT_PATH);
            commands.entity(row).with_children(|row| {
                for option in &prompt.options {
                    let style = feathrise_editor_ui::dialog_button_style(true);
                    row.spawn((
                        ChoiceButton {
                            key: prompt.key.clone(),
                            id: option.id.clone(),
                        },
                        InteractionButton,
                        style.node,
                        style.colors,
                        BackgroundColor(style.colors.normal),
                        BorderColor::all(c::DIALOG_BORDER),
                    ))
                    .with_child(label(&font, &option.text));
                }
            });
        }
    }
}
pub(super) fn select_choice(
    mut state: ResMut<MoviePanel>,
    buttons: Query<(&ChoiceButton, &EditorButtonClick), Changed<EditorButtonClick>>,
    mut fields: Query<(&Field, &mut EditableText)>,
    mut focus: ResMut<InputFocus>,
    channel: Option<Res<ProjectLogChannel>>,
) {
    if state.document.is_none() || state.running.is_some() {
        return;
    }
    let Some(task) = &state.task else { return; };
    let Some(prompt) = task.choice() else { return; };
    let Some((selection, _)) = buttons.iter().find(|(choice, action)| {
        action.is_clicked() && prompt.key == choice.key
    }) else {
        return;
    };
    focus.clear();
    let mut options = task.options.clone();
    options.settings.choices.insert(selection.key.clone(), selection.id.clone());
    if let Some((_, mut entry)) = fields.iter_mut().find(|(field, _)| **field == Field::Choices) {
        entry.clear();
        entry.editor.set_text(&serde_json::json!(options.settings.choices).to_string());
    }
    launch(&mut state, options, channel.as_deref());
}

pub(super) fn refresh(
    state: Res<MoviePanel>,
    picker: NonSend<MovieOutputPicker>,
    mut query: Query<&mut Text, With<Status>>,
    mut labels: Query<(&ButtonLabel, &mut Text), Without<Status>>,
    mut groups: Query<(&Section, &mut Node)>,
    mut buttons: Query<(&Action, &mut Node), Without<Section>>,
    mut scroll: Query<&mut ScrollPosition, With<Body>>,
    mut previous_task: Local<Option<Instant>>,
) {
    if state.document.is_none() || !state.is_changed() {
        return;
    }
    let started = state.task.as_ref().map(|task| task.started);
    if started != *previous_task {
        if let Ok(mut scroll) = scroll.single_mut() { scroll.y = 0.; }
        *previous_task = started;
    }
    let settings = state.task.is_none();
    let outcome = state.task.as_ref().and_then(MovieTask::outcome);
    let written = matches!(outcome, Some(Finished::Export(ExportResult::Written { .. })));
    let retry = matches!(outcome, Some(Finished::Failed(_) | Finished::Cancelled));
    for (group, mut node) in &mut groups {
        let show = match group {
            Section::Settings => settings,
            Section::Advanced => settings && state.advanced,
            Section::Task => !settings,
            Section::Log => state.shows_log(),
            Section::Latest => state.task.is_some() && !state.logs_open,
            Section::Meter => outcome.is_none() && state.task.as_ref().is_some_and(|task| matches!(task.phase, Phase::Encode { .. })),
            Section::Choices => state.task.as_ref().and_then(MovieTask::choice).is_some(),
            Section::Output => written,
        };
        display(&mut node, show);
    }
    for (action, mut node) in &mut buttons {
        display(&mut node, match action {
            Action::Close => true,
            Action::Options | Action::BrowseOutput | Action::Replace | Action::Export => settings,
            Action::Back => outcome.is_some() && !written,
            Action::Retry => retry,
            Action::RevealOutput => written,
            Action::Logs => !settings,
        });
    }
    for mut t in &mut query {
        if t.as_str() != state.form_error {
            t.0.clone_from(&state.form_error);
        }
    }
    for (ButtonLabel(action), mut t) in &mut labels {
        let title = match action {
            Action::BrowseOutput if picker.0.is_some() => "正在选择…",
            Action::BrowseOutput => "浏览…",
            Action::Options if state.advanced => "收起高级设置",
            Action::Options => "高级设置",
            Action::Replace if state.replace => "允许覆盖：开",
            Action::Replace => "允许覆盖：关",
            Action::Close if state.running.as_ref().is_some_and(|job| job.cancel_requested) => "正在取消…",
            Action::Close if state.running.is_some() => "取消导出 (Esc)",
            Action::Close => "关闭 (Esc)",
            Action::Export => "导出 MP4",
            Action::Back => "返回设置",
            Action::Retry => "重新导出",
            Action::RevealOutput if state.task.as_ref().is_some_and(|task| task.revealing.is_some()) => "正在定位…",
            Action::RevealOutput => "在文件夹中显示",
            Action::Logs if state.logs_open => "收起任务日志",
            Action::Logs => "展开任务日志",
        };
        if t.as_str() != title {
            t.0 = title.into();
        }
    }
}

fn display(node: &mut Node, show: bool) {
    let display = if show { Display::Flex } else { Display::None };
    if node.display != display { node.display = display; }
}
