//! 中央工程页常驻输入框；列表只在选择、搜索、配置或引用检查改变后刷新。
use super::selector::{DismissMenu, Expanded, Menu, ToggleMenu};
use super::*;
use crate::{
    components::SceneEditorPresetWorkspaceScroll,
    ui::{
        continuous_list,
        vegetation_preset_editor::{PresetWorkspaceEditorHost, PresetWorkspaceTabHost},
    },
};
use bevy::{
    text::{EditableText, LineBreak},
    ui::FocusPolicy,
};
use feathrise_editor_core::EditorTextInput;

#[derive(Component)]
struct Body;
#[derive(Component)]
struct Tab;
#[derive(Component)]
struct Details;
#[derive(Component)]
struct LayerList;
#[derive(Component)]
struct Status;
#[derive(Component)]
struct ReferenceList;
#[derive(Component)]
struct ReferenceRow(usize);

const REFERENCE_ROW_HEIGHT: f32 = feathrise_editor_ui::metrics::ROW_HEIGHT;

pub(super) fn text(font: &Handle<Font>, value: &str) -> impl Bundle {
    (
        Text::new(value),
        TextFont {
            font: font.clone().into(),
            font_size: px(14).into(),
            ..default()
        },
        TextColor(colors::TEXT_PRIMARY),
        TextLayout::linebreak(LineBreak::AnyCharacter),
        Pickable::IGNORE,
    )
}
fn row() -> Node {
    Node {
        flex_wrap: FlexWrap::Wrap,
        align_items: AlignItems::Center,
        column_gap: px(5),
        row_gap: px(4),
        ..default()
    }
}
fn column() -> Node {
    Node {
        width: percent(100),
        min_width: px(0),
        flex_direction: FlexDirection::Column,
        row_gap: px(5),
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
            width: px(210),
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
        BorderColor::all(colors::COPPER_BORDER_WEAK),
        BackgroundColor(colors::INPUT_BG),
    ));
}

pub(super) fn install(app: &mut App) {
    app.add_systems(
        Update,
        (mount, present, present_references)
            .chain()
            .after(crate::ui::vegetation_preset_editor::PresetWorkspaceRebuildSet)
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
                        row_gap: px(8),
                        ..column()
                    },
                ))
                .with_children(|p| {
                    p.spawn(row()).with_children(|r| {
                        r.spawn(text(&font, "搜索碰撞层"));
                        field(r, &font, Field::Search);
                        button(r, &font, "重新读取", Action::Reload);
                    });
                    p.spawn((LayerList, column()));
                    p.spawn(row()).with_children(|r| {
                        r.spawn(text(&font, "层名称"));
                        field(r, &font, Field::Name);
                        button(r, &font, "新增", Action::Add);
                        button(r, &font, "改名", Action::Rename);
                    });
                    p.spawn((Details, column()));
                    p.spawn((Status, text(&font, "")));
                    p.spawn((
                        ReferenceList,
                        Node {
                            flex_shrink: 0.0,
                            ..column()
                        },
                    ));
                });
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn present(
    mut commands: Commands,
    panel: Res<Panel>,
    catalog: Res<CollisionCatalog>,
    expanded: Res<Expanded>,
    workspace: Res<VegetationPresetEditorState>,
    domains: Res<WorkspaceDomainState>,
    server: Res<AssetServer>,
    hosts: Query<Entity, With<PresetWorkspaceTabHost>>,
    tabs: Query<Entity, With<Tab>>,
    mut bodies: Query<&mut Node, With<Body>>,
    lists: Query<Entity, With<LayerList>>,
    details: Query<Entity, With<Details>>,
    mut status: Query<&mut Text, With<Status>>,
    mut tab_key: Local<Option<(Entity, u64, bool, bool)>>,
    mut content_key: Local<Option<(Entity, u64, Option<CollisionLayerId>)>>,
) {
    let open = domains.is_open(TAB);
    let active = open && workspace.active_tab == TAB;
    if let Ok(host) = hosts.single() {
        let key = (host, domains.presented_revision, open, active);
        if *tab_key != Some(key) {
            *tab_key = Some(key);
            for tab in &tabs {
                commands.entity(tab).try_despawn();
            }
            if open {
                let font =
                    feathrise_editor_core::editor_font(&server, feathrise_editor_core::FONT_PATH);
                commands.entity(host).with_children(|p| {
                    p.spawn((Tab, feathrise_editor_ui::workspace_tabs::tab_list_node()))
                        .with_children(|r| {
                            feathrise_editor_ui::workspace_tabs::spawn_preset_tab(
                                r,
                                &font,
                                "碰撞层与关系",
                                OpenCollisionSettings,
                                Action::Close,
                                active,
                                false,
                            )
                        });
                });
            }
        }
    }
    for mut node in &mut bodies {
        visible(&mut node, active);
    }
    if !active {
        *content_key = None;
        return;
    }
    let (Ok(list), Ok(detail)) = (lists.single(), details.single()) else {
        return;
    };
    let key = (list, panel.revision, expanded.response());
    if *content_key == Some(key) && !catalog.is_changed() {
        return;
    }
    *content_key = Some(key);
    let font = feathrise_editor_core::editor_font(&server, feathrise_editor_core::FONT_PATH);
    let pattern = panel.search.trim().to_lowercase();
    let matches: Vec<_> = catalog
        .layers
        .iter()
        .filter(|l| l.name.to_lowercase().contains(&pattern))
        .collect();
    commands
        .entity(list)
        .despawn_related::<Children>()
        .with_children(|p| {
            if matches.is_empty() {
                p.spawn(text(&font, "没有匹配的碰撞层"));
            }
            p.spawn(row()).with_children(|r| {
                for l in &matches {
                    let label = if l.id == panel.selected {
                        format!("✓ {}", l.name)
                    } else {
                        l.name.clone()
                    };
                    button(r, &font, &label, Action::Select(l.id));
                }
            });
        });
    commands
        .entity(detail)
        .despawn_related::<Children>()
        .with_children(|p| {
            let Some(layer) = catalog.layer(panel.selected) else {
                p.spawn(text(&font, "请选择碰撞层"));
                return;
            };
            p.spawn(row()).with_children(|r| {
                r.spawn(text(&font, &format!("{} · 碰撞关系", layer.name)));
                button(r, &font, "查看引用", Action::References(None));
                button(r, &font, "删除此层", Action::Delete);
            });
            p.spawn(text(
                &font,
                "阻挡会阻止穿过。感应允许穿过并报告重叠的开始和结束。忽略会跳过这对层的接触和感应。",
            ));
            p.spawn(Node { align_items: AlignItems::FlexStart, ..row() }).with_children(|r| {
                for other in &catalog.layers {
                    let response = catalog.response(layer.id, other.id);
                    let open = expanded.response() == Some(other.id);
                    r.spawn(Node { width: Val::Auto, ..column() }).with_children(|menu| {
                        let arrow = if open { "▲" } else { "▼" };
                        button(menu, &font, &format!("{}　{} {arrow}", other.name, response.label()),
                            ToggleMenu(Menu::Response(other.id)));
                        if open {
                            for value in [CollisionResponse::Block, CollisionResponse::Sense, CollisionResponse::Ignore] {
                                let label = if response == value {
                                    format!("✓ {}", value.label())
                                } else {
                                    value.label().into()
                                };
                                button(menu, &font, &label, Action::Rule(layer.id, other.id, value))
                                    .insert(DismissMenu);
                            }
                        }
                    });
                }
            });
            if panel.references_open {
                p.spawn(row()).with_children(|r| {
                    for (scope, label) in [(ReferenceScope::Current, "当前场景"), (ReferenceScope::All, "所有场景")] {
                        let label = if panel.reference_scope == scope { format!("✓ {label}") } else { label.into() };
                        button(r, &font, &label, Action::References(Some(scope)));
                    }
                });
            }
        });
    for mut text in &mut status {
        text.0.clone_from(&panel.status);
    }
}

/// 复用正文的滚动位置和连续列表几何。完整结果决定高度，文字槽只跟随可见行数。
fn present_references(
    mut commands: Commands,
    panel: Res<Panel>,
    workspace: Res<VegetationPresetEditorState>,
    server: Res<AssetServer>,
    pages: Query<
        (&ComputedNode, &UiGlobalTransform, &ScrollPosition),
        With<SceneEditorPresetWorkspaceScroll>,
    >,
    parents: Query<&ChildOf>,
    mut lists: Query<(Entity, &mut Node, &ComputedNode, &UiGlobalTransform), With<ReferenceList>>,
    mut slots: Query<(&ReferenceRow, &mut Node, &mut Text), Without<ReferenceList>>,
    mut previous: Local<Option<(Entity, u64, usize, usize)>>,
) {
    if workspace.active_tab != TAB {
        return;
    }
    let Ok((entity, mut node, list, list_transform)) = lists.single_mut() else {
        return;
    };
    // 工作台内其他工具也能滚动。只使用引用列表所在正文的实际视区。
    let Some((page, page_transform, scroll)) = parents
        .iter_ancestors(entity)
        .find_map(|parent| pages.get(parent).ok())
    else {
        return;
    };
    let rows = panel
        .references
        .as_ref()
        .map_or(&[][..], |refs| refs.rows.as_slice());
    let height = px(continuous_list::content_height(
        rows.len(),
        1,
        REFERENCE_ROW_HEIGHT,
        0.0,
    ));
    if node.height != height {
        node.height = height;
    }
    let capacity = continuous_list::pool_capacity(
        page.size().y * page.inverse_scale_factor(),
        1,
        REFERENCE_ROW_HEIGHT,
    );
    let first = continuous_list::first_visible(
        list,
        list_transform,
        page,
        page_transform,
        scroll,
        1,
        REFERENCE_ROW_HEIGHT,
        rows.len(),
    );
    let window = &rows[first..(first + capacity).min(rows.len())];
    let key = (entity, panel.revision, first, window.len());
    if *previous == Some(key) {
        return;
    }
    *previous = Some(key);
    let offset = |slot| px((first + slot) as f32 * REFERENCE_ROW_HEIGHT);
    let mut allocated = 0;
    for (slot, mut row, mut text) in &mut slots {
        allocated = allocated.max(slot.0 + 1);
        let value = window.get(slot.0);
        visible(&mut row, value.is_some());
        if let Some(value) = value {
            row.top = offset(slot.0);
            if text.0 != *value {
                text.0.clone_from(value);
            }
        }
    }
    if allocated < window.len() {
        let font = feathrise_editor_core::editor_font(&server, feathrise_editor_core::FONT_PATH);
        commands.entity(entity).with_children(|children| {
            for (slot, value) in window.iter().enumerate().skip(allocated) {
                children
                    .spawn((
                        ReferenceRow(slot),
                        Node {
                            position_type: PositionType::Absolute,
                            top: offset(slot),
                            width: percent(100),
                            height: px(REFERENCE_ROW_HEIGHT),
                            overflow: Overflow::clip(),
                            ..default()
                        },
                        text(&font, value),
                    ))
                    .insert(TextLayout::linebreak(LineBreak::NoWrap));
            }
        });
    }
}
