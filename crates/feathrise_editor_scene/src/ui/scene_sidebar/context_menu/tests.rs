//! 目录菜单运行真实右键、原文件夹事务入口与鼠标门；不访问场景文件或启动原生窗口。

use feathrise_editor_ui::UiInteraction;
use super::super::components::SceneSidebarActionBinding;
use super::super::tests::{entry, initialize, scene_item, published_index};
use super::{SceneDirectoryMenuState, components::*};
use crate::{components::*, resources::*, types::*};
use bevy::{
    input_focus::InputFocus, math::DVec2, prelude::*, ui::RelativeCursorPosition,
    window::PrimaryWindow,
};

struct Fixture {
    app: App,
    row: Entity,
    root: Entity,
    popup: Entity,
    backdrop: Entity,
}

fn fixture(item: Option<SceneBrowserItem>) -> Fixture {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin::default(),
        bevy::scene::ScenePlugin,
        feathrise_editor_ui::EditorButtonInputPlugin,
    ))
    .init_asset::<Font>();
    initialize(&mut app);
    super::install(&mut app);
    app.init_resource::<ButtonInput<MouseButton>>()
        .init_resource::<ButtonInput<KeyCode>>()
        .init_resource::<InputFocus>()
        .init_resource::<feathrise_editor_ui::ActiveNumericInputScrub>()
        .add_systems(
            Update,
            (
                crate::scene_browser::handle_scene_browser_input,
                crate::ui::numeric_scrub_mouse_guard::update_scene_editor_numeric_scrub_mouse_guard,
                super::super::systems::sync_sidebar,
            )
                .chain(),
        );
    let mut window = Window {
        focused: true,
        ..default()
    };
    window.set_physical_cursor_position(Some(DVec2::new(400.0, 300.0)));
    app.world_mut().spawn((PrimaryWindow, window));
    app.world_mut().spawn((
        SceneEditorRoot,
        ComputedNode {
            size: Vec2::new(1280.0, 720.0),
            inverse_scale_factor: 1.0,
            ..default()
        },
        UiGlobalTransform::from_xy(640.0, 360.0),
    ));
    let row = app
        .world_mut()
        .spawn((
            SceneEditorSceneRow {
                slot: 0,
                item: item.clone(),
            },
            Node::default(),
            if matches!(
                item,
                Some(SceneBrowserItem::Scene(_) | SceneBrowserItem::Folder(_))
            ) {
                UiInteraction::Hovered
            } else {
                UiInteraction::None
            },
        ))
        .id();
    let root = app
        .world_mut()
        .spawn((
            SceneEditorSceneRootRow,
            Node::default(),
            if item == Some(SceneBrowserItem::Root) {
                UiInteraction::Hovered
            } else {
                UiInteraction::None
            },
        ))
        .id();
    app.world_mut().spawn((
        SceneEditorSceneTreeScroll,
        ScrollPosition::default(),
        RelativeCursorPosition {
            cursor_over: true,
            normalized: Some(Vec2::splat(0.5)),
            ..default()
        },
    ));
    if let Some(item) = item.filter(|item| *item != SceneBrowserItem::Root) {
        app.insert_resource(published_index(vec![entry(item.clone(), "右键目标")]));
        if let SceneBrowserItem::Folder(id) = item {
            app.world_mut()
                .resource_mut::<SceneBrowserState>()
                .document
                .folders
                .push(SceneFolderRecord {
                    id,
                    display_name: "右键目标".into(),
                    parent_id: None,
                });
        }
    }
    // 让正式菜单创建按钮、标签及绑定。无窗口夹具只补齐可见性和鼠标命中几何。
    step(&mut app);
    let world = app.world_mut();
    let popup = world.query_filtered::<Entity, With<DirectoryMenuPopup>>().single(world).unwrap();
    let backdrop = world.query_filtered::<Entity, With<DirectoryMenuBackdrop>>().single(world).unwrap();
    for mut visibility in world.query::<&mut InheritedVisibility>().iter_mut(world) {
        *visibility = InheritedVisibility::VISIBLE;
    }
    for (mut node, mut cursor) in world
        .query_filtered::<(&mut ComputedNode, &mut RelativeCursorPosition), With<SceneSidebarActionBinding>>()
        .iter_mut(world)
    {
        node.size = Vec2::new(120.0, 24.0);
        cursor.cursor_over = true;
    }
    Fixture { app, row, root, popup, backdrop }
}

fn step(app: &mut App) {
    app.update();
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .clear();
    app.world_mut()
        .resource_mut::<ButtonInput<KeyCode>>()
        .clear();
}

fn open(test: &mut Fixture) {
    test.app
        .world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .press(MouseButton::Right);
    step(&mut test.app);
    assert!(
        test.app
            .world()
            .resource::<SceneDirectoryMenuState>()
            .target
            .is_some()
    );
    test.app
        .world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .release(MouseButton::Right);
    step(&mut test.app);
}

fn action_entity(test: &mut Fixture, action: EditorAction) -> Entity {
    let world = test.app.world_mut();
    world
        .query::<(Entity, &SceneEditorActionButton)>()
        .iter(world)
        .find(|(_, button)| button.0 == action)
        .unwrap()
        .0
}

fn click(test: &mut Fixture, action: EditorAction) {
    let button = action_entity(test, action);
    *test.app.world_mut().get_mut::<UiInteraction>(button).unwrap() = UiInteraction::Pressed;
    test.app
        .world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .press(MouseButton::Left);
    step(&mut test.app);
}

fn finish_click(test: &mut Fixture) {
    let world = test.app.world_mut();
    for mut interaction in world.query_filtered::<&mut UiInteraction, With<SceneEditorActionButton>>().iter_mut(world) {
        if *interaction == UiInteraction::Pressed { *interaction = UiInteraction::Hovered; }
    } // 无窗口夹具模拟官方命中回到原菜单项，再交共享协议确认这次释放。
    test.app
        .world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .release(MouseButton::Left);
    for _ in 0..4 {
        step(&mut test.app);
    }
}

#[test]
fn right_click_selects_stable_context_without_expansion_or_entry_and_changes_menu_items() {
    for item in [
        Some(scene_item("SCENE-2")),
        Some(SceneBrowserItem::Folder("FOLDER-1".into())),
        Some(SceneBrowserItem::Root),
        None,
    ] {
        let mut test = fixture(item.clone());
        open(&mut test);
        let browser = test.app.world().resource::<SceneBrowserState>();
        assert_eq!(browser.selected_item, item);
        assert!(browser.expanded_folder_ids.is_empty());
        assert_eq!(browser.expansion_revision, 0);
        assert!(
            test.app
                .world()
                .resource::<SceneEditorState>()
                .pending_scene_transition
                .is_none()
        );
        use EditorAction::{CopySelectedScene, DeleteScene, EnterSelectedScene, NewScene, SceneFolderCreate, SceneFolderRename};
        let expected: &[EditorAction] = match item {
            Some(SceneBrowserItem::Scene(_)) => &[
                EnterSelectedScene, SceneFolderRename, CopySelectedScene, DeleteScene, NewScene, SceneFolderCreate,
            ],
            Some(SceneBrowserItem::Folder(_)) => &[SceneFolderRename, DeleteScene, NewScene, SceneFolderCreate],
            _ => &[NewScene, SceneFolderCreate],
        };
        let world = test.app.world();
        let visible: Vec<_> = world.get::<Children>(test.popup).unwrap().iter()
            .filter(|&button| world.get::<Node>(button).unwrap().display == Display::Flex)
            .map(|button| world.get::<SceneEditorActionButton>(button).unwrap().0)
            .collect();
        assert_eq!(visible, expected);
        assert_eq!(
            world.get::<Node>(test.backdrop).unwrap().display,
            Display::Flex
        );
    }
}

#[test]
fn folder_action_uses_original_dialog_only_after_mouse_release_and_quiet_frame() {
    let folder = SceneBrowserItem::Folder("FOLDER-1".into());
    let mut test = fixture(Some(folder));
    open(&mut test);
    click(&mut test, EditorAction::SceneFolderCreate);
    assert!(
        test.app
            .world()
            .resource::<SceneBrowserState>()
            .dialog
            .is_none()
    );
    assert!(
        test.app
            .world()
            .resource::<SceneDirectoryMenuState>()
            .queued
            .is_none(),
        "菜单项按住期间不冻结可派发动作"
    );
    assert_eq!(
        test.app.world().get::<Node>(test.backdrop).unwrap().display,
        Display::Flex
    );
    step(&mut test.app);
    assert!(
        test.app
            .world()
            .resource::<SceneBrowserState>()
            .dialog
            .is_none(),
        "按住关闭点击不产生事务"
    );
    finish_click(&mut test);
    let browser = test.app.world().resource::<SceneBrowserState>();
    let dialog = browser.dialog.as_ref().expect("唯一原目录入口应打开原模态");
    assert_eq!(dialog.mode, SceneFolderDialogMode::Create);
    assert_eq!(dialog.target_folder_id.as_deref(), Some("FOLDER-1"));
    assert_eq!(browser.document_revision, 1, "菜单和打开模态均不写目录数据");
}

#[test]
fn queued_click_is_cancelled_if_selection_or_source_changes_before_release() {
    for change_source in [false, true] {
        let mut test = fixture(Some(SceneBrowserItem::Folder("FOLDER-1".into())));
        open(&mut test);
        click(&mut test, EditorAction::SceneFolderRename);
        if change_source {
            test.app
                .world_mut()
                .resource_mut::<SceneBrowserState>()
                .document_revision += 1;
        } else {
            test.app
                .world_mut()
                .resource_mut::<SceneBrowserState>()
                .select_only(Some(SceneBrowserItem::Root));
        }
        finish_click(&mut test);
        assert!(
            test.app
                .world()
                .resource::<SceneBrowserState>()
                .dialog
                .is_none()
        );
        assert!(
            test.app
                .world()
                .resource::<SceneDirectoryMenuState>()
                .queued
                .is_none()
        );
    }
}

#[test]
fn outside_click_escape_hidden_page_and_scrub_never_dispatch_old_buttons() {
    for mode in 0..4 {
        let mut test = fixture(Some(SceneBrowserItem::Folder("FOLDER-1".into())));
        open(&mut test);
        match mode {
            0 => test
                .app
                .world_mut()
                .resource_mut::<ButtonInput<MouseButton>>()
                .press(MouseButton::Left),
            1 => test
                .app
                .world_mut()
                .resource_mut::<ButtonInput<KeyCode>>()
                .press(KeyCode::Escape),
            2 => {
                test.app
                    .world_mut()
                    .resource_mut::<crate::ui::sidebars::SceneEditorSidebarState>()
                    .navigator = crate::ui::sidebars::EditorNavigatorTab::SceneTree
            }
            _ => {
                test.app
                    .world_mut()
                    .resource_mut::<feathrise_editor_ui::ActiveNumericInputScrub>()
                    .entity = Some(test.root)
            }
        }
        step(&mut test.app);
        assert!(
            test.app
                .world()
                .resource::<SceneDirectoryMenuState>()
                .target
                .is_none()
        );
        assert!(
            test.app
                .world()
                .resource::<SceneDirectoryMenuState>()
                .queued
                .is_none()
        );
        assert!(
            test.app
                .world()
                .resource::<SceneBrowserState>()
                .dialog
                .is_none()
        );
    }
}

#[test]
fn row_rebinding_cannot_redirect_an_open_menu_and_folder_children_disable_delete() {
    let mut test = fixture(Some(SceneBrowserItem::Folder("FOLDER-1".into())));
    let child = SceneBrowserEntry {
        depth: 2,
        parent_folder_id: Some("FOLDER-1".into()),
        ..entry(scene_item("SCENE-2"), "子场景")
    };
    {
        let mut index = test.app.world_mut().resource_mut::<SceneBrowserIndexState>();
        std::sync::Arc::make_mut(&mut index.full_entries).push(child);
    }
    open(&mut test);
    let delete = action_entity(&mut test, EditorAction::DeleteScene);
    assert_eq!(
        test.app.world().get::<Node>(delete).unwrap().display,
        Display::None
    );
    test.app
        .world_mut()
        .get_mut::<SceneEditorSceneRow>(test.row)
        .unwrap()
        .item = Some(scene_item("SCENE-2"));
    click(&mut test, EditorAction::SceneFolderRename);
    finish_click(&mut test);
    let browser = test.app.world().resource::<SceneBrowserState>();
    assert_eq!(
        browser.dialog.as_ref().unwrap().target_folder_id.as_deref(),
        Some("FOLDER-1")
    );
}

#[test]
fn popup_is_inside_scaled_root_at_bottom_right_and_owns_every_directory_action() {
    let mut test = fixture(Some(scene_item("SCENE-2")));
    open(&mut test);
    test.app
        .world_mut()
        .resource_mut::<SceneDirectoryMenuState>()
        .anchor = Vec2::new(1279.0, 719.0);
    step(&mut test.app);
    let node = test.app.world().get::<Node>(test.popup).unwrap();
    let (Val::Px(left), Val::Px(top), Val::Px(width), Val::Px(height)) =
        (node.left, node.top, node.width, node.height)
    else {
        panic!("菜单应使用根逻辑像素")
    };
    assert!(left >= 0.0 && top >= 0.0 && left + width <= 1280.0 && top + height <= 720.0);
    let world = test.app.world_mut();
    for (entity, binding) in world.query::<(Entity, &SceneSidebarActionBinding)>().iter(world) {
        assert!(binding.menu_owned);
        assert_eq!(world.get::<ChildOf>(entity).unwrap().parent(), test.popup);
    }
}
