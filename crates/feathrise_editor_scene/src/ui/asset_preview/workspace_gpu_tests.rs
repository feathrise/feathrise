//! 用真实PNG、KTX2、GLTF与GLB验证中央预览和GPU回读。

use feathrise_editor_core::PresetWorkspaceState;
use feathrise_editor_ui::UiInteraction;
use super::{components::*, resources::*, types::*, workspace};
use crate::resources::*;
use crate::ui::{sidebars::*, vegetation_preset_editor::*};
use bevy::{
    asset::AssetPlugin,
    ecs::system::RunSystemOnce,
    prelude::*,
    render::{
        gpu_readback::{Readback, ReadbackComplete},
        render_resource::{TextureFormat, TextureUsages},
    },
    window::{ExitCondition, WindowPlugin},
    winit::WinitPlugin,
};
use gltf::binary::{Glb, Header};

const MODEL_GLTF: &str = "预览模型.gltf";
const EMPTY_SCENE_GLB: &str = "空场景静态图元.glb";

/// 图片、模型和音频使用同一个预览面板、媒体工作区和相机，离屏测试也共用完整装配。
pub(super) fn media_gpu_app(root: &std::path::Path, selected: &str) -> App {
    let target_font = root.join(crate::ui::scene::FONT_PATH);
    std::fs::create_dir_all(target_font.parent().unwrap()).unwrap();
    std::fs::write(target_font, feathrise_runtime::app::default_font::DEFAULT_FONT_BYTES).unwrap();
    let mut app = App::new();
    app.add_plugins(
        crate::authoring_default_plugins()
            .set(WindowPlugin {
                primary_window: None,
                exit_condition: ExitCondition::DontExit,
                ..default()
            })
            .set(AssetPlugin {
                file_path: root.to_string_lossy().into(),
                watch_for_changes_override: Some(false),
                ..default()
            })
            .disable::<WinitPlugin>()
            .disable::<bevy::log::LogPlugin>(),
    )
    .init_resource::<feathrise_editor_core::EditorSettings>()
    .init_resource::<feathrise_editor_core::WorkspaceDomainState>() // 文档引用页和文件标签共用返回目标。
    .init_resource::<SceneBrowserIndexState>()
    .init_resource::<EditorTextInputGuard>()
    .init_resource::<SceneEditorNumericScrubMouseGuard>()
    .init_resource::<feathrise_editor_ui::ActiveNumericInputScrub>()
    .init_resource::<SceneBrowserDragState>()
    .init_resource::<SceneBrowserState>()
    .init_resource::<SceneDeletionTask>()
    .init_resource::<crate::authoring::TerrainExternalChangeState>()
    .init_resource::<PresetWorkspaceState>()
    .init_resource::<SceneEditorLayoutState>()
    .init_resource::<EditorAssetCatalog>()
    .init_resource::<SceneEditorSidebarState>()
    // 唯一预览面板同时安装源场景动画与演出绑定，夹具需提供正式宿主的空会话和侧栏。
    .init_resource::<crate::authoring::EditorAuthoringSession>()
    // 树定位、形态键及候选图元的释放使用正式工作台的资源，不跳过任何生产系统。
    .init_resource::<crate::ui::gltf_browser::EditorGltfBrowserState>()
    .init_resource::<crate::ui::gltf_browser::TreeReveal>()
    .init_resource::<crate::authoring::mesh_edit::MeshEditState>()
    .init_resource::<crate::authoring::AuthoringRetirement>()
    // 调权模块与源文档通过正式请求和回执通信，离屏工作台也要安装这两条消息。
    .add_message::<crate::ui::scene_source_glb::SourceGlbRequest>()
    .add_message::<crate::ui::scene_source_glb::SourceGlbReceipt>()
    .init_resource::<crate::ui::scene_context_menu::SceneContextMenuState>()
    .init_resource::<crate::ui::gameplay_sidebar::GameplaySidebarState>()
    .init_resource::<bevy::input_focus::InputFocus>()
    .insert_resource(SceneEditorState {
        open: true,
        selected_asset: Some(selected.into()),
        ..default()
    })
    .configure_sets(
        Update,
        (
            crate::SceneEditorSystemSet::Input,
            crate::SceneEditorSystemSet::Tasks,
            crate::SceneEditorSystemSet::Cursor,
            crate::SceneEditorSystemSet::Presentation,
        )
            .chain(),
    );
    // 与正式编辑器一致装载共享控件依赖，动作编辑的数值输入也随唯一预览面板常驻。
    app.add_plugins((
        feathrise_editor_ui::EditorUiPlugin,
        feathrise_editor_mesh_projection::MeshProjectionPlugin,
        feathrise_editor_audio::AudioPreviewPlugin,
        feathrise_editor_documents::DocumentsEditorPlugin,
        feathrise_editor_glb::GlbEditorPlugin,
        feathrise_editor_project_browser::ProjectBrowserPlugin,
    ));
    app.insert_resource(feathrise_editor_scene_tree::asset_projection_for_test());
    super::install(&mut app); // 使用完整生产预览系统，包括模型异步加载、专层隔离、取景和唯一挂载。
    // 动画IO使用正式宿主发布的工程资产根，与AssetServer读取同一份临时模型。
    app.world_mut()
        .resource_mut::<super::DocumentState>()
        .set_asset_root_for_tests(root.to_owned());
    crate::viewport::instances::install(&mut app); // 真实公共相机工厂、控制器和视图同步。
    app.add_systems(Update, crate::viewport::sync_editor_camera_activity.in_set(crate::SceneEditorSystemSet::Cursor));
    app.add_plugins(feathrise_editor_viewport::ViewportPlugin);
    app
}

#[test]
#[ignore = "需要真实GPU；用--ignored --test-threads=1运行"]
fn gpu_asset_center_image_and_model_real_load_expand_restore() {
    let root = std::env::temp_dir().join(format!(
        "rpg-central-media-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&root).unwrap();
    image::RgbaImage::from_fn(512, 256, |x, y| {
        if (x / 64 + y / 64) % 2 == 0 {
            image::Rgba([179, 129, 61, 255])
        } else {
            image::Rgba([235, 223, 192, 255])
        }
    })
    .save(root.join("预览图片.png"))
    .unwrap();
    // 使用中央画布可辨识的真实尺寸；原生16×8图即使安全显示，也不足以通过中央亮像素验收。
    let indices: Vec<_> = (0..512 * 256)
        .flat_map(|pixel| [if pixel % 512 < 256 { 0u32 } else { 1 }, 2, 3, 0])
        .flat_map(u32::to_le_bytes)
        .collect();
    let (indices, _) = feathrise_editor_assets::ktx2::encode_surface_maps(
        &indices, &[200, 40, 15, 0].repeat(512 * 256), [512, 256], 4,
    ).unwrap();
    std::fs::write(root.join("数值索引.ktx2"), indices).unwrap();
    write_model(&root);
    let mut app = media_gpu_app(&root, "预览图片.png");
    // 展开按钮属于资产侧栏。先进入它实际可见的页，再通过正式动作迁移唯一画布。
    app.world_mut().resource_mut::<SceneEditorSidebarState>().right = EditorRightSidebarTab::Assets;
    app.finish();
    app.cleanup();
    let target = app.world_mut().resource_mut::<Assets<Image>>().add({
        let mut image = Image::new_target_texture(1280, 768, TextureFormat::Bgra8UnormSrgb, None);
        image.texture_descriptor.usage |= TextureUsages::COPY_SRC;
        image
    });
    let camera = app
        .world_mut()
        .spawn((
            Camera2d,
            Camera::default(),
            bevy::camera::RenderTarget::from(target.clone()),
        ))
        .id();
    // 与正式编辑器使用同一文档入口。该离屏夹具没有打开场景，只驱动三维/媒体页显隐。
    let body = app.world_mut().spawn_scene(crate::ui::scene::viewport_panel(
        &feathrise_editor_documents::scenes(), &feathrise_editor_animation::scenes(),
    )).unwrap().id();
    app.world_mut().entity_mut(body).insert(bevy::ui::UiTargetCamera(camera));
    {
        let mut node = app.world_mut().get_mut::<Node>(body).unwrap();
        node.position_type = PositionType::Absolute;
        node.left = px(12);
        node.top = px(28);
        node.width = px(936);
        node.height = px(728);
    }
    let world = app.world_mut();
    let central = world.query_filtered::<Entity, With<AssetPreviewCenterHost>>().single(world).unwrap();
    let document = world.query_filtered::<Entity, With<crate::viewport::components::DocumentCanvas>>().single(world).unwrap();
    let toolbar = world.query_filtered::<Entity, With<crate::ui::viewport_toolbar::ViewportToolbarShell>>().single(world).unwrap();
    app.add_systems(Update, (|media: Res<AssetPreviewWorkspace>,
        mut pages: Query<&mut Node, With<crate::viewport::components::ViewportWorkspace>>| {
        for mut node in &mut pages {
            node.display = if media.editing_model() { Display::Flex } else { Display::None };
        }
    }).in_set(crate::SceneEditorSystemSet::Presentation));
    let sidebar = app
        .world_mut()
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                left: px(960),
                top: px(56),
                width: px(308),
                height: px(700),
                padding: UiRect::all(px(4)),
                flex_direction: FlexDirection::Column,
                ..default()
            },
            bevy::ui::UiTargetCamera(camera),
        ))
        .id();
    app.world_mut()
        .run_system_once::<_, (), _>((|| super::scene::asset_preview_panel(&feathrise_editor_documents::scenes(), &feathrise_editor_animation::scenes(), &feathrise_editor_audio::scenes())).spawn())
        .unwrap();
    let panel = {
        let world = app.world_mut();
        let mut query = world.query_filtered::<Entity, With<AssetPreviewPanel>>();
        query.single(world).unwrap()
    };
    let sidebar_frame = app.world().get::<ChildOf>(panel).unwrap().parent();
    assert!(app.world().get::<AssetPreviewSidebarFrame>(sidebar_frame).is_some());
    app.world_mut().entity_mut(sidebar_frame).insert(ChildOf(sidebar));
    app.world_mut().run_system_once::<_, (), _>(super::scene::subasset_properties.spawn()).unwrap();
    let subassets = app.world_mut().query_filtered::<Entity, With<AssetPreviewSubAssetPanel>>().single(app.world()).unwrap();
    app.world_mut().entity_mut(subassets).insert(ChildOf(sidebar));
    app.world_mut()
        .run_system_once::<_, (), _>((|| workspace::sidebar_launch(&feathrise_editor_documents::scenes())).spawn())
        .unwrap();
    let launch = {
        let world = app.world_mut();
        let mut query = world.query_filtered::<Entity, With<AssetPreviewSidebarLaunch>>();
        query.single(world).unwrap()
    };
    app.world_mut().entity_mut(launch).insert(ChildOf(sidebar));
    // viewport_panel 已携带真实的文档标签栏，额外宿主会使标签挂接的 single 查询失效。
    let world = app.world_mut();
    world.query_filtered::<Entity, With<crate::components::SceneEditorPresetTabScroll>>().single(world).unwrap();
    wait_ready(&mut app, false);
    let image = {
        let state = app.world().resource::<AssetPreviewState>();
        if let AssetPreviewContent::Image { handle, .. } = &state.content {
            handle.id()
        } else {
            panic!("未加载真实PNG");
        }
    };
    app.world_mut()
        .resource_mut::<AssetPreviewNavigation>()
        .image
        .zoom = 1.25;
    app.world_mut()
        .resource_mut::<AssetPreviewNavigation>()
        .image
        .pan = Vec2::new(0.05, 0.02);
    press(&mut app, AssetPreviewWorkspaceAction::ToggleExpand);
    frames(&mut app, 6);
    assert_eq!(app.world().get::<ChildOf>(panel).unwrap().parent(), central);
    let state = app.world().resource::<AssetPreviewState>();
    assert!(
        matches!(&state.content, AssetPreviewContent::Image { handle, .. } if handle.id() == image)
    );
    assert_eq!(
        app.world().resource::<AssetPreviewNavigation>().image.zoom,
        1.25
    );
    snapshot(&mut app, target.clone(), "asset-browser-central-image.png", bright);
    press(&mut app, AssetPreviewWorkspaceAction::RestoreSidebar);
    frames(&mut app, 4);
    assert_eq!(app.world().get::<ChildOf>(panel).unwrap().parent(), sidebar_frame);
    assert_eq!(
        app.world().resource::<AssetPreviewNavigation>().image.zoom,
        1.25
    );
    // 实际整数KTX2必须经过相同UI绑定和截图回读，不只在CPU层检查元数据。
    app.world_mut().resource_mut::<SceneEditorState>().selected_asset = Some("数值索引.ktx2".into());
    wait_ready(&mut app, false);
    {
        let state = app.world().resource::<AssetPreviewState>();
        assert!(state.status.contains("Rgba32Uint") && state.status.contains("归一化"));
        let image = app.world().resource::<Assets<Image>>().get(state.display_image.as_ref().unwrap()).unwrap();
        assert_eq!(image.texture_descriptor.format, TextureFormat::Rgba8UnormSrgb);
        assert!(super::compatible_texture::sample_compatible(image));
        assert!(app.world().resource::<AssetServer>().get_handle::<Image>("数值索引.ktx2").is_none());
    }
    // 与普通图片相同，通过正式操作把唯一预览挂到中央；截图后恢复侧栏再继续模型流程。
    press(&mut app, AssetPreviewWorkspaceAction::ToggleExpand);
    frames(&mut app, 6);
    assert_eq!(app.world().get::<ChildOf>(panel).unwrap().parent(), central);
    snapshot(&mut app, target.clone(), "asset-browser-integer-image.png", bright);
    press(&mut app, AssetPreviewWorkspaceAction::RestoreSidebar);
    frames(&mut app, 4);
    assert_eq!(app.world().get::<ChildOf>(panel).unwrap().parent(), sidebar_frame);
    app.world_mut()
        .resource_mut::<SceneEditorState>()
        .selected_asset = Some(MODEL_GLTF.into());
    wait_ready(&mut app, true);
    wait_animation_document(&mut app, &root.join(MODEL_GLTF));
    let (model_root, model_camera) = {
        let state = app.world().resource::<AssetPreviewState>();
        (state.scene_root().unwrap(), state.camera.unwrap())
    };
    app.world_mut()
        .resource_mut::<AssetPreviewNavigation>()
        .view
        .yaw = 1.15;
    press(&mut app, AssetPreviewWorkspaceAction::ToggleExpand);
    app.world_mut()
        .resource_mut::<SceneEditorLayoutState>()
        .inspector_visible = false;
    app.world_mut()
        .resource_mut::<SceneEditorSidebarState>()
        .right = EditorRightSidebarTab::Environment;
    frames(&mut app, 12);
    assert_eq!(
        app.world().resource::<AssetPreviewState>().scene_root(),
        Some(model_root)
    );
    assert_eq!(
        app.world().resource::<AssetPreviewState>().camera,
        Some(model_camera)
    );
    assert!(app.world().get::<Camera>(model_camera).unwrap().is_active); // 右栏收起仍渲染中央模型。
    assert_eq!(
        app.world().resource::<AssetPreviewNavigation>().view.yaw,
        1.15
    );
    let (viewport, viewport_size) = {
        let world = app.world_mut();
        // 模型切入文档画布后，原侧栏表面只显示内容，不再拥有编辑输入。
        assert_eq!(world.query_filtered::<Entity, With<AssetPreviewCanvas>>().single(world).unwrap(), document);
        assert_eq!(world.get::<crate::ui::viewport_toolbar::ViewportToolbarShell>(toolbar).unwrap().0,
            crate::viewport::components::ViewportHost::Asset);
        let mut nodes = world.query_filtered::<(Entity, &ComputedNode), With<AssetPreviewModelViewport>>();
        let (viewport, computed) = nodes.single(world).unwrap();
        (viewport, computed.size())
    };
    assert!(
        viewport_size.x > 850.0 && viewport_size.y > 300.0,
        "中央画布没有使用正文真实尺寸：{viewport_size:?}"
    );
    let target_image = app
        .world()
        .resource::<AssetPreviewState>()
        ._render_target
        .as_ref()
        .unwrap();
    let dimensions = app
        .world()
        .resource::<Assets<Image>>()
        .get(target_image)
        .unwrap()
        .size();
    assert_eq!(dimensions.x, viewport_size.x.round() as u32);
    assert_eq!(dimensions.y, viewport_size.y.round() as u32);
    snapshot(&mut app, target.clone(), "asset-browser-central-model.png", bright);
    // 即使场景页的小预览也在看同一个文件，重新点击模型标签仍要取回工作台的视角。
    let tab = app.world().resource::<AssetPreviewWorkspace>().expanded.as_ref().unwrap().id;
    let before = app.world().resource::<AssetPreviewNavigation>().view;
    app.world_mut().resource_mut::<PresetWorkspaceState>().active_tab = PresetWorkspaceTab::Scene;
    frames(&mut app, 4);
    wait_ready(&mut app, true);
    assert_eq!(app.world().resource::<AssetPreviewState>().selected_tab, None);
    app.world_mut().resource_mut::<AssetPreviewNavigation>().reset_for_model_target();
    frames(&mut app, 3);
    press(&mut app, AssetPreviewWorkspaceAction::ActivateTab(tab));
    frames(&mut app, 4);
    wait_ready(&mut app, true);
    assert_eq!(app.world().resource::<AssetPreviewNavigation>().view, before);
    // 中央子模型入口沿用原函数和原材质；之后把唯一视图借给另一文件，验证完整恢复链。
    // 让右栏和实际加载器读取同一份夹具，防止合成目录漏写原材质而显示 DefaultMaterial。
    let inspect_first = |world: &mut World, path: &str| {
        let json = crate::ui::gltf_browser::content::read_json(&root, path, &default()).unwrap();
        super::interaction::inspect_indexed_primitive(world, path, AssetPreviewPrimitiveId { mesh: 0, primitive: 0 }, &json);
    };
    inspect_first(app.world_mut(), MODEL_GLTF);
    let button = app
        .world_mut()
        .spawn((feathrise_editor_ui::EditorButtonClick::triggered(), UiInteraction::Pressed, AssetPreviewAction::PreviewSelected))
        .id();
    app.world_mut()
        .run_system_once(super::interaction::handle_asset_preview_actions)
        .unwrap();
    app.world_mut().entity_mut(button).despawn();
    // 即使 Scene0 已缓存网格，按钮也只登记请求，必须等实际单体和原材质一起就绪。
    assert!(app.world().resource::<AssetPreviewState>().placement_target_for(MODEL_GLTF).is_err());
    wait_ready(&mut app, true);
    let expected_placement = feathrise_scene_content::ScenePlacementAssetTarget::Primitive {
        mesh: 0, primitive: 0, material: Some(0), collision: false,
    };
    assert_eq!(app.world().resource::<AssetPreviewState>().placement_target_for(MODEL_GLTF).unwrap(), expected_placement);
    let primitive = AssetPreviewModelTarget::Primitive(AssetPreviewPrimitiveId {
        mesh: 0,
        primitive: 0,
    });
    assert_eq!(
        app.world()
            .resource::<AssetPreviewState>()
            .model
            .as_ref()
            .unwrap()
            .target,
        primitive
    );
    app.world_mut()
        .resource_mut::<AssetPreviewNavigation>()
        .view
        .yaw = 2.0;
    app.world_mut()
        .resource_mut::<AssetPreviewNavigation>()
        .view
        .extent = 1.7;
    app.world_mut()
        .resource_mut::<PresetWorkspaceState>()
        .active_tab = PresetWorkspaceTab::Scene;
    frames(&mut app, 4);
    assert!(!app.world().get::<Camera>(model_camera).unwrap().is_active); // 后台中央标签停用额外View。
    app.world_mut()
        .resource_mut::<SceneEditorState>()
        .selected_asset = Some("预览图片.png".into());
    wait_ready(&mut app, false);
    let tab = app.world().resource::<AssetPreviewWorkspace>().expanded.as_ref().unwrap().id;
    press(&mut app, AssetPreviewWorkspaceAction::ActivateTab(tab));
    wait_ready(&mut app, true);
    frames(&mut app, 4);
    assert_eq!(
        app.world().resource::<AssetPreviewNavigation>().view.yaw,
        2.0
    );
    assert_eq!(
        app.world().resource::<AssetPreviewNavigation>().view.extent,
        1.7
    );
    assert_eq!(
        app.world()
            .resource::<AssetPreviewState>()
            .model
            .as_ref()
            .unwrap()
            .target,
        primitive
    );
    assert_ne!(
        app.world().resource::<AssetPreviewState>().scene_root(),
        Some(model_root)
    );
    assert_eq!(app.world().resource::<AssetPreviewState>().placement_target_for(MODEL_GLTF).unwrap(), expected_placement);
    assert_eq!(
        {
            let world = app.world_mut();
            let mut query = world.query_filtered::<Entity, With<AssetPreviewCamera>>();
            query.iter(world).count()
        },
        1
    );
    press(&mut app, AssetPreviewWorkspaceAction::RestoreSidebar);
    frames(&mut app, 5);
    assert_eq!(app.world().get::<ChildOf>(panel).unwrap().parent(), sidebar_frame);
    assert_eq!(
        app.world().resource::<AssetPreviewState>().camera,
        Some(model_camera)
    );
    assert!(
        app.world()
            .resource::<SceneEditorLayoutState>()
            .inspector_visible
    );

    // 仍有图元属性选择时也必须把同一个文件交还侧栏，且不让上个标签的编辑会话继续占用预览。
    let state = app.world().resource::<AssetPreviewState>();
    assert_eq!(state.selected_path.as_deref(), Some(MODEL_GLTF));
    assert_eq!(state.selected_tab, None);
    assert_eq!(app.world().resource::<AssetPreviewNavigation>().view.yaw, 2.0);
    assert_eq!(app.world().resource::<AssetPreviewNavigation>().view.extent, 1.7);

    // 第零场景失败后仍有真实静态单体可选。失败帧应保留右栏操作和中央恢复票据。
    app.world_mut().resource_mut::<SceneEditorState>().selected_asset = Some(EMPTY_SCENE_GLB.into());
    press(&mut app, AssetPreviewWorkspaceAction::OpenSelected);
    wait_for_preview(&mut app, |world| {
        let state = world.resource::<AssetPreviewState>();
        state.selected_path.as_deref() == Some(EMPTY_SCENE_GLB)
            && matches!(state.content, AssetPreviewContent::Model { phase: AssetPreviewPhase::Failed, .. })
            && state.model.as_ref().is_some_and(|model| {
                model.target == AssetPreviewModelTarget::Scene0
                    && model.catalog.phase == AssetPreviewCatalogPhase::Ready
            })
    });
    let world = app.world();
    let state = world.resource::<AssetPreviewState>();
    assert!(state.status.contains("没有找到可显示的Mesh"), "{}", state.status);
    let empty_scene = state.scene_root().unwrap();
    assert!(world.resource::<AssetPreviewWorkspace>().restore_view);
    assert_eq!(world.get::<ChildOf>(panel).unwrap().parent(), sidebar_frame);
    let world = app.world_mut();
    let surface = world.query_filtered::<Entity, With<crate::viewport::components::MediaSurface>>().single(world).unwrap();
    assert_eq!(world.get::<ChildOf>(surface).unwrap().parent(), document);
    assert_eq!(world.query_filtered::<Entity, With<crate::ui::viewport_toolbar::ViewportToolbarShell>>().single(world).unwrap(), toolbar);
    inspect_first(app.world_mut(), EMPTY_SCENE_GLB);
    frames(&mut app, 2);
    let preview_button = {
        let world = app.world_mut();
        let reference = world.query_filtered::<&Text, With<AssetPreviewMaterialReferenceText>>().single(world).unwrap();
        assert_eq!(reference.as_str(), format!("{EMPTY_SCENE_GLB}#Material0/std"));
        let (button, _, computed) = world.query::<(Entity, &AssetPreviewAction, &ComputedNode)>()
            .iter(world).find(|(_, action, _)| matches!(action, AssetPreviewAction::PreviewSelected)).unwrap();
        assert!(!computed.is_empty());
        let mut parents = world.query::<&ChildOf>();
        assert!(parents.query(world).iter_ancestors(button).any(|parent| parent == subassets));
        button
    };
    // 共享按钮的释放沿用原材质与网格加载链；右栏只持有树中选中的这个图元。
    app.world_mut().entity_mut(preview_button).insert(feathrise_editor_ui::EditorButtonClick::triggered());
    frames(&mut app, 1);
    app.world_mut().entity_mut(preview_button).insert(feathrise_editor_ui::EditorButtonClick::default());
    wait_ready(&mut app, true);
    wait_animation_document(&mut app, &root.join(EMPTY_SCENE_GLB));
    let world = app.world();
    let model = world.resource::<AssetPreviewState>().model.as_ref().unwrap();
    assert_eq!(model.target, primitive);
    assert!(model.primitive_load.is_none());
    let primitive_root = model.primitive_root.unwrap();
    let server = world.resource::<AssetServer>();
    let mesh = &world.get::<Mesh3d>(primitive_root).unwrap().0;
    let material = &world.get::<MeshMaterial3d<StandardMaterial>>(primitive_root).unwrap().0;
    assert_eq!(server.get_handle::<Mesh>(format!("{EMPTY_SCENE_GLB}#Mesh0/Primitive0")).as_ref(), Some(mesh));
    assert_eq!(server.get_handle::<StandardMaterial>(format!("{EMPTY_SCENE_GLB}#Material0/std")).as_ref(), Some(material));
    assert!(server.is_loaded_with_dependencies(mesh.id()) && server.is_loaded_with_dependencies(material.id()));
    // 空 Scene0 曾经预览失败，不能阻止独立、已核验的图元成为摆放目标。
    assert_eq!(world.resource::<AssetPreviewState>().placement_target_for(EMPTY_SCENE_GLB).unwrap(), expected_placement);
    assert_eq!(world.get::<Visibility>(empty_scene), Some(&Visibility::Hidden));
    assert_eq!(world.get::<bevy::ui::widget::ViewportNode>(viewport).unwrap().camera, Some(model_camera));
    assert!(world.get::<Camera>(model_camera).unwrap().is_active);
    // 单体材质的绿色只能来自新GLB，旧铜色模型、图片、网格和按钮无法通过中央像素门。
    snapshot(&mut app, target, "asset-browser-central-primitive-after-scene0-failure.png", |pixel| {
        pixel[1] > 100 && pixel[1].saturating_sub(pixel[0].max(pixel[2])) > 35
    });
    drop(app); // 先释放后台资产IO，再回收这一唯一临时根。
    assert_eq!(
        root.parent().unwrap().canonicalize().unwrap(),
        std::env::temp_dir().canonicalize().unwrap()
    );
    std::fs::remove_dir_all(root).unwrap();
}

fn press(app: &mut App, action: AssetPreviewWorkspaceAction) {
    let button = app.world_mut().spawn((feathrise_editor_ui::EditorButtonClick::triggered(), UiInteraction::Pressed, action)).id();
    app.world_mut().run_system_once(workspace::actions).unwrap();
    app.world_mut().entity_mut(button).despawn();
}

fn frames(app: &mut App, count: usize) {
    for _ in 0..count {
        app.update();
        std::thread::sleep(std::time::Duration::from_millis(16));
    }
}

fn wait_ready(app: &mut App, model: bool) {
    wait_for_preview(app, |world| {
        let state = world.resource::<AssetPreviewState>();
        let ready = if model {
            matches!(
                state.content,
                AssetPreviewContent::Model {
                    phase: AssetPreviewPhase::Ready,
                    ..
                }
            )
        } else {
            matches!(
                state.content,
                AssetPreviewContent::Image {
                    phase: AssetPreviewPhase::Ready,
                    ..
                }
            )
        };
        ready && !world.resource::<AssetPreviewWorkspace>().restore_view
    });
}

fn wait_animation_document(app: &mut App, path: &std::path::Path) {
    wait_for_preview(app, |world| {
        let animation = world.resource::<super::AnimationEditorState>();
        assert!(!animation.status.contains("无法打开动画文件"), "{}", animation.status);
        animation.source() == Some(path) && animation.active_document().is_some()
    });
}

fn wait_for_preview(app: &mut App, ready: impl Fn(&World) -> bool) {
    let started = std::time::Instant::now();
    loop {
        frames(app, 1);
        if ready(app.world()) { return; }
        assert!(
            started.elapsed().as_secs() < 30,
            "中央预览未到达预期状态：{}",
            app.world().resource::<AssetPreviewState>().status
        );
    }
}

fn bright(pixel: &[u8]) -> bool {
    pixel[0] > 90 && pixel[1] > 90 && pixel[2] > 90
}

fn snapshot(app: &mut App, target: Handle<Image>, filename: &str, matches_pixel: impl Fn(&[u8]) -> bool) {
    // AssetServer Ready不等于RenderApp已完成纹理上传/管线准备；只按真实中央像素验收，不靠固定等待帧数。
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    let readback = app
        .world_mut()
        .spawn(Readback::texture(target))
        .observe(move |event: On<ReadbackComplete>| {
            let _ = sender.try_send(event.data.clone());
        })
        .id(); // 单槽非阻塞回读，未准备帧继续轮询，不能无限累积截图。
    let started = std::time::Instant::now();
    let mut bytes = loop {
        frames(app, 1);
        if let Ok(bytes) = receiver.try_recv() {
            assert_eq!(bytes.len(), 1280 * 768 * 4);
            let visible = bytes
                .chunks_exact(4)
                .enumerate()
                .filter(|(index, pixel)| {
                    let x = index % 1280;
                    let y = index / 1280;
                    (20..940).contains(&x)
                        && (200..720).contains(&y)
                        && matches_pixel(pixel)
                })
                .count(); // 只核对中央画布，标题/按钮字形不能冒充图片或模型。
            if visible > 20_000 {
                break bytes;
            }
            if started.elapsed().as_secs() >= 10 {
                save_snapshot(bytes, filename);
                panic!(
                    "中央预览没有预期画面：{filename}，匹配像素{visible}，{}",
                    app.world().resource::<AssetPreviewState>().status
                );
            }
        }
        assert!(
            started.elapsed().as_secs() < 12,
            "中央预览GPU快照超时：{filename}"
        );
    };
    app.world_mut().entity_mut(readback).despawn();
    save_snapshot(std::mem::take(&mut bytes), filename);
}

pub(super) fn save_snapshot(mut bytes: Vec<u8>, filename: &str) {
    for pixel in bytes.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    // 每次验收单独留存，避免并行工作树或上次验收的快照被覆盖。
    let output = std::env::var_os("RPG_EDITOR_VALIDATION_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/validation").join(format!("central-media-{}", std::process::id())));
    std::fs::create_dir_all(&output).unwrap();
    image::RgbaImage::from_raw(1280, 768, bytes)
        .unwrap()
        .save(output.join(filename))
        .unwrap();
}

/// 同一个真实立方体分别写成可预览的GLTF和Scene0空白但有可选网格的GLB。
fn write_model(root: &std::path::Path) {
    let faces = [
        (
            [[-1., -1., 1.], [1., -1., 1.], [1., 1., 1.], [-1., 1., 1.]],
            [0., 0., 1.],
        ),
        (
            [
                [1., -1., -1.],
                [-1., -1., -1.],
                [-1., 1., -1.],
                [1., 1., -1.],
            ],
            [0., 0., -1.],
        ),
        (
            [[1., -1., 1.], [1., -1., -1.], [1., 1., -1.], [1., 1., 1.]],
            [1., 0., 0.],
        ),
        (
            [
                [-1., -1., -1.],
                [-1., -1., 1.],
                [-1., 1., 1.],
                [-1., 1., -1.],
            ],
            [-1., 0., 0.],
        ),
        (
            [[-1., 1., 1.], [1., 1., 1.], [1., 1., -1.], [-1., 1., -1.]],
            [0., 1., 0.],
        ),
        (
            [
                [-1., -1., -1.],
                [1., -1., -1.],
                [1., -1., 1.],
                [-1., -1., 1.],
            ],
            [0., -1., 0.],
        ),
    ];
    let mut positions = Vec::<f32>::new();
    let mut normals = Vec::<f32>::new();
    for (quad, normal) in faces {
        for i in [0, 1, 2, 0, 2, 3] {
            positions.extend(quad[i]);
            normals.extend(normal);
        }
    }
    let data: Vec<u8> = positions
        .into_iter()
        .chain(normals)
        .flat_map(f32::to_le_bytes)
        .collect();
    std::fs::write(root.join("cube.bin"), &data).unwrap();
    let mut model = serde_json::json!({"asset":{"version":"2.0"}, "buffers":[{"uri":"cube.bin","byteLength":data.len()}],
        "bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":432},{"buffer":0,"byteOffset":432,"byteLength":432}],
        "accessors":[{"bufferView":0,"componentType":5126,"count":36,"type":"VEC3","min":[-1,-1,-1],"max":[1,1,1]},
            {"bufferView":1,"componentType":5126,"count":36,"type":"VEC3"}],
        "materials":[{"pbrMetallicRoughness":{"baseColorFactor":[0.7,0.42,0.15,1.0],"metallicFactor":0.0,"roughnessFactor":0.65}}],
        "meshes":[{"name":"铜木立方体","primitives":[{"attributes":{"POSITION":0,"NORMAL":1},"material":0}]}],
        "nodes":[{"mesh":0}],"scenes":[{"nodes":[0]}],"scene":0});
    std::fs::write(root.join(MODEL_GLTF), model.to_string()).unwrap();
    model["buffers"][0].as_object_mut().unwrap().remove("uri");
    model["nodes"].as_array_mut().unwrap().push(serde_json::json!({"name":"Empty"}));
    model["scenes"].as_array_mut().unwrap().insert(0, serde_json::json!({"nodes":[1]}));
    model["materials"][0]["pbrMetallicRoughness"]["baseColorFactor"] = serde_json::json!([0.045, 0.8, 0.1, 1.0]);
    let bytes = Glb {
        header: Header { magic: *b"glTF", version: 2, length: 0 },
        json: serde_json::to_vec(&model).unwrap().into(),
        bin: Some(data.into()),
    }.to_vec().unwrap();
    std::fs::write(root.join(EMPTY_SCENE_GLB), bytes).unwrap();
}
