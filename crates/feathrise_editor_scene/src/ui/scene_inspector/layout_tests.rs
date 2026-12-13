//! 项目CJK字体下检查窄栏、缩放、DPI与固定行池；不替代原生窗口视觉验收。

use super::*;
use crate::ui::continuous_list::pool_capacity;
use crate::ui::list_layout::SCENE_OBJECT_ROW_PITCH;

fn set_tree_height(app: &mut App, height: f32) -> Entity {
    let world = app.world_mut();
    let tree = world.query_filtered::<Entity, With<InspectorTree>>().single(world).unwrap();
    let mut host = tree;
    while let Some(parent) = world.get::<ChildOf>(host) { host = parent.parent(); }
    *world.get_mut::<Node>(host).unwrap() = Node {
        width: px(340), height: px(height), flex_direction: FlexDirection::Column, ..default()
    };
    tree
}

#[test]
fn navigation_tree_and_properties_each_use_the_full_column_height() {
    let (mut app, host) = page(1);
    select(&mut app, false);
    let before = author(&app);
    let world = app.world_mut();
    world.resource_mut::<crate::ui::sidebars::SceneEditorSidebarState>().navigator = crate::ui::sidebars::EditorNavigatorTab::SceneTree;
    world.get_mut::<Node>(host).unwrap().height = px(800);
    let tree = set_tree_height(&mut app, 800.0);
    settle(&mut app);
    let world = app.world_mut();
    let body = world.query_filtered::<Entity, With<InspectorBody>>().single(world).unwrap();
    // 左列包含固定工具区和场景树，仍与右侧属性各自使用完整栏高。
    let tree_column = world.query_filtered::<Entity, With<crate::ui::gltf_browser::SceneTreePanel>>()
        .single(world).unwrap();
    assert_eq!(world.get::<ChildOf>(tree).unwrap().parent(), tree_column);
    for entity in [tree_column, body] {
        assert!(world.get::<ComputedNode>(entity).unwrap().size().y >= 790.0);
        assert_eq!(world.get::<Node>(entity).unwrap().flex_grow, 1.0);
    }
    assert_eq!(world.get::<Node>(tree).unwrap().flex_grow, 1.0);
    assert_eq!(author(&app), before);
}

#[test]
fn inspector_tree_and_properties_have_independent_scroll_hosts() {
    let (mut app, _) = page(1);
    select(&mut app, false);
    let before = author(&app);
    let world = app.world_mut();
    assert_eq!(
        world
            .query_filtered::<Entity, With<SceneEditorRightPanelScroll>>()
            .iter(world)
            .count(),
        1
    );
    assert_eq!(world.query_filtered::<Entity, With<crate::components::SceneEditorLeftPanelScroll>>().iter(world).count(), 1);
    for label in [
        "变换",
        "高度",
        "位置",
        "旋转 Y",
        "缩放",
        "网格水体（实验）",
    ] {
        assert_eq!(
            world
                .query::<(Entity, &Text)>()
                .iter(world)
                .filter(|(entity, text)| {
                    if text.as_str() != label { return false; }
                    if !matches!(label, "位置" | "缩放" | "变换" | "高度") { return true; }
                    // 应用菜单和隐藏的源节点属性也有同名文字；核对当前摆放面板参与布局的标签。
                    if world.get::<ComputedNode>(*entity).is_none_or(|node| node.size().min_element() <= 0.0) {
                        return false;
                    }
                    let mut ancestor = *entity;
                    loop {
                        if world.get::<SceneEditorPlacementTransformPanel>(ancestor).is_some() { return true; }
                        let Some(parent) = world.get::<ChildOf>(ancestor) else { return false; };
                        ancestor = parent.parent();
                    }
                })
                .count(),
            1,
            "检查器应保留唯一标签：{label}"
        );
    }
    assert_eq!(world.query::<&crate::ui::sidebars::SceneEditorSidebarHelpButton>()
        .iter(world).filter(|button| button.0 == crate::ui::sidebars::EditorSidebarHelp::Inspector).count(), 1,
        "完整来源通过唯一问号浮层查看，正文不再保留整行展开标签");
    assert!(world.query::<&Text>().iter(world)
        .all(|text| !matches!(text.as_str(), "定位" | "复制" | "删除")),
        "检查器只保留对象属性动作");
    for (action, expected) in [
        (PlacementTransformAction::RotateQuarterTurn, Display::None),
        (PlacementTransformAction::Relocate, Display::None),
        (PlacementTransformAction::FollowTerrain, Display::Flex),
        (PlacementTransformAction::FixedHeight, Display::Flex),
    ] {
        let (_, node) = world.query::<(&SceneEditorPlacementTransformActionButton, &Node)>()
            .iter(world).find(|(marker, _)| marker.0 == action).unwrap();
        assert_eq!(node.display, expected);
    }
    assert_eq!(author(&app), before);
}

#[test]
fn inspector_reflow_keeps_numeric_entities_specs_values_and_active_buffer() {
    let (mut app, host) = page(1);
    select(&mut app, true);
    app.world_mut().resource_mut::<SceneEditorState>().status =
        "失败反馈中的完整中文路径仍应可读。".repeat(12);
    let world = app.world_mut();
    let fields = world.query_filtered::<(Entity, &NumericInputConfig, &NumericInputValue), With<NumericInputRoot>>()
        .iter(world).map(|(entity, config, value)| (entity, *config, *value)).collect::<Vec<_>>();
    use crate::ui::placement_transform::SourceTransformField;
    // 同一源节点区供场景引用和独立 GLB 共用。选中整件摆放时只保留一组隐藏的源节点输入。
    let source_count = fields.iter().filter(|(id, ..)| world.get::<SourceTransformField>(*id).is_some()).count();
    assert_eq!(source_count, 9);
    assert_eq!(fields.len() - source_count, 27);
    let active = world
        .query::<(Entity, &PlacementTransformField)>()
        .iter(world)
        .find(|(_, field)| **field == PlacementTransformField::TranslationX)
        .unwrap()
        .0;
    world.resource_mut::<ActiveNumericInput>().entity = Some(active);
    let mut edit = world.get_mut::<NumericInputEditState>(active).unwrap();
    edit.editing = true;
    edit.buffer = "-123.456".into();
    let before = author(&app);
    let rotation_xyz = crate::authoring::placement_pose::placement_supports_full_rotation();
    for width in [260.0, 320.0, 420.0, 560.0] {
        app.world_mut().get_mut::<Node>(host).unwrap().width = px(width);
        for scale in [0.6, 1.0, 1.5] {
            app.world_mut().resource_mut::<UiScale>().0 = scale;
            for dpi in [1.0, 2.0] {
                let world = app.world_mut();
                for mut camera in world.query::<&mut Camera>().iter_mut(world) {
                    camera.computed.target_info.as_mut().unwrap().scale_factor = dpi;
                }
                settle(&mut app);
                let world = app.world_mut();
                let host_node = world.get::<ComputedNode>(host).unwrap();
                assert!((host_node.size().x - width * scale * dpi).abs() <= 1.1);
                let center = world.get::<UiGlobalTransform>(host).unwrap().translation.x;
                let left = center - host_node.size().x / 2.0;
                let right = center + host_node.size().x / 2.0;
                for (entity, config, value) in &fields {
                    assert_eq!(
                        world.get::<NumericInputConfig>(*entity).unwrap().0,
                        config.0
                    );
                    assert_eq!(world.get::<NumericInputValue>(*entity).unwrap(), value);
                    let node = world.get::<Node>(*entity).unwrap();
                    assert_eq!(node.width, percent(100));
                    assert_eq!(node.min_width, px(0));
                    let computed = world.get::<ComputedNode>(*entity).unwrap();
                    let field = world.get::<PlacementTransformField>(*entity);
                    if world.get::<SourceTransformField>(*entity).is_some()
                        || field.is_some_and(|field| field.is_cutout() || field.is_cuboid() || field.is_lod()
                        || (field.animation_rotation_axis().is_some() && !rotation_xyz)
                        || (*field == PlacementTransformField::Yaw && rotation_xyz))
                    {
                        assert_eq!(computed.size(), Vec2::ZERO); // 当前 SDK 和对象类型决定可见字段，隐藏项仍保留控件身份。
                    } else {
                        let axis = field.is_some_and(|field| field.translation_axis().is_some()
                            || field.animation_rotation_axis().is_some() || field.scale_axis().is_some());
                        let minimum_width = if axis { 55.0 } else { 160.0 };
                        assert!(computed.size().x > minimum_width * scale * dpi);
                        assert!(computed.size().x <= host_node.size().x + 1.1);
                    }
                }
                for axes in [
                    [PlacementTransformField::TranslationX, PlacementTransformField::TranslationY, PlacementTransformField::TranslationZ],
                    [PlacementTransformField::ScaleX, PlacementTransformField::ScaleY, PlacementTransformField::ScaleZ],
                ] {
                    let positions = axes.map(|axis| world.query::<(&PlacementTransformField, &UiGlobalTransform)>()
                        .iter(world).find(|(field, _)| **field == axis).unwrap().1.translation);
                    assert!((positions[0].y - positions[1].y).abs() <= 1.1);
                    assert!((positions[1].y - positions[2].y).abs() <= 1.1);
                    assert!(positions[0].x < positions[1].x && positions[1].x < positions[2].x);
                } // 同排只是布局变化，下面继续验证原焦点、完整缓冲与固定输入根数量。
                for (text, node, layout) in world.query::<(&Text, &ComputedNode, &TextLayout)>().iter(world) {
                    if node.size().x > 0.0 && matches!(text.as_str(), "位置" | "缩放") {
                        assert_eq!(layout.linebreak, bevy::text::LineBreak::NoWrap);
                        assert!(node.size().x + 1.1 >= 26.0 * scale * dpi);
                    }
                }
                for (entity, node, layout) in world
                    .query::<(Entity, &ComputedNode, &TextLayout)>()
                    .iter(world)
                {
                    if node.size().x == 0.0
                        || layout.linebreak != bevy::text::LineBreak::AnyCharacter
                    {
                        continue;
                    }
                    let center = world
                        .get::<UiGlobalTransform>(entity)
                        .unwrap()
                        .translation
                        .x;
                    assert!(center - node.size().x / 2.0 >= left - 1.1);
                    assert!(center + node.size().x / 2.0 <= right + 1.1);
                }
                assert_eq!(world.resource::<ActiveNumericInput>().entity, Some(active));
                assert_eq!(
                    world.get::<NumericInputEditState>(active).unwrap().buffer,
                    "-123.456"
                );
                assert_eq!(
                    world
                        .query_filtered::<Entity, With<NumericInputRoot>>()
                        .iter(world)
                        .count(),
                    fields.len()
                );
            }
        }
    }
    assert_eq!(author(&app), before);
}

#[test]
fn wall_properties_keep_both_height_fields_inside_the_inspector_at_real_scales() {
    use crate::authoring::BoundaryThicknessInputSlot;
    use crate::ui::scene_inspector::{
        SelectedToolPropertiesKind, install_selected_tool_properties_snapshot_presentation,
        set_selected_tool_properties_fixture, sync_selected_tool_properties,
    };

    let (mut app, host) = page(0);
    app.add_systems(Update, sync_selected_tool_properties.before(sync_scene_inspector));
    install_selected_tool_properties_snapshot_presentation(&mut app);
    set_selected_tool_properties_fixture(&mut app, Some(SelectedToolPropertiesKind::Boundary));
    settle(&mut app);
    let world = app.world_mut();
    let slot = world.query_filtered::<Entity, With<BoundaryThicknessInputSlot>>().single(world).unwrap();
    let fields: Vec<_> = world.get::<Children>(slot).unwrap().iter().collect();
    assert_eq!(fields.len(), 2, "空气墙只编辑底部和顶部世界高度");
    for width in [200.0, 260.0, 420.0] {
        app.world_mut().get_mut::<Node>(host).unwrap().width = px(width);
        for (scale, dpi) in [(0.6, 1.0), (1.0, 1.0), (1.5, 2.0)] {
            app.world_mut().resource_mut::<UiScale>().0 = scale;
            let world = app.world_mut();
            for mut camera in world.query::<&mut Camera>().iter_mut(world) {
                camera.computed.target_info.as_mut().unwrap().scale_factor = dpi;
            }
            settle(&mut app);
            let world = app.world();
            let host_width = world.get::<ComputedNode>(host).unwrap().size().x;
            for &field in &fields {
                let size = world.get::<ComputedNode>(field).unwrap().size();
                assert!(size.x > 0.0 && size.x <= host_width + 1.1, "空气墙属性越过栏宽 {width}/{scale}/{dpi}");
                let center = world.get::<UiGlobalTransform>(field).unwrap().translation.x;
                for child in world.get::<Children>(field).unwrap().iter() {
                    if world.get::<Text>(child).is_none() { continue; }
                    let label_center = world.get::<UiGlobalTransform>(child).unwrap().translation.x;
                    let label_width = world.get::<ComputedNode>(child).unwrap().size().x;
                    assert!((center - label_center).abs() + label_width * 0.5 <= size.x * 0.5 + 1.1);
                }
            }
        }
    }
}

#[test]
fn inspector_tree_reuses_rows_and_scrolls_to_the_last_object_in_low_window() {
    use bevy::ui_widgets::{Scrollbar, ScrollbarPlugin, ScrollbarThumb};

    for count in [0, 1, 8, 24] {
        let (mut app, _) = page(count);
        if !app.is_plugin_added::<ScrollbarPlugin>() { app.add_plugins(ScrollbarPlugin); }
        let tree = set_tree_height(&mut app, 160.0);
        let world = app.world_mut();
        let list_entity = world.query_filtered::<Entity, With<SceneEditorGltfBrowserList>>().single(world).unwrap();
        assert_eq!(list_entity, tree);
        // 轻量布局夹具不传播相机可见性，标志唯一视口可见以运行原生滚动条。
        world.entity_mut(tree).insert(InheritedVisibility::VISIBLE);
        settle(&mut app);
        let world = app.world_mut();
        let tree_layout = *world.get::<ComputedNode>(tree).unwrap();
        let tree_height = tree_layout.size().y * tree_layout.inverse_scale_factor();
        assert!(tree_height > 0.0 && tree_height <= 160.0);
        // 固定主 GLB 根行不占用滚动行池的槽位。
        assert_eq!(
            world
                .query_filtered::<Entity, (With<SceneEditorGltfBrowserRow>, Without<SceneTreeRootRow>)>()
                .iter(world)
                .count(),
            pool_capacity(tree_height, 1, SCENE_OBJECT_ROW_PITCH)
        );
        let tracks: Vec<_> = world.query::<(Entity, &Scrollbar)>().iter(world)
            .filter_map(|(entity, bar)| (bar.target == tree).then_some(entity)).collect();
        assert_eq!(tracks.len(), 1);
        let track = tracks[0];
        assert_eq!(world.get::<ChildOf>(track).unwrap().parent(), tree);
        let content_entity = world
            .query_filtered::<Entity, With<SceneEditorGltfBrowserListContent>>()
            .single(world).unwrap();
        let list = world.get::<Node>(content_entity).unwrap();
        let content_height = (count as f32 * SCENE_OBJECT_ROW_PITCH - 3.0).max(0.0);
        let maximum = (tree_layout.content_size().y - tree_layout.size().y).max(0.0)
            * tree_layout.inverse_scale_factor();
        assert_eq!(list.overflow.y, OverflowAxis::Clip);
        assert_eq!(list.height, px(content_height));
        assert_eq!(world.get::<Node>(track).unwrap().display == Display::Flex, maximum > 0.5,
            "{count} 行，真实滚动范围 {maximum}，视区高 {tree_height}");
        assert_eq!(
            list.display,
            if count == 0 {
                Display::None
            } else {
                Display::Flex
            }
        );
        let scroll = world.get::<Node>(tree).unwrap();
        assert_eq!(scroll.overflow.y, OverflowAxis::Scroll);
        assert_eq!(scroll.min_height, px(0));
        if count == 24 {
            let track_y = world.get::<UiGlobalTransform>(track).unwrap().translation.y;
            let thumb = world.get::<Children>(track).unwrap().iter()
                .find(|&child| world.get::<ScrollbarThumb>(child).is_some()).unwrap();
            assert!(world.get::<ComputedNode>(thumb).unwrap().size().y > 0.0);
            assert!(world.get::<ComputedNode>(thumb).unwrap().size().y < tree_height);
            world.get_mut::<ScrollPosition>(tree).unwrap().y = maximum + SCENE_OBJECT_ROW_PITCH;
            settle(&mut app);
            let world = app.world_mut();
            assert_eq!(world.get::<ScrollPosition>(tree).unwrap().y, maximum);
            assert_eq!(world.get::<UiGlobalTransform>(track).unwrap().translation.y, track_y);
            let mut bindings = world.query::<(Entity, &SceneEditorGltfBrowserRow, &Node)>();
            let last = bindings.iter(world).find_map(|(entity, row, node)| (row.entry_index == Some(count - 1)
                && node.top == px((count - 1) as f32 * SCENE_OBJECT_ROW_PITCH)).then_some(entity)).unwrap();
            let rect = |entity| crate::ui::list_layout::physical_rect(
                world.get::<ComputedNode>(entity).unwrap(), world.get::<UiGlobalTransform>(entity).unwrap());
            let view = rect(tree);
            let row = rect(last);
            assert!(row.min.y >= view.min.y && row.max.y <= view.max.y + 1.0, "最后一行应完整露出");
            assert!(!bindings.iter(world).any(|(_, row, _)| row.entry_index == Some(0)));

            set_tree_height(&mut app, 120.0);
            app.world_mut().resource_mut::<crate::ui::sidebars::SceneEditorSidebarState>()
                .scene_config_expanded = true;
            settle(&mut app);
            let world = app.world_mut();
            let mut rows = world.query::<(&Name, &ComputedNode)>();
            for entry in ["场景预览", "场景变量", "场景触发"] {
                assert!(rows.iter(world).any(|(name, node)| name.as_str() == entry && node.size().y > 0.));
            }
            let entries = world.query_filtered::<&ComputedNode, With<crate::ui::sidebars::SceneConfigEntries>>()
                .single(world).unwrap();
            assert!(entries.size().y > 0.0 && entries.content_size().y > entries.size().y);
            assert!(world.get::<ComputedNode>(tree).unwrap().size().y >= SCENE_OBJECT_ROW_PITCH);

            set_tree_height(&mut app, 1440.0);
            settle(&mut app);
            let world = app.world();
            assert_eq!(world.get::<Node>(track).unwrap().display, Display::None);
            assert_eq!(world.get::<ScrollPosition>(tree).unwrap().y, 0.0);
        }
    }
}

#[test]
fn inspector_tree_shows_later_group_in_the_available_viewport_without_inner_scrolling() {
    let mut placements: Vec<_> = (0..10).map(placement).collect();
    std::sync::Arc::make_mut(&mut placements[9].editor).group = "后续组".into();
    let (mut app, _) = page_with_placements(placements);
    let tree = set_tree_height(&mut app, 720.0);
    settle(&mut app);
    let world = app.world_mut();
    let group_index = world.resource::<EditorGltfBrowserState>().entries.iter().position(|entry| {
        matches!(&entry.kind, EditorGltfBrowserEntryKind::Group { name, .. } if name == "后续组")
    }).unwrap();
    assert_eq!(group_index, 9); // 组排在九条现有条目之后，位于旧八行裁切范围之外。
    let list = world.query_filtered::<Entity, With<SceneEditorGltfBrowserListContent>>().single(world).unwrap();
    assert_eq!(world.get::<ScrollPosition>(tree).unwrap().y, 0.0);
    let group = world.query::<(Entity, &SceneEditorGltfBrowserRow)>().iter(world)
        .find(|(_, row)| row.entry_index == Some(group_index)).unwrap().0;
    let vertical_extent = |entity| {
        let center = world.get::<UiGlobalTransform>(entity).unwrap().translation.y;
        let half_height = world.get::<ComputedNode>(entity).unwrap().size().y * 0.5;
        (center - half_height, center + half_height)
    };
    let (top, bottom) = vertical_extent(group);
    assert!(bottom > top);
    for viewport in [tree, list] {
        let (visible_top, visible_bottom) = vertical_extent(viewport);
        assert!(top >= visible_top && bottom <= visible_bottom);
    }
}

#[test]
fn inspector_tree_selection_keeps_the_single_measured_scroll_position() {
    let (mut app, _) = page(24);
    app.init_resource::<crate::resources::SceneEditorNumericScrubMouseGuard>()
        .init_resource::<crate::resources::EditorViewportSelectionState>()
        .init_resource::<crate::viewport::SelectedPlacementViewportState>()
        .add_systems(Update, handle_gltf_browser_input.before(refresh_gltf_browser_cache));
    let tree = set_tree_height(&mut app, 160.0);
    settle(&mut app);
    let world = app.world_mut();
    let list = world.query_filtered::<Entity, With<SceneEditorGltfBrowserListContent>>().single(world).unwrap();
    let layout = world.get::<ComputedNode>(tree).unwrap();
    let leading = crate::ui::continuous_list::scroll_content_top(
        world.get::<ComputedNode>(list).unwrap(), world.get::<UiGlobalTransform>(list).unwrap(),
        layout, world.get::<UiGlobalTransform>(tree).unwrap(),
    );
    let scroll = leading + 6.0 * SCENE_OBJECT_ROW_PITCH;
    assert!((layout.content_size().y - layout.size().y) * layout.inverse_scale_factor() > scroll);
    world.get_mut::<ScrollPosition>(tree).unwrap().y = scroll;
    settle(&mut app);

    for index in [7, 8] {
        let world = app.world_mut();
        let row = world.query::<(Entity, &SceneEditorGltfBrowserRow)>().iter(world)
            .find(|(_, row)| row.entry_index == Some(index)).unwrap().0;
        world.entity_mut(row).insert(EditorButtonClick::triggered());
        app.update();

        // 滚到列表中间后，原树行输入只更新选择，不拉回前一次定位。
        let world = app.world();
        let browser = world.resource::<EditorGltfBrowserState>();
        assert_eq!(browser.selected_placement_id, Some(format!("instance-{index}")));
        assert_eq!(world.get::<ScrollPosition>(tree).unwrap().y, scroll);
    }
}

#[test]
fn properties_scrollbar_stays_fixed_and_only_highlights_during_interaction() {
    use bevy::{
        picking::{backend::HitData, events::{Pointer, PointerDrag, PointerDragEnd, PointerDragStart},
            hover::Hovered, pointer::{Location, PointerButton, PointerId}},
        ui_widgets::{ControlOrientation, Scrollbar, ScrollbarDragState, ScrollbarPlugin},
    };

    let (mut app, host) = page(0);
    if !app.is_plugin_added::<ScrollbarPlugin>() { app.add_plugins(ScrollbarPlugin); }
    let world = app.world_mut();
    let body = world.query_filtered::<Entity, With<InspectorBody>>().single(world).unwrap();
    let camera = world.query_filtered::<Entity, With<Camera2d>>().single(world).unwrap();
    world.get_mut::<Node>(host).unwrap().height = px(180);
    world.entity_mut(body).insert(InheritedVisibility::VISIBLE); // 无渲染的布局夹具不传播相机可见性。
    world.spawn((ChildOf(body), Node { height: px(720), flex_shrink: 0.0, ..default() }));
    settle(&mut app);

    let world = app.world_mut();
    let mut bars = world.query::<(Entity, &Scrollbar)>();
    let mut for_body = bars.iter(world).filter(|(_, scrollbar)| scrollbar.target == body);
    let (track, scrollbar) = for_body.next().unwrap();
    assert_eq!(scrollbar.orientation, ControlOrientation::Vertical);
    assert!(for_body.next().is_none());
    assert_eq!(world.get::<ChildOf>(track).unwrap().parent(), body);
    let thumb = world.get::<Children>(track).unwrap()[0];
    assert_eq!(world.get::<Node>(track).unwrap().display, Display::Flex);
    let track_y = world.get::<UiGlobalTransform>(track).unwrap().translation.y;
    let idle = world.get::<BackgroundColor>(thumb).unwrap().0;

    app.world_mut().entity_mut(track).insert(Hovered(true));
    app.update();
    let hovered = app.world().get::<BackgroundColor>(thumb).unwrap().0;
    assert_ne!(hovered, idle);

    let world = app.world_mut();
    let window = world.spawn_empty().id();
    let target = bevy::camera::RenderTarget::Window(bevy::window::WindowRef::Entity(window));
    let location = Location { target: target.normalize(Some(window)).unwrap(), position: Vec2::ZERO };
    world.trigger(PointerDragStart { entity: thumb, pointer: Pointer::new(PointerId::Mouse, location.clone()),
        button: PointerButton::Primary, hit: HitData::new(camera, 0.0, None, None) });
    world.entity_mut(track).insert(Hovered(false));
    let distance = Vec2::new(0.0, 20.0);
    world.trigger(PointerDrag { entity: thumb, pointer: Pointer::new(PointerId::Mouse, location.clone()),
        button: PointerButton::Primary, distance, delta: distance });
    settle(&mut app);
    assert!(app.world().get::<ScrollPosition>(body).unwrap().y > 0.0);
    assert_eq!(app.world().get::<UiGlobalTransform>(track).unwrap().translation.y, track_y);
    assert_ne!(app.world().get::<BackgroundColor>(thumb).unwrap().0, idle);

    app.world_mut().trigger(PointerDragEnd { entity: thumb, pointer: Pointer::new(PointerId::Mouse, location.clone()),
        button: PointerButton::Primary, distance });
    app.update();
    assert_eq!(app.world().get::<BackgroundColor>(thumb).unwrap().0, idle);

    let world = app.world_mut();
    world.trigger(PointerDragStart { entity: thumb, pointer: Pointer::new(PointerId::Mouse, location),
        button: PointerButton::Primary, hit: HitData::new(camera, 0.0, None, None) });
    world.get_mut::<Node>(host).unwrap().height = px(1440);
    settle(&mut app);
    assert_eq!(app.world().get::<Node>(track).unwrap().display, Display::None);
    assert!(!app.world().get::<ScrollbarDragState>(thumb).unwrap().dragging);
}
