//! 桌面布局和有限可见行投影；目录快照 O(1) 共享，不在绘制帧扫描磁盘。

use super::{components::*, resources::*, types::*};
use crate::{components::SceneEditorRoot, resources::SceneEditorLayoutState,
    ui::{asset_icons, asset_thumbnails::{TILE_GAP, TILE_HEIGHT}, continuous_list::content_height, theme as colors}};
use bevy::{prelude::*, input_focus::{InputFocus, FocusCause}, text::EditableText, ui::InteractionDisabled};
use feathrise_editor_project_browser_model::file_operations::ConflictPolicy;
use feathrise_editor_ui::{EditorButtonClick, UiInteraction, localization::EditorLocale};
use feathrise_editor_project_browser_model::file_operations::{ReferencePreview, FileOperation};

pub(super) const REFERENCE_PAGE: usize = 6; // 沿用可滚动正文，每页只为当前六个文件生成文字。

pub(super) fn sync(world: &mut World) {
    world.resource_scope(|world, mut state: Mut<FileManagerState>| {
        let english = world.get_resource::<EditorLocale>().is_some_and(|locale| *locale == EditorLocale::English);
        let mut roots = world.query_filtered::<&ComputedNode, With<SceneEditorRoot>>();
        let size = roots.single(world).map(|node| node.size() * node.inverse_scale_factor).unwrap_or(Vec2::new(1280., 800.));
        let (left, right) = world.get_resource::<SceneEditorLayoutState>().map_or((0., 0.), |layout| (
            if layout.content_shown() { layout.content_width } else { 0. },
            if layout.inspector_shown() { layout.inspector_width } else { 0. }));
        // 浮窗可用到状态栏上缘，底部只扣除原来的单行状态栏高度。
        let bottom = size.y - crate::ui::status_bar::STATUS_BAR_HEIGHT;
        let mut bounds = Rect::from_corners(Vec2::new(left + 8., 88.), Vec2::new(size.x - right - 8., bottom));
        if bounds.width() < 360. { bounds.min.x = 4.; bounds.max.x = (size.x - 4.).max(5.); }
        if bounds.height() < 240. { bounds.min.y = 44.; bounds.max.y = bottom.max(45.); }
        state.bounds = bounds;
        state.movement_bounds = Rect::from_corners(Vec2::new(4., bounds.min.y), Vec2::new((size.x - 4.).max(5.), bounds.max.y));
        let movement_bounds = state.movement_bounds;
        let mut capacities = Vec::with_capacity(state.windows.len());
        let mut picker_labels = Vec::new();
        for window in &mut state.windows {
            window.rect = if window.maximized { bounds } else { clamp_rect(window.rect, movement_bounds) };
            let grid = world.get_resource::<super::browser::BrowserSessions>().and_then(|browser| browser.thumbnail_grid(window));
            let (first, capacity) = grid.map_or_else(
                || (window.clamp_list_first(window.first), window.visible_capacity()),
                |grid| (grid.clamp_first(window.entries.len(), window.first), grid.capacity()),
            );
            window.first = first;
            let (columns, row_height, gap) = grid.map_or((1, FILE_ROW_HEIGHT, 0.), |grid| (grid.columns(), TILE_HEIGHT, TILE_GAP));
            let top = (first / columns) as f32 * (row_height + gap);
            let logical_height = content_height(window.entries.len(), columns, row_height, gap);
            // 把当前视口未用完的高度补到末尾，使轨道拖到底与整行滚轮到末页一致。
            let trailing = if window.entries.len() > capacity {
                (window.rect.height() - FILE_LIST_FRAME_HEIGHT - content_height(capacity, columns, row_height, gap)).max(0.)
            } else { 0. };
            capacities.push((window.id, capacity, grid.is_some(), top, logical_height + trailing));
            if window.is_picker() {
                let label = window.project_picker_path()
                    .map(|path| path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned());
                let label = label.or_else(|| world.get_resource::<super::browser::BrowserSessions>()
                    .and_then(|browser| {
                        if window.relink_missing().is_some() { return browser.picker_replacement(window).map(str::to_owned); }
                        if window.is_glb_picker() { return browser.picker_glb(window).map(str::to_owned); }
                        if window.texture_target().is_some() { return browser.picker_texture(window).map(str::to_owned); }
                        browser.picker_clip(window).map(|(path, clip)| format!("{} · {}", std::path::Path::new(path).file_name().unwrap_or_default().to_string_lossy(), clip.label))
                    }));
                picker_labels.push((window.id, label));
            }
        }
        let prompt_visible = state.prompt.is_some() && !state.suspended;
        let body_visible = prompt_visible && state.prompt.as_ref().is_some_and(|prompt| !prompt.has_input());
        let review = state.prompt.as_ref().filter(|prompt| prompt.action == FileAction::ReviewReferences)
            .and_then(|_| state.reference_reviews.front().cloned());
        let focus_entity = world.get_resource::<InputFocus>().and_then(|focus| focus.get());
        let mut search_inputs = world.query::<(Entity, &FileSearchInput)>();
        let focused_search = search_inputs.iter(world).find_map(|(entity, input)| (focus_entity == Some(entity)).then_some(input.window));
        let mut drag_nodes = world.query_filtered::<&ComputedNode, With<DragLabel>>();
        let drag_size = drag_nodes.single(world).map(|node| node.size() * node.inverse_scale_factor).unwrap_or(Vec2::ZERO);
        let mut dialogs = world.query_filtered::<&ComputedNode, With<NameDialog>>();
        let dialog_height = dialogs.single(world).map(|node| node.size().y * node.inverse_scale_factor).unwrap_or(170.).max(170.);
        let show_window_buttons = state.windows.len() > 1 || state.windows.first().is_some_and(|window| window.minimized);
        let mut nodes = world.query_filtered::<(Entity, &mut Node, Option<&FileWindowRoot>, Has<FileWindowStrip>, Option<&NameDialog>, Option<&FileNameInput>, Option<&DragLabel>, Option<&NameDialogBackdrop>, Option<&NameDialogBody>, Option<&FileSearchHint>),
            Or<(With<FileWindowRoot>, With<FileWindowStrip>, With<NameDialog>, With<FileNameInput>, With<DragLabel>, With<NameDialogBackdrop>, With<NameDialogBody>, With<FileSearchHint>)>>();
        let mut z_updates = Vec::new();
        for (entity, mut node, root, strip, dialog, name, drag, backdrop, body, search_hint) in nodes.iter_mut(world) {
            if let Some(root) = root {
                if let Some((rank, window)) = state.windows.iter().enumerate().find(|(_, window)| window.id == root.id) {
                    node.display = if window.minimized { Display::None } else { Display::Flex };
                    node.left = px(window.rect.min.x); node.top = px(window.rect.min.y);
                    node.width = px(window.rect.width()); node.height = px(window.rect.height());
                    z_updates.push((entity, rank as i32));
                }
            }
            if strip {
                let display = if show_window_buttons { Display::Flex } else { Display::None };
                if node.display != display { node.display = display; }
            }
            if dialog.is_some() {
                node.display = if prompt_visible { Display::Flex } else { Display::None };
                let width = (size.x - 24.).clamp(200., 440.);
                node.width = px(width); node.max_height = px((size.y - 80.).max(100.));
                node.left = px(((size.x - width) * 0.5).max(0.)); node.top = px(((size.y - dialog_height) * 0.5).max(40.));
            }
            if name.is_some() { node.display = if prompt_visible && state.prompt.as_ref().is_some_and(NamePrompt::has_input) { Display::Flex } else { Display::None }; }
            if backdrop.is_some() { node.display = if prompt_visible { Display::Flex } else { Display::None }; }
            if body.is_some() { node.display = if body_visible { Display::Flex } else { Display::None }; node.max_height = px((size.y - 236.).clamp(48., 240.)); }
            if let Some(hint) = search_hint {
                node.display = if focused_search != Some(hint.window) && state.active(hint.window).is_some_and(|window| window.filter.is_empty()) { Display::Flex } else { Display::None };
            }
            if drag.is_some() {
                node.display = if state.drag.as_ref().is_some_and(|drag| drag.dragging) { Display::Flex } else { Display::None };
                let maximum = Vec2::new((size.x - 24.).clamp(24., 520.), (size.y - 112.).max(24.));
                node.max_width = px(maximum.x); node.max_height = px(maximum.y);
                // 提示层不参加拾取，手势可命中它下方的真实目标文件夹。
                if let Some(drag) = &state.drag {
                    let measured = if drag_size.min_element() > 0. { drag_size.min(maximum) } else { Vec2::new(maximum.x, 96.).min(maximum) };
                    node.left = px((drag.position.x + 16.).clamp(12., (size.x - measured.x - 12.).max(12.)));
                    node.top = px((drag.position.y + 18.).clamp(44., (size.y - measured.y - 56.).max(44.)));
                }
            }
        }
        let reset_prompt_scroll = state.prompt.as_ref().is_some_and(|prompt| !prompt.initialized);
        let mut body_scroll = world.query_filtered::<(&ComputedNode, &mut ScrollPosition), With<NameDialogBody>>();
        for (node, mut scroll) in body_scroll.iter_mut(world) {
            let maximum = ((node.content_size().y - node.size().y) * node.inverse_scale_factor).max(0.);
            scroll.y = if reset_prompt_scroll { 0. } else { scroll.y.clamp(0., maximum) };
        }
        for (entity, z) in z_updates { world.entity_mut(entity).insert(ZIndex(z)); }
        let mut lists = world.query::<(&mut FileList, &mut ScrollPosition)>();
        for (mut list, mut scroll) in lists.iter_mut(world) {
            if let Some((_, _, _, top, _)) = capacities.iter().find(|(id, ..)| *id == list.window) {
                if list.projected_y != *top { list.projected_y = *top; }
                if scroll.y != *top { scroll.y = *top; }
            }
        }
        let mut extents = world.query::<(&FileListExtent, &mut Node)>();
        for (extent, mut node) in extents.iter_mut(world) {
            if let Some((_, _, _, _, height)) = capacities.iter().find(|(id, ..)| *id == extent.0)
                && node.height != px(*height)
            {
                node.height = px(*height);
            }
        }
        let mut row_changes = Vec::new();
        let mut rows = world.query::<(Entity, &mut FileRow, &mut Node, &mut BackgroundColor, &mut EditorButtonClick, &UiInteraction)>();
        for (entity, mut row, mut node, mut background, mut click, interaction) in rows.iter_mut(world) {
            let Some(window) = state.active(row.window) else { continue; };
            let index = window.first + row.slot;
            let (capacity, thumbnail) = capacities.iter().find(|(id, ..)| *id == window.id)
                .map_or_else(|| (window.visible_capacity(), false), |(_, capacity, thumbnail, ..)| (*capacity, *thumbnail));
            let entry = (row.slot < capacity && (!window.is_project_picker() || window.rows_ready()))
                .then(|| window.entries.get(index)).flatten();
            let path = entry.map(|entry| entry.path.clone());
            let index = entry.map(|_| index);
            if row.path != path || row.revision != window.revision || row.index != index {
                click.invalidate(); row.path = path; row.revision = window.revision; row.index = index;
            }
            let display = if entry.is_some() { Display::Flex } else { Display::None };
            if node.display != display { node.display = display; }
            let selected = entry.is_some_and(|entry| window.selection.contains(&entry.path));
            background.0 = if selected { colors::SELECT_BG } else if *interaction != UiInteraction::None { colors::SELECT_BG_HOVER } else { colors::PANEL_BG };
            if let Some(entry) = entry {
                let cut = state.cut && state.clipboard.contains(&entry.path);
                // 文件夹图标已经说明类型；列表中只有文件附带大小，缩略卡名称由这里统一写入。
                let title = if entry.directory || thumbnail { entry.name.clone() }
                    else { format!("{}    {}", entry.name, bytes_label(entry.bytes)) };
                row_changes.push((entity, title, cut, asset_icons::file_row(&entry.path, entry.directory)));
            }
        }
        let assets = world.resource::<AssetServer>().clone();
        let mut icons = world.query_filtered::<(&ChildOf, &mut ImageNode), With<FileRowIcon>>();
        for (parent, mut image) in icons.iter_mut(world) {
            if let Some((_, _, cut, icon)) = row_changes.iter().find(|(row, ..)| *row == parent.parent()) {
                if image.image.path().is_none_or(|source| source.path() != std::path::Path::new(icon)) {
                    image.image = assets.load(*icon);
                }
                image.color = if *cut { colors::TEXT_MUTED } else { asset_icons::tint(icon, colors::TEXT_PRIMARY) };
            }
        }
        let mut texts = world.query_filtered::<(&mut Text, &mut TextColor, Option<&WindowTitle>, Option<&WindowStatus>, Option<&ButtonLabel>, Option<&NameDialogTitle>, Option<&DragLabel>, Option<&RowLabel>, Option<&ChildOf>, Option<&TaskTitle>, Option<&NameDialogBodyText>, Option<&FileSearchHint>),
            Or<(With<WindowTitle>, With<WindowStatus>, With<ButtonLabel>, With<NameDialogTitle>, With<DragLabel>, With<RowLabel>, With<TaskTitle>, With<NameDialogBodyText>, With<FileSearchHint>)>>();
        for (mut text, mut color, title, status, button, dialog_title, drag_label, row_label, parent, task_title, dialog_body, search_hint) in texts.iter_mut(world) {
            let wanted = if let Some(title) = title {
                state.active(title.0).map(|window| format!("{} — {}", window.display_location().title(english),
                    if window.relink_missing().is_some() { FileAction::SelectRelinkTarget.label(english) }
                    else if window.is_project_picker() { if english { "Choose Project" } else { "选择工程" } }
                    else if window.is_glb_picker() { if english { "Choose GLB" } else { "选择 GLB" } }
                    else if matches!(window.texture_target(), Some(TextureTarget::Skybox(_))) { if english { "Choose Sky Resource" } else { "选择天空资源" } }
                    else if window.surface_texture_target().is_some() { if english { "Choose Image" } else { "选择图片" } }
                    else if window.animation_picker().is_some() { if english { "Choose Animation" } else { "选择动画" } }
                    else if english { "Files" } else { "文件" }))
            } else if let Some(task) = task_title {
                state.active(task.0).map(|window| {
                    let tint = if window.minimized { colors::TEXT_MUTED } else { colors::TEXT_PRIMARY };
                    if color.0 != tint { color.0 = tint; }
                    let name = window.location.title(english);
                    if state.windows.len() == 1 && window.minimized {
                        let restore = if english { "Restore" } else { "恢复" };
                        format!("{restore} {name}")
                    } else { name.into_owned() }
                })
            } else if let Some(status) = status {
                state.active(status.0).map(|window| {
                    if let Some(error) = &window.error { error.clone() }
                    else if window.partial {
                        match (window.entries.is_empty(), english) {
                            (true, false) => "正在查找工程…", (true, true) => "Searching for projects…",
                            (false, false) => "已有条目可选，正在后台查找更多…", (false, true) => "Listed items are ready. Searching for more…",
                        }.into()
                    }
                    else if window.loading { if english { "Reading folder…".into() } else { "正在读取目录…".into() } }
                    else if let Some(missing) = window.relink_missing() {
                        let selected = picker_labels.iter().find(|(id, _)| *id == window.id).and_then(|(_, label)| label.as_deref());
                        if let Some(path) = selected { format!("{missing} → {path}") }
                        else if english { format!("Choose a replacement for {missing}") } else { format!("为 {missing} 选择替代文件") }
                    } else if window.is_picker() {
                        picker_labels.iter().find(|(id, _)| *id == window.id).and_then(|(_, label)| label.clone())
                            .unwrap_or_else(|| {
                                let hint = if window.is_project_picker() {
                                    match (&window.location, english) {
                                        (FileLocation::Drives, true) => "Double-click a drive to open it",
                                        (FileLocation::Drives, false) => "双击盘符进入磁盘",
                                        (_, true) => "Select a project directory or manifest",
                                        (_, false) => "请选择工程目录或清单",
                                    }
                                } else if matches!(window.texture_target(), Some(TextureTarget::Skybox(_))) {
                                    if english { "Choose a main KTX2 sky file" } else { "请选择 KTX2 天空主文件" }
                                } else {
                                    match (window.is_glb_picker(), window.surface_texture_target().is_some(), english) {
                                        (true, _, true) => "Select a GLB file from the project assets",
                                        (true, _, false) => "选择当前工程的 GLB 文件",
                                        (_, true, true) => "Choose a PNG, JPG or JPEG image",
                                        (_, true, false) => "选择 PNG/JPG/JPEG 图片",
                                        (_, _, true) => "Select a file and click its arrow to see its animations",
                                        (_, _, false) => "选择文件，点击箭头展开动画列表",
                                    }
                                };
                                hint.into()
                            })
                    }
                    else if english { format!("{} items  ·  {} selected  ·  Drag to move, Ctrl to copy", window.entries.len(), window.selection.len()) }
                    else { format!("{} 项 · 已选 {} 项 · 拖动移动，Ctrl 拖动复制", window.entries.len(), window.selection.len()) }
                })
            } else if let Some(button) = button {
                Some(if button.0 == FileAction::ConflictPolicy {
                    match (state.conflict, english) {
                        (ConflictPolicy::KeepBoth, false) => "同名：保留两者", (ConflictPolicy::KeepBoth, true) => "Conflict: keep both",
                        (ConflictPolicy::Skip, false) => "同名：跳过", (ConflictPolicy::Skip, true) => "Conflict: skip",
                        (ConflictPolicy::Fail, false) => "同名：停止", (ConflictPolicy::Fail, true) => "Conflict: stop",
                    }.into()
                } else { button.0.label(english).into() })
            } else if dialog_title.is_some() {
                state.prompt.as_ref().map(|prompt| {
                    if prompt.action == FileAction::Delete { if english { format!("Recycle {} items?", prompt.sources.len()) } else { format!("将 {} 项放入回收站？", prompt.sources.len()) } }
                    else { prompt.action.label(english).into() }
                })
            } else if dialog_body.is_some() {
                review.as_ref().map(|plan| {
                    let mut body = reference_body(plan, state.reference_page, english);
                    if let Some(prompt) = &state.prompt && !prompt.value.is_empty() {
                        body.push('\n');
                        body.push_str(&prompt.value);
                    }
                    body
                }).or_else(||
                    state.prompt.as_ref().filter(|prompt| prompt.action == FileAction::Delete).map(|prompt| delete_prompt_body(prompt, english)))
            } else if search_hint.is_some() {
                Some(if english { "Filter by filename".into() } else { "按文件名筛选".into() })
            } else if drag_label.is_some() {
                state.drag.as_ref().map(|drag| drag.destination.as_ref().map_or_else(
                    || if english { "Cannot drop here".into() } else { "不能放到这里".into() },
                    |destination| format!("{} {} {} → {}", match (drag.copy, english) { (true, true) => "Copy", (false, true) => "Move", (true, false) => "复制", (false, false) => "移动" }, drag.sources.len(), if english { "items" } else { "项" }, crate::ui::external_files::platform_path(destination).display())))
            } else if row_label.is_some() {
                parent.and_then(|parent| row_changes.iter().find(|(row, ..)| *row == parent.parent())).map(|(_, text, cut, _)| {
                    color.0 = if *cut { colors::TEXT_MUTED } else { colors::TEXT_PRIMARY }; text.clone()
                })
            } else { None };
            if let Some(wanted) = wanted { if text.as_str() != wanted { text.0 = wanted; } }
        }
        let mut task_buttons = world.query::<(&FileTaskButton, &mut BackgroundColor, &mut BorderColor)>();
        for (task, mut background, mut border) in task_buttons.iter_mut(world) {
            let focused = state.focused == Some(task.window);
            background.0 = if focused { colors::SELECT_BG } else { colors::BUTTON_DEV_SMALL_NORMAL };
            border.set_if_neq(BorderColor::all(if focused { colors::COPPER_BORDER } else { colors::COPPER_BORDER_WEAK }));
        }
        let mut icons = world.query::<(&FileWindowMaximizeIcon, &mut Node)>();
        for (icon, mut node) in icons.iter_mut(world) {
            // 点击和双击标题栏都更新同一个窗口状态，图标随实际状态投影。
            let visible = state.active(icon.window).is_some_and(|window| window.maximized == icon.maximized);
            let display = if visible { Display::Flex } else { Display::None };
            if node.display != display { node.display = display; }
        }
        let mut buttons = world.query::<(Entity, &FileManagerButton, &mut Node, Has<InteractionDisabled>)>();
        let mut enabled_updates = Vec::new();
        for (entity, button, mut node, disabled) in buttons.iter_mut(world) {
            let show = match button.action {
                FileAction::PreviousReferences => Some(review.is_some() && state.reference_page != 0),
                FileAction::NextReferences => Some(review.as_ref().is_some_and(|plan| (state.reference_page + 1) * REFERENCE_PAGE < plan.documents.len())),
                FileAction::MoveWithoutRepair => Some(review.as_ref().is_some_and(|plan| plan.unrepresentable)),
                FileAction::Confirm => Some(review.as_ref().is_none_or(|plan| !plan.unrepresentable)),
                _ => None,
            };
            if let Some(show) = show { node.display = if show { Display::Flex } else { Display::None }; }
            if matches!(button.action, FileAction::ChooseClip | FileAction::CancelPicker) {
                let picker = button.window.and_then(|id| picker_labels.iter().find(|(window, _)| *window == id));
                node.display = if picker.is_some() { Display::Flex } else { Display::None };
                if button.action == FileAction::ChooseClip {
                    let enabled = picker.is_some_and(|(_, label)| label.is_some());
                    if enabled == disabled { enabled_updates.push((entity, enabled)); }
                }
            } else if button.action == FileAction::Up {
                let enabled = button.window.and_then(|id| state.active(id)).is_some_and(|window| window.can_navigate_up());
                if enabled == disabled { enabled_updates.push((entity, enabled)); }
            }
        }
        for (entity, enabled) in enabled_updates {
            if enabled { world.entity_mut(entity).remove::<InteractionDisabled>(); }
            else { world.entity_mut(entity).insert(InteractionDisabled); }
        }
        let focus_entity = world.get_resource::<InputFocus>().and_then(|focus| focus.get());
        let mut next_focus = None;
        let mut inputs = world.query::<(Entity, &mut EditableText, Option<&PathInput>, Option<&FileSearchInput>, Option<&FileNameInput>)>();
        for (entity, mut input, path, search, name) in inputs.iter_mut(world) {
            if input.is_composing() || !input.pending_edits.is_empty() || input.pending_paste.is_some() { continue; }
            let wanted = if let Some(path) = path {
                if focus_entity == Some(entity) { None } else { state.active(path.window).map(|window| window.display_location().address(english)) }
            } else if let Some(search) = search {
                if focus_entity == Some(entity) { None } else { state.active(search.window).map(|window| window.filter.clone()) }
            } else if name.is_some() {
                state.prompt.as_mut().filter(|prompt| prompt_visible && !prompt.initialized).map(|prompt| { prompt.initialized = true; if prompt.has_input() { next_focus = Some(entity); } prompt.value.clone() })
            } else { None };
            if let Some(wanted) = wanted { if input.value().to_string() != wanted { crate::ui::text_input::replace_single_line_value(&mut input, &wanted, 4096); } }
        }
        if let Some(entity) = next_focus { world.resource_mut::<InputFocus>().set(entity, FocusCause::Navigated); }
        super::context_menu::sync(world, &mut state, english);
    });
}

impl FileManagerState {
    pub(crate) fn progress_text(&self, locale: EditorLocale) -> Option<String> {
        // 状态栏只读文件服务的快照。已处理字节来自后台，取消等待真实回执。
        let english = locale == EditorLocale::English;
        if let Some(task) = self.active_task() {
            let label = if task.cancel_requested {
                if english { "Cancelling file task" } else { "正在取消文件任务" }
            } else { locale.editor_label(&task.label) };
            let items = if english { "items" } else { "项" };
            return Some(format!("{label} · {} {items} · {}", task.completed, bytes_label(task.bytes)));
        }
        let queued = self.snapshot.as_ref()?.queued.iter().filter(|task| task.context == self.context).count();
        (queued != 0).then(|| {
            if english { format!("File tasks queued: {queued}") } else { format!("文件任务排队中 · {queued} 项") }
        })
    }
}

fn delete_prompt_body(prompt: &NamePrompt, english: bool) -> String {
    let mut lines: Vec<_> = prompt.sources.iter().take(5).map(|source| crate::ui::external_files::platform_path(source).display().to_string()).collect();
    if prompt.sources.len() > 5 { lines.push(if english { format!("… and {} more items", prompt.sources.len() - 5) } else { format!("……另有 {} 项", prompt.sources.len() - 5) }); }
    lines.push(if english { "Existing path references will need to be updated.".into() } else { "已有路径引用不会自动更新，请按需调整。".into() });
    lines.join("\n")
}

fn reference_body(plan: &ReferencePreview, page: usize, english: bool) -> String {
    let mut lines = Vec::new();
    if plan.moves.len() == 1 && let Some((source, target)) = plan.moves.first_key_value() {
        lines.push(format!("{} → {}", source.strip_prefix(&plan.root).unwrap_or(source).display(), target.strip_prefix(&plan.root).unwrap_or(target).display()));
    } else if let FileOperation::Move { destination, .. } = &plan.operation {
        lines.push(format!("{} → {}", plan.moves.len(), destination.display()));
    }
    let total = plan.documents.len();
    let pages = total.div_ceil(REFERENCE_PAGE);
    lines.push(if english { format!("{total} affected files · {}/{pages}", page + 1) } else { format!("受影响的文件共 {total} 份 · 第 {}／{pages} 页", page + 1) });
    for doc in plan.documents.iter().skip(page * REFERENCE_PAGE).take(REFERENCE_PAGE) {
        lines.push(format!("{}  ×{}", doc.path.strip_prefix(&plan.root).unwrap_or(&doc.path).display(), doc.matches));
    }
    if plan.unrepresentable {
        lines.push(if english { "The destination path or file format cannot be used by these references. Moving files only leaves references at their old paths." }
            else { "目标路径或文件格式无法用于这些引用。选择「仅移动文件」将保留文档中的旧路径。" }.into());
    }
    lines.join("\n")
}

fn bytes_label(bytes: u64) -> String {
    if bytes >= 1024 * 1024 * 1024 { format!("{:.1} GB", bytes as f64 / (1024. * 1024. * 1024.)) }
    else if bytes >= 1024 * 1024 { format!("{:.1} MB", bytes as f64 / (1024. * 1024.)) }
    else if bytes >= 1024 { format!("{:.1} KB", bytes as f64 / 1024.) }
    else { format!("{bytes} B") }
}
