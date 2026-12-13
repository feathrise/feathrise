//! 真实GPU离屏检查竖向工具栏的图标、鼠标命中和旁侧菜单；不启动窗口或保存作者设置。

use crate::viewport::shading::gpu_tests::{self as gpu, frames};
use feathrise_editor_ui::InteractionButton;
use super::*;
use bevy::window::{ExitCondition, PrimaryWindow};
use bevy::winit::WinitPlugin;

// 六个图标、顶行与折行的高级命令都保留在同一窄视口，640 像素的 BGRA 行满足回读对齐。
const SIZE: (u32, u32) = (640, 540);

fn bounds(app: &App, entity: Entity) -> Rect {
    Rect::from_center_size(
        app.world()
            .get::<UiGlobalTransform>(entity)
            .unwrap()
            .translation,
        app.world().get::<ComputedNode>(entity).unwrap().size(),
    )
}

fn click(app: &mut App, target: Entity) {
    gpu::press(app, target, Vec2::ZERO);
    assert!(
        app.world()
            .resource::<ViewportModeState>()
            .pointer_over_controls,
        "图标与菜单按钮的正式命中必须在同帧阻断世界操作"
    );
    gpu::release(app);
    gpu::move_pointer(app, Vec2::new(620.0, 340.0));
}

fn snapshot(app: &mut App, target: Handle<Image>, name: &str) {
    let bytes = gpu::read(app, target);
    assert_eq!(bytes.len(), (SIZE.0 * SIZE.1 * 4) as usize);
    assert!(
        bytes
            .chunks_exact(4)
            .filter(|pixel| pixel[0] > 100 && pixel[1] > 100 && pixel[2] > 100)
            .count()
            > 100,
        "实际工具图标和菜单中文必须绘制"
    );
    let world = app.world_mut();
    let mut visible_icons = 0;
    for (image, node, transform) in world
        .query::<(&ImageNode, &ComputedNode, &UiGlobalTransform)>()
        .iter(world)
    {
        assert!(
            world
                .resource::<Assets<Image>>()
                .get(&image.image)
                .is_some(),
            "正式图标资产必须完成加载"
        );
        if node.size().min_element() <= 0.0 {
            continue;
        }
        visible_icons += 1;
        let rect = Rect::from_center_size(transform.translation, node.size());
        let mut ink = 0;
        for y in (rect.min.y.ceil() as usize)..(rect.max.y.floor() as usize) {
            for x in (rect.min.x.ceil() as usize)..(rect.max.x.floor() as usize) {
                let pixel = &bytes[(y * SIZE.0 as usize + x) * 4..][..3];
                if pixel.iter().all(|channel| *channel > 150) {
                    ink += 1;
                }
            }
        }
        assert!(ink > 12, "透明线框图标应有实际像素，不能只存在空按钮矩形");
    }
    // 对象显示全部六项，单面编辑仅隐藏场景画笔。
    let editing = world.resource::<MeshEditState>().active();
    let caption = if editing { "已选 1 面" } else { "网格编辑 Tab" };
    for label in ["筛选与操作", caption] {
        let glyphs = world.query::<(&Text, &bevy::text::TextLayoutInfo)>().iter(world)
            .find(|(text, _)| text.as_str() == label).unwrap().1;
        assert!(!glyphs.glyphs.is_empty(), "窄视口中文字必须实际排版：{label}");
    }
    assert_eq!(visible_icons, if editing { 5 } else { 6 });
    gpu::save(bytes, SIZE, name);
}

#[test]
#[ignore = "需要真实GPU；核对170%缩放的竖向图标、正式鼠标命中与菜单像素，不启动原生窗口"]
fn viewport_mode_rail_gpu_actual_clicks_and_context_snapshot() {
    let mut app = App::new();
    app.add_plugins(
        DefaultPlugins
            .set(WindowPlugin {
                primary_window: None,
                exit_condition: ExitCondition::DontExit,
                ..default()
            })
            .set(AssetPlugin {
                file_path: concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets").into(),
                watch_for_changes_override: Some(false),
                ..default()
            })
            .disable::<WinitPlugin>()
            .disable::<bevy::log::LogPlugin>(),
    )
    .add_plugins(feathrise_editor_ui::EditorThemePlugin)
    .add_plugins(feathrise_editor_ui::EditorButtonInputPlugin)
    .insert_resource(UiScale(1.7))
    .insert_resource(ClearColor(Color::srgb(0.46, 0.35, 0.23))) // 测试底色用于辨认背景边界，工具配色仍走正式主题。
    .init_resource::<ViewportModeState>()
    .insert_resource(SceneEditorState {
        open: true,
        ..default()
    })
    .init_resource::<SceneEditorNumericScrubMouseGuard>()
    .init_resource::<MeshEditState>()
    .init_resource::<super::super::mesh_edit_ui::MeshAdvancedMenuState>()
    .add_systems(Update, (
        setup, input, style, mesh_tool_input,
        super::super::mesh_edit_ui::input, super::super::mesh_edit_ui::style,
    ).chain());
    crate::viewport::shading::install_snapshot_controls(&mut app);
    crate::ui::theme::install(&mut app);
    app.finish();
    app.cleanup();
    app.world_mut().spawn((
        crate::components::SceneEditorCamera,
        Transform::from_rotation(Quat::from_euler(EulerRot::YXZ, 0.5, -0.4, 0.0)),
    ));
    let target = gpu::image_target(&mut app, SIZE.0, SIZE.1);
    let camera = app
        .world_mut()
        .spawn((Camera2d, bevy::camera::RenderTarget::from(target.clone())))
        .id();
    let window = app
        .world_mut()
        .spawn((
            PrimaryWindow,
            Window {
                resolution: SIZE.into(),
                focused: true,
                ..default()
            },
        ))
        .id();
    gpu::install_pointer(&mut app, window, camera, target.clone());
    let root = app
        .world_mut()
        .spawn((
            crate::components::SceneEditorRoot,
            bevy::ui::UiTargetCamera(camera),
            Node {
                width: px(528.0 / 1.7),
                height: px(SIZE.1 as f32 / 1.7),
                flex_direction: FlexDirection::Column,
                ..default()
            },
        ))
        .id();
    let header = app
        .world_mut()
        .spawn_scene(global_mode_toolbar())
        .unwrap()
        .id();
    app.world_mut().entity_mut(header).insert(ChildOf(root));
    let viewport = app
        .world_mut()
        .spawn((
            SceneEditorViewport,
            ViewportCanvas(ViewportHost::Scene),
            ChildOf(root),
            Node {
                width: percent(100),
                min_height: px(0),
                flex_grow: 1.0,
                ..default()
            },
        ))
        .id();
    app.update();
    super::layout_tests::bind_font(app.world_mut());
    // 本夹具不安装蒙皮会话，按对象工作区的初始状态收起同位置的蒙皮工具。
    let world = app.world_mut();
    world.query_filtered::<&mut Node, With<crate::ui::asset_preview::weights::panel::BoneToolRail>>()
        .single_mut(world).unwrap().display = Display::None;
    frames(&mut app, 30);
    let (menu, options) = {
        let world = app.world_mut();
        (
            world
                .query_filtered::<Entity, With<ControlsRoot>>()
                .single(world)
                .unwrap(),
            world
                .query::<(Entity, &ModeButton)>()
                .iter(world)
                .find(|(_, button)| matches!(button, ModeButton::Options))
                .unwrap()
                .0,
        )
    };
    assert_eq!(
        app.world().get::<Node>(menu).unwrap().display,
        Display::None
    );
    click(&mut app, options);
    assert_eq!(
        app.world().get::<Node>(menu).unwrap().display,
        Display::Flex
    );
    for mode in [
        ViewportMode::Select,
        ViewportMode::Move,
        ViewportMode::Rotate,
        ViewportMode::Scale,
        ViewportMode::Transform,
        ViewportMode::Edit,
    ] {
        let button = {
            let world = app.world_mut();
            world
                .query::<(Entity, &ModeButton)>()
                .iter(world)
                .find(|(_, button)| matches!(button, ModeButton::Mode(value) if *value == mode))
                .unwrap()
                .0
        };
        click(&mut app, button);
        assert_eq!(app.world().resource::<ViewportModeState>().mode, mode);
        assert!(!app.world().resource::<SceneEditorState>().dirty);
    } // 六个真实图标沿用原互斥模式动作，点击仅改工具状态，不产生作者数据事务。
    for (mode, name) in [
        (ViewportMode::Select, "viewport-mode-rail-select.png"),
        (ViewportMode::Rotate, "viewport-mode-rail-rotate.png"),
    ] {
        app.world_mut().resource_mut::<ViewportModeState>().mode = mode;
        frames(&mut app, 5);
        let viewport_bounds = bounds(&app, viewport);
        let header_bounds = bounds(&app, header);
        let world = app.world_mut();
        let (node, transform) = world
            .query_filtered::<(&ComputedNode, &UiGlobalTransform), With<ControlsRoot>>()
            .single(world)
            .unwrap();
        let panel = Rect::from_center_size(transform.translation, node.size());
        let (entry, transform) = world
            .query_filtered::<(&ComputedNode, &UiGlobalTransform), With<super::super::MeshEditToolbarRoot>>()
            .single(world).unwrap();
        assert!(transform.translation.y + entry.size().y * 0.5 < panel.min.y,
            "窄视口的网格入口和展开菜单必须分行");
        let (axis, transform) = world
            .query_filtered::<(&ComputedNode, &UiGlobalTransform), With<crate::components::SceneEditorOrientationAxisRoot>>()
            .single(world).unwrap();
        let axis = Rect::from_center_size(transform.translation, axis.size());
        assert!(panel.intersect(axis).is_empty(), "筛选与操作不能被方向球遮挡");
        let (node, transform) = world
            .query_filtered::<(&ComputedNode, &UiGlobalTransform), With<ModeToolsRoot>>()
            .single(world)
            .unwrap();
        let rail = Rect::from_center_size(transform.translation, node.size());
        assert!(rail.min.x >= viewport_bounds.min.x && rail.max.x < panel.min.x);
        assert!(rail.min.y > header_bounds.max.y && rail.max.y <= viewport_bounds.max.y + 1.0);
        assert!((rail.width() - MODE_RAIL_WIDTH * 1.7).abs() <= 1.0);
        for (button, node, transform) in world
            .query::<(&ModeButton, &ComputedNode, &UiGlobalTransform)>()
            .iter(world)
        {
            if node.size().min_element() <= 0.0 {
                continue;
            }
            let rect = Rect::from_center_size(transform.translation, node.size());
            let panel = match button {
                ModeButton::Mode(_) => rail,
                ModeButton::Options => header_bounds,
                _ => panel,
            };
            assert!(rect.min.x >= panel.min.x - 1.0 && rect.max.x <= panel.max.x + 1.0);
            assert!(rect.min.y >= panel.min.y - 1.0 && rect.max.y <= panel.max.y + 1.0);
        }
        snapshot(&mut app, target.clone(), name);
    }
    // 用正式GPU与鼠标释放协议验收新网格工具栏；核心几何事务另有真实ECS覆盖。
    app.world_mut()
        .resource_mut::<crate::authoring::mesh_edit::MeshEditState>()
        .activate_for_test();
    app.world_mut().resource_mut::<ViewportModeState>().mode = ViewportMode::Select;
    frames(&mut app, 5);
    let edge = {
        let world = app.world_mut();
        world
            .query::<(&Text, &ChildOf)>()
            .iter(world)
            .find(|(text, _)| text.as_str() == "边 2")
            .unwrap()
            .1
            .parent()
    };
    click(&mut app, edge);
    assert!(matches!(
        app.world()
            .resource::<crate::authoring::mesh_edit::MeshEditState>()
            .request,
        Some(crate::authoring::mesh_edit::MeshEditAction::Kind(
            crate::authoring::mesh_edit::MeshElementKind::Edge
        ))
    ));
    app.world_mut()
        .resource_mut::<crate::authoring::mesh_edit::MeshEditState>()
        .kind = crate::authoring::mesh_edit::MeshElementKind::Edge;
    app.world_mut()
        .resource_mut::<crate::authoring::mesh_edit::MeshEditState>()
        .request = None;
    for mode in [ViewportMode::Move, ViewportMode::Rotate, ViewportMode::Transform, ViewportMode::Select] {
        let button = {
            let world = app.world_mut();
            world
                .query::<(Entity, &ModeButton)>()
                .iter(world)
                .find(|(_, button)| matches!(button, ModeButton::Mode(value) if *value == mode))
                .unwrap()
                .0
        };
        click(&mut app, button);
        assert_eq!(
            app.world()
                .resource::<crate::authoring::mesh_edit::MeshEditState>()
                .request,
            Some(crate::authoring::mesh_edit::MeshEditAction::Tool(mode))
        );
        assert_eq!(
            app.world().resource::<ViewportModeState>().mode,
            ViewportMode::Select
        );
        assert!(!app.world().resource::<SceneEditorState>().dirty);
        // 该夹具只安装正式UI，回写模拟核心采用意图后检查持续高亮；几何事务有独立ECS回归。
        {
            let mut state = app
                .world_mut()
                .resource_mut::<crate::authoring::mesh_edit::MeshEditState>();
            state.tool = mode;
            state.request = None;
        }
        frames(&mut app, 3);
        assert_eq!(
            app.world().get::<BackgroundColor>(button).unwrap().0,
            colors::SELECT_BG
        );
    }
    for (label, action, kind, selected, advanced) in [
        (
            "框选 B",
            crate::authoring::mesh_edit::MeshEditAction::BoxSelect,
            crate::authoring::mesh_edit::MeshElementKind::Vertex,
            1,
            false,
        ),
        (
            "挤出 E",
            crate::authoring::mesh_edit::MeshEditAction::Extrude,
            crate::authoring::mesh_edit::MeshElementKind::Face,
            1,
            false,
        ),
        (
            "内插面",
            crate::authoring::mesh_edit::MeshEditAction::Inset,
            crate::authoring::mesh_edit::MeshElementKind::Face,
            1,
            true,
        ),
        (
            "倒角",
            crate::authoring::mesh_edit::MeshEditAction::Bevel,
            crate::authoring::mesh_edit::MeshElementKind::Edge,
            1,
            true,
        ),
        (
            "环切",
            crate::authoring::mesh_edit::MeshEditAction::LoopCut,
            crate::authoring::mesh_edit::MeshElementKind::Edge,
            1,
            true,
        ),
        (
            "切割",
            crate::authoring::mesh_edit::MeshEditAction::Knife,
            crate::authoring::mesh_edit::MeshElementKind::Vertex,
            3,
            true,
        ),
        (
            "细分",
            crate::authoring::mesh_edit::MeshEditAction::Subdivide,
            crate::authoring::mesh_edit::MeshElementKind::Face,
            1,
            true,
        ),
    ] {
        app.world_mut()
            .resource_mut::<crate::authoring::mesh_edit::MeshEditState>()
            .select_for_test(kind, selected);
        frames(&mut app, 3);
        if advanced {
            let more = label_button(&mut app, "更多");
            click(&mut app, more);
            frames(&mut app, 2);
        }
        let button = label_button(&mut app, label);
        click(&mut app, button);
        assert_eq!(
            app.world()
                .resource::<crate::authoring::mesh_edit::MeshEditState>()
                .request,
            Some(action)
        );
        app.world_mut()
            .resource_mut::<crate::authoring::mesh_edit::MeshEditState>()
            .request = None;
        assert_eq!(
            app.world().resource::<ViewportModeState>().mode,
            ViewportMode::Select
        );
        assert!(!app.world().resource::<SceneEditorState>().dirty);
    } // 新入口同样经过真实鼠标按下/释放，不能用伪造完成事件掩盖菜单命中或裁切问题。
    frames(&mut app, 3);
    snapshot(&mut app, target.clone(), "viewport-mesh-edit-elements.png");
    // 相同正式夹具打开高级区，再检查四球和方向球的实际释放命中，不能仅比较孤立布局。
    let more = label_button(&mut app, "更多");
    click(&mut app, more);
    frames(&mut app, 3);
    snapshot(&mut app, target, "viewport-mesh-edit-advanced-axis-170.png");
    let (axis, shading_buttons) = {
        let world = app.world_mut();
        let axis = world
            .query_filtered::<Entity, With<crate::components::SceneEditorOrientationAxisRoot>>()
            .single(world)
            .unwrap();
        let shading = world
            .query::<(Entity, &Name, &InteractionButton)>()
            .iter(world)
            .filter(|(_, name, _)| matches!(name.as_str(), "线框" | "实体" | "材质预览" | "渲染"))
            .map(|(entity, _, _)| entity)
            .collect::<Vec<_>>();
        (axis, shading)
    };
    let axis_rect = bounds(&app, axis);
    let shading_roots = {
        let world = app.world_mut();
        world
            .query_filtered::<Entity, With<crate::viewport::shading::ViewShadingRoot>>()
            .iter(world)
            .filter(|entity| {
                world
                    .get::<ComputedNode>(*entity)
                    .is_some_and(|node| node.size().min_element() > 0.0)
            })
            .collect::<Vec<_>>()
    };
    for root in &shading_roots {
        assert!(
            axis_rect.intersect(bounds(&app, *root)).is_empty(),
            "四球容器和方向球必须各有独立位置"
        );
    }
    let element_buttons = {
        let world = app.world_mut();
        let root = world
            .query_filtered::<Entity, With<crate::viewport::modes::MeshEditToolbarRoot>>()
            .single(world)
            .unwrap();
        world
            .query_filtered::<Entity, With<InteractionButton>>()
            .iter(world)
            .filter(|entity| {
                let mut current = *entity;
                while let Some(parent) = world.get::<ChildOf>(current) {
                    current = parent.parent();
                    if current == root {
                        return true;
                    }
                }
                false
            })
            .collect::<Vec<_>>()
    };
    for button in element_buttons {
        let rect = bounds(&app, button);
        if rect.is_empty() {
            continue;
        }
        assert!(
            rect.intersect(axis_rect).is_empty(),
            "主栏和高级区全部按钮均须避让方向球：{rect:?}，{axis_rect:?}"
        );
        for shading in &shading_roots {
            assert!(
                rect.intersect(bounds(&app, *shading)).is_empty(),
                "建模按钮不得覆盖四球：{rect:?}"
            );
        }
    }
    for label in ["内插面", "切割", "细分"] {
        let button = label_button(&mut app, label);
        let rect = bounds(&app, button);
        assert!(
            rect.intersect(axis_rect).is_empty(),
            "170%高级操作不能被方向球盖住：{label} {rect:?}，方向球{axis_rect:?}"
        );
        click(&mut app, button);
        app.world_mut()
            .resource_mut::<crate::authoring::mesh_edit::MeshEditState>()
            .request = None;
        // 完成操作自动收起高级区；重新打开后继续验证下一按钮。
        click(&mut app, more);
        frames(&mut app, 2);
    }
    assert_eq!(shading_buttons.len(), 4);
    for button in shading_buttons {
        click(&mut app, button);
    }
    let endpoints = {
        let world = app.world_mut();
        world
            .query::<(
                Entity,
                &crate::components::SceneEditorOrientationAxisEndpoint,
                &Visibility,
            )>()
            .iter(world)
            .filter(|(_, endpoint, visibility)| {
                endpoint.positive && **visibility != Visibility::Hidden
            })
            .map(|(entity, _, _)| entity)
            .collect::<Vec<_>>()
    };
    assert_eq!(endpoints.len(), 3, "三个正方向端点必须全部就绪");
    for endpoint in endpoints {
        click(&mut app, endpoint);
    }
}

fn label_button(app: &mut App, label: &str) -> Entity {
    let world = app.world_mut();
    world
        .query::<(&Text, &ChildOf)>()
        .iter(world)
        .find(|(text, _)| text.as_str() == label)
        .unwrap()
        .1
        .parent()
}
