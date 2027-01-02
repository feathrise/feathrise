//! 按宿主实际目标呈现工程关闭或编辑器退出确认；原作者控件始终保留在后方。

use feathrise_editor_ui::UiInteraction;
use feathrise_editor_domain_api::project_save::{ProjectSaveReport, SavePlan, SavePlanRequest, SaveScope};
use feathrise_editor_scene::standalone::{SAVE_FILES_PER_PAGE, save_file_page};
use super::{components::*, resources::*};
use bevy::{
    input::mouse::MouseWheel,
    input_focus::InputFocus,
    prelude::*,
    ui::{FocusPolicy, InteractionDisabled, RelativeCursorPosition},
};
use feathrise_editor_scene::workbench::WorkbenchHeader;
use feathrise_editor_ui::colors as c;

pub(super) fn mount(
    mut commands: Commands,
    headers: Query<Entity, Added<WorkbenchHeader>>,
    assets: Res<AssetServer>,
) {
    let font = feathrise_editor_core::editor_font(&assets, feathrise_editor_core::FONT_PATH);
    for header in &headers {
        commands.entity(header).with_children(|header| {
            header
                .spawn((
                    CloseOverlay,
                    GlobalZIndex(6000),
                    FocusPolicy::Block,
                    UiInteraction::None,
                    Node {
                        display: Display::None,
                        position_type: PositionType::Absolute,
                        left: px(0),
                        top: px(0),
                        width: Val::Vw(100.),
                        height: Val::Vh(100.),
                        align_items: AlignItems::Center,
                        justify_content: JustifyContent::Center,
                        ..default()
                    },
                    BackgroundColor(c::DIALOG_BACKDROP),
                ))
                .with_children(|overlay| {
                    overlay
                        .spawn((
                            ClosePanel,
                            GlobalZIndex(6001),
                            FocusPolicy::Block,
                            Node {
                                width: px(440),
                                max_width: percent(94),
                                max_height: Val::Vh(92.),
                                // 日志、详情、设置与关闭确认使用同一边界和三段式外壳。
                                ..feathrise_editor_ui::dialog_panel_node()
                            },
                            BackgroundColor(c::DIALOG_BG), BorderColor::all(c::DIALOG_BORDER),
                        ))
                        .with_children(|panel| {
                            panel.spawn((CloseHeader, feathrise_editor_ui::dialog_header_node(),
                                BackgroundColor(c::DIALOG_HEADER_BG), BorderColor::all(c::DIALOG_BORDER),
                            )).with_children(|header| {
                                header.spawn(Node { flex_grow: 1., min_width: px(0), ..default() })
                                    .with_child((CloseTitle, caption(&font, CloseTarget::default().title(), feathrise_editor_ui::metrics::FONT_BODY)));
                                for (step, label) in [(-1, "‹"), (1, "›")] {
                                    let mut style = feathrise_editor_ui::dialog_close_button_style();
                                    style.node.display = Display::None;
                                    feathrise_editor_ui::spawn_custom_text_button(header, SavePage(step),
                                        font.clone(), label, style);
                                }
                                feathrise_editor_ui::spawn_custom_text_button(header, CloseHeaderClose,
                                    font.clone(), "×", feathrise_editor_ui::dialog_close_button_style());
                            });
                            panel.spawn((CloseBody, feathrise_editor_ui::dialog_body_node(),
                                BackgroundColor(c::DIALOG_BG),
                            )).with_children(|body| {
                                body.spawn((CloseStatus, caption(&font, "", 13.)));
                                body.spawn((
                                    CloseScroll, feathrise_editor_ui::EditorScrollArea, RelativeCursorPosition::default(), ScrollPosition::default(),
                                    Node { display: Display::None, width: percent(100), min_height: px(0),
                                        max_height: Val::Vh(28.), overflow: Overflow::scroll_y(), ..default() },
                                )).with_child((CloseDocuments, caption(&font, "", 13.)));
                            });
                            panel
                                .spawn((CloseFooter, CloseActions, feathrise_editor_ui::dialog_footer_node(),
                                    BackgroundColor(c::DIALOG_HEADER_BG), BorderColor::all(c::DIALOG_BORDER)))
                                .with_children(|buttons| {
                                    button(buttons, &font, CloseAction::Force);
                                    button(buttons, &font, CloseAction::Close);
                                    button(buttons, &font, CloseAction::Save);
                                    button(buttons, &font, CloseAction::Discard);
                                    button(buttons, &font, CloseAction::Cancel);
                                    button(buttons, &font, CloseAction::ConfirmForce);
                                });
                        });
                });
        });
    }
}

pub(super) fn handle(
    mut state: ResMut<NativeProjectCloseState>,
    buttons: Query<(
        Entity,
        &CloseAction,
        &feathrise_editor_ui::EditorButtonClick,
        Has<InteractionDisabled>,
        &Node,
    )>,
    header_close: Query<&feathrise_editor_ui::EditorButtonClick, With<CloseHeaderClose>>,
    mut focus: ResMut<InputFocus>,
    mut keys: ResMut<ButtonInput<KeyCode>>,
    mut was_open: Local<bool>,
    mut wheels: MessageReader<MouseWheel>,
    mut scrolls: Query<(&RelativeCursorPosition, &mut ScrollPosition), With<CloseScroll>>,
) {
    let open = state.active();
    // 取消确认的当前帧与下一输入阶段仍由浮层拥有，避免松开/Enter穿透成工具命令。
    let captured = open || *was_open;
    if state.input_active != captured {
        state.input_active = captured;
    }
    *was_open = open;
    if !open {
        wheels.clear();
        return;
    }
    if state.focus_cancel && state.stage != CloseStage::Blocked {
        if let Some((entity, ..)) = buttons
            .iter()
            .find(|(_, action, _, _, _)| **action == CloseAction::Cancel)
        {
            focus.set(entity, bevy::input_focus::FocusCause::Navigated);
            state.focus_cancel = false;
        }
    }
    let choice = if keys.just_pressed(KeyCode::Escape)
        || keys.just_pressed(KeyCode::Enter)
        || keys.just_pressed(KeyCode::NumpadEnter)
        || header_close.iter().any(feathrise_editor_ui::EditorButtonClick::is_clicked)
    {
        // 确认层没有“默认破坏”快捷键；回车和Esc都安全返回作者现场。
        Some(CloseAction::Cancel)
    } else {
        buttons.iter().find_map(|(_, action, click, disabled, node)| {
            (!disabled && node.display != Display::None && state.action_enabled(*action)
                && click.is_clicked()).then_some(*action)
        })
    };
    if choice.is_some() {
        state.choice = choice;
        // 确认框已消费的取消键不能再关闭底层设置，Enter也不能在取消后提交新建/打开表单。
        for key in [KeyCode::Escape, KeyCode::Enter, KeyCode::NumpadEnter] {
            keys.clear_just_pressed(key);
        }
    }
    for wheel in wheels.read() {
        for (cursor, mut scroll) in &mut scrolls {
            feathrise_editor_ui::EditorScrollArea::dialog_wheel(cursor, &mut scroll, wheel);
        }
    }
}

#[derive(Component)]
struct SavePage(isize);

/// 原确认层只换页查看，不增加保存授权或确认步骤。未接入文件清单的外部作者仍保留原摘要。
#[derive(bevy::ecs::system::SystemParam)]
pub(super) struct CloseFiles<'w, 's> {
    request: Option<ResMut<'w, SavePlanRequest>>,
    plan: Option<Res<'w, SavePlan>>,
    result: Option<Res<'w, ProjectSaveReport>>,
    page: Local<'s, usize>,
    steps: Query<'w, 's, (&'static SavePage, &'static mut Node, &'static mut feathrise_editor_ui::EditorButtonClick),
        (Without<CloseAction>, Without<CloseOverlay>, Without<ClosePanel>, Without<CloseScroll>)>,
}

pub(super) fn present(
    locale: Option<Res<feathrise_editor_ui::localization::EditorLocale>>,
    mut commands: Commands,
    state: Res<NativeProjectCloseState>,
    mut files: CloseFiles,
    mut overlays: Query<&mut Node, With<CloseOverlay>>,
    mut panels: Query<&mut Node, (With<ClosePanel>, Without<CloseOverlay>)>,
    mut statuses: Query<&mut Text, (With<CloseStatus>, Without<CloseDocuments>)>,
    mut documents: Query<&mut Text, (With<CloseDocuments>, Without<CloseStatus>)>,
    mut rendered_documents: Local<feathrise_editor_scene::standalone::ProjectUnsavedDocuments>,
    mounted_documents: Query<(), Added<CloseDocuments>>,
    mut labels: Query<(&mut Text, Option<&CloseActionLabel>, &ChildOf, &mut TextColor),
        (Or<(With<CloseTitle>, With<CloseActionLabel>)>, Without<CloseStatus>, Without<CloseDocuments>)>,
    mut scrolls: Query<&mut Node, (With<CloseScroll>, Without<CloseOverlay>, Without<ClosePanel>)>,
    mut buttons: Query<(Entity, &CloseAction, &mut Node, Has<InteractionDisabled>, &Children, &mut feathrise_editor_ui::EditorButtonClick),
        (Without<CloseOverlay>, Without<ClosePanel>, Without<CloseScroll>)>,
) {
    let visible = state.active() && !state.confirming_force()
        && (state.needs_save_decision() || state.stage == CloseStage::Saving);
    let drafts_changed = !state.documents.same_presentation(&rendered_documents);
    if let Some(request) = files.request.as_mut()
        && (request.closing != visible || (visible && drafts_changed))
    {
        request.closing = visible;
        request.revision = request.revision.wrapping_add(1);
    }
    let report = files.result.as_deref().filter(|r| r.scope() == SaveScope::Project
        && (state.stage == CloseStage::Saving || state.failed.is_some()));
    let count = files.plan.as_deref().map_or(0, SavePlan::len) + report.map_or(0, ProjectSaveReport::len);
    let pages = count.div_ceil(SAVE_FILES_PER_PAGE).max(1);
    let mut refresh = drafts_changed || files.plan.as_ref().is_some_and(|p| p.is_changed())
        || files.result.as_ref().is_some_and(|r| r.is_changed())
        || locale.as_ref().is_some_and(|l| l.is_changed()) || !mounted_documents.is_empty();
    if !visible { *files.page = 0; }
    *files.page = (*files.page).min(pages - 1);
    for (step, mut node, mut click) in &mut files.steps {
        if refresh { click.invalidate(); }
        if visible && node.display != Display::None && click.is_clicked() {
            *files.page = files.page.saturating_add_signed(step.0).min(pages - 1);
            refresh = true;
        }
        let show = visible && if step.0 < 0 { *files.page > 0 } else { *files.page + 1 < pages };
        let next = if show { Display::Flex } else { Display::None };
        if node.display != next { node.display = next; }
    }
    if !state.is_changed() && !refresh {
        return;
    }
    for mut node in &mut overlays {
        node.display = if state.active() {
            Display::Flex
        } else {
            Display::None
        };
    }
    if !state.active() {
        return;
    }
    for mut node in &mut panels {
        // 风险确认已收起草稿清单，只保留警告和两个按钮，沿用普通两项确认的排版。
        let width = px(if visible { 440. } else { 360. });
        if node.width != width {
            node.width = width;
        }
    }
    let locale = locale.as_deref().copied().unwrap_or_default();
    for (mut text, action, parent, _) in &mut labels {
        let label = locale.editor_label(action.map_or_else(|| state.target().title(), |action| state.target().action_label(action.0)));
        if text.as_str() != label {
            // 同一按钮改为另一退出目标时作废原按下代次，旧按钮松开不能确认新的含义。
            if action.is_some()
                && let Ok((.., mut click)) = buttons.get_mut(parent.parent())
            {
                click.invalidate();
            }
            text.0 = label.into();
        }
    }
    let status = ["app.quit.waiting", "app.quit.blocked"].into_iter()
        .find_map(|key| locale.editor_notice_with(key, &state.status, |_, reason| locale.editor_notice(reason).into_owned()))
        .map(std::borrow::Cow::Owned).unwrap_or_else(|| locale.editor_notice(&state.status));
    for mut text in &mut statuses {
        if text.as_str() != status.as_ref() {
            text.0 = status.as_ref().to_owned();
        }
    }
    if refresh {
        // 有文件投影时只列一次，保留未公开磁盘路径的插件文档和未提交表单。
        let rows = if visible && files.request.is_some() {
            save_file_page(locale, files.plan.as_deref(), report, *files.page, true)
        } else if visible {
            // 只译系统加在条目开头的类别。名称、方括号中的 ID 和保存错误匹配使用的原文保持不变。
            state.documents.outline_with(|label| {
                if locale == feathrise_editor_ui::localization::EditorLocale::English
                    && let Some(name) = label.strip_prefix("地表预设：")
                {
                    format!("{}: {name}", locale.text("status.source.surface_preset")).into()
                } else { label.into() }
            })
        } else { String::new() };
        for mut text in &mut documents {
            if text.0 != rows { text.0.clone_from(&rows); }
        }
        *rendered_documents = state.documents.clone();
    }
    // 干净工程只提供直接关闭和取消，保存/放弃仅在真实修改或未解决失败时出现。
    for mut node in &mut scrolls {
        node.display = if visible && (!state.documents.is_empty() || count > 0) { Display::Flex } else { Display::None };
    }
    for (entity, action, mut node, disabled, children, mut click) in &mut buttons {
        let display = if state.action_visible(*action) { Display::Flex } else { Display::None };
        let next = !state.action_enabled(*action);
        // 从等待进入二次确认时，原先的鼠标按下不得沿用到新动作。
        if node.display != display || next != disabled { click.invalidate(); }
        if node.display != display { node.display = display; }
        if next != disabled {
            // 交互变动会重写背景。切换可用性时同步三态色与当前填充，避免等待时仍像可点击的主按钮。
            let style = button_style(*action, next);
            commands.entity(entity).insert((style.colors, BackgroundColor(style.colors.normal)));
            for child in children.iter() {
                if let Ok((_, Some(_), _, mut color)) = labels.get_mut(child) {
                    color.set_if_neq(TextColor(style.text_color));
                }
            }
            if next {
                commands.entity(entity).insert(InteractionDisabled);
            } else {
                commands.entity(entity).remove::<InteractionDisabled>();
            }
        }
    }
}

fn caption(font: &Handle<Font>, label: &str, size: f32) -> impl Bundle {
    (
        Text::new(label),
        TextFont {
            font: font.clone().into(),
            font_size: size.into(),
            ..default()
        },
        TextColor(c::TEXT_PRIMARY),
        Pickable::IGNORE,
        Node {
            width: percent(100),
            flex_shrink: 0.,
            ..default()
        },
    )
}

fn button(
    parent: &mut ChildSpawnerCommands,
    font: &Handle<Font>,
    action: CloseAction,
) {
    feathrise_editor_ui::spawn_custom_text_button_with_text_marker(
        parent, action, CloseActionLabel(action), font.clone(), CloseTarget::default().action_label(action), button_style(action, false),
    );
}

fn button_style(action: CloseAction, disabled: bool) -> feathrise_editor_ui::TextButtonStyle {
    // 复用共享按钮实体树和配色，避免此弹窗继续维护一套全宽按钮及独立描边。
    let mut style = feathrise_editor_ui::confirmation_button_style(matches!(action, CloseAction::Close | CloseAction::Save));
    if matches!(action, CloseAction::Force | CloseAction::ConfirmForce) {
        style.colors = feathrise_editor_ui::ButtonColors::new(c::DANGER_BG, c::DANGER_BG, c::DANGER_BG);
        style.border_color = Some(c::DANGER_BORDER);
        style.text_color = c::DANGER_TEXT;
        // 首次动作靠左，二次确认回到右侧。原位置连续点击不会直接强退。
        if action == CloseAction::Force { style.node.margin.right = Val::Auto; }
    } else if disabled {
        let muted = c::SLOT_BG_DISABLED;
        style.colors = feathrise_editor_ui::ButtonColors::new(muted, muted, muted);
        style.text_color = c::TEXT_MUTED;
    }
    style
}
