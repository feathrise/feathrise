//! 中央图片/模型标签的真实ECS交互、父关系和切页回归；GPU画面另由离屏用例验证。

use feathrise_editor_ui::UiInteraction;
use super::*;
use bevy::asset::AssetPlugin;
use bevy::ecs::system::RunSystemOnce;

#[test]
fn model_tabs_show_the_filename_without_preview_prefix() {
    let locale = EditorLocale::default();
    assert_eq!(media_tab_caption(locale, "models/角色.GLB", false), "角色.GLB");
    assert_eq!(media_tab_caption(locale, "models/角色.gltf", true), "角色.gltf *");
    assert!(media_tab_caption(locale, "images/图.png", false).contains("预览"));
}

fn fixture() -> (App, Entity, Entity, Entity) {
    let mut app = App::new();
    app.insert_resource(feathrise_editor_asset_preview::START_PREVIEW);
    app.add_plugins((MinimalPlugins, AssetPlugin::default()))
        .init_resource::<SceneEditorState>()
        .init_resource::<SceneEditorSidebarState>()
        .init_resource::<SceneEditorNumericScrubMouseGuard>()
        .init_resource::<PresetWorkspaceState>()
        .init_resource::<AssetPreviewWorkspace>()
        .init_resource::<AssetPreviewFocus>()
        .init_resource::<AssetPreviewNavigation>()
        .init_resource::<AssetPreviewState>()
        .init_resource::<crate::game_authoring::ExternalAssetPreviewRequest>()
        .add_systems(
            Update,
            (
                actions,
                sync_activity,
                super::super::mounting::mount_asset_preview_panel,
            )
                .chain(),
        );
    app.world_mut().resource_mut::<SceneEditorState>().open = true;
    app.world_mut()
        .resource_mut::<SceneEditorState>()
        .selected_asset = Some("textures/preview.png".into());
    app.world_mut()
        .resource_mut::<SceneEditorSidebarState>()
        .right = EditorRightSidebarTab::Assets;
    let mut state = app.world_mut().resource_mut::<AssetPreviewState>();
    state.selected_path = Some("textures/preview.png".into());
    state.content = AssetPreviewContent::Image {
        handle: Handle::default(),
        phase: AssetPreviewPhase::Ready,
    };
    let sidebar = app.world_mut().spawn(Node::default()).id();
    let center = app
        .world_mut()
        .spawn((AssetPreviewCenterHost, Node::default()))
        .id();
    let panel = app
        .world_mut()
        .spawn((AssetPreviewPanel, Node::default(), ChildOf(sidebar)))
        .id();
    app.update(); // 挂载系统先记录侧栏原父级，与正式静态壳一致。
    (app, panel, sidebar, center)
}

fn press(app: &mut App, action: AssetPreviewWorkspaceAction) {
    let button = app
        .world_mut()
        .spawn((
            feathrise_editor_ui::EditorButtonClick::triggered(),
            UiInteraction::Pressed,
            action,
        ))
        .id();
    app.update();
    app.world_mut().entity_mut(button).despawn();
}

#[test]
fn background_mesh_entry_does_not_swallow_close_or_tab_switch() {
    use crate::{authoring::mesh_edit::MeshEditState,
        ui::numeric_scrub_mouse_guard::update_scene_editor_numeric_scrub_mouse_guard};
    use feathrise_editor_ui::ActiveNumericInputScrub;

    for close in [true, false] {
        let (mut app, _, _, _) = fixture();
        app.init_resource::<ActiveNumericInputScrub>().init_resource::<ButtonInput<MouseButton>>()
            .init_resource::<MeshEditState>()
            .add_systems(Update, update_scene_editor_numeric_scrub_mouse_guard.before(actions));
        press(&mut app, AssetPreviewWorkspaceAction::OpenSelected);
        let first = app.world().resource::<AssetPreviewWorkspace>().expanded.as_ref().unwrap().id;
        app.world_mut().resource_mut::<SceneEditorState>().selected_asset = Some("textures/second.png".into());
        press(&mut app, AssetPreviewWorkspaceAction::OpenSelected);
        let second = app.world().resource::<AssetPreviewWorkspace>().expanded.as_ref().unwrap().id;
        assert_ne!(first, second);
        {
            let mut mesh = app.world_mut().resource_mut::<MeshEditState>();
            mesh.activate_for_test();
            mesh.start_entry_job_for_test();
            assert!(mesh.moving(), "须经过真实后台任务席位，不能只测试空闲状态");
        }
        let action = if close { AssetPreviewWorkspaceAction::CloseTab(second) }
            else { AssetPreviewWorkspaceAction::ActivateTab(first) };
        press(&mut app, action);
        let media = app.world().resource::<AssetPreviewWorkspace>();
        assert_eq!(media.expanded.as_ref().unwrap().id, first,
            "网格后台准备不能吞掉真实关闭或切换动作");
        assert_eq!(media.tabs().count(), if close { 1 } else { 2 });
    }
}

#[test]
fn scene_and_model_keep_one_document_canvas_toolbar_and_controls_across_switches() {
    use crate::viewport::components::{ViewportCanvas, ViewportHost, ViewportWorkspace};
    use crate::ui::viewport_toolbar::ViewportToolbarShell;

    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default(), bevy::scene::ScenePlugin, bevy::text::TextPlugin))
        .init_asset::<Image>()
        .init_resource::<SceneEditorState>()
        .init_resource::<SceneEditorSidebarState>()
        .init_resource::<SceneEditorNumericScrubMouseGuard>()
        .init_resource::<PresetWorkspaceState>()
        .init_resource::<AssetPreviewWorkspace>()
        .init_resource::<AssetPreviewFocus>()
        .init_resource::<AssetPreviewNavigation>()
        .init_resource::<AssetPreviewState>()
        .init_resource::<crate::game_authoring::ExternalAssetPreviewRequest>()
        .add_systems(Update, (actions, sync_activity, super::super::mounting::mount_asset_preview_panel).chain());
    app.world_mut().resource_mut::<SceneEditorState>().open = true;
    app.world_mut().resource_mut::<SceneEditorState>().selected_asset = Some("models/test.glb".into());
    app.world_mut().resource_mut::<SceneEditorSidebarState>().right = EditorRightSidebarTab::Assets;
    app.world_mut().resource_mut::<AssetPreviewState>().selected_path = Some("models/test.glb".into());

    app.world_mut().spawn_scene(crate::ui::scene::viewport_panel(&feathrise_editor_documents::scenes(), &feathrise_editor_animation::scenes())).unwrap();
    let sidebar = app.world_mut().spawn(Node::default()).id();
    let frame = app.world_mut().spawn_scene(super::super::scene::asset_preview_panel(
        &feathrise_editor_documents::scenes(), &feathrise_editor_animation::scenes(),
        &feathrise_editor_audio::scenes(),
    )).unwrap().id();
    app.world_mut().entity_mut(frame).insert(ChildOf(sidebar));
    // 只记录一次实体身份。切换期间不允许另建一棵同样外观的工作台。
    let world = app.world_mut();
    let root = world.query_filtered::<Entity, With<ViewportWorkspace>>().single(world).unwrap();
    let toolbar = world.query_filtered::<Entity, With<ViewportToolbarShell>>().single(world).unwrap();
    let canvas = world.query_filtered::<Entity, With<crate::viewport::components::DocumentCanvas>>().single(world).unwrap();
    let content = world.query_filtered::<Entity, With<crate::viewport::components::MediaSurface>>().single(world).unwrap();
    let panel = world.get::<ChildOf>(content).unwrap().parent();
    let title = world.query_filtered::<Entity, With<AssetPreviewTitleText>>().single(world).unwrap();
    world.resource_mut::<AssetPreviewState>().content = AssetPreviewContent::Model {
        root: content, handle: Handle::default(), phase: AssetPreviewPhase::Ready,
    };
    let controls: Vec<_> = world.query::<(Entity, &crate::components::SceneEditorActionButton, &ViewportHost)>()
        .iter(world).map(|(id, action, _)| (id, action.0)).collect();
    assert!(controls.iter().any(|(_, action)| *action == crate::types::EditorAction::ToggleWindPreview));
    app.update();
    for host in [ViewportHost::Scene, ViewportHost::Asset, ViewportHost::Scene, ViewportHost::Asset] {
        if app.world().get::<ViewportCanvas>(canvas).unwrap().0 != host {
            press(&mut app, AssetPreviewWorkspaceAction::ToggleExpand);
        }
        app.world_mut().run_system_once(super::super::presentation::sync_asset_preview_presentation).unwrap();
        let world = app.world_mut();
        assert_eq!(world.query_filtered::<Entity, With<ViewportWorkspace>>().single(world).unwrap(), root);
        assert_eq!(world.query_filtered::<Entity, With<ViewportToolbarShell>>().single(world).unwrap(), toolbar);
        assert_eq!(world.get::<ChildOf>(toolbar).unwrap().parent(), root);
        assert_eq!(world.get::<ChildOf>(canvas).unwrap().parent(), root);
        assert_eq!(world.get::<ViewportCanvas>(canvas).unwrap().0, host);
        assert_eq!(world.get::<ViewportToolbarShell>(toolbar).unwrap().0, host);
        for (id, action) in &controls {
            assert_eq!(world.get::<ViewportHost>(*id), Some(&host));
            assert_eq!(world.get::<crate::components::SceneEditorActionButton>(*id).unwrap().0, *action);
        }
        let central = host == ViewportHost::Asset;
        assert_eq!(world.get::<ChildOf>(content).unwrap().parent(), if central { canvas } else { panel });
        assert_eq!(world.get::<ViewportCanvas>(content).is_none(), central);
        use bevy::ui::FocusPolicy;
        assert!(world.get::<UiInteraction>(canvas).is_some());
        assert_eq!(world.get::<FocusPolicy>(canvas), Some(&FocusPolicy::Block));
        assert_eq!(world.get::<UiInteraction>(content).is_none(), central);
        assert_eq!(world.get::<FocusPolicy>(content).copied(), Some(if central { FocusPolicy::Pass } else { FocusPolicy::Block }));
        assert_eq!(world.query_filtered::<Entity, With<AssetPreviewCanvas>>().single(world).unwrap(),
            if central { canvas } else { content });
        assert_eq!(world.get::<ChildOf>(panel).unwrap().parent(), frame);
        assert_eq!(world.get::<ChildOf>(frame).unwrap().parent(), sidebar);
        assert!(world.query::<&ChildOf>().query(world).iter_ancestors(title).any(|ancestor| ancestor == frame));
    }
}

#[test]
fn central_media_controls_follow_the_sidebar_file_without_hiding_the_preview() {
    for path in [
        "models/central.glb",
        "models/central.gltf",
        "textures/central.png",
        "textures/central.ktx2",
        "audio/central.wav",
    ] {
        let (mut app, panel, sidebar, center) = fixture();
        app.world_mut().resource_mut::<SceneEditorState>().selected_asset = Some(path.into());
        {
            let mut state = app.world_mut().resource_mut::<AssetPreviewState>();
            state.selected_path = Some(path.into());
            let phase = AssetPreviewPhase::Ready;
            state.content = match preview_file_kind(path) {
                AssetPreviewFileKind::Model => AssetPreviewContent::Model {
                    root: panel, handle: Handle::default(), phase,
                },
                AssetPreviewFileKind::Image => AssetPreviewContent::Image {
                    handle: Handle::default(), phase,
                },
                AssetPreviewFileKind::Audio => AssetPreviewContent::Audio { phase },
                _ => unreachable!("{path}"),
            };
        }
        let frame = app.world_mut().spawn((AssetPreviewSidebarFrame, Node::default(), ChildOf(sidebar))).id();
        app.world_mut().entity_mut(panel).insert(ChildOf(frame));
        let title_button = app.world_mut().spawn((AssetPreviewExpandButton, Node::default(), ChildOf(frame))).id();
        let launch = app.world_mut().spawn((AssetPreviewSidebarLaunch, Node::default(), ChildOf(sidebar))).id();
        app.add_systems(Update, (super::super::presentation::sync_asset_preview_presentation, sync_presentation).chain());
        press(&mut app, AssetPreviewWorkspaceAction::ToggleExpand);
        app.world_mut().resource_mut::<AssetPreviewWorkspace>().restore_view = false;
        app.update();
        let view = app.world().resource::<AssetPreviewNavigation>().view;
        // 活动 GLB 已把属性挂到公共对象面板，隐藏重复的文件预览框。
        let frame_display = if path.ends_with(".glb") { Display::None } else { Display::Flex };
        assert_eq!(app.world().get::<Node>(frame).unwrap().display, frame_display, "{path}");
        assert_eq!(app.world().get::<Node>(title_button).unwrap().display, Display::Flex);
        assert_eq!(app.world().get::<Node>(launch).unwrap().display, Display::None, "{path} 仍显示重复的侧栏操作");
        assert_eq!(app.world().get::<ChildOf>(panel).unwrap().parent(),
            if preview_file_kind(path) == AssetPreviewFileKind::Model { frame } else { center });

        // 另选文件后恢复打开和返回入口，中央仍固定在打开的媒体。
        app.world_mut().resource_mut::<SceneEditorState>().selected_asset = Some("models/other.glb".into());
        app.update();
        assert_eq!(app.world().get::<Node>(frame).unwrap().display, Display::None);
        assert_eq!(app.world().get::<Node>(launch).unwrap().display, Display::Flex);
        assert_eq!(app.world().get::<Node>(panel).unwrap().display, Display::Flex);
        assert_eq!(app.world().get::<ChildOf>(panel).unwrap().parent(),
            if preview_file_kind(path) == AssetPreviewFileKind::Model { frame } else { center });
        assert_eq!(app.world().resource::<AssetPreviewNavigation>().view, view);
        assert_eq!(app.world().resource::<AssetPreviewState>().selected_path.as_deref(), Some(path));

        app.world_mut().resource_mut::<SceneEditorState>().selected_asset = Some(path.into());
        app.update();
        assert_eq!(app.world().get::<Node>(frame).unwrap().display, frame_display, "{path}");
        assert_eq!(app.world().get::<Node>(launch).unwrap().display, Display::None);
    }
}

#[test]
fn asset_center_expand_restore_keeps_panel_view_and_file_selection() {
    let (mut app, panel, sidebar, center) = fixture();
    let view = super::super::types::ImagePreviewView {
        zoom: 2.5,
        pan: Vec2::new(0.2, -0.3),
        ..default()
    };
    app.world_mut()
        .resource_mut::<AssetPreviewNavigation>()
        .image = view;
    press(&mut app, AssetPreviewWorkspaceAction::ToggleExpand);
    assert_eq!(app.world().get::<ChildOf>(panel).unwrap().parent(), center);
    assert_eq!(
        app.world()
            .resource::<PresetWorkspaceState>()
            .active_tab,
        PresetWorkspaceTab::AssetPreview
    );
    assert_eq!(app.world().resource::<AssetPreviewNavigation>().image, view);
    assert_eq!(
        app.world()
            .resource::<AssetPreviewWorkspace>()
            .expanded
            .as_ref()
            .unwrap()
            .image,
        view
    );
    app.world_mut()
        .resource_mut::<SceneEditorState>()
        .selected_asset = Some("textures/other.png".into());
    app.world_mut()
        .resource_mut::<SceneEditorSidebarState>()
        .reveal_scene_properties();
    assert_eq!(
        app.world()
            .resource::<AssetPreviewWorkspace>()
            .expanded
            .as_ref()
            .unwrap()
            .path,
        "textures/preview.png"
    );
    press(&mut app, AssetPreviewWorkspaceAction::RestoreSidebar);
    assert_eq!(app.world().get::<ChildOf>(panel).unwrap().parent(), sidebar);
    assert_eq!(
        app.world()
            .resource::<PresetWorkspaceState>()
            .active_tab,
        PresetWorkspaceTab::Scene
    );
    assert_eq!(
        app.world()
            .resource::<SceneEditorState>()
            .selected_asset
            .as_deref(),
        Some("textures/preview.png")
    );
    assert_eq!(app.world().resource::<AssetPreviewNavigation>().image, view);
    {
        let mut state = app.world_mut().resource_mut::<SceneEditorSidebarState>();
        assert_eq!(
            state.inspector,
            crate::ui::sidebars::EditorInspectorTarget::Asset
        );
        state.right = EditorRightSidebarTab::Tools;
        state.reveal_properties();
        assert_eq!(state.right, EditorRightSidebarTab::Assets);
    }
}

#[test]
fn central_glb_viewport_returns_to_scene_and_keeps_the_model_tab() {
    use crate::standalone::viewport_projection::{central_glb_active, return_from_central_glb};
    use crate::ui::sidebars::{EditorNavigatorTab, EditorSidebarTab, SceneEditorSidebarTabButton,
        SceneEditorSidebarTabText, sync_editor_sidebar_presentation};
    use crate::workbench::WorkbenchHostPageState;

    let (mut app, panel, sidebar, _) = fixture();
    let button = app.world_mut().spawn((UiInteraction::None, BackgroundColor::default(), BorderColor::default(),
        SceneEditorSidebarTabButton(EditorSidebarTab::Navigator(EditorNavigatorTab::SceneTree)))).id();
    let label = app.world_mut().spawn((ChildOf(button), Text::new("场景树"), TextColor::default(),
        SceneEditorSidebarTabText, feathrise_editor_ui::localization::LocalizedText::new("sidebar.scene_tree"))).id();
    let assert_tree_label = |app: &mut App, expected: &str| {
        app.world_mut().run_system_once(sync_editor_sidebar_presentation).unwrap();
        assert_eq!(app.world().get::<Text>(label).unwrap().as_str(), expected);
    };
    let is_central_glb = |world: &World| {
        central_glb_active(
            world.get_resource(),
            world.get_resource(),
            world.get_resource(),
            world.get_resource(),
        )
    };
    press(&mut app, AssetPreviewWorkspaceAction::ToggleExpand);
    assert!(!is_central_glb(app.world()), "中央图片标签没有 3D 画布");
    assert_tree_label(&mut app, "场景树");

    app.world_mut()
        .resource_mut::<SceneEditorState>()
        .selected_asset = Some("gltf/tree.glb".into());
    press(&mut app, AssetPreviewWorkspaceAction::OpenSelected);
    assert!(is_central_glb(app.world()));
    assert_tree_label(&mut app, "GLB树");
    assert_eq!(app.world().get::<ChildOf>(panel).unwrap().parent(), sidebar);
    let model_tab = app
        .world()
        .resource::<AssetPreviewWorkspace>()
        .expanded
        .as_ref()
        .unwrap()
        .id;

    app.insert_resource(WorkbenchHostPageState { active: true, ..default() });
    assert!(!is_central_glb(app.world()), "开始页覆盖中央资产时以宿主页面为准");
    assert_tree_label(&mut app, "场景树");
    app.world_mut().resource_mut::<WorkbenchHostPageState>().active = false;
    return_from_central_glb(app.world_mut());
    app.update();
    assert!(!is_central_glb(app.world()));
    assert_eq!(
        app.world().resource::<PresetWorkspaceState>().active_tab,
        PresetWorkspaceTab::Scene,
    );
    assert_eq!(app.world().get::<ChildOf>(panel).unwrap().parent(), sidebar);
    assert_tree_label(&mut app, "场景树");

    press(&mut app, AssetPreviewWorkspaceAction::ActivateTab(model_tab));
    assert!(is_central_glb(app.world()), "返回地图后仍可打开同一个模型标签");
    assert_tree_label(&mut app, "GLB树");
    assert_eq!(app.world().get::<ChildOf>(panel).unwrap().parent(), sidebar);
    app.insert_resource(EditorLocale::English);
    assert_tree_label(&mut app, "GLB Tree");
}

#[test]
fn asset_center_closed_return_tab_and_hidden_sidebar_fall_back_safely() {
    let (mut app, panel, sidebar, _) = fixture();
    app.world_mut()
        .resource_mut::<PresetWorkspaceState>()
        .active_tab = PresetWorkspaceTab::Vegetation(999);
    press(&mut app, AssetPreviewWorkspaceAction::ToggleExpand);
    app.insert_resource(SceneEditorLayoutState::default());
    app.world_mut()
        .resource_mut::<SceneEditorLayoutState>()
        .inspector_visible = false;
    press(&mut app, AssetPreviewWorkspaceAction::RestoreSidebar);
    assert_eq!(
        app.world()
            .resource::<PresetWorkspaceState>()
            .active_tab,
        PresetWorkspaceTab::Scene
    );
    assert!(
        app.world()
            .resource::<SceneEditorLayoutState>()
            .inspector_visible
    );
    assert_eq!(app.world().get::<ChildOf>(panel).unwrap().parent(), sidebar);
}

#[test]
fn asset_center_inactive_tab_close_does_not_steal_author_page_or_selection() {
    let (mut app, panel, sidebar, _) = fixture();
    press(&mut app, AssetPreviewWorkspaceAction::ToggleExpand);
    app.world_mut()
        .resource_mut::<AssetPreviewWorkspace>()
        .restore_view = false;
    let view = super::super::types::ImagePreviewView {
        zoom: 3.0,
        ..default()
    };
    app.world_mut()
        .resource_mut::<AssetPreviewNavigation>()
        .image = view;
    app.world_mut()
        .resource_mut::<PresetWorkspaceState>()
        .active_tab = PresetWorkspaceTab::Scene;
    app.update();
    assert_eq!(
        app.world()
            .resource::<AssetPreviewWorkspace>()
            .expanded
            .as_ref()
            .unwrap()
            .image,
        view
    );
    assert_eq!(app.world().get::<ChildOf>(panel).unwrap().parent(), sidebar);
    app.world_mut()
        .resource_mut::<SceneEditorState>()
        .selected_asset = Some("config/another.json".into());
    press(&mut app, AssetPreviewWorkspaceAction::RestoreSidebar);
    assert_eq!(
        app.world()
            .resource::<PresetWorkspaceState>()
            .active_tab,
        PresetWorkspaceTab::Scene
    );
    assert_eq!(
        app.world()
            .resource::<SceneEditorState>()
            .selected_asset
            .as_deref(),
        Some("config/another.json")
    );
    assert!(
        app.world()
            .resource::<AssetPreviewWorkspace>()
            .expanded
            .is_none()
    );
}

#[test]
fn asset_center_modal_and_document_selection_cannot_replace_media_tab() {
    let (mut app, _, _, _) = fixture();
    app.world_mut()
        .resource_mut::<SceneEditorState>()
        .new_scene_dialog_open = true;
    press(&mut app, AssetPreviewWorkspaceAction::ToggleExpand);
    assert!(
        app.world()
            .resource::<AssetPreviewWorkspace>()
            .expanded
            .is_none()
    );
    app.world_mut()
        .resource_mut::<SceneEditorState>()
        .new_scene_dialog_open = false;
    app.world_mut()
        .resource_mut::<SceneEditorState>()
        .selected_asset = Some("config/test.json".into());
    press(&mut app, AssetPreviewWorkspaceAction::OpenSelected);
    assert!(
        app.world()
            .resource::<AssetPreviewWorkspace>()
            .expanded
            .is_none()
    );
    app.world_mut()
        .resource_mut::<SceneEditorState>()
        .selected_asset = Some("gltf/tree.glb".into());
    press(&mut app, AssetPreviewWorkspaceAction::OpenSelected);
    assert_eq!(
        app.world()
            .resource::<AssetPreviewWorkspace>()
            .expanded
            .as_ref()
            .unwrap()
            .path,
        "gltf/tree.glb"
    );
    assert!(!app.world().resource::<AssetPreviewWorkspace>().expanded.as_ref().unwrap().framed);
}

#[test]
fn asset_center_reopening_same_sidebar_file_uses_latest_view() {
    let (mut app, _, _, _) = fixture();
    press(&mut app, AssetPreviewWorkspaceAction::ToggleExpand);
    app.world_mut()
        .resource_mut::<PresetWorkspaceState>()
        .active_tab = PresetWorkspaceTab::Scene;
    app.update();
    let view = super::super::types::ImagePreviewView {
        zoom: 4.0,
        ..default()
    };
    app.world_mut()
        .resource_mut::<AssetPreviewNavigation>()
        .image = view;
    press(&mut app, AssetPreviewWorkspaceAction::ToggleExpand);
    assert_eq!(
        app.world()
            .resource::<AssetPreviewWorkspace>()
            .expanded
            .as_ref()
            .unwrap()
            .image,
        view
    );
}

#[test]
fn glb_scene_roundtrip_keeps_the_idle_root_until_the_tab_closes() {
    use super::super::loading::sync_asset_preview_selection;

    let (mut app, _, _, _) = fixture();
    let path = "scenes/2/models/cube.glb";
    app.world_mut().resource_mut::<SceneEditorState>().selected_asset = Some(path.into());
    press(&mut app, AssetPreviewWorkspaceAction::OpenSelected);
    let tab = app.world().resource::<AssetPreviewWorkspace>().expanded.as_ref().unwrap().id;
    let root = app.world_mut().spawn((AssetPreviewModelRoot, Visibility::Inherited)).id();
    app.insert_resource(AssetPreviewState {
        selected_path: Some(path.into()), selected_tab: Some(tab), render_visible: true,
        content: AssetPreviewContent::Model { root, handle: default(), phase: AssetPreviewPhase::Ready },
        model: Some(AssetPreviewModelSession::new(1, default())), ..default()
    });
    app.world_mut().run_system_once(restore_navigation).unwrap();
    app.world_mut().resource_mut::<SceneEditorState>().selected_asset = None;
    for return_to_file in [true, false] {
        app.world_mut().resource_mut::<PresetWorkspaceState>().active_tab = PresetWorkspaceTab::Scene;
        app.update();
        app.world_mut().run_system_once(sync_asset_preview_selection).unwrap();
        let preview = app.world().resource::<AssetPreviewState>();
        assert!(!preview.model_document_visible() && preview.sidebar_model_tools_hidden);
        assert_eq!(preview.scene_root(), Some(root));
        if return_to_file {
            press(&mut app, AssetPreviewWorkspaceAction::ActivateTab(tab));
            app.world_mut().run_system_once(restore_navigation).unwrap();
            app.world_mut().run_system_once(sync_asset_preview_selection).unwrap();
            assert_eq!(app.world().resource::<AssetPreviewState>().scene_root(), Some(root));
        }
    }
    press(&mut app, AssetPreviewWorkspaceAction::CloseTab(tab));
    app.world_mut().run_system_once(sync_asset_preview_selection).unwrap();
    assert!(app.world().resource::<AssetPreviewState>().scene_root().is_none());
    assert_eq!(app.world().get::<Visibility>(root), Some(&Visibility::Hidden));
    assert!(app.world().get::<AssetPreviewRetiredRoot>(root).is_some());
}

#[test]
fn glb_tabs_restore_independent_shading_on_the_shared_canvas() {
    use feathrise_editor_core::viewport::{ShadingMode, ViewportShading};
    let (mut app, panel, _, _) = fixture();
    let open = |app: &mut App, path: &str| {
        app.world_mut().resource_mut::<SceneEditorState>().selected_asset = Some(path.into());
        press(app, AssetPreviewWorkspaceAction::OpenSelected);
        let id = app.world().resource::<AssetPreviewWorkspace>().expanded.as_ref().unwrap().id;
        {
            let mut state = app.world_mut().resource_mut::<AssetPreviewState>();
            state.selected_path = Some(path.into());
            state.selected_tab = Some(id);
            state.content = AssetPreviewContent::Model { root: panel, handle: default(), phase: AssetPreviewPhase::Ready };
        }
        app.world_mut().run_system_once(restore_navigation).unwrap();
        assert!(!app.world().resource::<AssetPreviewWorkspace>().restore_view);
        app.world().resource::<AssetPreviewNavigation>().view.shading
    };
    let first = ViewportShading { mode: ShadingMode::Wireframe, xray: false, ..default() };
    let second = ViewportShading { mode: ShadingMode::Solid, normals: true, background: false, ..default() };
    assert_eq!(open(&mut app, "a.glb"), ViewportShading::default());
    app.world_mut().resource_mut::<AssetPreviewNavigation>().view.shading = first;
    assert_eq!(open(&mut app, "b.glb"), ViewportShading::default());
    app.world_mut().resource_mut::<AssetPreviewNavigation>().view.shading = second;
    app.world_mut().resource_mut::<AssetPreviewNavigation>().reset_for_model_target();
    assert_eq!(open(&mut app, "a.glb"), first);
    assert_eq!(open(&mut app, "b.glb"), second);
    assert_eq!(app.world().resource::<SceneEditorState>().shading, ViewportShading::default());
}

#[test]
fn glb_tab_waits_for_the_scene_to_return_the_same_file() {
    let (mut app, panel, _, _) = fixture();
    let path = "models/123.glb";
    app.world_mut().resource_mut::<SceneEditorState>().selected_asset = Some(path.into());
    {
        let mut state = app.world_mut().resource_mut::<AssetPreviewState>();
        state.selected_path = Some(path.into());
        state.content = AssetPreviewContent::Model { root: panel, handle: default(), phase: AssetPreviewPhase::Ready };
        state.model = Some(AssetPreviewModelSession::new(1, default()));
    }
    press(&mut app, AssetPreviewWorkspaceAction::OpenSelected);
    let tab = app.world().resource::<AssetPreviewWorkspace>().expanded.as_ref().unwrap().id;
    app.world_mut().resource_mut::<AssetPreviewState>().selected_tab = Some(tab);
    app.world_mut().run_system_once(restore_navigation).unwrap();
    let view = {
        let mut nav = app.world_mut().resource_mut::<AssetPreviewNavigation>();
        nav.framed = true;
        nav.view.center = Vec3::new(4., 1.5, 8.);
        nav.view.extent = 3.4;
        nav.view.yaw = 0.15;
        nav.view.pitch = 0.5;
        nav.view.orthographic = true;
        nav.view
    };
    crate::standalone::viewport_projection::return_from_central_glb(app.world_mut());
    app.update();
    // 场景原位工具已经接管同路径模型，路径相同也不能提前恢复或覆盖文档相机。
    app.world_mut().resource_mut::<AssetPreviewState>().selected_tab = Some(tab + 1);
    app.world_mut().resource_mut::<AssetPreviewNavigation>().reset_for_model_target();
    press(&mut app, AssetPreviewWorkspaceAction::ActivateTab(tab));
    app.world_mut().run_system_once(restore_navigation).unwrap();
    assert!(app.world().resource::<AssetPreviewWorkspace>().restore_view);
    assert!(!app.world().resource::<AssetPreviewNavigation>().framed);
    app.world_mut().resource_mut::<AssetPreviewState>().selected_tab = Some(tab);
    app.world_mut().run_system_once(restore_navigation).unwrap();
    let nav = app.world().resource::<AssetPreviewNavigation>();
    assert!(nav.framed);
    assert_eq!(nav.view, view);
}

#[test]
fn embedded_primitive_leaves_the_same_file_tab_view_independent() {
    let (mut app, panel, _, _) = fixture();
    let path = "models/shared.glb";
    let id = AssetPreviewPrimitiveId { mesh: 0, primitive: 0 };
    app.world_mut().resource_mut::<SceneEditorState>().selected_asset = Some(path.into());
    {
        let mut state = app.world_mut().resource_mut::<AssetPreviewState>();
        state.selected_path = Some(path.into());
        state.embedded_primitive = Some(id);
        let mut model = AssetPreviewModelSession::new(1, Handle::default());
        model.target = AssetPreviewModelTarget::Primitive(id);
        state.model = Some(model);
        state.content = AssetPreviewContent::Model {
            root: panel, handle: Handle::default(), phase: AssetPreviewPhase::Ready,
        };
    }

    press(&mut app, AssetPreviewWorkspaceAction::OpenSelected);
    let media = app.world().resource::<AssetPreviewWorkspace>();
    assert_eq!(media.expanded.as_ref().unwrap().target, AssetPreviewModelTarget::Scene0);

    // 同路径的草本图元仍在画布上时，文件标签必须等待正式加载移交，不能提前恢复视角。
    app.world_mut().run_system_once(restore_navigation).unwrap();
    assert!(app.world().resource::<AssetPreviewWorkspace>().restore_view);
    {
        let mut state = app.world_mut().resource_mut::<AssetPreviewState>();
        state.embedded_primitive = None;
        state.model.as_mut().unwrap().target = AssetPreviewModelTarget::Scene0;
    }
    app.world_mut().run_system_once(restore_navigation).unwrap();
    assert!(!app.world().resource::<AssetPreviewWorkspace>().restore_view);
}
#[test] // 用图元索引直接恢复。热更新移除原图元时，回退到完整场景并重新取景。
fn asset_center_missing_primitive_falls_back_to_scene() {
    let (mut app, panel, _, _) = fixture();
    let path = "models/changed.glb";
    app.world_mut().resource_mut::<SceneEditorState>().selected_asset = Some(path.into());
    app.world_mut().resource_mut::<AssetPreviewState>().selected_path = Some(path.into());
    press(&mut app, AssetPreviewWorkspaceAction::ToggleExpand);
    let missing = AssetPreviewPrimitiveId {
        mesh: 999,
        primitive: 0,
    };
    {
        let mut media = app.world_mut().resource_mut::<AssetPreviewWorkspace>();
        let entry = media.expanded.as_mut().unwrap();
        entry.target = AssetPreviewModelTarget::Primitive(missing);
        entry.view.extent = 5.0;
        entry.framed = true;
        media.restore_view = true;
    }
    let mut model = AssetPreviewModelSession::new(1, Handle::default());
    model.catalog.phase = AssetPreviewCatalogPhase::Ready;
    model.catalog.choices = (0..130)
        .map(|mesh| AssetPreviewPrimitiveChoice {
            id: AssetPreviewPrimitiveId { mesh, primitive: 0 },
            material: None,
            requires_skinning: false,
        })
        .collect();
    {
        let mut state = app.world_mut().resource_mut::<AssetPreviewState>();
        state.model = Some(model);
        state.content = AssetPreviewContent::Model {
            root: panel,
            handle: Handle::default(),
            phase: AssetPreviewPhase::Ready,
        };
    }
    app.world_mut().run_system_once(restore_navigation).unwrap();
    assert_eq!(app.world().resource::<AssetPreviewState>().status, "所选图元已从当前源文件移除");
    assert!(app.world().resource::<AssetPreviewWorkspace>().restore_view);
    assert_eq!(
        app.world()
            .resource::<AssetPreviewWorkspace>()
            .expanded
            .as_ref()
            .unwrap()
            .target,
        AssetPreviewModelTarget::Scene0
    );
    app.world_mut().run_system_once(restore_navigation).unwrap();
    assert!(!app.world().resource::<AssetPreviewWorkspace>().restore_view);
    assert!(!app.world().resource::<AssetPreviewNavigation>().framed); // 失效目标由公共视口重新取景。
}

#[test] // 源文件失败仍保留精确诊断，只把唯一文字回显移到底栏，不保留空白卡。
fn asset_center_load_failure_keeps_bottom_diagnostic_while_restore_is_pending() {
    let (mut app, _, _, _) = fixture();
    press(&mut app, AssetPreviewWorkspaceAction::ToggleExpand);
    let error = "图片加载失败：文件不存在";
    {
        let mut state = app.world_mut().resource_mut::<AssetPreviewState>();
        state.content = AssetPreviewContent::Image {
            handle: Handle::default(),
            phase: AssetPreviewPhase::Failed,
        };
        state.status = error.into();
    }
    let placeholder = app
        .world_mut()
        .spawn((AssetPreviewPlaceholder, Node::default(), Text::new("")))
        .id();
    let status = app
        .world_mut()
        .spawn((
            AssetPreviewStatusText,
            crate::ui::status_bar::PanelStatusText("资源预览"),
            Text::new(""),
            Node {
                display: Display::None,
                ..default()
            },
        ))
        .id();
    let canvas = app
        .world_mut()
        .spawn((AssetPreviewCanvas, crate::viewport::components::MediaSurface, Node::default()))
        .id();
    app.world_mut()
        .run_system_once(super::super::presentation::sync_asset_preview_presentation)
        .unwrap();
    assert_eq!(app.world().get::<Text>(status).unwrap().as_str(), error);
    assert_eq!(
        app.world().get::<Node>(placeholder).unwrap().display,
        Display::None
    );
    assert_eq!(
        app.world().get::<Node>(canvas).unwrap().display,
        Display::None
    );
    assert!(
        app.world()
            .get::<crate::ui::status_bar::PanelStatusText>(status)
            .is_some()
    );
    assert!(app.world().resource::<AssetPreviewWorkspace>().restore_view);
}

#[test]
fn asset_center_can_select_a_real_primitive_after_scene0_fails() {
    use super::super::{interaction, loading, model, subasset_presentation, subassets};
    use bevy::{
        asset::io::{
            AssetSourceBuilder, AssetSourceId,
            memory::{Dir, MemoryAssetReader},
        },
        gltf::GltfPlugin,
        world_serialization::WorldSerializationPlugin,
    };
    use gltf::binary::{Glb, Header};
    use std::{
        path::Path,
        time::{Duration, Instant},
    };

    let path = "isolated-primitive.glb";
    let mut source: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../../tests/fixtures/asset_reference/reference.gltf"
    ))
    .unwrap();
    // 第零场景合法但没有网格；真实静态图元仍可从文件目录加载。
    let nodes = source["nodes"].as_array_mut().unwrap();
    let empty = nodes.len();
    nodes.push(serde_json::json!({"name": "Empty"}));
    source["scenes"]
        .as_array_mut()
        .unwrap()
        .insert(0, serde_json::json!({"nodes": [empty]}));
    let bytes = Glb {
        header: Header {
            magic: *b"glTF",
            version: 2,
            length: 0,
        },
        json: serde_json::to_vec(&source).unwrap().into(),
        bin: None,
    }
    .to_vec()
    .unwrap();
    let assets = Dir::default();
    assets.insert_asset(Path::new(path), bytes);

    let mut app = App::new();
    app.insert_resource(feathrise_editor_asset_preview::START_PREVIEW);
    app.register_asset_source(
        AssetSourceId::Default,
        AssetSourceBuilder::new(move || {
            Box::new(MemoryAssetReader {
                root: assets.clone(),
            })
        }),
    )
    .add_plugins((
        MinimalPlugins,
        AssetPlugin::default(),
        WorldSerializationPlugin,
        GltfPlugin::default(),
    ))
    .init_asset::<Mesh>()
    .init_asset::<Image>()
    .init_asset::<StandardMaterial>()
    .init_asset::<bevy::mesh::skinning::SkinnedMeshInverseBindposes>()
    .insert_resource(SceneEditorState {
        open: true,
        selected_asset: Some(path.into()),
        ..default()
    })
    .init_resource::<SceneEditorSidebarState>()
    .init_resource::<SceneEditorNumericScrubMouseGuard>()
    .init_resource::<PresetWorkspaceState>()
    .init_resource::<AssetPreviewWorkspace>()
    .init_resource::<AssetPreviewFocus>()
    .init_resource::<AssetPreviewNavigation>()
    .init_resource::<AssetPreviewState>()
    .init_resource::<crate::game_authoring::ExternalAssetPreviewRequest>()
    .add_systems(
        Update,
        (
            actions,
            interaction::handle_asset_preview_actions,
            sync_activity,
            restore_navigation,
            loading::sync_asset_preview_selection,
            subassets::advance_model_catalog,
            loading::poll_asset_preview_loading,
            subasset_presentation::sync_asset_preview_subassets,
        )
            .chain(),
    )
    .add_systems(PostUpdate, model::advance_asset_preview_bounds)
    .add_observer(model::observe_asset_preview_world_ready);
    app.world_mut()
        .resource_mut::<SceneEditorSidebarState>()
        .right = EditorRightSidebarTab::Assets;
    let row = app
        .world_mut()
        .spawn((
            AssetPreviewSubAssetPanel,
            Node {
                display: Display::None,
                ..default()
            },
        ))
        .id();
    app.finish();
    app.cleanup();
    press(&mut app, AssetPreviewWorkspaceAction::OpenSelected);

    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let state = app.world().resource::<AssetPreviewState>();
        if let Some(model) = &state.model
            && model.catalog.phase == AssetPreviewCatalogPhase::Ready
            && matches!(
                state.content,
                AssetPreviewContent::Model {
                    phase: AssetPreviewPhase::Failed,
                    ..
                }
            )
        {
            assert!(
                state.status.contains("没有找到可显示的Mesh"),
                "{}",
                state.status
            );
            break;
        }
        assert!(
            Instant::now() < deadline,
            "预览与目录未完成：{}",
            state.status
        );
        std::thread::sleep(Duration::from_millis(1));
        app.update();
    }
    assert!(app.world().resource::<AssetPreviewWorkspace>().restore_view);
    interaction::inspect_primitive(app.world_mut(), path, AssetPreviewPrimitiveId { mesh: 0, primitive: 0 });
    app.update();
    assert_eq!(app.world().get::<Node>(row).unwrap().display, Display::Flex);
    let kept_diagnostic = app
        .world()
        .resource::<AssetPreviewState>()
        .status
        .contains("没有找到可显示的Mesh");
    app.world_mut().entity_mut(row).insert((
        AssetPreviewAction::PreviewSelected,
        feathrise_editor_ui::EditorButtonClick::triggered(),
    ));
    app.update();

    let world = app.world();
    let model = world
        .resource::<AssetPreviewState>()
        .model
        .as_ref()
        .unwrap();
    assert_eq!(
        (kept_diagnostic, model.target),
        (
            true,
            AssetPreviewModelTarget::Primitive(AssetPreviewPrimitiveId {
                mesh: 0,
                primitive: 0
            })
        ),
    );
    let request = model.primitive_load.as_ref().unwrap();
    assert_eq!(request.choice.material, Some(0));
    assert!(!world.resource::<AssetPreviewWorkspace>().restore_view);
    assert!(!world.resource::<SceneEditorState>().dirty);
}

#[test] // 尺寸来自已采用Image，复制回执不覆盖属性；选择换代也不能借用旧文件尺寸。
fn asset_image_metadata_keeps_real_dimensions_and_rejects_another_selected_file() {
    let (mut app, _, _, _) = fixture();
    let mut image = Image::default();
    image.resize(bevy::render::render_resource::Extent3d {
        width: 64,
        height: 32,
        depth_or_array_layers: 1,
    });
    let mut images = Assets::<Image>::default();
    let handle = images.add(image);
    app.insert_resource(images);
    {
        let mut state = app.world_mut().resource_mut::<AssetPreviewState>();
        state.content = AssetPreviewContent::Image {
            handle,
            phase: AssetPreviewPhase::Ready,
        };
        state.status = "已复制引用".into();
    }
    let metadata = app
        .world_mut()
        .spawn((AssetPreviewMetadataText, Text::new(""), Node::default()))
        .id();
    app.world_mut()
        .run_system_once(super::super::presentation::sync_asset_preview_presentation)
        .unwrap();
    assert!(
        app.world()
            .get::<Text>(metadata)
            .unwrap()
            .contains("64 × 32 px")
    );
    assert_eq!(
        app.world().resource::<AssetPreviewState>().status,
        "已复制引用"
    );
    app.world_mut()
        .resource_mut::<SceneEditorState>()
        .selected_asset = Some("other.png".into());
    app.world_mut()
        .run_system_once(super::super::presentation::sync_asset_preview_presentation)
        .unwrap();
    assert!(app.world().get::<Text>(metadata).unwrap().is_empty());
    assert_eq!(
        app.world().get::<Node>(metadata).unwrap().display,
        Display::None
    );
}

#[test]
fn asset_multiple_media_tabs_keep_views_and_close_only_the_requested_file() {
    let (mut app, _, _, _) = fixture();
    press(&mut app, AssetPreviewWorkspaceAction::ToggleExpand);
    let first = app
        .world()
        .resource::<AssetPreviewWorkspace>()
        .expanded
        .as_ref()
        .unwrap()
        .id;
    app.world_mut()
        .resource_mut::<AssetPreviewWorkspace>()
        .restore_view = false;
    let first_snap = feathrise_editor_core::EditorSnapSettings {
        enabled: true,
        show_grid: true,
        mode: feathrise_editor_core::EditorSnapMode::Relative,
        translation_meters: 0.025,
        ..default()
    };
    app.insert_resource(feathrise_editor_core::EditorSettings { editor_snapping: first_snap, ..default() });
    app.world_mut().resource_mut::<AssetPreviewNavigation>().image.zoom = 2.5;
    app.world_mut()
        .resource_mut::<SceneEditorState>()
        .selected_asset = Some("textures/second.png".into());
    press(&mut app, AssetPreviewWorkspaceAction::OpenSelected);
    let second = app
        .world()
        .resource::<AssetPreviewWorkspace>()
        .expanded
        .as_ref()
        .unwrap()
        .id;
    assert_eq!(app.world().resource::<feathrise_editor_core::EditorSettings>().editor_snapping, first_snap);
    app.world_mut().resource_mut::<feathrise_editor_core::EditorSettings>().editor_snapping.translation_meters = 1.1;
    assert_eq!(
        app.world().resource::<AssetPreviewWorkspace>().parked[0]
            .image
            .zoom,
        2.5
    );
    app.world_mut()
        .resource_mut::<AssetPreviewState>()
        .selected_path = Some("textures/second.png".into());
    app.world_mut()
        .resource_mut::<AssetPreviewWorkspace>()
        .restore_view = false;
    app.world_mut()
        .resource_mut::<AssetPreviewNavigation>()
        .image
        .zoom = 4.0;
    app.world_mut()
        .resource_mut::<PresetWorkspaceState>()
        .active_tab = PresetWorkspaceTab::Document;
    app.world_mut().run_system_once(sync_activity).unwrap();
    press(&mut app, AssetPreviewWorkspaceAction::ActivateTab(first));
    {
        let media = app.world().resource::<AssetPreviewWorkspace>();
        assert_eq!(media.tabs().count(), 2);
        assert_eq!(media.expanded.as_ref().unwrap().id, first);
        assert_eq!(media.expanded.as_ref().unwrap().image.zoom, 2.5);
        assert_eq!(
            media.expanded.as_ref().unwrap().return_tab,
            PresetWorkspaceTab::Document,
            "从文档页激活旧媒体标签应返回本次来源，不能沿用首次打开时的来源"
        );
        assert_eq!(media.parked[0].image.zoom, 4.0);
    }
    app.world_mut()
        .resource_mut::<AssetPreviewState>()
        .selected_path = Some("textures/preview.png".into());
    app.world_mut().run_system_once(restore_navigation).unwrap();
    assert_eq!(app.world().resource::<feathrise_editor_core::EditorSettings>().editor_snapping.translation_meters, 1.1);
    assert_eq!(
        app.world().resource::<AssetPreviewNavigation>().image.zoom,
        2.5
    );
    press(&mut app, AssetPreviewWorkspaceAction::CloseTab(second));
    assert_eq!(
        app.world()
            .resource::<AssetPreviewWorkspace>()
            .tabs()
            .count(),
        1
    );
    assert_eq!(
        app.world()
            .resource::<AssetPreviewWorkspace>()
            .expanded
            .as_ref()
            .unwrap()
            .id,
        first
    );
    assert_eq!(
        app.world().resource::<AssetPreviewNavigation>().image.zoom,
        2.5
    );
    app.world_mut()
        .resource_mut::<SceneEditorState>()
        .selected_asset = Some("textures/third.png".into());
    press(&mut app, AssetPreviewWorkspaceAction::OpenSelected);
    let third = app
        .world()
        .resource::<AssetPreviewWorkspace>()
        .expanded
        .as_ref()
        .unwrap()
        .id;
    press(&mut app, AssetPreviewWorkspaceAction::CloseTab(third));
    assert_eq!(
        app.world()
            .resource::<AssetPreviewWorkspace>()
            .expanded
            .as_ref()
            .unwrap()
            .id,
        first
    );
    assert!(app.world().resource::<AssetPreviewWorkspace>().restore_view);
}

#[test]
fn asset_multiple_media_tabs_have_a_fixed_metadata_budget_and_reuse_at_capacity() {
    let (mut app, _, _, _) = fixture();
    let mut media = app
        .world_mut()
        .remove_resource::<AssetPreviewWorkspace>()
        .unwrap();
    let mut workspace = PresetWorkspaceState::default();
    let state = AssetPreviewState::default();
    let navigation = AssetPreviewNavigation::default();
    for index in 0..MAX_MEDIA_TABS {
        expand(
            &mut media,
            &mut workspace,
            &format!("image-{index}.png"),
            &state,
            &navigation,
        )
        .unwrap();
    }
    assert_eq!(media.tabs().count(), MAX_MEDIA_TABS);
    assert!(
        expand(
            &mut media,
            &mut workspace,
            "overflow.png",
            &state,
            &navigation
        )
        .is_err()
    );
    expand(
        &mut media,
        &mut workspace,
        "image-0.png",
        &state,
        &navigation,
    )
    .unwrap();
    assert_eq!(media.tabs().count(), MAX_MEDIA_TABS);
    assert_eq!(media.expanded.as_ref().unwrap().path, "image-0.png");
}

#[test]
fn asset_audio_media_tabs_preserve_independent_positions_and_use_the_existing_panel() {
    let (mut app, panel, _, center) = fixture();
    assert!(media_path("audio/剑声.OGG"));
    assert!(media_path("audio/music.mp3"));
    assert!(!media_path("config/music.json"));
    app.world_mut()
        .resource_mut::<SceneEditorState>()
        .selected_asset = Some("audio/剑声.OGG".into());
    press(&mut app, AssetPreviewWorkspaceAction::OpenSelected);
    let first = app
        .world()
        .resource::<AssetPreviewWorkspace>()
        .expanded
        .as_ref()
        .unwrap()
        .id;
    assert_eq!(
        app.world()
            .resource::<AssetPreviewWorkspace>()
            .expanded
            .as_ref()
            .unwrap()
            .audio_position,
        0.0
    );
    app.world_mut()
        .resource_mut::<AssetPreviewWorkspace>()
        .expanded
        .as_mut()
        .unwrap()
        .audio_position = 12.25;
    app.world_mut()
        .resource_mut::<SceneEditorState>()
        .selected_asset = Some("audio/music.mp3".into());
    press(&mut app, AssetPreviewWorkspaceAction::OpenSelected);
    let second = app
        .world()
        .resource::<AssetPreviewWorkspace>()
        .expanded
        .as_ref()
        .unwrap()
        .id;
    assert_eq!(
        app.world()
            .resource::<AssetPreviewWorkspace>()
            .expanded
            .as_ref()
            .unwrap()
            .audio_position,
        0.0
    );
    app.world_mut()
        .resource_mut::<AssetPreviewWorkspace>()
        .expanded
        .as_mut()
        .unwrap()
        .audio_position = 3.5;
    press(&mut app, AssetPreviewWorkspaceAction::ActivateTab(first));
    let media = app.world().resource::<AssetPreviewWorkspace>();
    assert_eq!(media.expanded.as_ref().unwrap().audio_position, 12.25);
    assert_eq!(
        media
            .parked
            .iter()
            .find(|tab| tab.id == second)
            .unwrap()
            .audio_position,
        3.5
    );
    assert_eq!(app.world().get::<ChildOf>(panel).unwrap().parent(), center);
    let world = app.world_mut();
    assert_eq!(
        world
            .query_filtered::<Entity, With<AssetPreviewPanel>>()
            .iter(world)
            .count(),
        1
    );
    assert_eq!(
        world
            .query_filtered::<Entity, With<AssetPreviewCamera>>()
            .iter(world)
            .count(),
        0
    );
}

#[test]
fn asset_audio_restore_waits_for_complete_state_then_exposes_ready_or_failed_player() {
    let (mut app, _, _, _) = fixture();
    app.world_mut()
        .resource_mut::<SceneEditorState>()
        .selected_asset = Some("audio/剑声.wav".into());
    press(&mut app, AssetPreviewWorkspaceAction::OpenSelected);
    {
        let mut state = app.world_mut().resource_mut::<AssetPreviewState>();
        state.selected_path = Some("audio/剑声.wav".into());
        state.content = AssetPreviewContent::Audio {
            phase: AssetPreviewPhase::Loading,
        };
    }
    app.world_mut().run_system_once(restore_navigation).unwrap();
    assert!(app.world().resource::<AssetPreviewWorkspace>().restore_view);
    for phase in [AssetPreviewPhase::Ready, AssetPreviewPhase::Failed] {
        app.world_mut()
            .resource_mut::<AssetPreviewWorkspace>()
            .restore_view = true;
        app.world_mut().resource_mut::<AssetPreviewState>().content =
            AssetPreviewContent::Audio { phase };
        app.world_mut().run_system_once(restore_navigation).unwrap();
        assert!(!app.world().resource::<AssetPreviewWorkspace>().restore_view);
        assert_eq!(
            super::super::presentation::phase_label(
                app.world().resource::<AssetPreviewState>(),
                phase == AssetPreviewPhase::Failed
            ),
            if phase == AssetPreviewPhase::Failed {
                "加载失败"
            } else {
                "已就绪"
            }
        );
    }
}

#[test]
fn asset_audio_hides_image_model_controls_and_generic_placeholder() {
    let (mut app, _, _, _) = fixture();
    app.world_mut().resource_mut::<AssetPreviewState>().content = AssetPreviewContent::Audio {
        phase: AssetPreviewPhase::Ready,
    };
    let placeholder = app
        .world_mut()
        .spawn((
            AssetPreviewPlaceholder,
            Node::default(),
            Text::new("旧模型"),
            TextColor::default(),
        ))
        .id();
    let controls = app
        .world_mut()
        .spawn((AssetPreviewControls, Node::default()))
        .id();
    let hint = app
        .world_mut()
        .spawn((
            AssetPreviewNavigationHint,
            Node::default(),
            Text::new("旧模型操作"),
        ))
        .id();
    app.world_mut()
        .run_system_once(super::super::presentation::sync_asset_preview_presentation)
        .unwrap();
    app.world_mut()
        .run_system_once(super::super::presentation::sync_asset_preview_controls)
        .unwrap();
    for entity in [placeholder, controls, hint] {
        assert_eq!(
            app.world().get::<Node>(entity).unwrap().display,
            Display::None
        );
    }
    assert!(app.world().get::<Text>(hint).unwrap().0.is_empty());
}

// 直接驱动生产系统，隔离帧循环、GPU 和异步加载，观察空闲、光标变化与激活切换。
#[test]
fn media_tabs_keep_entities_and_bindings_across_motion_switch_and_rename() {
    use bevy::ecs::system::{IntoSystem, System};
    use crate::{resources::SceneCursorHit, ui::external_files::ExternalFileTab};
    use feathrise_editor_animation_model::request::GlbContentDropTarget;
    use feathrise_editor_ui::workspace_tabs::WorkspaceTabButton;
    let (mut app, ..) = fixture();
    app.init_asset::<Font>().init_resource::<SceneCursorHit>();
    let world = app.world_mut();
    let host = world.spawn((Node::default(), SceneEditorPresetTabScroll, ScrollPosition(Vec2::new(31., 0.)))).id();
    let mut system = IntoSystem::into_system(sync_presentation);
    system.initialize(world);
    let mut media = AssetPreviewWorkspace::default();
    let mut workspace = PresetWorkspaceState::default();
    for index in 0..8 {
        expand(&mut media, &mut workspace, &format!("models/{index}.glb"),
            world.resource::<AssetPreviewState>(), world.resource::<AssetPreviewNavigation>()).unwrap();
    }
    media.central_active = true;
    world.insert_resource(media);
    system.run((), world).unwrap();
    let mut buttons = world.query_filtered::<Entity, With<WorkspaceTabButton>>();
    let initial: Vec<_> = buttons.iter(world).collect();
    assert_eq!(initial.len(), 16);
    let root = world.query_filtered::<Entity, With<AssetPreviewTabRoot>>().single(world).unwrap();
    let order = world.get::<Children>(root).unwrap().to_vec();
    assert_eq!(order.len(), 8);
    for stage in ["idle", "cursor", "switch"] {
        let mut elapsed = std::time::Duration::ZERO;
        for frame in 0..512 {
            if stage == "cursor" {
                world.resource_mut::<SceneCursorHit>().cursor_world = Some(Vec3::X * frame as f32);
            } else if stage == "switch" {
                let mut media = world.resource_mut::<AssetPreviewWorkspace>();
                let old = media.parked.pop().unwrap();
                let parked = media.expanded.replace(old).unwrap();
                media.parked.push(parked);
            }
            let start = std::time::Instant::now();
            system.run((), world).unwrap();
            elapsed += start.elapsed();
        }
        eprintln!("media tabs {stage}: {:?}/frame", elapsed / 512);
        assert_eq!(buttons.iter(world).collect::<Vec<_>>(), initial);
        assert_eq!(world.get::<Children>(root).unwrap().to_vec(), order);
    }
    world.resource_mut::<AssetPreviewWorkspace>().expanded.as_mut().unwrap().path = "models/改名.glb".into();
    system.run((), world).unwrap();
    let mut actions = world.query::<(Entity, &AssetPreviewWorkspaceAction, &ExternalFileTab, Option<&GlbContentDropTarget>)>();
    for (entity, action, target, drop) in actions.iter(world) {
        if matches!(action, AssetPreviewWorkspaceAction::ActivateTab(8) | AssetPreviewWorkspaceAction::CloseTab(8)) {
            assert!(initial.contains(&entity));
            assert_eq!(target.0, "models/改名.glb");
            if let AssetPreviewWorkspaceAction::ActivateTab(_) = action {
                assert_eq!(drop.unwrap().0, target.0);
                assert_eq!(drop.unwrap().1, 8);
                let label = world.get::<Children>(entity).unwrap()[0];
                assert_eq!(world.get::<Text>(label).unwrap().as_str(), "改名.glb");
            }
        }
    }
    assert_eq!(world.get::<ScrollPosition>(host).unwrap().0.x, 31.);
    world.resource_mut::<AssetPreviewWorkspace>().parked.remove(0);
    system.run((), world).unwrap();
    assert_eq!(buttons.iter(world).count(), 14);
    assert_eq!(world.get::<Children>(root).unwrap().to_vec(), order[1..]);
}
