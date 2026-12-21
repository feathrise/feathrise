//! 碰撞管理的布局和公共操作。两种视图使用同一组输入、选层和引用容器。
use super::*;
use feathrise_editor_domain_api::mounts::{PresetWorkspaceEditorHost, PresetWorkspaceTabHost};
use bevy::{
    text::{EditableText, LineBreak},
    ui::FocusPolicy,
};
use feathrise_editor_core::EditorTextInput;
use feathrise_editor_ui::{data_table::{self, Column, Table}, workspace_tabs::{TabKey, TabList}};

pub(super) fn visible(node: &mut Node, show: bool) {
    let display = if show { Display::Flex } else { Display::None };
    if node.display != display {
        node.display = display;
    }
}

pub(super) fn button<'a>(
    parent: &'a mut ChildSpawnerCommands,
    font: &Handle<Font>,
    label: &str,
    mark: impl Component,
) -> EntityCommands<'a> {
    styled_button(
        parent,
        font,
        label,
        mark,
        feathrise_editor_ui::dialog_button_style(false),
    )
}

pub(super) fn styled_button<'a>(
    parent: &'a mut ChildSpawnerCommands,
    font: &Handle<Font>,
    label: &str,
    mark: impl Component,
    style: feathrise_editor_ui::TextButtonStyle,
) -> EntityCommands<'a> {
    let mut command = parent.spawn((
        InteractionButton,
        mark,
        style.node,
        style.colors,
        BackgroundColor(style.colors.normal),
        BorderColor::all(style.border_color.unwrap_or(colors::DIALOG_BORDER)),
    ));
    command.with_child(self::label(font, label, style.font_size, style.text_color));
    command
}

#[derive(Component)]
pub(super) struct Body;

#[derive(Component, Clone, Copy)]
enum Part {
    LayoutBar,
    Content,
    LayerPanel,
    Search,
    Layers,
    Main,
    NameForm,
    Context,
    DetailBar,
    Matrix,
    MatrixGrid,
    Relations,
    RelationRows(Entity),
    References,
    Scope,
}

#[derive(Component)]
enum Caption {
    SubmitName,
    Status,
}

pub(super) use super::response::button as response_button;

pub(super) fn label(font: &Handle<Font>, value: &str, size: f32, color: Color) -> impl Bundle {
    (
        Text::new(value),
        TextFont {
            font: font.clone().into(),
            font_size: px(size).into(),
            ..default()
        },
        TextColor(color),
        TextLayout::linebreak(LineBreak::AnyCharacter),
        Pickable::IGNORE,
    )
}

pub(super) fn text(font: &Handle<Font>, value: &str) -> impl Bundle {
    label(font, value, 14., colors::TEXT_PRIMARY)
}

pub(super) fn row() -> Node {
    Node {
        flex_wrap: FlexWrap::Wrap,
        align_items: AlignItems::Center,
        column_gap: px(6),
        row_gap: px(4),
        flex_shrink: 0.,
        ..default()
    }
}

pub(super) fn column() -> Node {
    Node {
        width: percent(100),
        min_width: px(0),
        flex_direction: FlexDirection::Column,
        flex_shrink: 0.,
        row_gap: px(6),
        ..default()
    }
}

fn field(parent: &mut ChildSpawnerCommands, font: &Handle<Font>, kind: Field) {
    parent.spawn((
        Name::new(if kind == Field::Name {
            "碰撞层名称输入"
        } else {
            "碰撞层搜索输入"
        }),
        kind,
        EditorTextInput,
        EditableText::new(""),
        FocusPolicy::Block,
        Node {
            width: if kind == Field::Name {
                px(200)
            } else {
                percent(100)
            },
            max_width: percent(100),
            height: px(28),
            padding: UiRect::horizontal(px(6)),
            border: UiRect::all(px(1)),
            align_items: AlignItems::Center,
            overflow: Overflow::clip(),
            ..default()
        },
        TextFont {
            font: font.clone().into(),
            font_size: px(14).into(),
            ..default()
        },
        TextColor(colors::TEXT_PRIMARY),
        BorderColor::all(colors::INPUT_BORDER),
        BackgroundColor(colors::INPUT_BG),
    ));
}

pub(super) fn install(app: &mut App) {
    app.add_systems(
        Update,
        (
            mount,
            present_tab,
            present,
            response::captions,
            response::present,
            references::present,
        )
            .chain()
            .after(feathrise_editor_core::PresetWorkspaceRebuildSet)
            .in_set(SceneEditorSystemSet::Presentation),
    );
}

fn mount(
    mut commands: Commands,
    server: Res<AssetServer>,
    hosts: Query<Entity, Added<PresetWorkspaceEditorHost>>,
) {
    for host in &hosts {
        let font = feathrise_editor_core::editor_font(&server, feathrise_editor_core::FONT_PATH);
        commands.entity(host).with_children(|parent| {
            parent
                .spawn((
                    Body,
                    Node {
                        display: Display::None,
                        padding: UiRect::all(px(12)),
                        row_gap: px(10),
                        ..column()
                    },
                ))
                .with_children(|body| {
                    body.spawn((
                        Part::LayoutBar,
                        Node {
                            width: percent(100),
                            padding: UiRect::bottom(px(9)),
                            border: UiRect::bottom(px(1)),
                            ..row()
                        },
                        BorderColor::all(colors::COPPER_BORDER_WEAK),
                    ));
                    body.spawn((
                        Part::Content,
                        Node {
                            width: percent(100),
                            min_width: px(0),
                            column_gap: px(12),
                            row_gap: px(9),
                            ..row()
                        },
                    ))
                    .with_children(|content| {
                        content
                            .spawn((
                                Part::LayerPanel,
                                Node {
                                    padding: UiRect::all(px(9)),
                                    border: UiRect::all(px(1)),
                                    ..column()
                                },
                                BackgroundColor(colors::PANEL_BG_STRONG),
                                BorderColor::all(colors::COPPER_BORDER_WEAK),
                            ))
                            .with_children(|browser| {
                                browser.spawn(row()).with_children(|heading| {
                                    heading.spawn(text(&font, "碰撞层"));
                                    switch_button(
                                        heading,
                                        &font,
                                        "新增",
                                        Action::EditName(NameEdit::Add),
                                        true,
                                    );
                                });
                                browser
                                    .spawn((Part::Search, column()))
                                    .with_children(|search| {
                                        search.spawn(label(
                                            &font,
                                            "搜索碰撞层",
                                            12.,
                                            colors::TEXT_MUTED,
                                        ));
                                        field(search, &font, Field::Search);
                                    });
                                browser.spawn((Part::Layers, column()));
                                button(browser, &font, "重新读取", Action::Reload);
                            });
                        content
                            .spawn((Part::Main, column()))
                            .with_children(|main| mount_main(main, &font));
                    });
                    response::mount(body);
                });
        });
    }
}

fn mount_main(parent: &mut ChildSpawnerCommands, font: &Handle<Font>) {
    parent.spawn((Part::NameForm, row())).with_children(|form| {
        form.spawn(text(font, "层名称"));
        field(form, font, Field::Name);
        // 字段实体在编辑期间保持原样，中文候选、光标和选区不因状态更新丢失。
        feathrise_editor_ui::spawn_custom_text_button_with_text_marker(
            form,
            Action::SaveName,
            Caption::SubmitName,
            font.clone(),
            "",
            feathrise_editor_ui::dialog_button_style(true),
        );
        button(form, font, "取消", Action::CancelName);
    });
    parent
        .spawn((Part::Matrix, column()))
        .with_children(|matrix| {
            matrix.spawn((Part::MatrixGrid, matrix::viewport()));
            legend(matrix, font, true);
        });
    parent.spawn((
        Part::Context,
        Node {
            width: percent(100),
            ..row()
        },
    ));
    parent.spawn((
        Part::DetailBar,
        Node {
            width: percent(100),
            padding: UiRect::bottom(px(6)),
            border: UiRect::bottom(px(1)),
            ..row()
        },
        BorderColor::all(colors::COPPER_BORDER_WEAK),
    ));
    parent.spawn((Caption::Status, label(font, "", 13., colors::TEXT_MUTED)));
    parent
        .spawn((Part::Relations, column()))
        .with_children(|relations| {
            let mut table = relations.spawn((
                Table::new([Column::flex(96., 1.), Column::fixed(132.)]),
                Node {
                    row_gap: px(0),
                    ..column()
                },
            ));
            let id = table.id();
            table.with_children(|p| {
                p.spawn(data_table::row(None)).with_children(|header| {
                    for (index, title) in ["目标层", "响应"].into_iter().enumerate() {
                        header.spawn(data_table::cell(id, index)).with_child(label(
                            font,
                            title,
                            13.,
                            colors::TEXT_MUTED,
                        ));
                    }
                });
                p.spawn((
                    Part::RelationRows(id),
                    Node {
                        row_gap: px(0),
                        ..column()
                    },
                ));
            });
            legend(relations, font, false);
        });
    parent
        .spawn((Part::References, column()))
        .with_children(|references| {
            references.spawn((
                Part::Scope,
                Node {
                    width: percent(100),
                    ..row()
                },
            ));
            super::references::spawn(references, font);
        });
}

fn legend(parent: &mut ChildSpawnerCommands, font: &Handle<Font>, matrix: bool) {
    parent.spawn(row()).with_children(|p| {
        p.spawn(label(font, "阻挡 · 实体相撞", 12., colors::TEXT_ACCENT));
        p.spawn(label(
            font,
            "感应 · 穿过时报告重叠",
            12.,
            colors::TEXT_GREEN,
        ));
        p.spawn(label(font, "忽略 · 互不作用", 12., colors::TEXT_MUTED));
        if matrix {
            p.spawn(label(font, "每对层共用一个设置", 12., colors::TEXT_MUTED));
            p.spawn(matrix::scroll_cue(font));
        }
    });
}

fn switch_button(
    parent: &mut ChildSpawnerCommands,
    font: &Handle<Font>,
    caption: &str,
    action: Action,
    selected: bool,
) {
    styled_button(
        parent,
        font,
        caption,
        action,
        feathrise_editor_ui::dialog_button_style(selected),
    );
}

fn present_tab(
    mut commands: Commands,
    workspace: Res<PresetWorkspaceState>,
    domains: Res<WorkspaceDomainState>,
    server: Res<AssetServer>,
    hosts: Query<Entity, With<PresetWorkspaceTabHost>>,
    mut tabs: Local<TabList>,
    mut previous: Local<Option<(Entity, bool, bool)>>,
) {
    let open = domains.is_open(TAB);
    let active = open && workspace.active_tab == TAB;
    let Ok(host) = hosts.single() else { return };
    let key = (host, open, active);
    if *previous == Some(key) {
        return;
    }
    *previous = Some(key);
    let font = feathrise_editor_core::editor_font(&server, feathrise_editor_core::FONT_PATH);
    commands.entity(host).with_children(|parent| {
        tabs.sync(parent, (), &font, |row| {
            if open {
                row.tab(TabKey::Preset(TAB), "碰撞层与关系", false, active, false,
                    || (OpenCollisionSettings, (Action::Close, CloseCollisionSettings)));
            }
        });
    });
}

#[derive(Default)]
struct Previous {
    body: Option<Entity>,
    revision: u64,
    layout: Layout,
    detail_page: DetailPage,
    selected: CollisionLayerId,
    names: Vec<(CollisionLayerId, String)>,
    search: String,
}

fn present(
    mut commands: Commands,
    panel: Res<Panel>,
    catalog: Res<CollisionCatalog>,
    workspace: Res<PresetWorkspaceState>,
    server: Res<AssetServer>,
    mut bodies: Query<(Entity, &mut Node), With<Body>>,
    mut parts: Query<(Entity, &Part, &mut Node), Without<Body>>,
    mut captions: Query<(&Caption, &mut Text, &mut Node), (Without<Body>, Without<Part>)>,
    mut previous: Local<Previous>,
) {
    let Ok((body, mut node)) = bodies.single_mut() else {
        return;
    };
    let active = workspace.active_tab == TAB;
    if (node.display != Display::None) != active {
        visible(&mut node, active);
    }
    if !active {
        previous.body = None;
        return;
    }
    let mounted = previous.body != Some(body);
    if !mounted && previous.revision == panel.revision && !catalog.is_changed() {
        return;
    }
    let structure = mounted
        || !catalog
            .layers
            .iter()
            .map(|layer| (layer.id, layer.name.as_str()))
            .eq(previous.names.iter().map(|(id, name)| (*id, name.as_str())));
    let layout = mounted || previous.layout != panel.layout;
    let selected = mounted || previous.selected != panel.selected;
    let detail = layout || previous.detail_page != panel.detail_page;
    let filtered = previous.search != panel.search;
    let matrix = panel.layout == Layout::Matrix;
    let show_rules = !matrix && panel.detail_page == DetailPage::Relations;
    let show_references = panel.shows_references();
    let authorized_layer = catalog.layer(panel.selected);
    let font = feathrise_editor_core::editor_font(&server, feathrise_editor_core::FONT_PATH);
    for (entity, part, mut node) in &mut parts {
        match *part {
            Part::LayoutBar if layout => {
                commands
                    .entity(entity)
                    .despawn_related::<Children>()
                    .with_children(|bar| {
                        bar.spawn((
                            Node {
                                flex_grow: 1.,
                                min_width: px(0),
                                ..row()
                            },
                            Pickable::IGNORE,
                        ))
                        .with_child(label(
                            &font,
                            "工程设置",
                            13.,
                            colors::TEXT_MUTED,
                        ));
                        for (mode, title) in
                            [(Layout::Details, "分栏详情"), (Layout::Matrix, "关系矩阵")]
                        {
                            switch_button(
                                bar,
                                &font,
                                title,
                                Action::Layout(mode),
                                mode == panel.layout,
                            );
                        }
                    });
            }
            Part::Content if layout => {
                node.flex_direction = if matrix {
                    FlexDirection::Column
                } else {
                    FlexDirection::Row
                };
                node.flex_wrap = if matrix {
                    FlexWrap::NoWrap
                } else {
                    FlexWrap::Wrap
                };
                node.align_items = AlignItems::FlexStart;
            }
            Part::LayerPanel if layout => {
                node.width = if matrix { percent(100) } else { px(188) };
                node.max_width = percent(100);
                node.flex_direction = if matrix {
                    FlexDirection::Row
                } else {
                    FlexDirection::Column
                };
                node.flex_wrap = if matrix {
                    FlexWrap::Wrap
                } else {
                    FlexWrap::NoWrap
                };
                node.align_items = if matrix {
                    AlignItems::FlexEnd
                } else {
                    AlignItems::Stretch
                };
                node.column_gap = px(8);
            }
            Part::Search if layout => {
                node.width = if matrix { px(188) } else { percent(100) };
                node.max_width = percent(100);
            }
            Part::Layers if layout || structure || selected || filtered => {
                render_layer_list(
                    &mut commands,
                    entity,
                    &font,
                    &catalog,
                    &panel,
                    matrix,
                    &mut node,
                );
            }
            Part::Main if layout => {
                // 在窄工作区允许两栏换行，矩阵继续占满正文并在自己的视区横滚。
                node.width = if matrix { percent(100) } else { Val::Auto };
                node.flex_basis = if matrix { Val::Auto } else { px(0) };
                node.min_width = if matrix { px(0) } else { px(260) };
                node.flex_grow = if matrix { 0. } else { 1. };
            }
            Part::NameForm => visible(&mut node, panel.name_edit.is_some()),
            Part::Context if layout || selected || structure => {
                commands
                    .entity(entity)
                    .despawn_related::<Children>()
                    .with_children(|context| {
                        let Some(layer) = authorized_layer else {
                            context.spawn(text(&font, "请选择碰撞层"));
                            return;
                        };
                        let title = if matrix {
                            format!("{}的引用", layer.name)
                        } else {
                            layer.name.clone()
                        };
                        context.spawn((
                            Name::new("当前碰撞层"),
                            label(&font, &title, 19., colors::TEXT_PRIMARY),
                            Node {
                                flex_grow: 1.,
                                min_width: px(0),
                                ..default()
                            },
                        ));
                        button(context, &font, "改名", Action::EditName(NameEdit::Rename));
                        if !layer.id.is_world() {
                            button(context, &font, "删除此层", Action::Delete);
                        }
                    });
            }
            Part::DetailBar if detail => {
                visible(&mut node, !matrix);
                if !matrix {
                    commands
                        .entity(entity)
                        .despawn_related::<Children>()
                        .with_children(|bar| {
                            for (page, title) in [
                                (DetailPage::Relations, "碰撞关系"),
                                (DetailPage::References, "查看引用"),
                            ] {
                                switch_button(
                                    bar,
                                    &font,
                                    title,
                                    Action::DetailPage(page),
                                    page == panel.detail_page,
                                );
                            }
                        });
                }
            }
            Part::Matrix if layout => visible(&mut node, matrix),
            Part::MatrixGrid if layout || structure || selected => {
                commands.entity(entity).despawn_related::<Children>();
                if matrix {
                    commands.entity(entity).with_children(|parent| {
                        matrix::spawn(parent, &font, &catalog, panel.selected)
                    });
                }
            }
            Part::Relations if detail => visible(&mut node, show_rules),
            Part::RelationRows(table) if detail || structure || selected => {
                commands.entity(entity).despawn_related::<Children>();
                if show_rules && let Some(layer) = authorized_layer {
                    commands.entity(entity).with_children(|parent| {
                        for (i, target) in catalog.layers.iter().enumerate() {
                            parent.spawn(data_table::row(Some(i))).with_children(|row| {
                                row.spawn(data_table::cell(table, 0))
                                    .with_child(text(&font, &target.name));
                                row.spawn(data_table::cell(table, 1)).with_children(|cell| {
                                    response_button(
                                        cell,
                                        &font,
                                        layer.id,
                                        target.id,
                                        catalog.response(layer.id, target.id),
                                    );
                                });
                            });
                        }
                    });
                }
            }
            Part::References => visible(&mut node, show_references),
            Part::Scope if show_references => {
                commands
                    .entity(entity)
                    .despawn_related::<Children>()
                    .with_children(|scope| {
                        let summary = panel.references.as_ref().map_or_else(
                            || {
                                if panel.reference_status.is_empty() {
                                    "场景引用".to_owned()
                                } else {
                                    panel.reference_status.clone()
                                }
                            },
                            |results| format!("找到 {} 条引用", results.rows.len()),
                        );
                        scope.spawn((
                            label(&font, &summary, 13., colors::TEXT_MUTED),
                            Node {
                                flex_grow: 1.,
                                min_width: px(0),
                                ..default()
                            },
                        ));
                        for (value, title) in [
                            (ReferenceScope::Current, "当前场景"),
                            (ReferenceScope::All, "所有场景"),
                        ] {
                            let selected = value == panel.reference_scope;
                            let title = if selected {
                                format!("✓ {title}")
                            } else {
                                title.to_owned()
                            };
                            switch_button(
                                scope,
                                &font,
                                &title,
                                Action::ReferenceScope(value),
                                selected,
                            );
                        }
                    });
            }
            _ => {}
        }
    }
    for (caption, mut text, mut node) in &mut captions {
        match caption {
            Caption::SubmitName => {
                text.set_if_neq(Text::new(match panel.name_edit {
                    Some(NameEdit::Add) => "创建碰撞层",
                    Some(NameEdit::Rename) | None => "保存名称",
                }));
            }
            Caption::Status => {
                visible(&mut node, !panel.status.is_empty());
                if text.0 != panel.status {
                    text.0.clone_from(&panel.status);
                }
            }
        };
    }
    previous.body = Some(body);
    previous.revision = panel.revision;
    previous.layout = panel.layout;
    previous.detail_page = panel.detail_page;
    previous.selected = panel.selected;
    if filtered {
        previous.search.clone_from(&panel.search);
    }
    if structure {
        previous.names = catalog
            .layers
            .iter()
            .map(|layer| (layer.id, layer.name.clone()))
            .collect();
    }
}

fn render_layer_list(
    commands: &mut Commands,
    entity: Entity,
    font: &Handle<Font>,
    catalog: &CollisionCatalog,
    panel: &Panel,
    matrix: bool,
    node: &mut Node,
) {
    let pattern = panel.search.trim().to_lowercase();
    let show = !matrix || !pattern.is_empty();
    visible(node, show);
    node.flex_direction = if matrix {
        FlexDirection::Row
    } else {
        FlexDirection::Column
    };
    node.flex_wrap = if matrix {
        FlexWrap::Wrap
    } else {
        FlexWrap::NoWrap
    };
    node.column_gap = px(4);
    commands.entity(entity).despawn_related::<Children>();
    if show {
        commands.entity(entity).with_children(|list| {
            let mut matches = 0;
            for layer in catalog
                .layers
                .iter()
                .filter(|l| l.name.to_lowercase().contains(&pattern))
            {
                let selected = layer.id == panel.selected;
                let caption = if selected {
                    format!("✓ {}", layer.name)
                } else {
                    layer.name.clone()
                };
                let mut style = feathrise_editor_ui::dialog_button_style(selected);
                if !matrix {
                    style.node.width = percent(100);
                    style.node.justify_content = JustifyContent::Start;
                }
                styled_button(list, font, &caption, Action::Select(layer.id), style);
                matches += 1;
            }
            if matches == 0 {
                list.spawn(label(font, "没有匹配的碰撞层", 13., colors::TEXT_MUTED));
            }
        });
    }
}
