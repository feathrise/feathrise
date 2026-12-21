//! 碰撞页两种视图共用的引用表，按工作台正文实际视区复用文字行。
use super::{Panel, TAB, view::text, visible};
use feathrise_editor_core::PresetWorkspaceState;
use feathrise_editor_core::SceneEditorPresetWorkspaceScroll;
use feathrise_editor_preset_workspace::collision::ReferenceRow;
use feathrise_editor_ui::continuous_list;
use bevy::prelude::*;
use feathrise_editor_ui::{
    colors,
    data_table::{self, Column, Table},
    metrics::ROW_HEIGHT,
};

#[derive(Component)]
pub(super) struct ReferenceList(Entity);

#[derive(Component)]
pub(super) struct ReferenceSlot {
    index: usize,
    labels: [Entity; 4],
}

// 对象名和稳定 ID 分行显示，固定行高让滚动位置与复用窗口共享同一几何。
const REFERENCE_ROW_HEIGHT: f32 = 2.0 * ROW_HEIGHT;

pub(super) fn spawn(parent: &mut ChildSpawnerCommands, font: &Handle<Font>) {
    let mut table = parent.spawn((
        Table::new([
            Column::flex(100.0, 3.0),
            Column::flex(80.0, 1.0),
            Column::flex(80.0, 0.75),
        ]),
        Node {
            width: percent(100),
            flex_direction: FlexDirection::Column,
            flex_shrink: 0.0,
            ..default()
        },
        Pickable::IGNORE,
    ));
    let table_id = table.id();
    table.with_children(|children| {
        children.spawn(data_table::row(None)).with_children(|row| {
            for (column, label) in ["对象", "场景", "来源"].into_iter().enumerate() {
                row.spawn(data_table::cell(table_id, column))
                    .with_child(text(font, label));
            }
        });
        children.spawn((
            ReferenceList(table_id),
            Node {
                width: percent(100),
                flex_shrink: 0.0,
                ..default()
            },
            Pickable::IGNORE,
        ));
    });
}

fn labels(row: &ReferenceRow) -> [&str; 4] {
    let id = row.object_id.as_deref().unwrap_or_default();
    let (name, id) = if row.object.is_empty() {
        (id, "")
    } else if row.object == id {
        (row.object.as_str(), "")
    } else {
        (row.object.as_str(), id)
    };
    [name, id, &row.scene, row.source]
}

fn spawn_slot(
    parent: &mut ChildSpawnerCommands,
    font: &Handle<Font>,
    table: Entity,
    index: usize,
    position: usize,
    value: &ReferenceRow,
) {
    let (mut node, fill, border, pickable) = data_table::row(Some(position));
    node.position_type = PositionType::Absolute;
    node.top = px(position as f32 * REFERENCE_ROW_HEIGHT);
    node.height = px(REFERENCE_ROW_HEIGHT);
    // 行内裁剪允许对象 ID 自动折行，同时保证长文字不改变全表的滚动高度。
    node.overflow = Overflow::clip();
    let mut row = parent.spawn((Name::new("碰撞层引用行"), node, fill, border, pickable));
    let mut entities = [Entity::PLACEHOLDER; 4];
    let [object, id, scene, source] = labels(value);
    row.with_children(|cells| {
        cells
            .spawn(data_table::cell(table, 0))
            .with_children(|cell| {
                cell.spawn((
                    Node {
                        width: percent(100),
                        min_width: px(0),
                        flex_direction: FlexDirection::Column,
                        justify_content: JustifyContent::Center,
                        ..default()
                    },
                    Pickable::IGNORE,
                ))
                .with_children(|column| {
                    entities[0] = column.spawn(text(font, object)).id();
                    entities[1] = column
                        .spawn(text(font, id))
                        .insert((
                            TextFont {
                                font: font.clone().into(),
                                font_size: px(11).into(),
                                ..default()
                            },
                            TextColor(colors::TEXT_MUTED),
                        ))
                        .id();
                });
            });
        for (column, label) in [(1, scene), (2, source)] {
            cells
                .spawn(data_table::cell(table, column))
                .with_children(|cell| {
                    entities[column + 1] = cell.spawn(text(font, label)).id();
                });
        }
    });
    row.insert(ReferenceSlot {
        index,
        labels: entities,
    });
}

/// 全部引用决定滚动高度，仅为当前视区和过扫预留可见行实体。
#[allow(clippy::too_many_arguments)]
pub(super) fn present(
    mut commands: Commands,
    panel: Res<Panel>,
    workspace: Res<PresetWorkspaceState>,
    server: Res<AssetServer>,
    pages: Query<
        (&ComputedNode, &UiGlobalTransform, &ScrollPosition),
        With<SceneEditorPresetWorkspaceScroll>,
    >,
    parents: Query<&ChildOf>,
    mut lists: Query<(
        Entity,
        &ReferenceList,
        &mut Node,
        &ComputedNode,
        &UiGlobalTransform,
    )>,
    mut slots: Query<(&ReferenceSlot, &mut Node, &mut BackgroundColor), Without<ReferenceList>>,
    mut texts: Query<&mut Text>,
    mut previous: Local<Option<(Entity, u64, usize, usize)>>,
) {
    if workspace.active_tab != TAB || !panel.shows_references() {
        return;
    }
    let Ok((entity, table, mut node, list, list_transform)) = lists.single_mut() else {
        return;
    };
    // 工作台内其他工具也能滚动。只使用引用表所在正文的实际视区。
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
    let window = &rows[first..first.saturating_add(capacity).min(rows.len())];
    let key = (entity, panel.revision, first, window.len());
    if *previous == Some(key) {
        return;
    }
    *previous = Some(key);
    let mut allocated = 0;
    for (slot, mut row, mut fill) in &mut slots {
        allocated = allocated.max(slot.index + 1);
        let value = window.get(slot.index);
        visible(&mut row, value.is_some());
        if let Some(value) = value {
            let position = first + slot.index;
            row.top = px(position as f32 * REFERENCE_ROW_HEIGHT);
            fill.set_if_neq(data_table::row(Some(position)).1);
            if let Ok(fields) = texts.get_many_mut(slot.labels) {
                for (mut text, label) in fields.into_iter().zip(labels(value)) {
                    if text.0 != label {
                        text.0.clear();
                        text.0.push_str(label);
                    }
                }
            }
        }
    }
    if allocated < window.len() {
        let font = feathrise_editor_core::editor_font(&server, feathrise_editor_core::FONT_PATH);
        commands.entity(entity).with_children(|children| {
            for (index, value) in window.iter().enumerate().skip(allocated) {
                spawn_slot(children, &font, table.0, index, first + index, value);
            }
        });
    }
}
