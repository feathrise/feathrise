//! 真实固定文件栏、私有图片加载器和离屏 GPU 与独立烘焙插件的集成回归。

use super::*;
use feathrise_editor_thumbnails::test_support::*;
use feathrise_editor_thumbnails_model::{CacheEntry, ThumbnailCache, ThumbnailResult};
use feathrise_editor_ui::{InteractionButton, UiInteraction};
use crate::{components::*, types::EditorAssetEntry};
use feathrise_scene_content::SceneAssetKind;

#[test]
fn grid_adapts_columns_and_last_page_uses_only_real_rows() {
    let narrow = grid_layout(260.0, 12);
    let wide = grid_layout(550.0, 12);
    assert_eq!(narrow.columns, 2);
    assert_eq!(grid_layout(218.0, 12).columns, 2); // 默认左栏有效宽度不能退化成一张一行。
    assert_eq!(wide.columns, 4);
    assert_eq!(grid_layout(260.0, 1).height, TILE_HEIGHT);
    assert_eq!(grid_layout(260.0, 0).height, 0.0);
    assert!(wide.height < narrow.height);
    assert!(grid_layout(f32::NAN, 12).width.is_finite());
    let count = crate::ui::continuous_list::pool_capacity(3000., 3, TILE_HEIGHT + TILE_GAP);
    assert!(count > feathrise_editor_thumbnails_model::SharedThumbnailDemand::CAPACITY, "4K 与低 UI 缩放下行池大小可超过快照缓存容量");
}

#[test]
fn thumbnail_demand_follows_left_browser_instead_of_right_properties() {
    let mut app = App::new();
    app.add_plugins(MinimalPlugins)
        .insert_resource(SceneEditorState { open: true, ..default() })
        .init_resource::<SceneEditorSidebarState>()
        .init_resource::<crate::resources::SceneEditorLayoutState>()
        .init_resource::<EditorAssetCatalog>()
        .init_resource::<ThumbnailState>()
        .insert_resource(EditorSettings { asset_browser_view_mode: AssetBrowserViewMode::Thumbnails, ..default() })
        .init_resource::<ThumbnailCache>()
        .init_resource::<ThumbnailWindow>()
        .add_systems(Update, (sync_window, sync_demand).chain());
    app.world_mut().resource_mut::<SceneEditorSidebarState>().navigator = EditorNavigatorTab::Assets;
    app.world_mut().resource_mut::<SceneEditorSidebarState>().right = crate::ui::sidebars::EditorRightSidebarTab::Tools;
    app.world_mut().resource_mut::<crate::resources::SceneEditorLayoutState>().inspector_visible = false;
    app.update();
    assert!(app.world().resource::<ThumbnailState>().identity.is_some());
    app.world_mut().resource_mut::<SceneEditorSidebarState>().right = crate::ui::sidebars::EditorRightSidebarTab::Assets;
    app.update();
    assert!(app.world().resource::<ThumbnailState>().identity.is_some());
    app.world_mut().resource_mut::<crate::resources::SceneEditorLayoutState>().content_visible = false;
    app.update();
    assert!(app.world().resource::<ThumbnailState>().identity.is_none());
    app.world_mut().resource_mut::<crate::resources::SceneEditorLayoutState>().content_visible = true;
    app.world_mut().resource_mut::<SceneEditorSidebarState>().navigator = EditorNavigatorTab::SceneTree;
    app.update();
    assert!(app.world().resource::<ThumbnailState>().identity.is_none());
}

#[test]
fn view_mode_click_respects_shared_guard_and_preserves_asset_and_author_state() {
    let mut app = App::new();
    let mut sidebar = SceneEditorSidebarState::default();
    sidebar.navigator = EditorNavigatorTab::Assets;
    app.insert_resource(SceneEditorState {
        open: true,
        selected_asset: Some("keep.glb".into()),
        dirty: true,
        ..default()
    })
    .insert_resource(sidebar)
    .init_resource::<SceneEditorNumericScrubMouseGuard>()
    .init_resource::<EditorSettings>()
    .add_systems(Update, control_view_mode);
    let button = app
        .world_mut()
        .spawn((
            ViewModeButton,
            feathrise_editor_ui::EditorButtonClick::triggered(), UiInteraction::Pressed,
        ))
        .id();
    app.world_mut()
        .resource_mut::<SceneEditorNumericScrubMouseGuard>()
        .advance(true, true, false);
    app.update();
    app.world_mut()
        .resource_mut::<SceneEditorNumericScrubMouseGuard>()
        .advance(false, false, false);
    app.update();
    assert_eq!(
        app.world()
            .resource::<EditorSettings>()
            .asset_browser_view_mode,
        AssetBrowserViewMode::List
    );
    *app.world_mut().get_mut::<UiInteraction>(button).unwrap() = UiInteraction::None;
    app.update();
    *app.world_mut().get_mut::<UiInteraction>(button).unwrap() = UiInteraction::Pressed;
    app.world_mut().entity_mut(button).insert(feathrise_editor_ui::EditorButtonClick::triggered());
    app.update();
    assert_eq!(
        app.world()
            .resource::<EditorSettings>()
            .asset_browser_view_mode,
        AssetBrowserViewMode::Thumbnails
    );
    app.update();
    assert_eq!(
        app.world().resource::<EditorSettings>().asset_browser_view_mode,
        AssetBrowserViewMode::Thumbnails,
        "同一次释放只切换一次"
    );
    app.world_mut().entity_mut(button).insert(feathrise_editor_ui::EditorButtonClick::triggered());
    app.update();
    assert_eq!(
        app.world().resource::<EditorSettings>().asset_browser_view_mode,
        AssetBrowserViewMode::List,
        "同一按钮再次点击关闭缩略图"
    );
    let editor = app.world().resource::<SceneEditorState>();
    assert!(editor.dirty);
    assert_eq!(editor.selected_asset.as_deref(), Some("keep.glb"));
}

#[test]
fn fixed_row_switches_grid_and_back_without_replacing_identity_or_selection() {
    let mut app = App::new();
    let mut catalog = EditorAssetCatalog::default();
    catalog.entries.push(EditorAssetEntry {
        asset_path: "texture.png".into(),
        display_name: "纹理.png".into(),
        is_directory: false,
        kind: SceneAssetKind::Texture,
        metadata: Default::default(),
    });
    app.insert_resource(catalog)
        .init_resource::<ThumbnailCache>()
        .init_resource::<ThumbnailWindow>()
        .init_resource::<EditorSettings>()
        .init_resource::<ThumbnailState>()
        .insert_resource(SceneEditorState {
            open: true,
            selected_asset: Some("texture.png".into()),
            ..default()
        })
        .add_systems(
            Update,
            (crate::ui::rows::sync_asset_rows, sync_presentation).chain(),
        );
    let pool = app
        .world_mut()
        .spawn((
            SceneEditorAssetList,
            Node::default(),
            ComputedNode {
                size: Vec2::new(280.0, 20.0),
                ..default()
            },
        ))
        .id();
    let row = app
        .world_mut()
        .spawn((
            InteractionButton, // 与真实行池一致，由按钮提供悬停和按下反馈。
            SceneEditorAssetRow {
                slot: 0,
                entry_index: Some(0),
            },
            Node::default(),
            BorderColor::default(),
            BackgroundColor::default(),
        ))
        .id();
    app.world_mut()
        .commands()
        .entity(row)
        .with_children(|parent| {
            spawn_thumbnail_nodes(parent, 0, &Handle::default());
            parent.spawn((SceneEditorAssetRowText, Text::new("[纹理] 纹理.png")));
        });
    app.world_mut().flush();
    let text = app
        .world_mut()
        .query_filtered::<Entity, With<SceneEditorAssetRowText>>()
        .single(app.world())
        .unwrap();
    app.world_mut()
        .resource_mut::<EditorSettings>()
        .asset_browser_view_mode = AssetBrowserViewMode::Thumbnails;
    app.update(); // 此处也验证所有可变UI查询的过滤器互斥，无B0001查询冲突。
    assert_eq!(
        app.world().get::<Node>(row).unwrap().position_type,
        PositionType::Absolute
    );
    assert_eq!(
        app.world().get::<Node>(pool).unwrap().height,
        px(TILE_HEIGHT)
    );
    assert_eq!(app.world().get::<Text>(text).unwrap().as_str(), "纹理.png");
    assert_eq!(
        app.world().get::<TextLayout>(text).unwrap().linebreak,
        bevy::text::LineBreak::AnyCharacter
    );
    for (interaction, expected) in [
        (UiInteraction::None, crate::ui::theme::SELECT_BG),
        (UiInteraction::Hovered, crate::ui::theme::SELECT_BG_HOVER),
        (UiInteraction::Pressed, crate::ui::theme::SELECT_BG_PRESSED),
    ] {
        *app.world_mut().get_mut::<UiInteraction>(row).unwrap() = interaction;
        app.update();
        assert_eq!(app.world().get::<BackgroundColor>(row).unwrap().0, expected);
        assert_eq!(
            app.world()
                .resource::<SceneEditorState>()
                .selected_asset
                .as_deref(),
            Some("texture.png")
        );
    }
    *app.world_mut().get_mut::<UiInteraction>(row).unwrap() = UiInteraction::None;
    app.world_mut()
        .resource_mut::<EditorSettings>()
        .asset_browser_view_mode = AssetBrowserViewMode::List;
    app.update();
    assert_eq!(
        app.world().get::<Node>(row).unwrap().position_type,
        PositionType::Absolute // 连续列表与缩略图都以全目录绝对索引定位可见行。
    );
    assert_eq!(app.world().get::<Node>(row).unwrap().height, px(feathrise_editor_ui::metrics::ROW_HEIGHT));
    assert_eq!(
        app.world()
            .get::<SceneEditorAssetRow>(row)
            .unwrap()
            .entry_index,
        Some(0)
    );
    assert_eq!(app.world().get::<Node>(pool).unwrap().height, px(feathrise_editor_ui::metrics::ROW_HEIGHT));
    assert_eq!(
        app.world().get::<Text>(text).unwrap().as_str(),
        "纹理.png"
    );
    assert_eq!(
        app.world().get::<TextLayout>(text).unwrap().linebreak,
        bevy::text::LineBreak::NoWrap
    );
    app.world_mut()
        .resource_mut::<SceneEditorState>()
        .selected_asset = None;
    app.update();
    assert_eq!(
        app.world().get::<BackgroundColor>(row).unwrap().0,
        crate::ui::theme::PANEL_BG
    );
}

#[test]
fn cold_texture_refresh_drains_old_parent_events_before_waiting_for_new_modified() {
    use bevy::world_serialization::WorldAsset;
    use bevy::image::{CompressedImageFormats, ImageLoader, ImagePlugin};
    use bevy::asset::LoadState;
    use crate::ui::asset_preview::compatible_texture::CompatiblePreviewTexture;
    let fixture = Fixture::new();
    let write_valid = || image::RgbaImage::from_pixel(16, 8, image::Rgba([20, 80, 160, 255])).save(fixture.root.join("warm.png")).unwrap();
    write_valid();
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, bevy::asset::AssetPlugin { file_path: fixture.root.to_string_lossy().into_owned(), ..default() }, ImagePlugin::default()))
        .register_asset_loader(ImageLoader::new(CompressedImageFormats::NONE)).init_asset::<WorldAsset>();
    crate::ui::asset_preview::compatible_texture::install(&mut app);
    app.finish(); app.cleanup();
    let parent = app.world().resource::<AssetServer>().load::<CompatiblePreviewTexture>("warm.png");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(12);
    loop {
        app.update();
        if let LoadState::Failed(error) = app.world().resource::<AssetServer>().load_state(parent.id()) {
            assert!(crate::ui::asset_preview::compatible_texture::retry_capacity(app.world().resource::<AssetServer>(), &parent, &error.to_string()), "{error}");
        }
        if app.world().resource::<Assets<CompatiblePreviewTexture>>().contains(parent.id()) { break; }
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    let image = app.world().resource::<Assets<CompatiblePreviewTexture>>().get(&parent).unwrap().image.clone();
    let mut state = current_state();
    let mut pending = job(None);
    pending.path = "warm.png".into();
    pending.image = Some(image.clone());
    pending.texture_preview = Some(parent.clone());
    pending.await_reload = true;
    pending.refresh_after_load = true;
    state.active = Some(pending);
    app.insert_resource(state);
    let poll = app.world_mut().register_system(poll_reloaded_assets);
    for event in [AssetEvent::Added { id: parent.id() }, AssetEvent::Modified { id: parent.id() }] {
        app.world_mut().resource_mut::<Messages<AssetEvent<CompatiblePreviewTexture>>>().write(event);
    }
    app.world_mut().run_system(poll).unwrap();
    let pending = app.world().resource::<ThumbnailState>().active.as_ref().unwrap();
    assert!(!pending.refresh_after_load);
    assert!(pending.await_reload, "同批旧Modified不能解除刚派发的新reload");
    app.world_mut().resource_mut::<Messages<AssetEvent<Image>>>().write(AssetEvent::Modified { id: image.id() });
    app.world_mut().resource_mut::<Messages<AssetEvent<CompatiblePreviewTexture>>>().write(AssetEvent::LoadedWithDependencies { id: parent.id() });
    app.world_mut().run_system(poll).unwrap();
    assert!(app.world().resource::<ThumbnailState>().active.as_ref().unwrap().await_reload, "图片label或旧依赖完成不能冒充新父发布");
    app.world_mut().resource_mut::<Messages<AssetEvent<CompatiblePreviewTexture>>>().write(AssetEvent::Modified { id: parent.id() });
    app.world_mut().run_system(poll).unwrap();
    assert!(!app.world().resource::<ThumbnailState>().active.as_ref().unwrap().await_reload);
    // 已有旧发布值的失败也必须typed重试同步进入Loading，不能被旧Failed抢先解锁。
    std::fs::write(fixture.root.join("warm.png"), b"invalid image").unwrap();
    app.world().resource::<AssetServer>().reload("warm.png");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(12);
    while !matches!(app.world().resource::<AssetServer>().load_state(parent.id()), LoadState::Failed(_)) {
        app.update();
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    write_valid();
    {
        let mut state = app.world_mut().resource_mut::<ThumbnailState>();
        let pending = state.active.as_mut().unwrap();
        pending.refresh_after_load = true;
        pending.await_reload = false;
    }
    app.world_mut().run_system(poll).unwrap();
    let pending = app.world().resource::<ThumbnailState>().active.as_ref().unwrap();
    assert!(!pending.refresh_after_load && !pending.await_reload);
    assert!(matches!(app.world().resource::<AssetServer>().load_state(parent.id()), LoadState::Loading));
}

#[test]
fn scroll_window_change_waits_for_visible_rows_to_bind_to_the_current_window() {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, bevy::asset::AssetPlugin::default()))
        .init_asset::<Image>()
        .init_resource::<Assets<Mesh>>()
        .init_resource::<Assets<StandardMaterial>>()
        .add_systems(Update, drive_jobs);
    crate::ui::asset_preview::compatible_texture::install(&mut app);
    let mut catalog = EditorAssetCatalog::default();
    catalog.entries = (0..13)
        .map(|index| EditorAssetEntry {
            asset_path: format!("test-{index}.png"),
            display_name: format!("test-{index}.png"),
            is_directory: false,
            kind: SceneAssetKind::Texture,
            metadata: Default::default(),
        })
        .collect();
    catalog.visible_start = 12;
    catalog.visible_count = 1;
    let mut state = current_state();
    state.identity.as_mut().unwrap().start = 12;
    state.identity.as_mut().unwrap().count = 1;
    state.paths = vec!["test-12.png".into()];
    let mut cache = ThumbnailCache::default();
    for path in ["test-0.png", "test-12.png"] {
        cache.insert(
            path.into(),
            CacheEntry {
                source: Ok(source(1)),
                result: ThumbnailResult::Queued,
                used: 0,
            },
        );
    }
    app.insert_resource(catalog).insert_resource(state).insert_resource(cache)
        .init_resource::<ThumbnailWindow>()
        .init_resource::<SceneEditorState>()
        .init_resource::<SceneEditorSidebarState>()
        .init_resource::<EditorSettings>()
        .init_resource::<crate::resources::SceneEditorLayoutState>()
        .add_systems(Update, sync_window.before(drive_jobs));
    app.world_mut().spawn((
        crate::ui::sidebars::SceneEditorSidebarPage(crate::ui::sidebars::EditorSidebarTab::Navigator(
            EditorNavigatorTab::Assets,
        )),
        ComputedNode {
            size: Vec2::splat(200.0),
            ..default()
        },
        UiGlobalTransform::default(),
    ));
    let row = app
        .world_mut()
        .spawn((
            SceneEditorAssetRow {
                slot: 0,
                entry_index: Some(0),
            },
            ComputedNode {
                size: Vec2::splat(100.0),
                ..default()
            },
            UiGlobalTransform::default(),
        ))
        .id();
    app.update();
    assert!(app.world().resource::<ThumbnailState>().active.is_none());
    assert!(
        app.world()
            .resource::<AssetServer>()
            .get_handle::<Image>("test-0.png")
            .is_none()
    );
    app.world_mut()
        .get_mut::<SceneEditorAssetRow>(row)
        .unwrap()
        .entry_index = Some(12);
    app.update();
    assert_eq!(
        app.world()
            .resource::<ThumbnailState>()
            .active
            .as_ref()
            .unwrap()
            .path,
        "test-12.png"
    );
}

#[test]
fn closing_and_reopening_keeps_pending_io_single_flight_and_discards_old_epoch() {
    let mut app = App::new();
    app.add_plugins(MinimalPlugins);
    let mut sidebar = SceneEditorSidebarState::default();
    sidebar.navigator = EditorNavigatorTab::Assets;
    let mut catalog = EditorAssetCatalog::default();
    catalog.current_folder = "gltf".into();
    catalog.requested_revision = 1;
    catalog.applied_revision = 1;
    catalog.entries.push(EditorAssetEntry {
        asset_path: "gltf/test.glb".into(),
        display_name: "test.glb".into(),
        is_directory: false,
        kind: SceneAssetKind::Scene,
        metadata: Default::default(),
    });
    catalog.visible_count = 1;
    let mut state = current_state();
    state.identity.as_mut().unwrap().count = 1;
    let mut cache = ThumbnailCache::default();
    cache.insert(
        "gltf/test.glb".into(),
        CacheEntry {
            source: Ok(source(1)),
            result: ThumbnailResult::Ready(Handle::default()),
            used: 0,
        },
    );
    state.inspection = Some(bevy::tasks::IoTaskPool::get().spawn(async {
        std::thread::sleep(std::time::Duration::from_millis(100));
        InspectionResult {
            epoch: 2,
            sources: vec![("gltf/test.glb".into(), Ok(source(99)))],
        }
    }));
    app.insert_resource(state)
        .insert_resource(cache)
        .insert_resource(catalog)
        .insert_resource(sidebar)
        .insert_resource(EditorSettings {
            asset_browser_view_mode: AssetBrowserViewMode::Thumbnails,
            ..default()
        })
        .init_resource::<crate::resources::SceneEditorLayoutState>()
        .insert_resource(SceneEditorState {
            open: true,
            ..default()
        })
        .init_resource::<ThumbnailWindow>()
        .add_systems(Update, (sync_window, sync_demand).chain());
    app.update();
    app.world_mut().resource_mut::<SceneEditorState>().open = false;
    app.update();
    assert!(
        app.world()
            .resource::<ThumbnailState>()
            .inspection
            .is_some()
    );
    app.world_mut().resource_mut::<SceneEditorState>().open = true;
    app.update();
    assert!(
        app.world()
            .resource::<ThumbnailState>()
            .inspection
            .is_some()
    );
    app.world_mut()
        .resource_mut::<ThumbnailState>()
        .inspect_after = f64::INFINITY;
    for _ in 0..25 {
        app.update();
        if app
            .world()
            .resource::<ThumbnailState>()
            .inspection
            .is_none()
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let state = app.world().resource::<ThumbnailState>();
    let cache = app.world().resource::<ThumbnailCache>();
    assert!(state.inspection.is_none());
    assert_eq!(
        cache["gltf/test.glb"].source.as_ref().unwrap().stamp,
        1
    );
    assert!(matches!(
        cache["gltf/test.glb"].result,
        ThumbnailResult::Ready(_)
    ));
}

/// 手动GPU验收：真实透明纹理与Deferred Scene0均生成非空快照，下一任务不能改旧图片。
#[test]
#[ignore = "需要真实GPU；cargo test -p feathrise_editor_scene --lib gpu_thumbnail_snapshots -- --ignored --test-threads=1"]
fn gpu_thumbnail_snapshots_render_texture_and_deferred_model_and_freeze_previous_image() {
    use bevy::asset::AssetPlugin;
    use bevy::core_pipeline::prepass::{DeferredPrepass, DepthPrepass};
    use bevy::ecs::system::RunSystemOnce;
    use bevy::pbr::DefaultOpaqueRendererMethod;
    use bevy::render::{
        gpu_readback::{Readback, ReadbackComplete},
        render_resource::{TextureFormat, TextureUsages},
    };
    use bevy::window::{ExitCondition, WindowPlugin};
    use bevy::winit::WinitPlugin;

    let fixture = Fixture::new();
    fixture.scene();
    let target_font = fixture.root.join(crate::ui::scene::FONT_PATH);
    std::fs::create_dir_all(target_font.parent().unwrap()).unwrap();
    std::fs::write(target_font, feathrise_runtime::app::default_font::DEFAULT_FONT_BYTES).unwrap(); // 真正渲染正式编辑器中文字体，避免截图缺字仍通过。
    // 本测试把整个资产根换成了临时工程。正式列表和工具栏仍要从同一根加载真实图标。
    let icons = fixture.root.join("icons/editor");
    std::fs::create_dir_all(&icons).unwrap();
    for entry in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/icons/editor")).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_file() {
            std::fs::copy(entry.path(), icons.join(entry.file_name())).unwrap();
        }
    }
    image::RgbaImage::from_pixel(64, 32, image::Rgba([220, 70, 20, 255]))
        .save(fixture.root.join("texture.png"))
        .unwrap();
    // 真实地表索引KTX2曾被原样绑定进PBR而崩溃；必须验证实际解码与GPU烘焙。
    let indices: Vec<_> = (0..128).flat_map(|pixel| [if pixel % 16 < 8 { 0u32 } else { 1 }, 2, 3, 0])
        .flat_map(u32::to_le_bytes).collect();
    let (indices, _) = feathrise_editor_assets::ktx2::encode_surface_maps(&indices, &[200, 40, 15, 0].repeat(128), [16, 8], 4).unwrap();
    std::fs::write(fixture.root.join("indices.ktx2"), indices).unwrap();
    let mut app = App::new();
    app.add_plugins(
        DefaultPlugins
            .set(AssetPlugin {
                file_path: fixture.root.to_string_lossy().into_owned(),
                ..default()
            })
            .set(WindowPlugin {
                primary_window: None,
                exit_condition: ExitCondition::DontExit,
                ..default()
            })
            .disable::<WinitPlugin>(),
    )
    .init_resource::<EditorAssetCatalog>();
    crate::ui::asset_preview::compatible_texture::install(&mut app);
    install_gpu(&mut app);
    while !app.plugins_state().eq(&bevy::app::PluginsState::Ready) {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    app.finish();
    app.cleanup();
    let mut first = None;
    let mut first_bytes = Vec::new();
    for (index, path) in ["texture.png", "scene.gltf", "indices.ktx2"].into_iter().enumerate() {
        if index == 1 {
            app.world_mut()
                .insert_resource(DefaultOpaqueRendererMethod::deferred());
        }
        app.world_mut()
            .run_system_once(
                move |mut commands: Commands,
                      server: Res<AssetServer>,
                      mut images: ResMut<Assets<Image>>,
                      mut state: ResMut<ThumbnailState>,
                      mut cache: ResMut<ThumbnailCache>,
                      time: Res<Time<Real>>| {
                    ensure_view(&mut commands, &mut state);
                    let camera = state.camera.unwrap();
                    if index == 1 {
                        commands
                            .entity(camera)
                            .insert((DepthPrepass, DeferredPrepass, Msaa::Off));
                    }
                    let mut target = Image::new_target_texture(
                        IMAGE_SIZE,
                        IMAGE_SIZE,
                        TextureFormat::Bgra8UnormSrgb,
                        None,
                    );
                    target.texture_descriptor.usage |= TextureUsages::COPY_SRC; // 仅测试回读，不进入正式缩略图路径。
                    let target = images.add(target);
                    let mut current = job(None);
                    current.path = path.into();
                    current.camera = camera;
                    current.target = target;
                    current.started = time.elapsed_secs_f64();
                    current.phase = JobPhase::Loading;
                    if index != 1 {
                        current.image = Some(Handle::default());
                        current.texture_preview = Some(server.load(path));
                    } else {
                        let scene =
                            server.load(bevy::gltf::GltfAssetLabel::Scene(0).from_asset(path));
                        current.root = Some(
                            commands
                                .spawn((
                                    ThumbnailRoot,
                                    bevy::world_serialization::WorldAssetRoot(scene.clone()),
                                    Transform::default(),
                                    Visibility::Hidden,
                                ))
                                .id(),
                        );
                        current.scene = Some(scene);
                    }
                    state.epoch = 2;
                    state.identity = Some(WindowKey {
                        folder: String::new(),
                        start: 0,
                        count: 12,
                        revision: 1,
                    });
                    state.paths = vec![path.into()];
                    cache.insert(
                        path.into(),
                        CacheEntry {
                            source: Ok(source(1)),
                            result: ThumbnailResult::Queued,
                            used: 0,
                        },
                    );
                    state.active = Some(current);
                },
            )
            .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(45);
        let mut saw_integer_material = false;
        let target = loop {
            app.update();
            let state = app.world().resource::<ThumbnailState>();
            if index == 2 && let Some(job) = &state.active
                && let Some(material) = job.owned_material.as_ref().and_then(|handle| app.world().resource::<Assets<StandardMaterial>>().get(handle))
            {
                let preview = app.world().resource::<Assets<crate::ui::asset_preview::compatible_texture::CompatiblePreviewTexture>>()
                    .get(job.texture_preview.as_ref().unwrap()).unwrap();
                assert!(preview.description.contains("Rgba32Uint"));
                let image = app.world().resource::<Assets<Image>>().get(material.base_color_texture.as_ref().unwrap()).unwrap();
                assert!(crate::ui::asset_preview::compatible_texture::sample_compatible(image));
                assert_eq!(image.texture_descriptor.format, TextureFormat::Rgba8UnormSrgb);
                saw_integer_material = true;
            }
            match &app.world().resource::<ThumbnailCache>()[path].result {
                ThumbnailResult::Ready(image) => break image.clone(),
                ThumbnailResult::Failed(error) => panic!("{path}: {error}"),
                _ => assert!(
                    std::time::Instant::now() < deadline,
                    "GPU缩略图没有完成：{path}"
                ),
            }
            std::thread::sleep(std::time::Duration::from_millis(16));
        };
        if index == 2 { assert!(saw_integer_material, "真实整数源没有经过安全PBR材质"); }
        let bytes = read_texture(&mut app, target.clone());
        let mut min = UVec2::splat(u32::MAX);
        let mut max = UVec2::ZERO;
        let mut colored = 0;
        for (pixel, color) in bytes.chunks_exact(4).enumerate() {
            let visible = if index == 0 {
                color[2] as u32 > color[1] as u32 * 3 / 2 && color[2] > 40
            } else if index == 1 {
                color[1] as u32 > color[2] as u32 * 6 / 5 && color[1] > 30
            } else {
                color[2] > 100 && color[1] > 50 && color[0] > 50
            };
            if visible {
                let point = UVec2::new(pixel as u32 % IMAGE_SIZE, pixel as u32 / IMAGE_SIZE);
                min = min.min(point);
                max = max.max(point);
                colored += 1;
            }
        }
        assert!(
            colored > 1000,
            "{path}只有清屏或未绘制内容；彩色像素{colored}"
        );
        if index == 0 {
            let size = max - min + UVec2::ONE;
            assert!(
                (size.x as f32 / size.y as f32 - 2.0).abs() < 0.08,
                "纹理比例被拉伸：{size:?}"
            );
            first = Some(target.clone());
            first_bytes = bytes.clone();
        }
        let output = crate::gpu::gpu_snapshot_dir(".local/validation");
        let mut rgba = bytes;
        for pixel in rgba.chunks_exact_mut(4) {
            pixel.swap(0, 2);
        }
        image::RgbaImage::from_raw(IMAGE_SIZE, IMAGE_SIZE, rgba)
            .unwrap()
            .save(output.join(match index {
                0 => "asset-thumbnail-texture.png",
                1 => "asset-thumbnail-model-deferred.png",
                _ => "asset-thumbnail-integer-texture.png",
            }))
            .unwrap();
        for _ in 0..10 {
            app.update();
            std::thread::sleep(std::time::Duration::from_millis(16));
        }
        assert!(app.world().resource::<ThumbnailState>().active.is_none());
        assert!(
            !app.world()
                .get::<Camera>(app.world().resource::<ThumbnailState>().camera.unwrap())
                .unwrap()
                .is_active
        );
    }
    assert_eq!(
        first_bytes,
        read_texture(&mut app, first.unwrap()),
        "第二张截图覆盖了缓存中的第一张图片"
    );

    // 左栏默认显示工程文件。复用正式来源切换，否则两张截图都只有“尚未打开工程”。
    crate::ui::project_browser::install_asset_view_for_tests(&mut app);
    app.init_resource::<EditorSettings>()
        .init_resource::<crate::resources::SceneBrowserIndexState>()
        .insert_resource(SceneEditorState {
            open: true,
            ..default()
        })
        .add_systems(
            Update,
            (
                crate::ui::rows::spawn_dynamic_rows,
                crate::ui::rows::sync_dynamic_list_layouts,
                crate::ui::rows::sync_asset_rows,
                sync_presentation,
            )
                .chain(),
        );
    {
        let mut catalog = app.world_mut().resource_mut::<EditorAssetCatalog>();
        catalog.entries = vec![
            EditorAssetEntry {
                asset_path: "folder".into(),
                display_name: "预设目录".into(),
                is_directory: true,
                kind: SceneAssetKind::Unsupported,
                metadata: Default::default(),
            },
            EditorAssetEntry {
                asset_path: "texture.png".into(),
                display_name: "横向纹理.png".into(),
                is_directory: false,
                kind: SceneAssetKind::Texture,
                metadata: Default::default(),
            },
            EditorAssetEntry {
                asset_path: "scene.gltf".into(),
                display_name: "场景模型.gltf".into(),
                is_directory: false,
                kind: SceneAssetKind::Scene,
                metadata: Default::default(),
            },
            EditorAssetEntry {
                asset_path: "preset.json".into(),
                display_name: "预设数据.json".into(),
                is_directory: false,
                kind: SceneAssetKind::Data,
                metadata: Default::default(),
            },
        ];
    }
    let target = app.world_mut().resource_mut::<Assets<Image>>().add({
        let mut image = Image::new_target_texture(320, 768, TextureFormat::Bgra8UnormSrgb, None);
        image.texture_descriptor.usage |= TextureUsages::COPY_SRC;
        image
    });
    let ui_camera = app
        .world_mut()
        .spawn((
            Camera2d,
            Camera {
                order: 20,
                ..default()
            },
            bevy::camera::RenderTarget::from(target.clone()),
        ))
        .id();
    app.world_mut()
        .run_system_once::<_, (), _>((|| crate::ui::sidebars::left_sidebar(&feathrise_editor_documents::scenes())).spawn())
        .unwrap();
    {
        let world = app.world_mut();
        let mut panes = world.query_filtered::<(Entity, &mut Node), With<SceneEditorPane>>();
        let pane = panes.iter_mut(world).next().unwrap().0;
        world
            .entity_mut(pane)
            .insert(bevy::ui::UiTargetCamera(ui_camera));
        world.get_mut::<Node>(pane).unwrap().width = percent(100);
        let mut pages = world.query::<(&crate::ui::sidebars::SceneEditorSidebarPage, &mut Node)>();
        for (page, mut node) in pages.iter_mut(world) {
            node.display = if page.0
                == crate::ui::sidebars::EditorSidebarTab::Navigator(EditorNavigatorTab::Assets)
            {
                Display::Flex
            } else {
                Display::None
            };
        }
    }
    let mut frames = Vec::new();
    for (mode, filename) in [
        (
            AssetBrowserViewMode::Thumbnails,
            "asset-browser-thumbnails.png",
        ),
        (AssetBrowserViewMode::List, "asset-browser-list.png"),
    ] {
        app.world_mut()
            .resource_mut::<EditorSettings>()
            .asset_browser_view_mode = mode;
        for _ in 0..90 {
            app.update();
            std::thread::sleep(std::time::Duration::from_millis(16));
        }
        let mut rgba = read_texture(&mut app, target.clone());
        for pixel in rgba.chunks_exact_mut(4) {
            pixel.swap(0, 2);
        }
        let output = crate::gpu::gpu_snapshot_dir(".local/validation").join(filename);
        image::save_buffer(output, &rgba, 320, 768, image::ColorType::Rgba8).unwrap();
        // 同名资产在两种模式都要有可见文字。卡片必须展示刚才实际烘焙的两张图，列表须收起它们。
        let world = app.world_mut();
        let mut labels = world.query_filtered::<(&Text, &ComputedNode), With<SceneEditorAssetRowText>>();
        for entry in &world.resource::<EditorAssetCatalog>().entries {
            assert!(labels.iter(world).any(|(text, node)| !node.is_empty() && text.as_str() == entry.display_name),
                "{mode:?} 未显示 {}", entry.display_name);
        }
        let mut cards = world.query_filtered::<(&ImageNode, &ComputedNode), With<ThumbnailImage>>();
        for path in ["texture.png", "scene.gltf"] {
            let ThumbnailResult::Ready(handle) = &world.resource::<ThumbnailCache>()[path].result else {
                panic!("{path} 缩略图缓存丢失");
            };
            let shown = cards.iter(world).any(|(image, node)| !node.is_empty() && image.image == *handle);
            assert_eq!(shown, mode == AssetBrowserViewMode::Thumbnails, "{mode:?} {path}");
        }
        frames.push(rgba);
    }
    assert!(frames[0] != frames[1], "切换缩略图后屏幕内容没有变化");

    fn read_texture(app: &mut App, target: Handle<Image>) -> Vec<u8> {
        let image = app
            .world()
            .resource::<Assets<Image>>()
            .get(&target)
            .unwrap();
        let bytes_expected = image.width() as usize * image.height() as usize * 4;
        let (sender, receiver) = std::sync::mpsc::channel();
        app.world_mut().spawn(Readback::texture(target)).observe(
            move |event: On<ReadbackComplete>, mut commands: Commands| {
                let _ = sender.send(event.data.clone());
                commands.entity(event.entity).try_despawn();
            },
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            app.update();
            if let Ok(bytes) = receiver.try_recv() {
                assert_eq!(bytes.len(), bytes_expected);
                return bytes;
            }
            assert!(std::time::Instant::now() < deadline, "GPU回读超时");
            std::thread::sleep(std::time::Duration::from_millis(16));
        }
    }
}
