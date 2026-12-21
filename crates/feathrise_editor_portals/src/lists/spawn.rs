//! 源点和目标落点共享顺序检查与增删预算，已有行的交互身份保持稳定。
use bevy::prelude::*;
use feathrise_editor_scene_model::portals::{PortalLists, PortalRowCaption, components::*};
use feathrise_editor_ui::{InteractionButton, colors, metrics as ui_metrics};
use super::PORTAL_ROW_HEIGHT;

const PORTAL_ROW_ENTITY_CHANGES_PER_FRAME: usize = 32;

pub(super) fn spawn_portal_list_rows(
    mut commands: Commands,
    lists: Res<PortalLists>,
    server: Res<AssetServer>,
    current: Query<(Entity, Option<&Children>), With<SceneEditorCurrentPortalList>>,
    targets: Query<(Entity, Option<&Children>), With<SceneEditorTargetPortalList>>,
    added: Query<(), Or<(Added<SceneEditorCurrentPortalList>, Added<SceneEditorTargetPortalList>)>>,
    current_rows: Query<&SceneEditorCurrentPortalRow>,
    target_rows: Query<&SceneEditorTargetPortalRow>,
    mut applied: Local<Option<(usize, usize)>>,
) {
    let counts = (lists.current_count, lists.target_count);
    if !lists.visible { *applied = None; return; }
    if *applied == Some(counts) && added.is_empty() { return; }
    let font = feathrise_editor_core::editor_font(&server, feathrise_editor_core::FONT_PATH);
    let mut budget = PORTAL_ROW_ENTITY_CHANGES_PER_FRAME;
    let mut complete = true;
    for (container, children) in &current {
        complete &= reconcile_rows(&mut commands, container, children, &current_rows, counts.0, &font, &mut budget);
    }
    for (container, children) in &targets {
        complete &= reconcile_rows(&mut commands, container, children, &target_rows, counts.1, &font, &mut budget);
    }
    *applied = complete.then_some(counts);
}

/// 差异只有行绑定的身份和文字标记。零槽的默认落点由目标绑定系统解释。
trait PortalRow: Component + Sized {
    type Label: Component + Default;
    fn new(slot: usize) -> Self;
    fn slot(&self) -> usize;
}

impl PortalRow for SceneEditorCurrentPortalRow {
    type Label = SceneEditorCurrentPortalRowText;
    fn new(slot: usize) -> Self { Self { slot, portal_id: None } }
    fn slot(&self) -> usize { self.slot }
}

impl PortalRow for SceneEditorTargetPortalRow {
    type Label = SceneEditorTargetPortalRowText;
    fn new(slot: usize) -> Self { Self { slot, target: None } }
    fn slot(&self) -> usize { self.slot }
}

fn reconcile_rows<R: PortalRow>(
    commands: &mut Commands, container: Entity, children: Option<&Children>,
    rows: &Query<&R>, expected: usize, font: &Handle<Font>, remaining: &mut usize,
) -> bool {
    let existing: Vec<_> = children.into_iter().flat_map(|items| items.iter())
        .filter_map(|child| rows.get(child).ok().map(|row| (child, row.slot()))).collect();
    let count = existing.len();
    let valid = rows_form_ordered_prefix(&existing);
    if !valid || count > expected {
        let remove = if valid { count - expected } else { count };
        let changed = remove.min(*remaining);
        for (entity, _) in existing.into_iter().rev().take(changed) {
            commands.entity(entity).try_despawn();
        }
        *remaining -= changed;
        return (valid || expected == 0) && count - changed == expected;
    }
    let end = expected.min(count + *remaining);
    if count == end { return end == expected; }
    *remaining -= end - count;
    commands.entity(container).with_children(|parent| {
        for slot in count..end {
            parent.spawn((
                InteractionButton, R::new(slot), PortalRowCaption::default(), portal_row_node(),
                BackgroundColor(colors::SLOT_BG), BorderColor::all(colors::COPPER_BORDER_WEAK),
            )).with_child((
                R::Label::default(), Text::new(""), portal_row_font(font.clone()),
                TextColor(colors::TEXT_PRIMARY), TextLayout::no_wrap(), portal_row_text_node(),
            ));
        }
    });
    end == expected
}

/// 验证Children中的行marker严格形成`0..len`前缀，防止异常实体顺序造成错绑。
fn rows_form_ordered_prefix(existing: &[(Entity, usize)]) -> bool {
    existing
        .iter()
        .enumerate()
        .all(|(expected, (_, actual))| expected == *actual) // 正常增删只维护尾部，不需要重建既有行。
}

/// 构造传送行的共享布局；每次调用只创建普通值，不分配资产。
fn portal_row_node() -> Node {
    Node {
        display: Display::None,        // Presentation绑定真实对象后才恢复布局和命中。
        width: percent(100),           // 使用玩法页正文完整宽度。
        height: px(PORTAL_ROW_HEIGHT), // 与容器高度公式共享24px。
        flex_shrink: 0.0,              // 低窗口由外层滚动，不压扁点击区域。
        align_items: AlignItems::Center, // 单行文字垂直居中。
        padding: UiRect::horizontal(px(4)), // 铜边内保留紧凑安全距离。
        border: UiRect::all(px(1)),    // 一像素边界不抢主按钮层级。
        overflow: Overflow::clip_x(),  // 长标签和SceneId不撑宽左栏。
        ..default()                    // 其余采用Bevy稳定默认布局。
    }
}

fn portal_row_text_node() -> Node {
    Node { width: percent(100), min_width: px(0), overflow: Overflow::clip_x(), ..default() }
}

/// 构造传送行共享字体组件；句柄克隆保持O(1)。
fn portal_row_font(font: Handle<Font>) -> TextFont {
    TextFont {
        font: font.into(),
        font_size: ui_metrics::FONT_CONTROL.into(), // 与水域对象行保持同一信息密度。
        ..default()            // 字重和抗锯齿沿用项目字体默认值。
    }
}

#[cfg(test)]
mod tests {
    use bevy::asset::AssetPlugin; // 正式字体句柄路径需要最小AssetServer资源。

    use super::*; // 直接验证生产行生成器不再把完整列表截断成四项。

    /// 返回当前测试World中已经生成的源点行槽位。
    fn current_row_slots(world: &mut World) -> Vec<usize> {
        let mut rows = world.query::<&SceneEditorCurrentPortalRow>(); // QueryState只读取行marker。
        let mut slots = rows.iter(world).map(|row| row.slot).collect::<Vec<_>>(); // ECS迭代顺序不作为显示顺序依据。
        slots.sort_unstable(); // 通过扁平索引验证完整连续集合。
        slots
    }

    #[test]
    fn current_portal_rows_generate_all_forty_three_entries_in_order() {
        let mut app = App::new(); // 最小ECS应用足以执行真实Commands父子关系生成。
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Font>() // AssetServer分配正式字体句柄前必须登记字体资产类型。
            .insert_resource(PortalLists { visible: true, current_count: 43, target_count: 2, ..default() })
            .add_systems(Update, spawn_portal_list_rows); // 使用产品中的同一有界增量函数。
        app.world_mut().spawn(SceneEditorTargetPortalList);
        app.world_mut().spawn(SceneEditorCurrentPortalList); // 模拟BSN创建当前场景列表容器。

        app.update(); // 首帧Deferred Commands只采用固定预算允许的行与文字子项。
        assert_eq!(
            current_row_slots(app.world_mut()),
            (0..PORTAL_ROW_ENTITY_CHANGES_PER_FRAME).collect::<Vec<_>>(),
        ); // 四十三项不会被误当成固定四行，但也不能单帧无上限创建。
        let world = app.world_mut();
        assert_eq!(world.query::<&SceneEditorTargetPortalRow>().iter(world).count(), 0);
        app.update(); // 第二帧继续从连续前缀尾部补齐剩余十一项。

        assert_eq!(
            current_row_slots(app.world_mut()),
            (0..43).collect::<Vec<_>>(),
        ); // 最终不得漏掉任何真实索引。
        let world = app.world_mut();
        assert_eq!(world.query::<&SceneEditorTargetPortalRow>().iter(world).count(), 2);
        world.resource_mut::<PortalLists>().current_count = 0;
        app.update();
        assert_eq!(current_row_slots(app.world_mut()).len(), 11);
        app.update();
        assert!(current_row_slots(app.world_mut()).is_empty());
    }

    #[test]
    fn row_prefix_validation_rejects_gaps_and_reordering() {
        let first = Entity::from_raw_u32(1).expect("测试实体编号有效"); // 实体身份只用于占位，不访问World。
        let second = Entity::from_raw_u32(2).expect("测试实体编号有效"); // 第二个占位实体保持唯一。
        assert!(rows_form_ordered_prefix(&[(first, 0), (second, 1)])); // 连续Children顺序可安全增量维护尾部。
        assert!(!rows_form_ordered_prefix(&[(first, 1), (second, 0)])); // 错序时必须走完整修复路径。
        assert!(!rows_form_ordered_prefix(&[(first, 0), (second, 2)])); // 断号时不得把显示位置错绑到数据索引。
    }
}
