//! 中央工程页常驻输入框；列表只在选择、搜索、配置或引用检查改变后刷新。
use super::*;
use crate::ui::vegetation_preset_editor::{PresetWorkspaceEditorHost, PresetWorkspaceTabHost};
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
        (mount, present)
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
                });
        });
    }
}

fn pager(p: &mut ChildSpawnerCommands, font: &Handle<Font>, page: usize, total: usize) {
    if total <= PAGE_SIZE {
        return;
    }
    p.spawn(row()).with_children(|r| {
        if page > 0 {
            button(r, font, "上一页", Action::Page(page - 1));
        }
        r.spawn(text(
            font,
            &format!("{} / {}", page + 1, total.div_ceil(PAGE_SIZE)),
        ));
        if (page + 1) * PAGE_SIZE < total {
            button(r, font, "下一页", Action::Page(page + 1));
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn present(
    mut commands: Commands,
    panel: Res<Panel>,
    catalog: Res<CollisionCatalog>,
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
    mut content_key: Local<Option<(Entity, u64)>>,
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
    if *content_key == Some((list, panel.revision)) && !catalog.is_changed() {
        return;
    }
    *content_key = Some((list, panel.revision));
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
                button(r, &font, "查看引用", Action::References);
                button(r, &font, "删除此层", Action::Delete);
            });
            p.spawn(text(
                &font,
                "点击下方关系可切换。阻挡会拦住物体，感应会报告接触，忽略会让物体直接穿过。",
            ));
            p.spawn(row()).with_children(|r| {
                for other in &catalog.layers {
                    let response = catalog.response(layer.id, other.id);
                    button(
                        r,
                        &font,
                        &format!("{}　{}", other.name, response.label()),
                        Action::Rule(other.id),
                    );
                }
            });
            if !panel.references.is_empty() {
                let page = panel
                    .reference_page
                    .min((panel.references.len() - 1) / PAGE_SIZE);
                for item in panel
                    .references
                    .iter()
                    .skip(page * PAGE_SIZE)
                    .take(PAGE_SIZE)
                {
                    p.spawn(text(&font, item));
                }
                pager(p, &font, page, panel.references.len());
            }
        });
    for mut text in &mut status {
        text.0.clone_from(&panel.status);
    }
}
