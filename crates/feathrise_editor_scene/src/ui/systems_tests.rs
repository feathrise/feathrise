//! F12壳层纯输入与滚动换算回归。

use super::*;
use bevy::input::mouse::MouseScrollUnit;

#[test]
fn native_asset_scrollbar_cancels_pending_location() {
    use crate::ui::project_browser::{ProjectBrowserContent, ProjectBrowserView};
    use feathrise_editor_ui::EditorScrollbarPress;
    let mut app = App::new();
    app.init_resource::<EditorAssetCatalog>().add_observer(record_asset_scrollbar_press);
    let world = app.world_mut();
    let files = world.spawn((SceneEditorLeftPanelScroll, ProjectBrowserContent(ProjectBrowserView::ProjectFiles))).id();
    let assets = world.spawn((SceneEditorLeftPanelScroll, ProjectBrowserContent(ProjectBrowserView::Assets))).id();
    let revision = world.resource::<EditorAssetCatalog>().scroll_intent_revision;
    world.trigger(EditorScrollbarPress { entity: files });
    assert_eq!(world.resource::<EditorAssetCatalog>().scroll_intent_revision, revision);
    world.trigger(EditorScrollbarPress { entity: assets });
    assert_eq!(world.resource::<EditorAssetCatalog>().scroll_intent_revision, revision.wrapping_add(1));
}
use crate::game_authoring::scene_interaction::DomainHorizontalScroll;
use crate::resources::SceneBrowserDragState; // 拖拽门已移入模态参数组，沿用夹具显式导入自己的原资源。

#[test]
fn editor_shell_refresh_preserves_another_text_fields_ime() {
    let mut app = App::new(); // 直接执行真实壳体系统，覆盖菜单与 F12 同时安装的场景。
    app.init_resource::<SceneEditorState>(); // F12 默认关闭，但壳体仍需响应后台目录变化。
    app.init_resource::<EditorAssetCatalog>(); // 模拟启动目录就绪触发壳体回显。
    app.insert_resource(State::new(ScenePhase::Idle)); // 用户在新游戏姓名页，尚未进入场景。
    let window = app
        .world_mut()
        .spawn((
            Window {
                ime_enabled: true,
                ..default()
            }, // 模拟菜单本帧刚为姓名框开启 IME。
            PrimaryWindow, // 与游戏运行时一样使用唯一主窗口。
        ))
        .id(); // 后续精确检查该窗口，而不是测试一份复制状态。
    app.add_systems(Update, sync_editor_shell); // 壳体回显不能撤销另一个输入域的窗口请求。
    app.update(); // 首次目录回显必须保留主菜单的中文输入。
    assert!(app.world().get::<Window>(window).unwrap().ime_enabled);
    app.world_mut().resource_mut::<SceneEditorState>().open = true; // F12 打开后其他文本框也可能拥有焦点。
    app.update(); // 新场景模态关闭时，壳体也不能抢占角色预设等字段的 IME。
    assert!(app.world().get::<Window>(window).unwrap().ime_enabled);
}

#[test]
fn left_panel_scroll_uses_down_as_positive_for_wheel_and_touchpad() {
    for multiplier in [0.2, 1.0, 2.0, 20.0] {
        let settings = EditorSettings { wheel_scroll_multiplier: multiplier, ..default() };
        assert_eq!(
            editor_scroll_delta(Some(&settings), MouseScrollUnit::Line, -1.0, EDITOR_SCROLL_LINE_HEIGHT),
            EDITOR_SCROLL_LINE_HEIGHT * multiplier
        );
        assert_eq!(
            editor_scroll_delta(Some(&settings), MouseScrollUnit::Pixel, -12.0, EDITOR_SCROLL_LINE_HEIGHT),
            12.0
        );
    }
}

#[test]
fn editor_scroll_system_keeps_tree_tabs_and_panels_disjoint() {
    use bevy::ecs::system::{IntoSystem, System};

    let mut world = World::new();
    let mut system = IntoSystem::into_system(scroll_editor_side_panels);
    system.initialize(&mut world); // 三个可变ScrollPosition查询必须在真实系统元数据中保持互斥。
}

fn scroll_workspace_fixture() -> (App, Entity, RelativeCursorPosition) {
    let mut app = App::new();
    app.add_message::<MouseWheel>()
        .insert_resource(SceneEditorState { open: true, ..default() })
        .init_resource::<ButtonInput<KeyCode>>()
        .init_resource::<SceneBrowserDragState>()
        .init_resource::<SceneEditorNumericScrubMouseGuard>()
        .add_systems(Update, scroll_editor_side_panels);
    let cursor = RelativeCursorPosition { cursor_over: true, normalized: Some(Vec2::splat(0.5)) };
    let form = app.world_mut().spawn((
        SceneEditorPresetWorkspaceScroll,
        cursor,
        ScrollPosition(Vec2::new(0.0, 70.0)),
        ComputedNode { size: Vec2::new(300.0, 200.0), content_size: Vec2::new(300.0, 900.0), ..default() },
    )).id();
    (app, form, cursor)
}

fn workspace_wheel(app: &mut App, x: f32, y: f32) {
    app.world_mut().write_message(MouseWheel {
        unit: MouseScrollUnit::Pixel, x, y,
        window: Entity::PLACEHOLDER, phase: bevy::input::touch::TouchPhase::Moved,
    });
    app.update();
}

#[test]
fn domain_character_list_moves_before_its_parent_form_in_both_tools() {
    let (mut app, form, cursor) = scroll_workspace_fixture();
    let list = app.world_mut().spawn((
        DomainScrollViewport,
        cursor,
        ScrollPosition::default(),
        ComputedNode { size: Vec2::new(300.0, 120.0), content_size: Vec2::new(300.0, 720.0), ..default() },
        ChildOf(form),
    )).id();

    for tool in [crate::types::EditorTool::Domain("rpg.characters"), crate::types::EditorTool::Inspect] {
        app.world_mut().resource_mut::<SceneEditorState>().tool = tool;
        app.world_mut().get_mut::<ScrollPosition>(list).unwrap().y = 0.0;
        app.world_mut().get_mut::<ScrollPosition>(form).unwrap().y = 70.0;
        workspace_wheel(&mut app, 0.0, -10_000.0);
        assert_eq!(app.world().get::<ScrollPosition>(list).unwrap().y, 600.0);
        assert_eq!(app.world().get::<ScrollPosition>(form).unwrap().y, 70.0);
        workspace_wheel(&mut app, 0.0, -27.0);
        assert_eq!(app.world().get::<ScrollPosition>(list).unwrap().y, 600.0);
        assert_eq!(app.world().get::<ScrollPosition>(form).unwrap().y, 97.0);
    }
}

#[test]
fn domain_status_scroll_shows_full_summary_without_scrolling_the_form() {
    let (mut app, form, cursor) = scroll_workspace_fixture();
    let status = app.world_mut().spawn((
        DomainHorizontalScroll,
        cursor,
        ScrollPosition::default(),
        ComputedNode { size: Vec2::new(300.0, 20.0), content_size: Vec2::new(900.0, 20.0), ..default() },
        ChildOf(form),
    )).id();
    for (distance, expected) in [(27.0, 27.0), (10_000.0, 600.0), (-10_000.0, 0.0)] {
        workspace_wheel(&mut app, 0.0, -distance);
        assert_eq!(app.world().get::<ScrollPosition>(status).unwrap().0, Vec2::new(expected, 0.0));
        assert_eq!(app.world().get::<ScrollPosition>(form).unwrap().y, 70.0);
    }
}

#[test]
fn collision_matrix_scroll_routes_horizontal_and_vertical_gestures_once() {
    let (mut app, form, cursor) = scroll_workspace_fixture();
    let matrix = app.world_mut().spawn((
        feathrise_editor_preset_workspace::collision::MatrixHorizontalScroll,
        DomainHorizontalScroll,
        cursor,
        ScrollPosition::default(),
        ComputedNode { size: Vec2::new(300.0, 160.0), content_size: Vec2::new(900.0, 160.0), ..default() },
        ChildOf(form),
    )).id();

    // 即使触控板的纵向滚动带少量横向偏移，也应继续滚动正文。
    workspace_wheel(&mut app, -2.0, -27.0);
    assert_eq!(app.world().get::<ScrollPosition>(matrix).unwrap().x, 0.0);
    assert_eq!(app.world().get::<ScrollPosition>(form).unwrap().y, 97.0);

    workspace_wheel(&mut app, -36.0, -1.0);
    assert_eq!(app.world().get::<ScrollPosition>(matrix).unwrap().x, 36.0);
    assert_eq!(app.world().get::<ScrollPosition>(form).unwrap().y, 97.0);

    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::ShiftLeft);
    workspace_wheel(&mut app, 0.0, -54.0);
    assert_eq!(app.world().get::<ScrollPosition>(matrix).unwrap().x, 90.0);
    assert_eq!(app.world().get::<ScrollPosition>(form).unwrap().y, 97.0);
}
