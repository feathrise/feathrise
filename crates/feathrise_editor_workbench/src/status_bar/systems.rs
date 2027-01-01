//! 底栏回执保留、详情鼠标所有权与差异回显；不执行或重试作者任务。

use feathrise_editor_ui::EditorButtonClick;

use bevy::input::mouse::{MouseScrollUnit, MouseWheel};
use bevy::prelude::*;
use bevy::ui::RelativeCursorPosition;

use super::components::*;
use super::helpers::{copy_detail, phase_color};
use super::resources::EditorStatusBarState;
use super::types::{StatusAction, StatusTextRole};
use feathrise_editor_scene_model::workbench::{SceneEditorRoot, WorkbenchFloatingPanels};
use feathrise_editor_core::SceneEditorNumericScrubMouseGuard;
use feathrise_editor_file_manager_model::messages::CancelFileTask;
use feathrise_editor_ui::colors;

/// 在领域表现完成之后隐藏重复反馈；保留原唯一文字实体，业务阶段与错误内容不被重写。
pub fn hide_panel_status_texts(mut texts: Query<&mut Node, With<PanelStatusText>>) {
    for mut node in &mut texts {
        if node.display != Display::None { node.display = Display::None; }
    }
}

/// 在所有Update作者输入之前取得浮层下方的鼠标门，避免刚移入正文的首帧点透。
#[derive(bevy::ecs::system::SystemParam)]
pub struct PopupPointer<'w, 's> {
    mouse: Res<'w, ButtonInput<MouseButton>>,
    state: ResMut<'w, EditorStatusBarState>,
    guard: ResMut<'w, SceneEditorNumericScrubMouseGuard>,
    popups: Query<'w, 's,
        (&'static RelativeCursorPosition, &'static ComputedNode, &'static InheritedVisibility),
        With<StatusPopup>,
    >,
    windows: Query<'w, 's, &'static Window, With<bevy::window::PrimaryWindow>>,
    panels: WorkbenchFloatingPanels<'w, 's>,
}

pub fn track_pointer(suppressed: bool, params: PopupPointer) {
    let PopupPointer { mouse, mut state, mut guard, popups, windows, panels } = params;
    if state.captured_this_frame {
        state.captured_this_frame = false;
    }
    let hovered = state.popup_open
        && !suppressed
        && !windows.single().is_ok_and(|window| !window.focused)
        // 详情仍可留在原位，只有实际处于最上层的面板接收重叠处滚轮。
        && panels.hovered().is_none_or(|entity| popups.contains(entity))
        && popups.iter().any(|(cursor, node, visible)| {
            visible.get() && node.size().min_element() > 0.0 && cursor.cursor_over()
        });
    if state.popup_hovered != hovered {
        state.popup_hovered = hovered;
    }
    if hovered {
        guard.advance(
            true,
            mouse.get_pressed().next().is_some(),
            mouse.get_just_released().next().is_some(),
        );
    }
}

#[derive(bevy::ecs::system::SystemParam)]
pub struct DetailInput<'w, 's> {
    mouse: Res<'w, ButtonInput<MouseButton>>,
    active: Option<Res<'w, feathrise_editor_ui::ActiveNumericInputScrub>>,
    state: ResMut<'w, EditorStatusBarState>,
    guard: ResMut<'w, SceneEditorNumericScrubMouseGuard>,
    clipboard: ResMut<'w, Clipboard>,
    file_cancellations: Option<ResMut<'w, Messages<CancelFileTask>>>,
    buttons: Query<'w, 's, (&'static StatusButton, &'static EditorButtonClick), Changed<EditorButtonClick>>,
    wheels: MessageReader<'w, 's, MouseWheel>,
    scrolls: Query<'w, 's,
        (&'static RelativeCursorPosition, &'static ComputedNode, &'static mut ScrollPosition),
        With<StatusDetailScroll>,
    >,
    previous: Local<'s, (bool, u64)>,
    windows: Query<'w, 's, &'static Window, With<bevy::window::PrimaryWindow>>,
}

pub fn control_details(suppressed: bool, cancellable: Option<CancelFileTask>, params: DetailInput) {
    let DetailInput {
        mouse, active, mut state, mut guard, mut clipboard, mut file_cancellations, buttons,
        mut wheels, mut scrolls, mut previous, windows,
    } = params;
    let delta: f32 = wheels
        .read()
        .map(|event| {
            -event.y
                * match event.unit {
                    MouseScrollUnit::Line => 24.0,
                    MouseScrollUnit::Pixel => 1.0,
                }
        })
        .sum(); // 所有关闭/模态帧也消费边沿，不在恢复可用后重放旧点击或滚轮。
    let unavailable = suppressed
        || windows.single().is_ok_and(|window| !window.focused)
        || active
            .as_ref()
            .is_some_and(|active| active.entity.is_some())
        || (guard.blocked() && !state.owns_mouse());
    for (button, interaction) in &buttons {
        if unavailable || !interaction.is_clicked() {
            continue;
        }
        if button.0 != StatusAction::Toggle && !state.popup_open {
            continue;
        }
        state.captured_this_frame = true;
        guard.advance(
            true,
            mouse.get_pressed().next().is_some(),
            mouse.get_just_released().next().is_some(),
        );
        match button.0 {
            StatusAction::Toggle => {
                state.popup_open = !state.popup_open;
                if state.popup_open {
                    state.file_receipt = Default::default(); // 每次展开先显示最近一次实际文件任务回执。
                    state.save_list = false;
                }
                state.detail_dirty = true;
                state.copy_result.clear();
            }
            StatusAction::Close => state.popup_open = false,
            StatusAction::SaveList | StatusAction::Details => {
                state.save_list = button.0 == StatusAction::SaveList;
                state.file_receipt = Default::default();
                state.detail_dirty = true;
                state.copy_result.clear();
                state.scroll_revision = state.scroll_revision.wrapping_add(1);
            }
            StatusAction::Dismiss => {
                state.retained = None;
                state.notices = Default::default();
                state.retained_runtime = None;
                state.detail_dirty = true;
                state.popup_open = false;
            }
            StatusAction::Copy => {
                let (failed, result) =
                    copy_detail(&state.detail, |detail| clipboard.set_text(detail));
                state.copy_failed = failed;
                state.copy_result = result; // 只执行本次明确复制，不读取或隐式重试系统剪贴板。
            }
            StatusAction::CancelFileTask => {
                if let (Some(messages), Some(task)) = (file_cancellations.as_mut(), cancellable) {
                    messages.write(task);
                }
            }
            action => {
                if state.file_receipt.navigate(action) {
                    state.detail_dirty = true;
                    state.scroll_revision = state.scroll_revision.wrapping_add(1);
                }
            }
        }
    }
    for (cursor, node, mut scroll) in &mut scrolls {
        let reset = !state.popup_open || *previous != (state.popup_open, state.scroll_revision);
        let maximum =
            ((node.content_size().y - node.size().y) * node.inverse_scale_factor()).max(0.0);
        let next = if reset {
            0.0
        } else if !unavailable && cursor.cursor_over() && node.size().min_element() > 0.0 {
            (scroll.y + delta).clamp(0.0, maximum)
        } else {
            scroll.y.min(maximum)
        };
        if scroll.y != next {
            scroll.y = next;
        }
    }
    *previous = (state.popup_open, state.scroll_revision);
}

#[derive(bevy::ecs::system::SystemParam)]
pub struct StatusPresentation<'w, 's> {
    locale: Option<Res<'w, feathrise_editor_ui::localization::EditorLocale>>,
    state: Res<'w, EditorStatusBarState>,
    roots: Query<'w, 's, &'static ComputedNode, With<SceneEditorRoot>>,
    popups: Query<'w, 's, (&'static mut Node, &'static mut GlobalZIndex), With<StatusPopup>>,
    footers: Query<'w, 's, &'static mut GlobalZIndex, (With<StatusFooter>, Without<StatusPopup>)>,
    contents: Query<'w, 's, &'static mut Node, (With<StatusFooterContent>, Without<StatusPopup>, Without<StatusText>)>,
    texts: Query<'w, 's, (&'static StatusText, &'static mut Text, &'static mut TextColor, &'static mut Node), Without<StatusPopup>>,
    navigation: Query<'w, 's, &'static mut Node, (With<StatusReceiptNavigation>, Without<StatusPopup>, Without<StatusFooterContent>, Without<StatusText>)>,
}

pub fn sync_presentation(suppressed: bool, loading: bool, params: StatusPresentation) {
    let StatusPresentation {
        locale, state, roots, mut popups, mut footers, mut contents, mut texts,
        mut navigation,
    } = params;
    let visible = state.popup_open && !suppressed;
    // 只把诊断和原恢复按钮提到加载输入门上方，工作台与世界控件仍不可操作。
    for mut layer in &mut footers {
        let wanted = if loading { 1901 } else { 421 }; // 恢复后仍须高于工作台根的420。
        if layer.0 != wanted { layer.0 = wanted; }
    }
    for mut node in &mut contents {
        let wanted = if loading { Display::None } else { Display::Flex };
        if node.display != wanted { node.display = wanted; }
    }
    for (mut popup, mut layer) in &mut popups {
        let wanted = if loading { 1902 } else { 425 };
        if layer.0 != wanted { layer.0 = wanted; }
        let display = if visible {
            Display::Flex
        } else {
            Display::None
        };
        if popup.display != display {
            popup.display = display;
        }
    }
    for mut node in &mut navigation {
        let display = if visible && state.file_receipt.has_navigation() { Display::Flex } else { Display::None };
        if node.display != display { node.display = display; }
    }
    let width = roots
        .single()
        .map_or(0.0, |node| node.size().x * node.inverse_scale_factor());
    let full_context = width >= 700.0;
    let locale = locale.as_deref().copied().unwrap_or_default();
    let file_notice = locale.editor_notice(&state.file_notice);
    let task = state.task_summary.as_deref().unwrap_or_else(|| {
        if state.task.is_empty() { file_notice.as_ref() } else { state.task.as_str() }
    });
    for (role, mut text, mut color, mut node) in &mut texts {
        let (value, tint, show) = match role.0 {
            StatusTextRole::Phase => (state.phase.label(), phase_color(state.phase), true),
            StatusTextRole::Summary => (state.summary.as_str(), colors::TEXT_PRIMARY, true),
            StatusTextRole::Task => (
                task,
                colors::TEXT_ACCENT,
                !task.is_empty() && (width >= 360.0 || !state.file_notice.is_empty()),
            ),
            StatusTextRole::Context => (state.context.as_str(), colors::TEXT_MUTED, full_context),
            StatusTextRole::Detail => (
                if visible { state.detail.as_str() } else { "" },
                colors::TEXT_PRIMARY,
                true,
            ),
            StatusTextRole::Title => (if state.save_list { "保存清单" } else { "状态详情" }, colors::TEXT_PRIMARY, true),
            StatusTextRole::CopyResult => (
                if state.save_list && !state.copy_failed && !state.copy_result.is_empty() {
                    "本页已复制"
                } else {
                    state.copy_result.as_str()
                },
                if state.copy_failed {
                    colors::DANGER_TEXT
                } else {
                    colors::TEXT_GREEN
                },
                !state.copy_result.is_empty(),
            ),
        };
        let value = if matches!(role.0, StatusTextRole::Detail | StatusTextRole::Context | StatusTextRole::Task) {
            std::borrow::Cow::Borrowed(value) // 已按当前语言组装；保持正文中的原始错误载荷。
        } else {
            locale.editor_notice(value)
        };
        if text.as_str() != value.as_ref() {
            **text = value.into_owned();
        }
        if color.0 != tint {
            color.0 = tint;
        }
        let display = if show { Display::Flex } else { Display::None };
        if node.display != display {
            node.display = display;
        }
    }
}

/// 小逻辑视口沿用UI库的共同紧凑档，保持原锚点/60%高度上限及唯一可滚动正文。
#[derive(bevy::ecs::system::SystemParam)]
pub struct PopupLayout<'w, 's> {
    state: Res<'w, EditorStatusBarState>,
    roots: Query<'w, 's, &'static ComputedNode, With<SceneEditorRoot>>,
    sections: Query<'w, 's, (&'static mut Node, Has<StatusPopupHeader>, Has<StatusPopupFooter>),
        (Or<(With<StatusPopupHeader>, With<StatusPopupFooter>, With<StatusDetailScroll>)>, Without<StatusButton>)>,
    buttons: Query<'w, 's, (&'static StatusButton, &'static mut Node, Option<&'static mut EditorButtonClick>, Option<&'static Children>),
        (Without<StatusPopupHeader>, Without<StatusPopupFooter>, Without<StatusDetailScroll>)>,
    labels: Query<'w, 's, (&'static mut feathrise_editor_ui::localization::LocalizedText, &'static mut Text)>,
    displayed_task: Local<'s, Option<CancelFileTask>>,
    displayed_receipt: Local<'s, Option<(u64, u64, usize)>>,
}

pub fn sync_popup_layout(cancellable: Option<CancelFileTask>, params: PopupLayout) {
    let PopupLayout { state, roots, mut sections, mut buttons, mut labels, mut displayed_task, mut displayed_receipt } = params;
    let Ok(root) = roots.single() else { return; };
    let size = root.size() * root.inverse_scale_factor();
    let available = Vec2::new((size.x - 16.).max(0.), (size.y * 0.6).min(280.));
    let compact = feathrise_editor_ui::dialog_uses_compact_layout(available);
    for (mut node, header, footer) in &mut sections {
        let next = if header {
            if compact { feathrise_editor_ui::dialog_compact_header_node() }
            else { feathrise_editor_ui::dialog_header_node() }
        } else if footer {
            if compact { feathrise_editor_ui::dialog_compact_footer_node() }
            else { feathrise_editor_ui::dialog_footer_node() }
        } else { super::scene::detail_scroll_node(compact) };
        if *node != next { *node = next; }
    }
    let receipt = state.file_receipt.identity().filter(|_| state.popup_open);
    for (action, mut node, click, children) in &mut buttons {
        // 24px底栏的入口不属于弹窗外壳，不因展开或缩放改变原命中范围。
        if action.0 == StatusAction::Toggle { continue; }
        let mut style = match (compact, action.0 == StatusAction::Close) {
            (true, true) => feathrise_editor_ui::dialog_compact_close_button_style(),
            (true, false) => feathrise_editor_ui::dialog_compact_button_style(false),
            (false, true) => feathrise_editor_ui::dialog_close_button_style(),
            (false, false) => feathrise_editor_ui::dialog_button_style(false),
        };
        if matches!(action.0, StatusAction::Details | StatusAction::SaveList | StatusAction::Dismiss) {
            // 清除只处理原诊断，避免在只读清单中给出会影响其他视图的操作。
            if (action.0 == StatusAction::Details) != state.save_list {
                style.node.display = Display::None;
            }
        } else if action.0 == StatusAction::CancelFileTask {
            // 任务换位时废弃旧按下，释放不能把同一按钮的动作改派给新任务。
            if *displayed_task != cancellable {
                if let Some(mut click) = click { click.invalidate(); }
            }
            if cancellable.is_none() || state.save_list { style.node.display = Display::None; }
        } else if action.0.navigates_receipt() {
            // 在按下和松开之间切换任务或页时，旧操作不得作用到新显示的回执。
            if *displayed_receipt != receipt {
                if let Some(mut click) = click { click.invalidate(); }
            }
            if receipt.is_none() || !state.file_receipt.can_navigate(action.0) {
                style.node.display = Display::None;
            }
        }
        let label = match action.0 {
            // 高 DPI 下标题行要同时容纳切换入口和关闭键。紧凑档只缩短按钮标签，正文不缩放。
            StatusAction::SaveList => Some(if compact { "清单" } else { "保存清单" }),
            StatusAction::Details => Some(if compact { "状态" } else { "状态详情" }),
            // 保存清单的 detail 只包含当前页，复制会包含该页滚动区内的全部内容。
            StatusAction::Copy => Some(if state.save_list { "复制本页" } else { "复制" }),
            _ => None,
        };
        if style.node.display != Display::None
            && let Some(value) = label
            && let Some(child) = children.and_then(|items| items.first())
            && let Ok((mut message, mut text)) = labels.get_mut(*child)
            && message.set_if_neq(feathrise_editor_ui::localization::LocalizedText::label(value))
        {
            **text = value.into();
        }
        if *node != style.node { *node = style.node; }
    }
    *displayed_task = cancellable;
    *displayed_receipt = receipt;
}

#[test]
fn save_list_copy_label_and_feedback_follow_the_active_view() {
    use feathrise_editor_ui::localization::{EditorLocale, LocalizedText, editor_label};

    let mut app = App::new();
    app.init_resource::<EditorStatusBarState>()
        .add_systems(Update, |params: PopupLayout| sync_popup_layout(None, params))
        .add_systems(Update, |params: StatusPresentation| sync_presentation(false, false, params));
    let root = app.world_mut().spawn((SceneEditorRoot, ComputedNode::default())).id();
    let button = app.world_mut().spawn((StatusButton(StatusAction::Copy), Node::default())).id();
    let label = app.world_mut().spawn((ChildOf(button), editor_label("复制"))).id();
    let result = app.world_mut().spawn((StatusText(StatusTextRole::CopyResult), Text::default())).id();
    let mut state = app.world_mut().resource_mut::<EditorStatusBarState>();
    state.popup_open = true;
    state.copy_result = copy_detail("正文", |_| Ok(())).1;

    for (size, locale, copy, page, copied, page_copied) in [
        (Vec2::new(800., 600.), EditorLocale::Chinese, "复制", "复制本页", "完整详情已复制", "本页已复制"),
        (Vec2::new(208., 260.), EditorLocale::English, "Copy", "Copy page", "Copied Full Details", "Page copied"),
    ] {
        app.insert_resource(locale);
        app.world_mut().get_mut::<ComputedNode>(root).unwrap().size = size;
        for (save_list, caption, feedback) in [(false, copy, copied), (true, page, page_copied), (false, copy, copied)] {
            app.world_mut().resource_mut::<EditorStatusBarState>().save_list = save_list;
            app.update();
            assert_eq!(app.world().get::<LocalizedText>(label).unwrap().render(locale), caption);
            assert_eq!(app.world().get::<Text>(result).unwrap().as_str(), feedback);
        }
    }
    let mut state = app.world_mut().resource_mut::<EditorStatusBarState>();
    state.save_list = true;
    state.copy_failed = true;
    state.copy_result = "Clipboard error".into();
    app.update();
    assert_eq!(app.world().get::<Text>(result).unwrap().as_str(), "Clipboard error");
}
