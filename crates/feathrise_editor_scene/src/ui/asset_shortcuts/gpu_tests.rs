//! 复用原生UI命中与真正GPU绘制，文件只写隔离的临时项目。

use feathrise_editor_ui::UiInteraction;
use super::{components::*, constants::*, resources::AssetShortcuts, types::Section};
use crate::{
    components::SceneEditorAssetRow,
    resources::{EditorAssetCatalog, SceneEditorState},
    ui::{asset_context_menu, test_support::gpu_pointer_frame},
};
use bevy::{ecs::system::RunSystemOnce, input::ButtonState, prelude::*, ui::RelativeCursorPosition};

fn frames(app: &mut App, count: usize) {
    for _ in 0..count {
        app.update();
    }
}
fn settle(app: &mut App) {
    for _ in 0..1000 {
        app.update();
        let state = app.world().resource::<AssetShortcuts>();
        let catalog = app.world().resource::<EditorAssetCatalog>();
        if state.loaded
            && state.task.is_none()
            && state.revision == state.saved_revision
            && catalog.requested_revision == catalog.applied_revision
        {
            frames(app, 4);
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    panic!("收藏/定位任务未完成");
}

fn click(
    app: &mut App,
    window: Entity,
    camera: Entity,
    entity: Entity,
    button: MouseButton,
    menu: bool,
) {
    let position = app
        .world()
        .get::<UiGlobalTransform>(entity)
        .unwrap()
        .affine()
        .translation;
    // 离屏窗口也要经过正式拾取和 UiInteraction 同步，单跑 ui_focus_system 只会更新旧状态。
    for state in [ButtonState::Pressed, ButtonState::Released] {
        gpu_pointer_frame(app, window, camera, position, Some((button, state)));
        if state == ButtonState::Pressed {
            assert_eq!(
                *app.world().get::<UiInteraction>(entity).unwrap(),
                if button == MouseButton::Right { UiInteraction::Hovered } else { UiInteraction::Pressed },
                "真实鼠标未命中导航控件 {entity:?}，位置 {position:?}，按键 {button:?}"
            );
        }
        if menu {
            asset_context_menu::control_menu_for_tests(app.world_mut());
        }
        if button == MouseButton::Left {
            app.world_mut().run_system_once(super::systems::control).unwrap();
            // 本夹具已运行正式采用点，不能再让另一个 MessageReader 重放同一点击。
            app.world_mut().resource_mut::<Messages<super::SetAssetFavorite>>().clear();
        }
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().clear();
    }
    frames(app, 4);
}
fn row(app: &mut App, index: usize) -> Entity {
    let world = app.world_mut();
    world
        .query::<(Entity, &SceneEditorAssetRow)>()
        .iter(world)
        .find(|(_, row)| row.entry_index == Some(index))
        .unwrap()
        .0
}
fn action(
    app: &mut App,
    predicate: impl Fn(&ShortcutAction, Option<&ShortcutBinding>) -> bool,
) -> Entity {
    let world = app.world_mut();
    world
        .query::<(Entity, &ShortcutAction, Option<&ShortcutBinding>)>()
        .iter(world)
        .find(|(_, action, binding)| predicate(action, *binding))
        .unwrap()
        .0
}
fn favorite(app: &mut App, window: Entity, camera: Entity, index: usize) {
    let entry = row(app, index);
    click(app, window, camera, entry, MouseButton::Right, true);
    let button = {
        let world = app.world_mut();
        world
            .query_filtered::<Entity, With<asset_context_menu::AssetMenuFavoriteButton>>()
            .single(world)
            .unwrap()
    };
    let children = app.world().get::<Children>(button).unwrap();
    assert_eq!(app.world().get::<Text>(children[0]).unwrap().0, "收藏");
    click(app, window, camera, button, MouseButton::Left, true);
    settle(app);
    assert_eq!(
        app.world()
            .resource::<AssetShortcuts>()
            .snapshot
            .favorites
            .len(),
        index + 1
    );
}

pub(crate) fn assert_gpu(
    app: &mut App,
    window: Entity,
    camera: Entity,
    target: Handle<Image>,
    width: u32,
    path: &str,
    snapshot: fn(&mut App, Handle<Image>, &str, u32),
) {
    settle(app);
    app.world_mut()
        .resource_mut::<EditorAssetCatalog>()
        .entries
        .push(crate::types::EditorAssetEntry {
            asset_path: "常用目录".into(),
            display_name: "常用目录".into(),
            is_directory: true,
            kind: feathrise_scene_content::SceneAssetKind::Unsupported,
            metadata: Default::default(),
        });
    frames(app, 4);
    let selected = app
        .world()
        .resource::<SceneEditorState>()
        .selected_asset
        .clone();
    favorite(app, window, camera, 0);
    favorite(app, window, camera, 1);
    assert_eq!(
        app.world().resource::<SceneEditorState>().selected_asset,
        selected,
        "收藏不能连带选择资产"
    );
    let list = {
        let world = app.world_mut();
        world
            .query::<(Entity, &ShortcutList)>()
            .iter(world)
            .find(|(_, list)| list.0 == Section::Favorites)
            .unwrap()
            .0
    };
    assert_eq!(
        app.world().get::<ComputedNode>(list).unwrap().size().y,
        ROW_HEIGHT * 2.0 + ROW_GAP
    );
    snapshot(
        app,
        target.clone(),
        "asset-browser-favorites-and-recent.png",
        width,
    );
    let toggle = action(app, |action, _| {
        matches!(action, ShortcutAction::Collapse(Section::Favorites))
    });
    let check_paths = action(app, |action, _| matches!(action, ShortcutAction::Refresh));
    let clear_recent = action(app, |action, _| matches!(action, ShortcutAction::ClearRecent));
    assert!(!app.world().get::<ComputedNode>(check_paths).unwrap().is_empty());
    assert!(app.world().get::<ComputedNode>(clear_recent).unwrap().is_empty());
    click(app, window, camera, toggle, MouseButton::Left, false);
    assert_eq!(
        app.world().get::<Node>(list).unwrap().display,
        Display::None
    );
    assert!(app.world().get::<ComputedNode>(check_paths).unwrap().is_empty());
    click(app, window, camera, toggle, MouseButton::Left, false);
    assert!(!app.world().get::<ComputedNode>(check_paths).unwrap().is_empty());
    let directory = action(app, |action, binding| {
        matches!(action, ShortcutAction::Locate(Section::Favorites))
            && binding
                .is_some_and(|binding| binding.0.as_ref().is_some_and(|target| target.is_directory))
    });
    click(app, window, camera, directory, MouseButton::Left, false);
    settle(app);
    assert_eq!(
        app.world().resource::<EditorAssetCatalog>().current_folder,
        "常用目录"
    );
    assert_eq!(
        app.world().resource::<SceneEditorState>().selected_asset,
        selected
    );
    assert_eq!(
        app.world().resource::<AssetShortcuts>().snapshot.recent[0]
            .target
            .path,
        "assets/常用目录"
    );
    let file = action(app, |action, binding| {
        matches!(action, ShortcutAction::Locate(Section::Favorites))
            && binding.is_some_and(|binding| {
                binding
                    .0
                    .as_ref()
                    .is_some_and(|target| !target.is_directory)
            })
    });
    click(app, window, camera, file, MouseButton::Left, false);
    settle(app);
    assert_eq!(
        app.world().resource::<EditorAssetCatalog>().current_folder,
        ""
    );
    assert_eq!(
        app.world().resource::<AssetShortcuts>().snapshot.recent[0]
            .target
            .path,
        format!("assets/{path}")
    );
    let toggle_recent = action(app, |action, _| {
        matches!(action, ShortcutAction::Collapse(Section::Recent))
    });
    click(app, window, camera, toggle_recent, MouseButton::Left, false);
    snapshot(
        app,
        target.clone(),
        "asset-browser-favorites-recent-expanded.png",
        width,
    );

    // 实际删除临时资产后校验、显示失效并只移除记录；不调用作者保存。
    let root = app.world().resource::<AssetShortcuts>().root.clone();
    std::fs::remove_file(root.join(path)).unwrap();
    let refresh = action(app, |action, _| matches!(action, ShortcutAction::Refresh));
    click(app, window, camera, refresh, MouseButton::Left, false);
    settle(app);
    assert!(!app.world().resource::<AssetShortcuts>().snapshot.favorites[0].available);
    snapshot(
        app,
        target.clone(),
        "asset-browser-favorites-missing.png",
        width,
    );
    let remove = action(app, |action, binding| {
        matches!(action, ShortcutAction::Remove(Section::Favorites))
            && binding.is_some_and(|binding| {
                binding
                    .0
                    .as_ref()
                    .is_some_and(|target| !target.is_directory)
            })
    });
    click(app, window, camera, remove, MouseButton::Left, false);
    settle(app);
    assert_eq!(
        app.world().get::<ComputedNode>(list).unwrap().size().y,
        ROW_HEIGHT
    );

    for index in 0..20 {
        app.world_mut().write_message(super::AssetVisited {
            path: format!("常用目录/文件{index:02}.txt"),
            is_directory: false,
        });
    }
    settle(app);
    let recent = {
        let world = app.world_mut();
        world
            .query::<(Entity, &ShortcutList)>()
            .iter(world)
            .find(|(_, list)| list.0 == Section::Recent)
            .unwrap()
            .0
    };
    assert_eq!(
        app.world().get::<ComputedNode>(recent).unwrap().size().y,
        LIST_HEIGHT
    );
    // 移到近期记录视区后再滚轮，验证真实裁剪和命中，不手工改写各列表的悬停状态。
    let position = app.world().get::<UiGlobalTransform>(recent).unwrap().affine().translation;
    gpu_pointer_frame(app, window, camera, position, None);
    assert!(app.world().get::<RelativeCursorPosition>(recent).unwrap().cursor_over());
    assert!(!app.world().get::<RelativeCursorPosition>(list).unwrap().cursor_over());
    let wheel = bevy::input::mouse::MouseWheel {
        unit: bevy::input::mouse::MouseScrollUnit::Pixel,
        x: 0.0,
        y: -50.0,
        window,
        phase: bevy::input::touch::TouchPhase::Moved,
    };
    app.world_mut().write_message(wheel);
    app.world_mut().write_message(bevy::window::WindowEvent::MouseWheel(wheel));
    app.world_mut()
        .run_system_once(crate::ui::systems::scroll_editor_side_panels)
        .unwrap();
    assert!(
        app.world().get::<ScrollPosition>(recent).unwrap().y > 0.0,
        "多条记录必须能局部滚动"
    );
    snapshot(app, target, "asset-browser-recent-scrolling.png", width);
    assert!(!app.world().resource::<SceneEditorState>().dirty);
}
