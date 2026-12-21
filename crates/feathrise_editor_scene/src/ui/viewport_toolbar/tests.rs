//! 真实BSN与中文字体布局回归，验证固定一排、视口矩形稳定、横滚与原共享输入桥；不创建场景或GPU视口。

use feathrise_editor_ui::UiInteraction;
use super::{components::*, viewport_toolbar};
use crate::authoring::EditorAuthoringSession;
use crate::components::{SceneEditorActionButton, SceneEditorBrushSlider, SceneEditorBrushSliderKind};
use crate::resources::{SceneBrowserDragState, SceneEditorNumericScrubMouseGuard, SceneEditorState};
use crate::types::{EditorAction, EditorTool, EditorView};
use crate::ui::brush_controls::{
    BrushNumericInputState, configure_brush_slider_focus, handle_brush_numeric_inputs,
    restore_brush_preferences, sync_brush_sliders,
};
use bevy::app::{HierarchyPropagatePlugin, PropagateSet};
use bevy::camera::{ComputedCameraValues, RenderTargetInfo, Viewport};
use bevy::input::mouse::{MouseScrollUnit, MouseWheel};
use bevy::prelude::*;
use bevy::ui::RelativeCursorPosition;
use bevy::ui::{
    ComputedUiRenderTargetInfo, ComputedUiTargetCamera, ui_layout_system, ui_surface::UiSurface,
    update::propagate_ui_target_cameras,
};
use feathrise_editor_ui::{
    ActiveNumericInput, ActiveNumericInputScrub, EditorScrollArea, EditorUiPlugin, EditorUiSystemSet,
    NumericInputConfig, NumericInputDisabled, NumericInputDisplayText, NumericInputEditState,
    NumericInputProgressFill, NumericInputScrubConfig, NumericInputScrubSensitivityText,
    NumericInputValue, NumericValue,
};
use feathrise_editor_core::EditorSettings;
use bevy::ui_widgets::{Scrollbar, ScrollbarPlugin};

const COLLAPSED_HEIGHT: f32 = 32.0 + EditorScrollArea::THICKNESS;

#[derive(Component)]
struct TestViewport;

fn tick(app: &mut App) {
    app.update();
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .clear();
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .clear();
}

fn page(width: f32, scale: f32, dpi: f32, tool: EditorTool, domain_brush: bool) -> App {
    page_with_input(width, scale, dpi, tool, domain_brush, false)
}

fn page_with_input(width: f32, scale: f32, dpi: f32, tool: EditorTool, domain_brush: bool, window_input: bool) -> App {
    let physical_size = if window_input { UVec2::new(width as u32, 1200) } else { UVec2::new(4096, 2160) };
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin {
            file_path: concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets").into(),
            ..default()
        },
        bevy::scene::ScenePlugin,
        bevy::text::TextPlugin,
        bevy::transform::TransformPlugin,
        bevy::mesh::MeshPlugin,
        bevy::camera::visibility::VisibilityPlugin, // 复用真实层级显隐传播，否则无GPU夹具的InheritedVisibility始终为false。
        ScrollbarPlugin,
    ));
    if window_input {
        app.add_plugins((
            bevy::input::InputPlugin,
            bevy::picking::input::PointerInputPlugin,
            bevy::picking::PickingPlugin,
            bevy::picking::InteractionPlugin,
            bevy::ui::UiPlugin,
        ))
        .add_message::<bevy::window::WindowEvent>()
        .add_message::<bevy::window::CursorMoved>()
        .init_asset::<Image>()
        .init_asset::<bevy::image::TextureAtlasLayout>()
        .init_resource::<SceneEditorNumericScrubMouseGuard>()
        .add_systems(Update, crate::ui::numeric_scrub_mouse_guard::update_scene_editor_numeric_scrub_mouse_guard
            .after(EditorUiSystemSet::NumericInput));
        let mut window = Window { resolution: (physical_size.x, physical_size.y).into(), focused: true, ..default() };
        window.resolution.set_scale_factor_override(Some(dpi));
        app.world_mut().spawn((window, bevy::window::PrimaryWindow));
        super::wrapping::install(&mut app);
    } else {
        install_test_layout(&mut app);
        app.add_systems(Startup, viewport_toolbar.spawn());
    }
    app.init_resource::<ButtonInput<KeyCode>>()
        .init_resource::<ButtonInput<MouseButton>>()
        .add_plugins(EditorUiPlugin)
        .insert_resource(SceneEditorState {
            open: true,
            tool,
            domain_brush_active: domain_brush,
            ..default()
        })
        .init_resource::<EditorSettings>()
        .init_resource::<BrushNumericInputState>()
        .init_resource::<crate::resources::NewSceneForm>()
        .init_resource::<EditorAuthoringSession>()
        .insert_resource(UiScale(scale));
    app.add_systems(
        Update,
        (
            restore_brush_preferences, // 和正式工具栏一样，先将输入归属对齐到当前笔刷组。
            configure_brush_slider_focus,
            handle_brush_numeric_inputs,
            sync_brush_sliders,
            crate::ui::actions::sync_editor_action_button_styles,
            super::presentation::sync,
            crate::viewport::snapping::sync_buttons,
        )
            .chain()
            .after(EditorUiSystemSet::NumericInput),
    );
    let font = app
        .world_mut()
        .resource_mut::<Assets<Font>>()
        .add(Font::from_bytes(
            feathrise_runtime::app::default_font::DEFAULT_FONT_BYTES.to_vec(),
        ));
    let camera = app.world_mut().spawn((
        Camera2d,
        Camera {
            computed: ComputedCameraValues {
                target_info: Some(RenderTargetInfo {
                    physical_size,
                    scale_factor: dpi,
                }),
                ..default()
            },
            viewport: Some(Viewport {
                physical_size,
                ..default()
            }),
            ..default()
        },
    )).id();
    tick(&mut app);
    let world = app.world_mut();
    let canvas = if window_input {
        // 完整工作台提供实际工具栏祖先、兄弟面板和层叠顺序，命中不能用孤立字段矩形代替。
        let root = world.spawn_scene(crate::ui::scene::scene_editor_scene(
            &crate::ui::sidebars::test_document_scenes(),
            &feathrise_editor_weights::scenes(),
            &feathrise_editor_rigging::scenes(),
            &feathrise_editor_animation::scenes(),
            &feathrise_editor_audio::scenes(),
            &feathrise_editor_scene_browser::scenes(),
            false,
        )).unwrap().id();
        world.entity_mut(root).insert(bevy::ui::UiTargetCamera(camera));
        world.get_mut::<Node>(root).unwrap().display = Display::Flex;
        world.query::<(Entity, &crate::viewport::components::ViewportCanvas)>()
            .iter(world).find(|(_, canvas)| canvas.0 == crate::viewport::components::ViewportHost::Scene)
            .unwrap().0
    } else {
        let toolbar = world
            .query_filtered::<Entity, With<ViewportToolbar>>()
            .single(world)
            .unwrap();
        let host = world
            .spawn(Node {
                width: Val::Px(width / (scale * dpi)),
                height: Val::Px(500.0 / (scale * dpi)),
                min_width: Val::Px(0.0),
                min_height: Val::Px(0.0),
                flex_direction: FlexDirection::Column,
                ..default()
            }).id();
        let shell = world.get::<ChildOf>(toolbar).unwrap().parent();
        world.entity_mut(shell).insert(ChildOf(host));
        world.spawn((
            Node {
                width: Val::Percent(100.0),
                min_height: Val::Px(0.0),
                flex_grow: 1.0,
                ..default()
            },
            ChildOf(host),
        )).id()
    };
    world.entity_mut(canvas).insert(TestViewport);
    // 同步装载真实中文字体，避免异步字体就绪速度掩盖窄窗字宽；不替换生产节点。
    for mut text_font in world.query::<&mut TextFont>().iter_mut(world) {
        text_font.font = font.clone().into();
    }
    for _ in 0..4 {
        tick(&mut app);
    }
    app
}

fn install_test_layout(app: &mut App) {
    // 直接驱动控件三态的现有用例只跑排版。窗口输入用例通过 UiPlugin 生成真实命中栈。
    app.init_resource::<UiSurface>();
    app.add_plugins(HierarchyPropagatePlugin::<ComputedUiTargetCamera>::new(PostUpdate));
    app.add_plugins(HierarchyPropagatePlugin::<ComputedUiRenderTargetInfo>::new(PostUpdate));
    app.configure_sets(
        PostUpdate,
        PropagateSet::<ComputedUiTargetCamera>::default()
            .after(propagate_ui_target_cameras)
            .before(bevy::ui::widget::measure_text_system),
    );
    app.configure_sets(
        PostUpdate,
        PropagateSet::<ComputedUiRenderTargetInfo>::default()
            .after(propagate_ui_target_cameras)
            .before(bevy::ui::widget::measure_text_system),
    );
    app.add_systems(
        PostUpdate,
        (
            propagate_ui_target_cameras,
            bevy::ui::widget::measure_text_system.after(bevy::text::detect_text_needs_rerender),
            ui_layout_system.in_set(bevy::ui::UiSystems::Layout),
        )
            .chain(),
    );
}

fn roots(app: &mut App) -> Vec<(SceneEditorBrushSliderKind, Entity)> {
    let world = app.world_mut();
    let mut controls: Vec<_> = world
        .query::<(Entity, &SceneEditorBrushSlider)>()
        .iter(world)
        .map(|(entity, field)| (field.0, entity))
        .collect();
    controls.sort_unstable_by_key(|(_, entity)| entity.to_bits()); // 显隐会迁移archetype，不能把查询顺序误当作根身份。
    controls
}

fn displayed_text(app: &mut App, root: Entity) -> String {
    let world = app.world_mut();
    world
        .query::<(&NumericInputDisplayText, &Text)>()
        .iter(world)
        .find(|(marker, _)| marker.root == root)
        .unwrap()
        .1
        .to_string()
}

fn first_view_button(world: &mut World) -> (Entity, Entity) {
    world.query::<(Entity, &Text, &ChildOf)>().iter(world)
        .find_map(|(text, label, parent)| (label.as_str() == "自由").then_some((parent.parent(), text)))
        .expect("真实工具条应保留自由视图按钮")
}

fn expected_fields(tool: EditorTool, domain_brush: bool) -> Vec<SceneEditorBrushSliderKind> {
    use SceneEditorBrushSliderKind::*;
    if domain_brush {
        return vec![Radius, Spacing];
    }
    match tool {
        EditorTool::Raise | EditorTool::Lower | EditorTool::Smooth | EditorTool::Flatten => vec![Radius, Strength, TerrainSpeed],
        EditorTool::VolumeDig | EditorTool::VolumeFill | EditorTool::VolumeSmooth | EditorTool::VolumeFlatten
        | EditorTool::Surface
        | EditorTool::Puddles
        | EditorTool::Vegetation
        | EditorTool::Water => vec![Radius, Strength],
        _ => Vec::new(),
    }
}

#[test]
fn wind_preview_toggle_only_changes_the_current_scene_camera() {
    use crate::components::SceneEditorCamera;
    use crate::resources::SceneEditorViewportState;
    use crate::standalone::EmbeddedAuthorInput;
    use feathrise_editor_scene_model::viewport::capture_render;
    use crate::viewport::{author_wind_preview, author_wind_preview_playing, components::{ViewportCamera, ViewportHost}};
    use feathrise_editor_ui::EditorButtonClick;
    use feathrise_scene::author_view::ShadingView;

    let mut app = crate::ui::action_availability::test_editor_app(true);
    app.add_systems(Update, super::input::handle);
    let world = app.world_mut();
    let shading = ShadingView { options: Vec4::ZERO, wire: Vec4::ZERO };
    let current = world.spawn((SceneEditorCamera, ViewportCamera(ViewportHost::Scene), shading, author_wind_preview(false))).id();
    let other = world.spawn((SceneEditorCamera, ViewportCamera(ViewportHost::Scene), shading, author_wind_preview(false))).id();
    let paused = author_wind_preview_playing(world.entity(current));
    assert_ne!(paused, Some(true));
    world.resource_mut::<SceneEditorViewportState>().camera = current;
    let button = world.spawn((
        SceneEditorActionButton(EditorAction::ToggleWindPreview),
        ViewportHost::Scene,
    )).id();
    let revision = world.resource::<EditorAuthoringSession>().revision;
    assert!(!capture_render(world).unwrap().wind_preview);

    for playing in [true, false] {
        let world = app.world_mut();
        world.resource_mut::<SceneEditorState>().suppress_world_pick_this_frame = false;
        world.entity_mut(button).insert(EditorButtonClick::triggered());
        app.update();
        let world = app.world();
        let expected = paused.map(|_| playing);
        assert_eq!(capture_render(world).unwrap().wind_preview, expected == Some(true));
        assert_eq!(author_wind_preview_playing(world.entity(current)), expected);
        assert_eq!(author_wind_preview_playing(world.entity(other)), paused);
        let session = world.resource::<EditorAuthoringSession>();
        assert_eq!(session.revision, revision);
        assert!(session.undo.is_empty() && session.redo.is_empty());
        assert!(!world.resource::<SceneEditorState>().dirty);
    }

    let world = app.world_mut();
    let mut input = EmbeddedAuthorInput::default();
    input.wind_preview_supported = Some(false);
    world.insert_resource(input);
    world.resource_mut::<SceneEditorState>().suppress_world_pick_this_frame = false;
    world.entity_mut(button).insert(EditorButtonClick::triggered());
    app.update();
    assert!(!capture_render(app.world()).unwrap().wind_preview);
}

#[test]
fn narrow_map_toolbar_wraps_all_visible_controls_and_returns_to_one_row() {
    use feathrise_editor_ui::EditorButtonClick;

    let mut app = page(450.0, 1.0, 1.0, EditorTool::Raise, false);
    // 公共工具栏输入系统复用场景导航门，夹具也需提供同一个鼠标占用状态。
    app.init_resource::<SceneEditorNumericScrubMouseGuard>();
    // 正式装配由视口插件提供折行系统，简化布局夹具也需接入。
    super::wrapping::install(&mut app);
    super::install(&mut app);
    for _ in 0..3 {
        tick(&mut app);
    }
    let original = viewport_geometry(&mut app);
    let world = app.world_mut();
    let row = world.query_filtered::<Entity, With<ViewportToolbar>>().single(world).unwrap();
    let button = world.query_filtered::<Entity, With<ViewportToolbarExpandButton>>()
        .single(world).unwrap();
    assert_eq!(world.get::<Node>(button).unwrap().display, Display::Flex);
    assert_eq!(world.get::<ScrollPosition>(row).unwrap().x, 0.0);
    let rect = |world: &World, entity| {
        let center = world.get::<UiGlobalTransform>(entity).unwrap().affine().translation;
        Rect::from_center_size(center, world.get::<ComputedNode>(entity).unwrap().size())
    };
    let (free, _) = first_view_button(world);
    assert!((rect(world, free).min.x - rect(world, row).min.x).abs() <= 1.0);
    assert!(rect(world, button).min.x >= rect(world, row).max.x);
    let click = |app: &mut App| {
        *app.world_mut().get_mut::<EditorButtonClick>(button).unwrap() =
            EditorButtonClick::triggered();
        for _ in 0..3 {
            tick(app);
        }
    };
    click(&mut app);
    let world = app.world();
    let expanded = rect(world, row);
    assert_eq!(world.get::<Node>(row).unwrap().flex_wrap, FlexWrap::Wrap);
    assert!(expanded.height() > 90.0, "窄地图工具栏应按需显示多行");
    for section in world.get::<Children>(row).unwrap().iter() {
        for entity in world.get::<Children>(section).unwrap().iter() {
            let bounds = rect(world, entity);
            if bounds.width() > 1.0 {
                assert!(
                    bounds.min.cmpge(expanded.min - Vec2::ONE).all()
                        && bounds.max.cmple(expanded.max + Vec2::ONE).all(),
                    "展开后的工具控件必须完整显示"
                );
            }
        }
    }
    click(&mut app);
    assert_eq!(app.world().get::<Node>(row).unwrap().flex_wrap, FlexWrap::NoWrap);
    assert_eq!(app.world().get::<ScrollPosition>(row).unwrap().x, 0.0);
    assert_eq!(viewport_geometry(&mut app), original);
}

#[test]
fn toolbar_keeps_one_row_with_real_chinese_font_scale_and_dpi() {
    for (tool, domain_brush) in [
        (EditorTool::Inspect, false),
        (EditorTool::Raise, false),
        (EditorTool::Smooth, false),
        (EditorTool::Flatten, false),
        (EditorTool::Surface, false),
        (EditorTool::Puddles, false),
        (EditorTool::PlaceAsset, false),
        (EditorTool::Domain("fixture.domain"), true),
    ] {
        for (width, scale, dpi) in [240.0, 360.0, 760.0, 1200.0]
            .into_iter()
            .flat_map(|width| [0.6, 1.0, 1.5].map(|scale| (width, scale, 1.0)))
            .chain([(1100.0, 1.25, 2.0)])
        {
            let mut app = page(width, scale, dpi, tool, domain_brush);
            let controls = roots(&mut app);
            assert_eq!(controls.len(), 4);
            let world = app.world_mut();
            let toolbar = world.query_filtered::<(&Node, &ComputedNode, &UiGlobalTransform, Entity), With<ViewportToolbar>>().single(world).unwrap();
            assert_eq!(toolbar.0.min_height, Val::Px(COLLAPSED_HEIGHT));
            assert_eq!(toolbar.0.overflow, Overflow::scroll_x());
            assert!((toolbar.1.size().y - COLLAPSED_HEIGHT * scale * dpi).abs() <= 1.01);
            let row = toolbar.3;
            let overflowing = toolbar.1.content_size().x > toolbar.1.size().x + 0.5;
            let toolbar_left = toolbar.2.translation.x - toolbar.1.size().x * 0.5;
            let toolbar_bottom = toolbar.2.translation.y + toolbar.1.size().y * 0.5;
            let toolbar_content_right =
                toolbar_left + toolbar.1.content_size().x.max(toolbar.1.size().x);
            assert!(toolbar.1.size().x <= width + 1.01);
            let views = world
                .query_filtered::<(&ComputedNode, &UiGlobalTransform), With<ViewportViewControls>>()
                .single(world)
                .unwrap();
            let views_bottom = views.1.translation.y + views.0.size().y * 0.5;
            let views_center = views.1.translation.y;
            let views_left = views.1.translation.x - views.0.size().x * 0.5;
            assert!((views.0.size().y - 26.0 * scale * dpi).abs() <= 1.01);
            // 创建统一位于顶部网格工具，视口工具栏从视图组开始。
            let views_content_right = views_left + views.0.content_size().x.max(views.0.size().x);
            assert!(views_content_right <= toolbar_content_right + 1.01);
            assert!((views_left - toolbar_left).abs() <= 1.01);
            assert!(!world.query::<&Text>().iter(world).any(|text| text.as_str() == "添加"));
            let (add, label) = first_view_button(world);
            let add_node = world.get::<ComputedNode>(add).unwrap();
            let add_transform = world.get::<UiGlobalTransform>(add).unwrap();
            let add_left = add_transform.translation.x - add_node.size().x * 0.5;
            let add_right = add_transform.translation.x + add_node.size().x * 0.5;
            let label_node = world.get::<ComputedNode>(label).unwrap();
            let label_transform = world.get::<UiGlobalTransform>(label).unwrap();
            assert!((add_node.size().y - 26.0 * scale * dpi).abs() <= 1.01);
            assert!((add_transform.translation.y - views_center).abs() <= 1.01);
            assert!(add_left >= toolbar_left - 1.01);
            assert!(add_right <= toolbar_left + width + 1.01);
            assert!(label_transform.translation.x - label_node.size().x * 0.5 >= add_left - 1.01);
            assert!(label_transform.translation.x + label_node.size().x * 0.5 <= add_right + 1.01);
            let parameters = world.query_filtered::<(&Node, &ComputedNode, &UiGlobalTransform), With<ViewportBrushParameters>>().single(world).unwrap();
            let fields = expected_fields(tool, domain_brush);
            assert_eq!(
                parameters.0.display,
                if fields.is_empty() {
                    Display::None
                } else {
                    Display::Flex
                }
            );
            assert_eq!(parameters.0.height, Val::Px(26.0));
            if fields.is_empty() {
                assert_eq!(parameters.1.size().y, 0.0);
            } else {
                assert!((parameters.1.size().y - 26.0 * scale * dpi).abs() <= 1.01);
                assert!((parameters.2.translation.y - views_center).abs() <= 1.01);
                assert!(
                    parameters.2.translation.x - parameters.1.size().x * 0.5
                        >= views_content_right + 8.0 * scale * dpi - 1.01
                );
            }
            assert!((toolbar_bottom - views_bottom - (COLLAPSED_HEIGHT - 26.0) * scale * dpi).abs() <= 1.01);
            let (track, layout, transform) = world.query::<(&Scrollbar, &Node, &ComputedNode, &UiGlobalTransform)>()
                .iter(world).find_map(|(track, node, layout, transform)| (track.target == row).then_some((node, layout, transform))).unwrap();
            assert_eq!(track.display == Display::Flex, overflowing);
            if overflowing {
                let track_top = transform.translation.y - layout.size().y * 0.5;
                assert!(track_top >= views_bottom - 1.01, "滚动条不能遮住工具按钮");
                assert!(track_top + layout.size().y <= toolbar_bottom + 1.01);
            }
            assert_eq!(
                world
                    .query_filtered::<Entity, With<ViewportToolbarScroll>>()
                    .iter(world)
                    .count(),
                1
            ); // 只有整条工具栏滚动，不能保留旧的双排或嵌套滚动宿主。
            let viewport = world
                .query_filtered::<(&ComputedNode, &UiGlobalTransform), With<TestViewport>>()
                .single(world)
                .unwrap();
            assert!(viewport.1.translation.y - viewport.0.size().y * 0.5 >= toolbar_bottom - 1.01);
            assert!(viewport.0.size().y > 100.0);
            let mut views_count = 0;
            for (button, computed, transform) in world
                .query::<(&SceneEditorActionButton, &ComputedNode, &UiGlobalTransform)>()
                .iter(world)
            {
                assert!(matches!(
                    button.0,
                    EditorAction::ViewPerspective
                        | EditorAction::ViewTop
                        | EditorAction::ViewFront
                        | EditorAction::ViewSide
                        | EditorAction::ToggleOrthographic
                        | EditorAction::ToggleWindPreview
                        | EditorAction::FocusSelected
                        | EditorAction::FrameScene
                ));
                views_count += 1;
                assert!((computed.size().y - 26.0 * scale * dpi).abs() <= 1.01);
                assert!(transform.translation.x - computed.size().x * 0.5 >= views_left - 1.01);
                assert!(
                    transform.translation.x + computed.size().x * 0.5 <= views_content_right + 1.01
                );
            }
            assert_eq!(views_count, 8); // 方向、投影、取景和风摆预览共用一组；移动属于视口模式组。
            let mut snap_positions: Vec<_> = world.query_filtered::<(&ComputedNode, &UiGlobalTransform), With<crate::viewport::snapping::SnapButton>>()
                .iter(world).map(|(node, transform)| {
                    assert!((node.size().y - 26.0 * scale * dpi).abs() <= 1.01);
                    assert!((transform.translation.y - views_center).abs() <= 1.01);
                    assert!(node.size().x > 16.0 * scale * dpi);
                    (transform.translation.x - node.size().x * 0.5, transform.translation.x + node.size().x * 0.5)
                }).collect();
            assert_eq!(snap_positions.len(), 4);
            snap_positions.sort_by(|left, right| left.0.total_cmp(&right.0));
            assert!(snap_positions.windows(2).all(|pair| pair[0].1 <= pair[1].0 + 1.01));
            assert!(snap_positions[0].0 >= views_content_right + 8.0 * scale * dpi - 1.01);
            for (kind, entity) in controls {
                let computed = world.get::<ComputedNode>(entity).unwrap();
                let node = world.get::<Node>(entity).unwrap();
                assert_eq!(
                    world.get::<NumericInputDisabled>(entity).is_none(),
                    fields.contains(&kind)
                );
                assert_eq!(node.width, Val::Percent(100.0));
                if fields.contains(&kind) {
                    let transform = world.get::<UiGlobalTransform>(entity).unwrap();
                    assert!((computed.size().y - 26.0 * scale * dpi).abs() <= 1.01);
                    assert!(computed.size().x >= 160.0 * scale * dpi - 1.01);
                    assert!(computed.size().x <= 220.0 * scale * dpi + 1.01);
                    assert!(
                        transform.translation.x - computed.size().x * 0.5 >= toolbar_left - 1.01
                    );
                    assert!(
                        transform.translation.x + computed.size().x * 0.5
                            <= toolbar_content_right + 1.01
                    );
                    let children = world.get::<Children>(entity).unwrap();
                    let mut texts = 0;
                    for child in children.iter() {
                        if world.get::<NumericInputScrubSensitivityText>(child).is_some() {
                            assert_eq!(world.get::<Node>(child).unwrap().display, Display::None);
                            assert_eq!(world.get::<ComputedNode>(child).unwrap().size(), Vec2::ZERO);
                            continue;
                        } // 右拖的倍率读数平时不参与排版，不能把隐藏节点的原点当作可见文字中心。
                        if world.get::<Text>(child).is_some() {
                            texts += 1;
                            let child_computed = world.get::<ComputedNode>(child).unwrap();
                            let child_transform = world.get::<UiGlobalTransform>(child).unwrap();
                            assert!(
                                child_transform.translation.x - child_computed.size().x * 0.5
                                    >= transform.translation.x - computed.size().x * 0.5 - 1.01
                            );
                            assert!(
                                child_transform.translation.x + child_computed.size().x * 0.5
                                    <= transform.translation.x + computed.size().x * 0.5 + 1.01
                            );
                            assert!(
                                (child_transform.translation.y - transform.translation.y).abs()
                                    <= 1.01
                            );
                        }
                    }
                    assert_eq!(texts, 3); // 普通状态只排版标签、数值和单位，右拖读数保持零占位。
                    assert_eq!(
                        children.iter().filter(|child| world.get::<NumericInputScrubSensitivityText>(*child).is_some()).count(),
                        1,
                    );
                    assert_eq!(
                        children
                            .iter()
                            .filter(|child| world.get::<NumericInputProgressFill>(*child).is_some())
                            .count(),
                        1
                    );
                }
            }
        }
    }
}

#[test]
fn all_tool_contexts_keep_applicable_field_rules_and_stable_entities() {
    let mut app = page(360.0, 1.0, 1.0, EditorTool::Raise, false);
    let original = roots(&mut app);
    for tool in [
        EditorTool::Raise,
        EditorTool::Lower,
        EditorTool::Smooth,
        EditorTool::Flatten,
        EditorTool::VolumeDig,
        EditorTool::VolumeFill,
        EditorTool::VolumeSmooth,
        EditorTool::VolumeFlatten,
        EditorTool::Surface,
        EditorTool::Puddles,
        EditorTool::Vegetation,
        EditorTool::Water,
        EditorTool::Inspect,
        EditorTool::PlaceAsset,
        EditorTool::Portal,
        EditorTool::Boundary,
        EditorTool::Building,
        EditorTool::Domain("fixture.domain"),
        EditorTool::RiverSpline,
        EditorTool::Waterfall,
    ] {
        for domain_brush in [false, true] {
            {
                let mut editor = app.world_mut().resource_mut::<SceneEditorState>();
                editor.tool = tool;
                editor.domain_brush_active = domain_brush;
            }
            tick(&mut app);
            let expected = expected_fields(tool, domain_brush);
            for (kind, entity) in &original {
                assert!(app.world().get_entity(*entity).is_ok());
                assert_eq!(
                    app.world().get::<NumericInputDisabled>(*entity).is_none(),
                    expected.contains(kind)
                );
            }
            assert_eq!(roots(&mut app), original);
        }
    }
    let original_values: Vec<_> = original
        .iter()
        .map(|(_, entity)| app.world().get::<NumericInputValue>(*entity).unwrap().0)
        .collect();
    app.world_mut().resource_mut::<UiScale>().0 = 1.5;
    for _ in 0..3 {
        tick(&mut app);
    }
    assert_eq!(roots(&mut app), original);
    for ((_, entity), value) in original.iter().zip(original_values) {
        assert_eq!(
            app.world().get::<NumericInputValue>(*entity).unwrap().0,
            value
        );
    }
}

#[test]
fn current_view_highlight_keeps_original_action_bindings() {
    use crate::viewport::{author_wind_preview, author_wind_preview_playing};

    let mut app = page(760.0, 1.0, 1.0, EditorTool::Inspect, false);
    let draft = crate::authoring::test_heightfield_draft(vec![0; 121].into());
    let scene_id = draft.scene_id.clone();
    app.insert_resource(State::new(feathrise_scene_core::state::ScenePhase::Active));
    app.insert_resource(feathrise_scene_content::ActiveDynamicScene { scene_id: Some(scene_id.clone()) });
    app.world_mut().resource_mut::<SceneEditorState>().selected_scene_id = Some(scene_id.clone());
    app.world_mut().resource_mut::<EditorAuthoringSession>().draft = Some(draft);
    let camera = app.world_mut().spawn((
        crate::components::SceneEditorCamera,
        crate::viewport::components::ViewportCamera(crate::viewport::components::ViewportHost::Scene),
        author_wind_preview(false),
    )).id();
    let wind_supported = author_wind_preview_playing(app.world().entity(camera)).is_some();
    app.insert_resource(crate::resources::SceneEditorViewportState {
        _image: Handle::default(), camera,
        center: Vec3::ZERO, scene_center: Vec3::ZERO, scene_half_extents: Vec3::ONE,
        extent: 50.0, yaw: 0.0, pitch: 0.5, framed_scene_id: Some(scene_id),
        render_size: UVec2::new(800, 600),
    });
    for (view, action) in [
        (EditorView::Perspective, EditorAction::ViewPerspective),
        (EditorView::Top, EditorAction::ViewTop),
        (EditorView::Front, EditorAction::ViewFront),
        (EditorView::Side, EditorAction::ViewSide),
    ] {
        app.world_mut().resource_mut::<SceneEditorState>().view = view;
        let (yaw, pitch) = feathrise_editor_core::viewport::orbit_angles_from_view(view);
        {
            let mut viewport = app.world_mut().resource_mut::<crate::resources::SceneEditorViewportState>();
            viewport.yaw = yaw;
            viewport.pitch = pitch;
        }
        tick(&mut app);
        let world = app.world_mut();
        let mut selected = 0;
        for (button, background) in world
            .query::<(&SceneEditorActionButton, &BackgroundColor)>()
            .iter(world)
        {
            assert_eq!(
                background.0,
                if button.0 == action {
                    crate::ui::theme::SELECT_BG
                } else if button.0 == EditorAction::FocusSelected
                    || (button.0 == EditorAction::ToggleWindPreview && !wind_supported) {
                    crate::ui::theme::SLOT_BG_DISABLED // 无对象可聚焦，旧 SDK 下也无法播放风摆。
                } else {
                    crate::ui::theme::BUTTON_DEV_SMALL_NORMAL
                }
            );
            selected += usize::from(button.0 == action);
        }
        assert_eq!(selected, 1);
    }
}

#[test]
fn external_numeric_updates_use_the_same_shared_text_and_fill_root() {
    let mut app = page(760.0, 1.0, 1.0, EditorTool::Raise, false);
    let controls = roots(&mut app);
    let radius = controls
        .iter()
        .find(|(kind, _)| *kind == SceneEditorBrushSliderKind::Radius)
        .unwrap()
        .1;
    let config = app
        .world()
        .get::<NumericInputScrubConfig>(radius)
        .unwrap()
        .clone();
    let input = app.world().get::<NumericInputConfig>(radius).unwrap().0;
    app.world_mut()
        .resource_mut::<SceneEditorState>()
        .brush_radius = 128.5;
    for _ in 0..2 {
        tick(&mut app);
    }
    assert_eq!(
        app.world().get::<NumericInputValue>(radius).unwrap().0,
        NumericValue::F32(128.5)
    );
    assert_eq!(displayed_text(&mut app, radius), "128.5");
    assert_eq!(
        app.world().get::<NumericInputConfig>(radius).unwrap().0,
        input
    );
    assert_eq!(
        *app.world().get::<NumericInputScrubConfig>(radius).unwrap(),
        config
    );
    assert_eq!(roots(&mut app), controls);
    assert!(
        app.world()
            .resource::<ActiveNumericInput>()
            .entity
            .is_none()
    );
    assert!(
        app.world()
            .resource::<ActiveNumericInputScrub>()
            .entity
            .is_none()
    );
}

fn point_at(app: &mut App, entity: Entity, normalized_x: f32) {
    app.world_mut().entity_mut(entity).insert((
        UiInteraction::Hovered,
        RelativeCursorPosition {
            cursor_over: true,
            normalized: Some(Vec2::new(normalized_x, 0.5)),
        },
    ));
}

fn viewport_geometry(app: &mut App) -> (Vec2, Vec2) {
    let world = app.world_mut();
    let (computed, transform) = world
        .query_filtered::<(&ComputedNode, &UiGlobalTransform), With<TestViewport>>()
        .single(world)
        .unwrap();
    (computed.size(), transform.translation)
}

#[test]
fn brush_toolbar_window_input_adjusts_surface_sculpt_and_vegetation() {
    use bevy::{input::{ButtonState, mouse::MouseButtonInput}, window::{CursorMoved, PrimaryWindow, WindowEvent}};
    use feathrise_editor_core::SceneEditorScrubField;

    for tool in [EditorTool::Surface, EditorTool::Raise, EditorTool::Vegetation] {
        let mut app = page_with_input(1800.0, 1.25, 1.5, tool, false, true);
        let controls = roots(&mut app);
        let world = app.world_mut();
        let window = world.query_filtered::<Entity, With<PrimaryWindow>>().single(world).unwrap();
        let shell = world.query::<(&ViewportToolbarShell, &Children)>().iter(world)
            .find(|(shell, _)| shell.0 == crate::viewport::components::ViewportHost::Scene).unwrap().1;
        let toolbar = shell.iter().find(|&entity| world.get::<ViewportToolbarScroll>(entity).is_some()).unwrap();
        let expand = shell.iter().find(|&entity| world.get::<ViewportToolbarExpandButton>(entity).is_some()).unwrap();
        let mut editor = world.resource_mut::<SceneEditorState>();
        editor.brush_radius = 24.0;
        editor.brush_strength = 0.35;
        for _ in 0..3 { tick(&mut app); }
        let move_to = |app: &mut App, point: Vec2| {
            let world = app.world_mut();
            let mut state = world.get_mut::<Window>(window).unwrap();
            state.set_physical_cursor_position(Some(point.round().as_dvec2()));
            let event = CursorMoved { window, position: state.cursor_position().unwrap(), delta: None };
            world.write_message(event.clone());
            world.write_message(WindowEvent::CursorMoved(event));
            tick(app);
        };
        let mouse = |app: &mut App, button, state| {
            let event = MouseButtonInput { window, button, state };
            app.world_mut().write_message(event);
            app.world_mut().write_message(WindowEvent::MouseButtonInput(event));
            tick(app);
        };
        let value = |app: &App, kind| {
            let editor = app.world().resource::<SceneEditorState>();
            if kind == SceneEditorBrushSliderKind::Radius { editor.brush_radius } else { editor.brush_strength }
        };
        let expand_center = app.world().get::<UiGlobalTransform>(expand).unwrap().translation;
        move_to(&mut app, expand_center);
        mouse(&mut app, MouseButton::Left, ButtonState::Pressed);
        mouse(&mut app, MouseButton::Left, ButtonState::Released);
        tick(&mut app);
        assert_eq!(app.world().get::<Node>(toolbar).unwrap().flex_wrap, FlexWrap::Wrap);
        let canvas_y = viewport_geometry(&mut app).1.y;
        for (kind, field, expected) in [
            (SceneEditorBrushSliderKind::Radius, SceneEditorScrubField::BrushRadius, 48.0),
            (SceneEditorBrushSliderKind::Strength, SceneEditorScrubField::BrushStrength, 0.83),
        ] {
            let root = controls.iter().find(|(key, _)| *key == kind).unwrap().1;
            let center = app.world().get::<UiGlobalTransform>(root).unwrap().translation.round();
            move_to(&mut app, center);
            mouse(&mut app, MouseButton::Left, ButtonState::Pressed);
            assert_eq!(app.world().resource::<ActiveNumericInputScrub>().entity, Some(root),
                "{tool:?} {kind:?} 左键应捕获原数值控件");
            // 指针离开工具栏进入画布也应继续调整，场景输入门必须持有到整笔释放。
            move_to(&mut app, Vec2::new(center.x + 48.0, canvas_y));
            assert_eq!(value(&app, kind), expected, "{tool:?} {kind:?}");
            mouse(&mut app, MouseButton::Left, ButtonState::Released);
            assert_eq!(value(&app, kind), expected);
            assert!(app.world().resource::<SceneEditorNumericScrubMouseGuard>().blocked());
            tick(&mut app);
            assert!(!app.world().resource::<SceneEditorNumericScrubMouseGuard>().blocked());

            let sensitivity = |app: &App| app.world().resource::<EditorSettings>().scene_editor_scrub_sensitivities.get(field);
            let before = sensitivity(&app);
            move_to(&mut app, center);
            mouse(&mut app, MouseButton::Right, ButtonState::Pressed);
            move_to(&mut app, center + Vec2::X * 48.0);
            assert_eq!(value(&app, kind), expected);
            assert_eq!(sensitivity(&app), before);
            mouse(&mut app, MouseButton::Right, ButtonState::Released);
            assert_eq!(sensitivity(&app), before * 2.0);
            tick(&mut app);

            move_to(&mut app, center);
            mouse(&mut app, MouseButton::Left, ButtonState::Pressed);
            mouse(&mut app, MouseButton::Left, ButtonState::Released);
            assert_eq!(app.world().resource::<ActiveNumericInput>().entity, Some(root));
            assert_eq!(value(&app, kind), expected);
        }
    }
}

#[test]
fn every_tool_switch_preserves_toolbar_height_and_scene_rectangle() {
    for (width, scale, dpi) in [240.0, 360.0, 760.0, 1200.0]
        .into_iter()
        .flat_map(|width| [0.6, 1.0, 1.5].map(|scale| (width, scale, 1.0)))
        .chain([(1100.0, 1.25, 2.0)])
    {
        let mut app = page(width, scale, dpi, EditorTool::Raise, false);
        let original = viewport_geometry(&mut app);
        let original_roots = roots(&mut app);
        for tool in [
            EditorTool::Inspect,
            EditorTool::Domain("fixture.domain"),
            EditorTool::Raise,
            EditorTool::Lower,
            EditorTool::Smooth,
            EditorTool::Flatten,
            EditorTool::Water,
            EditorTool::RiverSpline,
            EditorTool::Waterfall,
            EditorTool::PlaceAsset,
            EditorTool::Building,
            EditorTool::Portal,
            EditorTool::Surface,
            EditorTool::Puddles,
            EditorTool::Vegetation,
            EditorTool::Boundary,
        ] {
            for domain_brush in [false, true] {
                {
                    let mut editor = app.world_mut().resource_mut::<SceneEditorState>();
                    editor.tool = tool;
                    editor.domain_brush_active = domain_brush;
                }
                tick(&mut app);
                assert_eq!(viewport_geometry(&mut app), original); // 单帧就必须稳定，不能靠动画掩盖RTT矩形跳变。
                assert_eq!(roots(&mut app), original_roots);
                let world = app.world_mut();
                let height = world
                    .query_filtered::<&ComputedNode, With<ViewportToolbar>>()
                    .single(world)
                    .unwrap()
                    .size()
                    .y;
                assert!((height - COLLAPSED_HEIGHT * scale * dpi).abs() <= 1.01);
            }
        }
    }
}

#[test]
fn single_row_scrolls_to_last_controls_and_consumes_wheel_during_numeric_capture() {
    let mut app = page(240.0, 1.5, 1.0, EditorTool::Raise, false);
    app.add_message::<MouseWheel>()
        .init_resource::<SceneBrowserDragState>()
        .init_resource::<SceneEditorNumericScrubMouseGuard>()
        .add_systems(
            Update,
            (
                crate::ui::numeric_scrub_mouse_guard::update_scene_editor_numeric_scrub_mouse_guard,
                crate::ui::systems::scroll_editor_side_panels,
            )
                .chain()
                .after(EditorUiSystemSet::NumericInput),
        );
    let speed = roots(&mut app)
        .into_iter()
        .find(|(kind, _)| *kind == SceneEditorBrushSliderKind::TerrainSpeed)
        .unwrap()
        .1;
    let world = app.world_mut();
    let toolbar = world
        .query_filtered::<Entity, With<ViewportToolbar>>()
        .single(world)
        .unwrap();
    let last_view = world
        .query::<(Entity, &SceneEditorActionButton)>()
        .iter(world)
        .find(|(_, action)| action.0 == EditorAction::ViewSide)
        .unwrap()
        .0;
    let toolbar_node = world.get::<ComputedNode>(toolbar).unwrap();
    let toolbar_right = world
        .get::<UiGlobalTransform>(toolbar)
        .unwrap()
        .translation
        .x
        + toolbar_node.size().x * 0.5;
    let view_right = world
        .get::<UiGlobalTransform>(last_view)
        .unwrap()
        .translation
        .x
        + world.get::<ComputedNode>(last_view).unwrap().size().x * 0.5;
    let view_scroll = ((view_right - toolbar_right) * toolbar_node.inverse_scale_factor()).max(0.0);
    let original = viewport_geometry(&mut app);
    for (distance, last_control) in [(view_scroll, last_view), (10_000.0, speed)] {
        point_at(&mut app, toolbar, 0.5);
        app.world_mut().write_message(MouseWheel {
            unit: MouseScrollUnit::Pixel,
            x: 0.0,
            y: -distance,
            window: Entity::PLACEHOLDER,
            phase: bevy::input::touch::TouchPhase::Moved,
        });
        tick(&mut app);
        let computed = app.world().get::<ComputedNode>(toolbar).unwrap();
        let maximum =
            (computed.content_size().x - computed.size().x) * computed.inverse_scale_factor();
        assert!(maximum > 0.0);
        assert!(
            (app.world().get::<ScrollPosition>(toolbar).unwrap().x - distance.min(maximum)).abs()
                <= 1.01
        );
        let transform = app.world().get::<UiGlobalTransform>(toolbar).unwrap();
        let control = app.world().get::<ComputedNode>(last_control).unwrap();
        let control_transform = app.world().get::<UiGlobalTransform>(last_control).unwrap();
        assert!(
            control_transform.translation.x - control.size().x * 0.5
                >= transform.translation.x - computed.size().x * 0.5 - 1.01
        );
        assert!(
            control_transform.translation.x + control.size().x * 0.5
                <= transform.translation.x + computed.size().x * 0.5 + 1.01
        );
        assert_eq!(viewport_geometry(&mut app), original); // 视图和参数由同一个横滚宿主访问，不挤压场景。
    }
    let scroll_before = app.world().get::<ScrollPosition>(toolbar).unwrap().x;
    point_at(&mut app, speed, 0.5);
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .press(MouseButton::Left);
    app.world_mut().write_message(MouseWheel {
        unit: MouseScrollUnit::Pixel,
        x: 0.0,
        y: 10_000.0,
        window: Entity::PLACEHOLDER,
        phase: bevy::input::touch::TouchPhase::Moved,
    });
    tick(&mut app);
    assert_eq!(
        app.world().resource::<ActiveNumericInputScrub>().entity,
        Some(speed)
    );
    assert_eq!(
        app.world().get::<ScrollPosition>(toolbar).unwrap().x,
        scroll_before
    );
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .release(MouseButton::Left);
    app.world_mut().write_message(MouseWheel {
        unit: MouseScrollUnit::Pixel,
        x: 0.0,
        y: 10_000.0,
        window: Entity::PLACEHOLDER,
        phase: bevy::input::touch::TouchPhase::Moved,
    });
    tick(&mut app);
    assert!(
        app.world()
            .resource::<SceneEditorNumericScrubMouseGuard>()
            .blocked()
    );
    assert_eq!(
        app.world().get::<ScrollPosition>(toolbar).unwrap().x,
        scroll_before
    );
    tick(&mut app);
    assert!(
        !app.world()
            .resource::<SceneEditorNumericScrubMouseGuard>()
            .blocked()
    );
    assert_eq!(
        app.world().get::<ScrollPosition>(toolbar).unwrap().x,
        scroll_before
    ); // 被隔离的滚轮已经消费，静默帧不能补放。
    app.world_mut().write_message(MouseWheel {
        unit: MouseScrollUnit::Pixel,
        x: 0.0,
        y: 10_000.0,
        window: Entity::PLACEHOLDER,
        phase: bevy::input::touch::TouchPhase::Moved,
    });
    tick(&mut app);
    assert_eq!(app.world().get::<ScrollPosition>(toolbar).unwrap().x, 0.0);
    {
        let world = app.world_mut();
        let (add, _) = first_view_button(world);
        let bar_node = world.get::<ComputedNode>(toolbar).unwrap();
        let bar_transform = world.get::<UiGlobalTransform>(toolbar).unwrap();
        let add_node = world.get::<ComputedNode>(add).unwrap();
        let add_transform = world.get::<UiGlobalTransform>(add).unwrap();
        assert!(add_transform.translation.x - add_node.size().x * 0.5
            >= bar_transform.translation.x - bar_node.size().x * 0.5 - 1.01);
        assert!(add_transform.translation.x + add_node.size().x * 0.5
            <= bar_transform.translation.x + bar_node.size().x * 0.5 + 1.01);
    } // 窄窗大缩放下，从末端参数横滚回起点后，首个视图按钮仍能完整点击。
    app.world_mut().write_message(MouseWheel {
        unit: MouseScrollUnit::Pixel,
        x: 0.0,
        y: -10_000.0,
        window: Entity::PLACEHOLDER,
        phase: bevy::input::touch::TouchPhase::Moved,
    });
    tick(&mut app);
    app.world_mut().resource_mut::<SceneEditorState>().tool = EditorTool::Inspect;
    tick(&mut app);
    let world = app.world_mut();
    assert_eq!(
        world
            .query_filtered::<&Node, With<ViewportBrushParameters>>()
            .single(world)
            .unwrap()
            .display,
        Display::None
    );
    assert!((world.get::<ComputedNode>(toolbar).unwrap().size().y - COLLAPSED_HEIGHT * 1.5).abs() <= 1.01);
    assert_eq!(viewport_geometry(&mut app), original);
}

#[test]
fn shared_left_click_and_drag_gestures_keep_realtime_values_and_independent_sensitivity() {
    let mut app = page(760.0, 1.0, 1.0, EditorTool::Raise, false);
    let controls = roots(&mut app);
    let radius = controls
        .iter()
        .find(|(kind, _)| *kind == SceneEditorBrushSliderKind::Radius)
        .unwrap()
        .1;
    assert!(app.world().get::<feathrise_editor_ui::NumericInputScrubSettingsKey>(radius).is_none(),
        "已有类型化速度槽不能重复登记另一份通用倍率");
    app.world_mut()
        .resource_mut::<SceneEditorState>()
        .brush_radius = 32.0;
    for _ in 0..2 {
        tick(&mut app);
    }
    let normalized_delta = 48.0 / app.world().get::<ComputedNode>(radius).unwrap().size().x;
    point_at(&mut app, radius, 0.5);
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .press(MouseButton::Left);
    tick(&mut app);
    assert_eq!(
        app.world().resource::<ActiveNumericInputScrub>().entity,
        Some(radius)
    );
    point_at(&mut app, radius, 0.5 + normalized_delta);
    tick(&mut app);
    assert_eq!(app.world().resource::<SceneEditorState>().brush_radius, 64.0); // 尚未松开就更新真实业务值。
    assert_eq!(displayed_text(&mut app, radius), "64.0");
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .release(MouseButton::Left);
    tick(&mut app);
    assert_eq!(app.world().resource::<SceneEditorState>().brush_radius, 64.0);
    assert!(
        app.world()
            .resource::<ActiveNumericInputScrub>()
            .entity
            .is_none()
    );

    let settings = app
        .world()
        .resource::<EditorSettings>()
        .scene_editor_scrub_sensitivities
        .clone();
    point_at(&mut app, radius, 0.5);
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .press(MouseButton::Right);
    tick(&mut app);
    point_at(&mut app, radius, 0.5 + normalized_delta);
    tick(&mut app);
    assert!(
        (app.world()
            .get::<NumericInputScrubConfig>(radius)
            .unwrap()
            .sensitivity
            - settings.brush_radius * 2.0)
            .abs()
            < 0.0001
    );
    assert_eq!(
        app.world()
            .resource::<EditorSettings>()
            .scene_editor_scrub_sensitivities
            .brush_radius,
        settings.brush_radius
    );
    assert_eq!(app.world().resource::<SceneEditorState>().brush_radius, 64.0);
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .release(MouseButton::Right);
    tick(&mut app);
    let after = &app
        .world()
        .resource::<EditorSettings>()
        .scene_editor_scrub_sensitivities;
    assert!((after.brush_radius - settings.brush_radius * 2.0).abs() < 0.0001);
    assert_eq!(after.brush_spacing, settings.brush_spacing);
    assert_eq!(after.brush_strength, settings.brush_strength);
    assert_eq!(after.terrain_speed, settings.terrain_speed);

    point_at(&mut app, radius, 0.5);
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .press(MouseButton::Left);
    tick(&mut app);
    assert!(app.world().resource::<ActiveNumericInput>().entity.is_none());
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .release(MouseButton::Left);
    tick(&mut app);
    assert_eq!(
        app.world().resource::<ActiveNumericInput>().entity,
        Some(radius)
    );
    assert!(
        app.world()
            .get::<NumericInputEditState>(radius)
            .unwrap()
            .editing
    );
    for key in [KeyCode::Digit9, KeyCode::Period, KeyCode::Digit5] {
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(key);
        tick(&mut app);
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .release(key);
        tick(&mut app);
    }
    assert_eq!(
        app.world()
            .get::<NumericInputEditState>(radius)
            .unwrap()
            .buffer,
        "9.5"
    );
    assert_eq!(app.world().resource::<SceneEditorState>().brush_radius, 64.0);
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .press(KeyCode::Enter);
    tick(&mut app);
    assert_eq!(app.world().resource::<SceneEditorState>().brush_radius, 9.5);
    assert_eq!(displayed_text(&mut app, radius), "9.5");
    assert!(
        app.world()
            .resource::<ActiveNumericInput>()
            .entity
            .is_none()
    );
    assert_eq!(roots(&mut app), controls);
}

#[test]
fn smooth_and_flatten_share_editable_sculpt_speed_and_preserve_numeric_root() {
    let mut app = page(760.0, 1.0, 1.0, EditorTool::Smooth, false);
    let controls = roots(&mut app);
    let speed = controls.iter().find(|(kind, _)| *kind == SceneEditorBrushSliderKind::TerrainSpeed).unwrap().1;
    let revision = app.world().resource::<EditorAuthoringSession>().revision;
    app.world_mut().resource_mut::<SceneEditorState>().terrain_sculpt_speed = 12.0;
    for _ in 0..2 { tick(&mut app); }
    assert!(app.world().get::<NumericInputDisabled>(speed).is_none());
    let delta = 48.0 / app.world().get::<ComputedNode>(speed).unwrap().size().x;
    point_at(&mut app, speed, 0.5);
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
    tick(&mut app);
    point_at(&mut app, speed, 0.5 + delta);
    tick(&mut app);
    assert_eq!(app.world().resource::<SceneEditorState>().terrain_sculpt_speed, 24.0);
    assert_eq!(displayed_text(&mut app, speed), "24.0");
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().release(MouseButton::Left);
    tick(&mut app);
    app.world_mut().resource_mut::<SceneEditorState>().tool = EditorTool::Flatten;
    tick(&mut app);
    assert!(app.world().get::<NumericInputDisabled>(speed).is_none());
    // 压平复用平滑调整后的同一字段，继续通过真实左键单击字符输入提交，不能另建工具私有速度。
    point_at(&mut app, speed, 0.5);
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
    tick(&mut app);
    assert!(app.world().resource::<ActiveNumericInput>().entity.is_none());
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().release(MouseButton::Left);
    tick(&mut app);
    assert_eq!(app.world().resource::<ActiveNumericInput>().entity, Some(speed));
    for key in [KeyCode::Digit6, KeyCode::Period, KeyCode::Digit5] {
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(key);
        tick(&mut app);
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().release(key);
        tick(&mut app);
    }
    assert_eq!(app.world().resource::<SceneEditorState>().terrain_sculpt_speed, 24.0);
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Enter);
    tick(&mut app);
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().release(KeyCode::Enter);
    tick(&mut app);
    assert_eq!(app.world().resource::<SceneEditorState>().terrain_sculpt_speed, 6.5);
    for tool in [EditorTool::Raise, EditorTool::Lower, EditorTool::Smooth, EditorTool::Flatten] {
        app.world_mut().resource_mut::<SceneEditorState>().tool = tool;
        tick(&mut app);
        assert_eq!(displayed_text(&mut app, speed), "6.5");
        assert_eq!(roots(&mut app), controls);
        assert!(app.world().get::<NumericInputDisabled>(speed).is_none());
    }
    assert_eq!(app.world().resource::<EditorAuthoringSession>().revision, revision);
    assert!(!app.world().resource::<SceneEditorState>().dirty, "工具速度调整不属于场景作者修改");
}

#[test]
fn hidden_parameter_area_restores_raw_and_keeps_capture_until_release() {
    let mut app = page(360.0, 1.0, 1.0, EditorTool::Raise, false);
    let controls = roots(&mut app);
    let radius = controls
        .iter()
        .find(|(kind, _)| *kind == SceneEditorBrushSliderKind::Radius)
        .unwrap()
        .1;
    app.world_mut()
        .resource_mut::<SceneEditorState>()
        .brush_radius = 32.0;
    for _ in 0..2 {
        tick(&mut app);
    }
    let delta = 48.0 / app.world().get::<ComputedNode>(radius).unwrap().size().x;
    point_at(&mut app, radius, 0.5);
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .press(MouseButton::Left);
    tick(&mut app);
    point_at(&mut app, radius, 0.5 + delta);
    tick(&mut app);
    assert_eq!(app.world().resource::<SceneEditorState>().brush_radius, 64.0);
    app.world_mut().resource_mut::<SceneEditorState>().tool = EditorTool::PlaceAsset;
    for _ in 0..2 {
        tick(&mut app);
    }
    assert_eq!(app.world().resource::<SceneEditorState>().brush_radius, 32.0);
    let scrub = app.world().resource::<ActiveNumericInputScrub>();
    assert!(scrub.entity.is_none()); // 隐藏字段立即取消数值编辑事务。
    assert!(scrub.owns_mouse()); // 业务已取消，但按住周期仍隔离鼠标，不能提前点透到场景。
    assert!(app.world().get::<NumericInputDisabled>(radius).is_some());
    let world = app.world_mut();
    assert_eq!(
        world
            .query_filtered::<&Node, With<ViewportBrushParameters>>()
            .single(world)
            .unwrap()
            .display,
        Display::None
    ); // 参数组退出同排布局，原数值根已隐藏并禁用，外层工具栏高度不变。
    point_at(&mut app, radius, 0.5 + delta * 2.0);
    tick(&mut app);
    assert_eq!(app.world().resource::<SceneEditorState>().brush_radius, 32.0); // 隐藏后的迟到位移不能覆盖恢复值。
    assert!(app.world().resource::<ActiveNumericInputScrub>().owns_mouse());
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .release(MouseButton::Left);
    tick(&mut app);
    assert!(
        app.world()
            .resource::<ActiveNumericInputScrub>()
            .entity
            .is_none()
    );
    assert!(app.world().resource::<ActiveNumericInputScrub>().owns_mouse()); // 松键帧仍由原控件消费。
    tick(&mut app);
    assert!(!app.world().resource::<ActiveNumericInputScrub>().owns_mouse());
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .press(MouseButton::Left);
    tick(&mut app);
    assert!(
        app.world()
            .resource::<ActiveNumericInput>()
            .entity
            .is_none()
    );
    assert_eq!(app.world().resource::<SceneEditorState>().brush_radius, 32.0);
    assert_eq!(roots(&mut app), controls);
}

#[test]
fn constructed_model_without_file_path_uses_the_same_toolbar() {
    use crate::{game_authoring::ExternalPreviewIdentity,
        ui::asset_preview::{AssetPreviewState, types::{AssetPreviewContent, AssetPreviewPhase}},
        viewport::components::ViewportHost};
    let mut app = page(360.0, 1.0, 1.0, EditorTool::Inspect, false);
    let shell = app.world_mut().spawn((ViewportToolbarShell(ViewportHost::Asset), Node {
        display: Display::None, ..default()
    })).id();
    app.insert_resource(AssetPreviewState {
        external_preview: Some(ExternalPreviewIdentity { domain: "test", tab: 1, revision: 1, ticket: 0 }),
        content: AssetPreviewContent::Model {
            handle: default(), root: Entity::PLACEHOLDER, phase: AssetPreviewPhase::Loading,
        },
        ..default()
    });
    tick(&mut app);
    assert_eq!(app.world().get::<Node>(shell).unwrap().display, Display::Flex);
    app.world_mut().resource_mut::<AssetPreviewState>().content = AssetPreviewContent::Image {
        handle: default(), phase: AssetPreviewPhase::Ready,
    };
    tick(&mut app);
    assert_eq!(app.world().get::<Node>(shell).unwrap().display, Display::None);
}
