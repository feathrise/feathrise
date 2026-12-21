//! 文件窗口复用作者字体、暗色面板和释放点击；每窗固定六十四行，不随目录大小增加实体。

use feathrise_editor_file_manager_model::{components::*, resources::FileManagerState, types::{FILE_LIST_PADDING, FILE_RESIZE_EDGE, FILE_ROW_HEIGHT, FILE_ROW_SLOTS, FileAction, FileWindow}};
use feathrise_editor_scene_model::{input::EditorAction, workbench::{SceneEditorRoot, EditorTooltipTarget, TooltipAction, WorkbenchFloatingPanel}};
use feathrise_editor_core::FONT_PATH;
use feathrise_editor_ui::colors;
use bevy::{math::BVec2, prelude::*, ui::{FocusPolicy, IgnoreScroll, RelativeCursorPosition}, input_focus::tab_navigation::TabIndex};
use feathrise_editor_ui::{InteractionButton, UiInteraction, metrics, window_caption_icons::{WindowCaptionIcon, icon_frame}};

pub(super) fn label(value: &str, font: &Handle<Font>) -> impl Bundle {
    (Text::new(value), TextFont { font: font.clone().into(), font_size: metrics::FONT_CONTROL.into(), ..default() },
        TextColor(colors::TEXT_PRIMARY), TextLayout::no_wrap(), FocusPolicy::Pass, Pickable::IGNORE)
}

fn icon(image: Handle<Image>) -> impl Bundle {
    // 文件图标复用原树形列表资产，不再依赖中文字体是否覆盖特殊符号。
    (ImageNode { image, color: colors::TEXT_PRIMARY, ..default() },
        Node { width: px(16), height: px(16), flex_shrink: 0., ..default() }, Pickable::IGNORE, FocusPolicy::Pass)
}

fn button_frame<'a>(parent: &'a mut ChildSpawnerCommands, window: Option<u64>, action: FileAction, padding: f32) -> EntityCommands<'a> {
    parent.spawn((InteractionButton, FileManagerButton { window, action },
        Node { height: px(26), min_width: px(26), flex_shrink: 0., align_items: AlignItems::Center,
            justify_content: JustifyContent::Center, padding: UiRect::horizontal(px(padding)), border: UiRect::all(px(1)),
            border_radius: BorderRadius::all(px(3)), ..default() },
        BackgroundColor(colors::BUTTON_DEV_SMALL_NORMAL), BorderColor::all(colors::COPPER_BORDER_WEAK)))
}

fn button(parent: &mut ChildSpawnerCommands, font: &Handle<Font>, window: Option<u64>, action: FileAction) {
    button_frame(parent, window, action, 6.)
        .with_child((ButtonLabel(action), label(action.label(false), font)));
}

fn maximize_button(parent: &mut ChildSpawnerCommands, window: &FileWindow) {
    button_frame(parent, Some(window.id), FileAction::Maximize, 0.)
        .with_children(|button| {
            // 两种字形共用一个点击区域及 16px 图标槽。
            for (maximized, glyph) in [(false, WindowCaptionIcon::Maximize), (true, WindowCaptionIcon::Restore)] {
                let mut node = icon_frame();
                if maximized != window.maximized { node.display = Display::None; }
                button.spawn((FileWindowMaximizeIcon { window: window.id, maximized }, node, Pickable::IGNORE))
                    .with_children(|icon| {
                        for stroke in glyph.strokes() { icon.spawn(stroke); }
                    });
            }
        });
}

fn input(parent: &mut ChildSpawnerCommands, font: &Handle<Font>, marker: impl Bundle, value: &str) -> Entity {
    parent.spawn((marker, feathrise_editor_core::EditorTextInput, TabIndex(0), FocusPolicy::Block,
        feathrise_editor_ui::single_line_input(value, 4096), bevy::text::EditableTextFilter::new(|character| !character.is_control()),
        bevy::text::TextCursorStyle::default(), TextLayout::no_wrap(),
        Node { height: px(28), min_width: px(0), flex_grow: 1., flex_basis: px(0),
            padding: UiRect::horizontal(px(6)), border: UiRect::all(px(1)), overflow: Overflow::clip(), ..default() },
        BackgroundColor(colors::INPUT_BG), BorderColor::all(colors::COPPER_BORDER_WEAK),
        TextFont { font: font.clone().into(), font_size: metrics::FONT_CONTROL.into(), ..default() }, TextColor(colors::TEXT_VALUE))).id()
}

pub(super) fn mount(
    mut commands: Commands,
    roots: Query<Entity, With<SceneEditorRoot>>,
    windows: Query<(Entity, &FileWindowRoot)>,
    tasks: Query<(Entity, &FileTaskButton)>,
    strips: Query<Entity, With<FileWindowStrip>>,
    dialogs: Query<(), With<NameDialog>>,
    project_backdrop: Query<Entity, With<ProjectPickerBackdrop>>,
    state: Res<FileManagerState>,
    assets: Res<AssetServer>,
) {
    let Ok(root) = roots.single() else { return; };
    let font = feathrise_editor_core::editor_font(&assets, FONT_PATH);
    let folder_image: Handle<Image> = assets.load("icons/editor/tree_folder.png");
    let file_image: Handle<Image> = assets.load("icons/editor/tree_file.png");
    let refresh_image: Handle<Image> = assets.load(feathrise_editor_file_manager_model::asset_icons::REFRESH);
    // 工程选择沿用模态表单行为。遮挡层放在普通文件窗上方，保留当前选择窗的拖动和缩放。
    match (state.project_picker_id().is_some() && !state.suspended, project_backdrop.single().ok()) {
        (true, None) => {
            commands.entity(root).with_child((ProjectPickerBackdrop, WorkbenchFloatingPanel, GlobalZIndex(424),
                FocusPolicy::Block, UiInteraction::default(), RelativeCursorPosition::default(),
                Node { position_type: PositionType::Absolute, width: percent(100), height: percent(100),
                    left: px(0), top: px(0), ..default() }));
        }
        (false, Some(entity)) => { commands.entity(entity).despawn(); }
        _ => {}
    }
    if dialogs.is_empty() {
        let arrow = assets.load(feathrise_editor_ui::menu_style::ARROW_ICON);
        commands.entity(root).with_children(|parent| {
            super::context_menu::mount(parent, &font, &arrow);
            // 确认期间由透明背景接管空白点击；不能仅靠业务鼠标门让官方文本焦点落到背后的文件。
            parent.spawn((NameDialogBackdrop, WorkbenchFloatingPanel, GlobalZIndex(428), FocusPolicy::Block, UiInteraction::default(),
                Node { display: Display::None, position_type: PositionType::Absolute, left: px(0), top: px(0), width: percent(100), height: percent(100), ..default() }));
            parent.spawn((NameDialog, WorkbenchFloatingPanel, GlobalZIndex(429), FocusPolicy::Block, UiInteraction::default(),
                Node { display: Display::None, position_type: PositionType::Absolute, width: px(440), min_height: px(150),
                    flex_direction: FlexDirection::Column, padding: UiRect::all(px(12)), row_gap: px(12), border: UiRect::all(px(1)),
                    border_radius: BorderRadius::all(px(3)), ..default() },
                BackgroundColor(feathrise_editor_ui::colors::DIALOG_BG), BorderColor::all(feathrise_editor_ui::colors::DIALOG_BORDER)))
                .with_children(|dialog| {
                    dialog.spawn((NameDialogTitle, label("文件操作", &font), Node { min_height: px(26), ..default() }));
                    dialog.spawn((NameDialogBody, ScrollPosition::default(), feathrise_editor_ui::EditorScrollArea,
                        Node { display: Display::None, width: percent(100), min_height: px(0), max_height: px(240),
                            flex_direction: FlexDirection::Column, flex_shrink: 1., overflow: Overflow::scroll_y(), ..default() }))
                        .with_children(|body| {
                            body.spawn((NameDialogBodyText, label("", &font), Node { width: percent(100), min_width: px(0), flex_shrink: 0., ..default() }))
                                .insert(TextLayout::linebreak(bevy::text::LineBreak::AnyCharacter));
                        });
                    input(dialog, &font, FileNameInput, "");
                    dialog.spawn((Node { justify_content: JustifyContent::FlexEnd, column_gap: px(6), ..default() },)).with_children(|row| {
                        button(row, &font, None, FileAction::PreviousReferences); button(row, &font, None, FileAction::NextReferences);
                        button(row, &font, None, FileAction::MoveWithoutRepair);
                        button(row, &font, None, FileAction::Confirm); button(row, &font, None, FileAction::Cancel);
                    });
                });
            parent.spawn((DragLabel, GlobalZIndex(427), label("", &font),
                Node { display: Display::None, position_type: PositionType::Absolute, min_width: px(0), max_width: px(520),
                    padding: UiRect::all(px(8)), border: UiRect::all(px(1)), overflow: Overflow::clip(), ..default() },
                BackgroundColor(colors::PANEL_BG_STRONG), BorderColor::all(colors::COPPER_BORDER)))
                .insert(TextLayout::linebreak(bevy::text::LineBreak::AnyCharacter));
        });
    }
    for (entity, window) in &windows {
        if !state.windows.iter().any(|candidate| candidate.id == window.id) { commands.entity(entity).despawn(); }
    }
    for (entity, task) in &tasks {
        if !state.windows.iter().any(|candidate| candidate.id == task.window) { commands.entity(entity).despawn(); }
    }
    for window in &state.windows {
        if !windows.iter().any(|(_, existing)| existing.id == window.id) {
            let id = window.id;
            let project_picker = window.is_project_picker();
            commands.entity(root).with_children(|parent| {
                parent.spawn((FileWindowRoot { id }, WorkbenchFloatingPanel, UiInteraction::default(), FocusPolicy::Block,
                    GlobalZIndex(if project_picker { 425 } else { 423 }), ZIndex(0), Node { position_type: PositionType::Absolute, width: px(window.rect.width()), height: px(window.rect.height()),
                        left: px(window.rect.min.x), top: px(window.rect.min.y), flex_direction: FlexDirection::Column, border: UiRect::all(px(1)),
                        border_radius: BorderRadius::all(px(3)), overflow: Overflow::clip(), ..default() },
                    BackgroundColor(colors::PANEL_BG), BorderColor::all(colors::COPPER_BORDER_WEAK)))
                    .with_children(|panel| {
                        panel.spawn((FileTitleBar { window: id }, InteractionButton,
                            Node { width: percent(100), height: px(36), flex_shrink: 0., align_items: AlignItems::Center,
                                column_gap: px(4), padding: UiRect::horizontal(px(8)), ..default() }, BackgroundColor(colors::PANEL_BG_STRONG)))
                            .with_children(|header| {
                                header.spawn(icon(folder_image.clone()));
                                header.spawn((WindowTitle(id), label("文件", &font), Node { flex_grow: 1., min_width: px(0), overflow: Overflow::clip_x(), ..default() }));
                                if !project_picker { button(header, &font, Some(id), FileAction::Minimize); }
                                maximize_button(header, window);
                                button(header, &font, Some(id), FileAction::Close);
                            });
                        panel.spawn((Node { width: percent(100), height: px(38), flex_shrink: 0., align_items: AlignItems::Center,
                            column_gap: px(4), padding: UiRect::horizontal(px(8)), ..default() },)).with_children(|navigation| {
                            button(navigation, &font, Some(id), FileAction::Back);
                            button(navigation, &font, Some(id), FileAction::Forward);
                            button_frame(navigation, Some(id), FileAction::Up, 6.)
                                .insert(EditorTooltipTarget(TooltipAction::Editor(EditorAction::AssetFolderUp)))
                                .with_child((ButtonLabel(FileAction::Up), label(FileAction::Up.label(false), &font)));
                            input(navigation, &font, PathInput { window: id }, &window.location.address(false));
                            button_frame(navigation, Some(id), FileAction::Refresh, 0.)
                                .insert(EditorTooltipTarget(TooltipAction::Editor(EditorAction::RefreshAssets)))
                                .with_child(icon(refresh_image.clone()));
                        });
                        super::browser::scene::spawn_toolbar(panel, &font, id);
                        panel.spawn((FileList { window: id, projected_y: 0. }, feathrise_editor_ui::EditorScrollArea,
                            UiInteraction::default(), RelativeCursorPosition::default(),
                            Node { min_height: px(0), flex_grow: 1., flex_direction: FlexDirection::Column,
                            margin: UiRect::right(px(FILE_RESIZE_EDGE)), overflow: Overflow::scroll_y(), ..default() },)).with_children(|body| {
                            // 占位节点提供完整目录的滚动范围。Taffy 会忽略零宽节点的内容尺寸。
                            body.spawn((FileListExtent(id), Node { width: percent(100), height: px(0), flex_shrink: 0., ..default() }, Pickable::IGNORE));
                            for slot in 0..FILE_ROW_SLOTS {
                                body.spawn((FileRow { window: id, slot, index: None, path: None, revision: 0 }, InteractionButton,
                                    IgnoreScroll(BVec2::TRUE),
                                    Node { display: Display::None, position_type: PositionType::Absolute, top: px(slot as f32 * FILE_ROW_HEIGHT),
                                        left: px(FILE_LIST_PADDING), right: px(FILE_LIST_PADDING - FILE_RESIZE_EDGE), height: px(FILE_ROW_HEIGHT), flex_shrink: 0., align_items: AlignItems::Center,
                                        padding: UiRect::horizontal(px(6)), column_gap: px(6), border_radius: BorderRadius::all(px(2)), ..default() },
                                    BackgroundColor(colors::PANEL_BG)))
                                    .with_children(|row| {
                                        row.spawn((FileRowIcon, icon(file_image.clone())));
                                        row.spawn((RowLabel, label("", &font), Node { min_width: px(0), overflow: Overflow::clip_x(), ..default() }));
                                    });
                            }
                        });
                        // 选择模式沿用原状态栏高度，确认与取消不会挤压列表的可见行预算。
                        panel.spawn((Node { width: percent(100), height: px(26), flex_shrink: 0.,
                            align_items: AlignItems::Center, padding: UiRect::horizontal(px(8)), column_gap: px(6), ..default() },))
                            .with_children(|footer| {
                                // 文字作为子节点裁剪，长名称或错误路径不会绘到确认和取消按钮下面。
                                footer.spawn((Node { flex_grow: 1., min_width: px(0), overflow: Overflow::clip_x(), ..default() }, Pickable::IGNORE))
                                    .with_child((WindowStatus(id), label("", &font)));
                                button(footer, &font, Some(id), FileAction::ChooseClip);
                                button(footer, &font, Some(id), FileAction::CancelPicker);
                            });
                        // 独立边角命中条只占 5px；不把正文整块当作缩放手柄。
                        for edges in [1_u8, 2, 4, 8, 5, 6, 9, 10] {
                            let corner = edges.count_ones() == 2;
                            let mut node = Node { position_type: PositionType::Absolute,
                                width: if corner || edges & 3 != 0 { px(if corner { 10. } else { FILE_RESIZE_EDGE }) } else { percent(100) },
                                height: if corner || edges & 12 != 0 { px(if corner { 10. } else { FILE_RESIZE_EDGE }) } else { percent(100) }, ..default() };
                            if edges & 1 != 0 { node.left = px(0); }
                            if edges & 2 != 0 { node.right = px(0); }
                            if edges & 4 != 0 { node.top = px(0); }
                            if edges & 8 != 0 { node.bottom = px(0); }
                            if edges == 1 || edges == 2 { node.top = px(0); }
                            if edges == 4 || edges == 8 { node.left = px(0); }
                            panel.spawn((FileResizeHandle { window: id, edges }, InteractionButton, node));
                        }
                    });
            });
        }
        if !tasks.iter().any(|(_, task)| task.window == window.id) {
            if let Ok(strip) = strips.single() {
                commands.entity(strip).with_children(|row| {
                    // 每窗同一基础宽度，拥挤时一起收窄。置顶只改浮窗层级，按钮保持创建时的排列。
                    row.spawn((FileTaskButton { window: window.id }, InteractionButton,
                        Node { height: px(20), width: px(132), min_width: px(0), flex_shrink: 1., align_items: AlignItems::Center,
                            padding: UiRect::horizontal(px(2)), column_gap: px(3), border: UiRect::all(px(1)),
                            border_radius: BorderRadius::all(px(3)), overflow: Overflow::clip(), ..default() },
                        BackgroundColor(colors::BUTTON_DEV_SMALL_NORMAL), BorderColor::all(colors::COPPER_BORDER_WEAK)))
                        .with_children(|task| {
                            task.spawn(icon(folder_image.clone()));
                            task.spawn((TaskTitle(window.id), label("", &font),
                                Node { min_width: px(0), overflow: Overflow::clip_x(), ..default() }));
                        });
                });
            }
        }
    }
}
