//! 恢复选择使用工作台同一模态层、按钮、滚动区域与输入门。冲突项只能留存或明确放弃。

use super::storage::{Record, Store};
use bevy::{prelude::*, ui::{FocusPolicy, RelativeCursorPosition}};
use feathrise_editor_ui::{self as ui, colors as c, localization::EditorLocale};
use std::{collections::HashSet, time::{SystemTime, UNIX_EPOCH}};

#[derive(Component, PartialEq, Eq, Clone, Copy, Debug)]
pub(super) enum Action { Restore, Later, Discard }

#[derive(Resource, Default)]
pub struct RecoveryPrompt {
    pub(super) scanned: bool,
    pub(super) rows: Vec<(Record, bool)>,
    pub(super) recovered: usize,
    damaged: usize,
    open: bool,
    confirm: bool,
    covered: bool,
    released: bool,
    choice: Option<Action>,
}

impl RecoveryPrompt {
    pub fn captures_input(&self) -> bool { self.open || self.released }

    /// 关闭确认可能位于恢复选择上方。滚轮的几何命中不受遮罩控制，须显式停用下层。
    pub fn set_covered(&mut self, covered: bool) { self.covered = covered; }

    /// 工程菜单会认领此帧的快捷键，在它清空按键前将 Esc 交给最上面的对话框。
    pub fn cancel(&mut self) {
        if self.open && !self.covered { self.choose(Action::Later); }
    }

    pub(super) fn scan(store: &Store, recovered: usize) -> Result<Self, String> {
        let mut view = Self { recovered, scanned: true, ..default() };
        for row in store.scan()? {
            match row {
                Ok(row) => view.rows.push(row),
                Err(e) => {
                    warn!("{}：{e}", store.folder.display());
                    view.damaged += 1;
                }
            }
        }
        // 延后后另有新改动时只自动选取最新一条，旧副本留在恢复区。
        view.rows.sort_by_key(|(r, _)| std::cmp::Reverse(r.captured));
        let mut seen = HashSet::new();
        for (row, ok) in &mut view.rows {
            *ok &= seen.insert(&row.doc);
        }
        view.open = !view.rows.is_empty() || view.damaged != 0 || recovered != 0;
        Ok(view)
    }

    pub(super) fn unavailable(&mut self) { self.scanned = true; }

    pub(super) fn take_action(&mut self) -> Option<(Vec<Record>, bool)> {
        let choice = self.choice.take()?;
        if choice == Action::Later { return None; }
        let discard = choice == Action::Discard;
        let selected = self.rows.iter().filter(|(_, ok)| discard || *ok)
            .map(|(r, _)| r.clone()).collect();
        Some((selected, discard))
    }

    fn enabled(&self, action: Action) -> bool {
        match action {
            Action::Restore => !self.confirm && self.rows.iter().any(|(_, ok)| *ok),
            Action::Discard => !self.rows.is_empty(),
            Action::Later => true,
        }
    }

    fn choose(&mut self, action: Action) {
        if !self.enabled(action) { return; }
        if action == Action::Discard && !self.confirm { self.confirm = true; return; }
        if action == Action::Later && self.confirm { self.confirm = false; return; }
        self.choice = Some(action);
        self.open = false;
        self.released = true;
    }
}

#[derive(Component)]
pub(super) struct Overlay;
#[derive(Component)]
pub(super) struct FileList;
#[derive(Component, Clone, Copy)]
pub(super) enum Label { Heading, Hint, Files, Footnote, Button(Action) }

fn caption(font: &Handle<Font>, label: Label, size: f32, color: Color) -> impl Bundle {
    (label, Text::default(), TextFont { font: font.clone().into(), font_size: size.into(), ..default() },
        TextColor(color), TextLayout::linebreak(bevy::text::LineBreak::AnyCharacter), Pickable::IGNORE,
        Node { width: percent(100), min_width: px(0), flex_shrink: 0., ..default() })
}

pub(super) fn mount(
    mut commands: Commands,
    headers: Query<Entity, Added<crate::workbench::WorkbenchHeader>>,
    assets: Res<AssetServer>,
) {
    for header in &headers {
        let font = feathrise_editor_core::editor_font(&assets, feathrise_editor_core::FONT_PATH);
        commands.entity(header).with_children(|parent| {
            parent.spawn((Overlay, ui::EditorDialogBackdrop, GlobalZIndex(5900), FocusPolicy::Block,
                ui::UiInteraction::None, BackgroundColor(c::DIALOG_BACKDROP),
                Node { display: Display::None, position_type: PositionType::Absolute, left: px(0), top: px(0),
                    width: Val::Vw(100.), height: Val::Vh(100.), align_items: AlignItems::Center,
                    justify_content: JustifyContent::Center, ..default() }))
                .with_children(|root| {
                    root.spawn((GlobalZIndex(5901), FocusPolicy::Block, BackgroundColor(c::DIALOG_BG),
                        BorderColor::all(c::DIALOG_BORDER), Node {
                            width: px(540), max_width: percent(94), max_height: Val::Vh(92.), ..ui::dialog_panel_node()
                        })).with_children(|panel| {
                        panel.spawn((ui::dialog_header_node(), BackgroundColor(c::DIALOG_HEADER_BG),
                            BorderColor::all(c::DIALOG_BORDER))).with_child(caption(&font, Label::Heading,
                                ui::metrics::FONT_BODY, c::TEXT_PRIMARY));
                        panel.spawn(ui::dialog_body_node()).with_children(|body| {
                            body.spawn(caption(&font, Label::Hint, ui::metrics::FONT_CONTROL, c::TEXT_PRIMARY));
                            body.spawn((FileList, ui::EditorScrollArea, RelativeCursorPosition::default(), ScrollPosition::default(),
                                BackgroundColor(c::PANEL_BG_SECTION), Node { width: percent(100), min_height: px(0),
                                    max_height: Val::Vh(32.), padding: UiRect::all(px(9)),
                                    overflow: Overflow::scroll_y(), ..default() }))
                                .with_child(caption(&font, Label::Files, ui::metrics::FONT_CONTROL, c::TEXT_PRIMARY));
                            body.spawn(caption(&font, Label::Footnote, ui::metrics::FONT_CONTROL, c::TEXT_MUTED));
                        });
                        panel.spawn((ui::dialog_footer_node(), BackgroundColor(c::DIALOG_HEADER_BG),
                            BorderColor::all(c::DIALOG_BORDER))).with_children(|footer| {
                            for action in [Action::Discard, Action::Later, Action::Restore] {
                                ui::spawn_custom_text_button_with_text_marker(footer, action, Label::Button(action),
                                    font.clone(), "", ui::dialog_button_style(action == Action::Restore));
                            }
                        });
                    });
                });
        });
    }
}

pub(super) fn input(
    mut view: ResMut<RecoveryPrompt>,
    mut wheels: MessageReader<bevy::input::mouse::MouseWheel>,
    mut lists: Query<(&RelativeCursorPosition, &mut ScrollPosition), With<FileList>>,
    clicks: Query<(&Action, &ui::EditorButtonClick), Changed<ui::EditorButtonClick>>,
) {
    if view.released { view.released = false; }
    if !view.open || view.covered {
        wheels.clear();
        return;
    }
    for wheel in wheels.read() {
        for (cursor, mut scroll) in &mut lists {
            ui::EditorScrollArea::dialog_wheel(cursor, &mut scroll, wheel);
        }
    }
    if let Some((action, _)) = clicks.iter().find(|(_, click)| click.is_clicked()) {
        view.choose(*action);
    }
}

pub(super) fn present(
    view: Res<RecoveryPrompt>, locale: Res<EditorLocale>,
    mut overlays: Query<(Ref<Overlay>, &mut Node), Without<Action>>,
    mut buttons: Query<(&Action, &mut Node), Without<Overlay>>,
    mut labels: Query<(&Label, &mut Text)>,
) {
    let mut refresh = view.is_changed() || locale.is_changed();
    for (overlay, mut node) in &mut overlays {
        refresh |= overlay.is_added();
        let display = if view.open { Display::Flex } else { Display::None };
        if node.display != display { node.display = display; }
    }
    if !refresh || !view.open { return; }
    for (action, mut node) in &mut buttons {
        node.display = if view.enabled(*action) { Display::Flex } else { Display::None };
    }
    for (label, mut text) in &mut labels {
        **text = match *label {
            Label::Files => listing(&view, *locale),
            other => locale.text(match other {
                Label::Heading if view.confirm => "recovery.confirm",
                Label::Heading if view.rows.is_empty() => "recovery.check",
                Label::Heading => "recovery.heading",
                Label::Hint if view.confirm => "recovery.remove",
                Label::Hint if view.rows.is_empty() => "recovery.checked",
                Label::Hint => "recovery.hint",
                Label::Footnote if view.confirm => "recovery.irreversible",
                Label::Footnote if view.rows.is_empty() => "recovery.unchanged",
                Label::Footnote if view.rows.iter().any(|(_, ok)| !ok) => "recovery.conflict",
                Label::Footnote => "recovery.note",
                Label::Button(Action::Discard) if view.confirm => "recovery.delete",
                Label::Button(Action::Discard) => "recovery.discard",
                Label::Button(Action::Later) if view.confirm => "recovery.cancel",
                Label::Button(Action::Later) if view.rows.is_empty() => "recovery.continue",
                Label::Button(Action::Later) => "recovery.later",
                Label::Button(Action::Restore) => "recovery.restore",
                Label::Files => unreachable!(),
            }).to_owned(),
        };
    }
}

fn listing(view: &RecoveryPrompt, locale: EditorLocale) -> String {
    let mut lines = Vec::new();
    if view.recovered != 0 { lines.push(locale.text("recovery.transaction").to_owned()); }
    if view.damaged != 0 { lines.push(locale.text("recovery.damaged").to_owned()); }
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    for (r, ok) in &view.rows {
        let kind = locale.text(match r.doc.kind.as_str() {
            "scene" => "recovery.scene", "glb" => "recovery.glb", _ => "recovery.text",
        });
        let minutes = now.saturating_sub(r.captured / 1_000_000_000) / 60;
        let age = if minutes == 0 { locale.text("recovery.recent").to_owned() }
            else { locale.format("recovery.minutes", &[("n", minutes.to_string())]) };
        let status = if *ok { String::new() } else { format!("{} ", locale.text("recovery.kept")) };
        lines.push(format!("{status}{kind}   ·   {}   ·   {age}", r.doc.key));
    }
    lines.join("\n")
}

#[test]
fn closing_overlay_owns_wheel_click_and_escape_until_released() {
    use bevy::input::mouse::{MouseScrollUnit, MouseWheel};
    let mut app = App::new();
    app.add_message::<MouseWheel>().add_systems(Last, input);
    let mut prompt = RecoveryPrompt { open: true, ..default() };
    prompt.set_covered(true);
    prompt.cancel();
    app.insert_resource(prompt);
    let entity = app.world_mut().spawn((FileList, ScrollPosition::default(),
        RelativeCursorPosition { cursor_over: true, normalized: Some(Vec2::ZERO) })).id();
    let wheel = || MouseWheel {
        unit: MouseScrollUnit::Line, x: 0., y: -1., window: entity,
        phase: bevy::input::touch::TouchPhase::Moved,
    };
    app.world_mut().spawn((Action::Later, ui::EditorButtonClick::triggered()));
    app.world_mut().write_message(wheel());
    app.update();
    assert!(app.world().resource::<RecoveryPrompt>().open);
    assert_eq!(app.world().get::<ScrollPosition>(entity).unwrap().y, 0.);
    app.world_mut().resource_mut::<RecoveryPrompt>().set_covered(false);
    app.update();
    assert_eq!(app.world().get::<ScrollPosition>(entity).unwrap().y, 0.);
    app.world_mut().write_message(wheel());
    app.update();
    assert_eq!(app.world().get::<ScrollPosition>(entity).unwrap().y, 24.);
    app.world_mut().resource_mut::<RecoveryPrompt>().cancel();
    assert!(!app.world().resource::<RecoveryPrompt>().open);
}
