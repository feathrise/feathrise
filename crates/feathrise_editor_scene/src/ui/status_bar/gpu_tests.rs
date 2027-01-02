//! 正式底栏的离屏中文画面与真实鼠标回归；不创建原生窗口或写入用户配置。

use feathrise_editor_ui::UiInteraction;
use feathrise_editor_ui::InteractionButton;
use super::components::*;
use super::resources::EditorStatusBarState;
use super::types::StatusAction;
use super::*;
use crate::components::{
    SceneEditorSceneLoadingFill, SceneEditorSceneLoadingInputBlocker, SceneEditorSceneLoadingPanel,
    SceneEditorSceneLoadingPercent, SceneEditorRoot, SceneLoadingRecoveryButton,
};
use crate::resources::{SceneEditorNumericScrubMouseGuard, SceneEditorState, SceneLoadingRecovery};
use crate::ui::{scene_loading, scene_loading_recovery, test_support::provide_gpu_pointer};
use crate::ui::scene::FONT_PATH;
use crate::ui::theme as colors;
use bevy::ecs::system::RunSystemOnce;
use bevy::input::ButtonState;
use bevy::input::mouse::{MouseScrollUnit, MouseWheel};
use bevy::render::gpu_readback::{Readback, ReadbackComplete};
use bevy::render::render_resource::{TextureFormat, TextureUsages};
use bevy::text::FontSourceTemplate;
use bevy::window::{ExitCondition, PrimaryWindow};
use bevy::winit::WinitPlugin;
use feathrise_editor_core::EditorSettings;
use feathrise_editor_core::EditorColorTheme;
use feathrise_scene_core::state::{ScenePhase, LoadingProgress, LoadingStage, PendingSceneTransition};
use sha2::{Digest, Sha256};
use std::{fs::OpenOptions, path::PathBuf, time::{Duration, Instant}};

#[derive(Resource)]
struct ReportDirectory(PathBuf);

#[derive(Resource)]
struct FixtureFont {
    handle: Handle<Font>,
    sha256: String,
    bytes: usize,
}

/// 精简GPU夹具没有宿主资源绑定；直接登记正式SDK字体，再交给原Text/Parley排版与绘制。
fn use_fixture_font(font: Res<FixtureFont>, mut texts: Query<&mut TextFont>) {
    for mut text in &mut texts {
        if text.font != font.handle.clone().into() { text.font = font.handle.clone().into(); }
    }
}

/// 显式GPU验收只写本轮独占目录，不能继续覆盖.local中的历史图片。
fn report_directory(case: &str) -> PathBuf {
    let root = PathBuf::from(std::env::var_os("FEATHRISE_STATUS_UI_GPU_REPORT")
        .expect("显式指定本轮FEATHRISE_STATUS_UI_GPU_REPORT绝对目录"));
    assert!(root.is_absolute());
    if !root.exists() {
        std::fs::create_dir_all(root.parent().unwrap()).unwrap();
        std::fs::create_dir(&root).unwrap();
        let owner = serde_json::json!({"fixture":"status-dialog-ui-v2","pid":std::process::id()});
        serde_json::to_writer(OpenOptions::new().write(true).create_new(true).open(root.join("owner.json")).unwrap(), &owner).unwrap();
    }
    let owner: serde_json::Value = serde_json::from_slice(&std::fs::read(root.join("owner.json")).unwrap()).unwrap();
    assert_eq!(owner["fixture"], "status-dialog-ui-v2");
    assert_eq!(owner["pid"], std::process::id(), "不能复用旧进程的GPU报告");
    let output = root.join(case);
    std::fs::create_dir(&output).expect("每个GPU场景必须使用本轮新目录");
    output
}

#[derive(Resource)]
struct TestSurface {
    window: Entity,
    camera: Entity,
    target: Handle<Image>,
    pointer: Option<Vec2>,
    button: Option<ButtonState>,
}

#[derive(Component, Clone, Default)]
struct TestViewport;

#[derive(Component, Clone, Default)]
struct TestWorkbenchAction;

fn test_scene() -> impl Scene {
    bsn! {
        SceneEditorRoot
        // 与正式工作台相同，根节点由窗口定位。普通弹性子项会被未裁切的长场景名撑宽。
        Node { position_type: PositionType::Absolute, left: px(0), top: px(0),
            width: percent(100), height: percent(100), flex_direction: FlexDirection::Column }
        GlobalZIndex(420)
        BackgroundColor(colors::PANEL_BG)
        Children [
            Node { height: px(28), flex_shrink: 0.0, padding: UiRect::horizontal(px(12)), align_items: AlignItems::Center }
                BackgroundColor(colors::PANEL_BG_STRONG) Children [
                    Text("场景编辑器 · 状态栏验证")
                    TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(12) }
                    TextColor(colors::TEXT_PRIMARY)
                ]--
            TestViewport Node { width: percent(100), flex_grow: 1.0, min_height: px(0) }
                BackgroundColor(colors::MODEL_PREVIEW_BG)
                Children [
                    TestWorkbenchAction InteractionButton
                    Node { width: px(80), height: px(20), margin: UiRect::all(px(8)) }
                    BackgroundColor(colors::BUTTON_DEV_SMALL_NORMAL)
                ]--
            @footer()--
            @scene_loading::scene_loading_input_blocker()--
            @popup()
        ]
    }
}

/// 完整 app.update 中让正式拾取读取同尺寸测试窗口，原相机仍向离屏图像绘制。
fn provide_pointer(world: &mut World) {
    let mut surface = world.resource_mut::<TestSurface>();
    let Some(point) = surface.pointer else { return; };
    let (window, camera) = (surface.window, surface.camera);
    let button = surface.button.take().map(|state| (MouseButton::Left, state));
    provide_gpu_pointer(world, window, camera, point, button);
}

fn restore_target(surface: Res<TestSurface>, mut targets: Query<&mut bevy::camera::RenderTarget>) {
    if surface.pointer.is_some() {
        *targets.get_mut(surface.camera).unwrap() = surface.target.clone().into();
    }
}

fn frames(app: &mut App, count: usize) {
    for _ in 0..count {
        app.update();
        std::thread::sleep(Duration::from_millis(16));
    }
}

fn entity<Marker: Component>(app: &mut App) -> Entity {
    let world = app.world_mut();
    world
        .query_filtered::<Entity, With<Marker>>()
        .single(world)
        .unwrap()
}

fn bounds(app: &App, entity: Entity) -> Rect {
    Rect::from_center_size(
        app.world()
            .get::<UiGlobalTransform>(entity)
            .unwrap()
            .translation,
        app.world().get::<ComputedNode>(entity).unwrap().size(),
    )
}

fn button(app: &mut App, action: StatusAction) -> Entity {
    let world = app.world_mut();
    world
        .query::<(Entity, &StatusButton)>()
        .iter(world)
        .find(|(_, button)| button.0 == action)
        .unwrap()
        .0
}

fn pointer(app: &mut App, point: Vec2) {
    app.world_mut().resource_mut::<TestSurface>().pointer = Some(point);
    frames(app, 3);
}

fn mouse(app: &mut App, state: ButtonState) {
    app.world_mut().resource_mut::<TestSurface>().button = Some(state);
    frames(app, 1);
}

#[track_caller]
fn click(app: &mut App, target: Entity) {
    let point = bounds(app, target).center();
    pointer(app, point);
    mouse(app, ButtonState::Pressed);
    let world = app.world();
    let surface = world.resource::<TestSurface>();
    assert_eq!(
        world.get::<UiInteraction>(target), Some(&UiInteraction::Pressed),
        "正式鼠标必须命中底栏按钮 {target:?}，按下位置 {point:?}，按钮 {:?}，鼠标 {:?}，视口 {:?}，实际命中 {:?}",
        bounds(app, target),
        world.get::<Window>(surface.window).unwrap().physical_cursor_position(),
        world.get::<Camera>(surface.camera).unwrap().physical_viewport_rect(),
        world.resource::<bevy::picking::hover::HoverMap>().get(&bevy::picking::pointer::PointerId::Mouse),
    );
    mouse(app, ButtonState::Released);
    frames(app, 2);
}

fn snapshot(app: &mut App, name: &str) {
    let target = app.world().resource::<TestSurface>().target.clone();
    let image = app
        .world()
        .resource::<Assets<Image>>()
        .get(&target)
        .unwrap();
    let (width, height) = (image.width(), image.height());
    let (sender, receiver) = std::sync::mpsc::channel();
    app.world_mut().spawn(Readback::texture(target)).observe(
        move |event: On<ReadbackComplete>, mut commands: Commands| {
            let _ = sender.send(event.data.clone());
            commands.entity(event.entity).try_despawn();
        },
    );
    let started = Instant::now();
    let mut bytes = loop {
        app.update();
        if let Ok(bytes) = receiver.try_recv() {
            break bytes;
        }
        assert!(started.elapsed().as_secs() < 10, "底栏GPU回读超时");
        std::thread::sleep(Duration::from_millis(16));
    };
    assert_eq!(bytes.len(), width as usize * height as usize * 4);
    for pixel in bytes.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    // 失败也保留本次真实GPU图，不能只在断言成功后留下看似完整的证据。
    let output = app.world().resource::<ReportDirectory>().0.clone();
    let captured = image::RgbaImage::from_raw(width, height, bytes).unwrap();
    let mut file = OpenOptions::new().write(true).create_new(true).open(output.join(name)).unwrap();
    captured.write_to(&mut file, image::ImageFormat::Png).unwrap();
    let bytes = captured.as_raw();
    let popup = entity::<StatusPopup>(app);
    let visible = app.world().get::<Node>(popup).unwrap().display != Display::None;
    let surface = if visible { popup } else { entity::<StatusFooter>(app) };
    let rect = bounds(app, surface);
    let root = entity::<SceneEditorRoot>(app);
    assert!(
        rect.min.min_element() >= 0.0 && rect.max.x <= width as f32 && rect.max.y <= height as f32,
        "{name} 底栏或详情 {rect:?} 超出 {width}×{height} 窗口，根节点 {:?}",
        bounds(app, root),
    );
    let expected = app
        .world()
        .resource::<feathrise_editor_ui::EditorPalette>()
            .resolve(if visible { feathrise_editor_ui::colors::DIALOG_HEADER_BG } else { colors::PANEL_BG_STRONG })
        .to_srgba();
    let logical_scale = app
        .world()
        .get::<ComputedNode>(surface)
        .unwrap()
        .inverse_scale_factor();
    let sample = rect.min + Vec2::splat(4.0 / logical_scale); // 取样避开按UI倍率放大的圆角铜边。
    let offset = (sample.y as usize * width as usize + sample.x as usize) * 4;
    for (actual, expected) in
        bytes[offset..offset + 3]
            .iter()
            .zip([expected.red, expected.green, expected.blue])
    {
        assert!(
            (*actual as f32 - expected * 255.0).abs() <= 4.0,
            "主题背景没有采用：{name}"
        );
    }
    let mut glyph_pixels = 0;
    for vertical in rect.min.y as usize..rect.max.y as usize {
        for horizontal in rect.min.x as usize..rect.max.x as usize {
            let offset = (vertical * width as usize + horizontal) * 4;
            if bytes[offset] > 100 && bytes[offset + 1] > 100 && bytes[offset + 2] > 100 {
                glyph_pixels += 1;
            }
        }
    }
    assert!(glyph_pixels > 50, "中文诊断没有绘制：{name}");
    let mut chrome = if visible {
        let panel_node = app.world().get::<Node>(popup).unwrap();
        let shared = feathrise_editor_ui::dialog_panel_node();
        assert_eq!(panel_node.border, shared.border);
        assert_eq!(panel_node.border_radius, shared.border_radius);
        let root = entity::<SceneEditorRoot>(app);
        let root_node = app.world().get::<ComputedNode>(root).unwrap();
        let logical = root_node.size() * root_node.inverse_scale_factor();
        let compact = feathrise_editor_ui::dialog_uses_compact_layout(
            Vec2::new((logical.x - 16.).max(0.), (logical.y * 0.6).min(280.)));
        let header = entity::<StatusPopupHeader>(app);
        let footer = entity::<StatusPopupFooter>(app);
        let expected_header = if compact { feathrise_editor_ui::dialog_compact_header_node() }
            else { feathrise_editor_ui::dialog_header_node() };
        let expected_footer = if compact { feathrise_editor_ui::dialog_compact_footer_node() }
            else { feathrise_editor_ui::dialog_footer_node() };
        assert_eq!(app.world().get::<Node>(header).unwrap(), &expected_header);
        assert_eq!(app.world().get::<Node>(footer).unwrap(), &expected_footer);
        let body = entity::<StatusDetailScroll>(app);
        let body_rect = bounds(app, body);
        assert!(body_rect.width() > 0. && body_rect.height() > 0.);
        let world = app.world_mut();
        let labels = world.query::<(&StatusText, &Text)>().iter(world)
            .filter(|(role, _)| role.0 == super::types::StatusTextRole::Title)
            .map(|(_, value)| value.as_str().to_owned()).collect::<Vec<_>>();
        let title = match world.resource::<EditorSettings>().ui_locale {
            feathrise_editor_core::EditorLocalePreference::English => "Status Details",
            _ => "状态详情",
        };
        assert_eq!(labels, [title], "复制反馈不能替换对话框标题");
        let edge = rect.min + Vec2::new(0.5 / logical_scale, rect.height() * 0.5);
        let inner = Vec2::new(rect.min.x + 4. / logical_scale, edge.y);
        let at = |point: Vec2| (point.y as usize * width as usize + point.x as usize) * 4;
        let (edge_at, inner_at) = (at(edge), at(inner));
        let border = &bytes[edge_at..edge_at + 3];
        let inside = &bytes[inner_at..inner_at + 3];
        assert!(border.iter().zip(inside).any(|(a, b)| a.abs_diff(*b) >= 2),
            "实际GPU外沿须有弱边界，不能退回无边框：{name}");
        assert!(border.iter().copied().max().unwrap() < 180,
            "实际外沿不能再画成高亮闭合框：{name}");
        serde_json::json!({"compact":compact,
            "panel":[rect.min.x,rect.min.y,rect.max.x,rect.max.y],
            "body":[body_rect.min.x,body_rect.min.y,body_rect.max.x,body_rect.max.y],
            "border_pixels":border,"inner_pixels":inside,
            "header_min_height":format!("{:?}",expected_header.min_height),
            "footer_min_height":format!("{:?}",expected_footer.min_height)})
    } else { serde_json::json!({}) };
    if app.world().resource::<SceneEditorState>().scene_transition_in_progress {
        let viewport_entity = entity::<TestViewport>(app);
        let viewport = bounds(app, viewport_entity);
        let sample = Vec2::new(viewport.center().x, viewport.min.y + 4.0 / logical_scale);
        let offset = (sample.y as usize * width as usize + sample.x as usize) * 4;
        let expected = app.world().resource::<feathrise_editor_ui::EditorPalette>()
            .resolve(colors::MODEL_PREVIEW_BG).to_srgba();
        for (actual, expected) in bytes[offset..offset + 3].iter()
            .zip([expected.red, expected.green, expected.blue]) {
            assert!((*actual as f32 - expected * 255.0).abs() <= 4.0,
                "透明加载输入门不能覆盖工作区底色：{name}");
        }
    }
    let fixture = app.world().resource::<FixtureFont>();
    let font_handle = fixture.handle.clone();
    chrome["font"] = serde_json::json!({"source":"SDK NotoSansCJKsc-VF.otf",
        "sha256":fixture.sha256,"bytes":fixture.bytes,"handle":format!("{:?}",fixture.handle.id())});
    chrome["glyph_pixels"] = glyph_pixels.into();
    chrome["rgba_sha256"] = Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect::<String>().into();
    let world = app.world_mut();
    let glyphs = world.query::<(&StatusText, &Text, &TextFont, &bevy::text::TextLayoutInfo)>().iter(world)
        .filter(|(role, ..)| matches!(role.0, super::types::StatusTextRole::Title | super::types::StatusTextRole::Detail))
        .map(|(role, text, font, layout)| {
            assert_eq!(font.font, font_handle.clone().into(), "诊断必须使用夹具实际登记的SDK字体");
            if visible && role.0 == super::types::StatusTextRole::Title {
                assert!(layout.glyphs.len() >= 4, "中文标题须经过真实字形排版");
            }
            serde_json::json!({"role":format!("{:?}",role.0),"text_bytes":text.len(),"glyphs":layout.glyphs.len()})
        }).collect::<Vec<_>>();
    chrome["text_layouts"] = glyphs.into();
    chrome["passed"] = true.into(); // 只有本次像素、边界与实际字形断言全部完成后才发布成功。
    serde_json::to_writer_pretty(OpenOptions::new().write(true).create_new(true)
        .open(output.join(format!("{name}.json"))).unwrap(), &chrome).unwrap();
}

fn gpu_page(case: &str) -> App {
    let mut app = App::new();
    app.insert_resource(ReportDirectory(report_directory(case)));
    app.add_plugins(
        DefaultPlugins
            .build()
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
    .add_plugins(feathrise_editor_ui::EditorUiPlugin)
    .init_resource::<EditorSettings>()
    .init_resource::<SceneEditorNumericScrubMouseGuard>()
    .init_resource::<SceneLoadingRecovery>()
    .insert_resource(SceneEditorState {
        open: true,
        tool: crate::types::EditorTool::Raise,
        dirty: true,
        ..default()
    });
    let font_bytes = feathrise_runtime::app::default_font::DEFAULT_FONT_BYTES.to_vec();
    let sha256 = Sha256::digest(&font_bytes).iter().map(|byte| format!("{byte:02x}")).collect();
    let bytes = font_bytes.len();
    let handle = app.world_mut().resource_mut::<Assets<Font>>().add(Font::from_bytes(font_bytes));
    app.insert_resource(FixtureFont { handle, sha256, bytes })
        .add_systems(Update, use_fixture_font);
    install(&mut app);
    crate::ui::theme::install(&mut app);
    app.add_systems(First, provide_pointer.before(bevy::picking::PickingSystems::Input))
    .add_systems(
        PreUpdate,
        restore_target
            .after(feathrise_editor_ui::UiInteractionSystems::Sync)
            .after(feathrise_editor_ui::update_editor_button_clicks)
            .after(systems::track_pointer),
    )
    .add_systems(
        Update,
        (
            scene_loading_recovery::handle_recovery_buttons.in_set(crate::SceneEditorSystemSet::Input),
            crate::ui::numeric_scrub_mouse_guard::update_scene_editor_numeric_scrub_mouse_guard,
        ),
    )
    .add_systems(
        PostUpdate,
        (scene_loading::sync_scene_loading, scene_loading_recovery::sync_recovery_buttons)
            .chain().before(systems::observe_status),
    );
    app.finish();
    app.cleanup();
    let window = app
        .world_mut()
        .spawn((
            Window {
                focused: true,
                ..default()
            },
            PrimaryWindow,
        ))
        .id();
    app.world_mut()
        .get_mut::<Window>(window)
        .unwrap()
        .resolution
        .set_physical_resolution(1280, 720);
    let mut image = Image::new_target_texture(1280, 720, TextureFormat::Bgra8UnormSrgb, None);
    image.texture_descriptor.usage |= TextureUsages::COPY_SRC;
    let target = app.world_mut().resource_mut::<Assets<Image>>().add(image);
    let camera = app
        .world_mut()
        .spawn((Camera2d, bevy::camera::RenderTarget::from(target.clone())))
        .id();
    app.insert_resource(TestSurface {
        window,
        camera,
        target,
        pointer: None,
        button: None,
    });
    app.world_mut()
        .run_system_once::<_, (), _>(test_scene.spawn())
        .unwrap();
    let root = entity::<SceneEditorRoot>(&mut app);
    app.world_mut()
        .entity_mut(root)
        .insert(bevy::ui::UiTargetCamera(camera));
    frames(&mut app, 16);
    app
}

fn recovery_button(app: &mut App, action: SceneLoadingRecoveryButton) -> Entity {
    let world = app.world_mut();
    world.query::<(Entity, &SceneLoadingRecoveryButton)>().iter(world)
        .find(|(_, button)| **button == action).unwrap().0
}

fn resize(app: &mut App, width: u32, height: u32, scale: f32) {
    let surface = app.world().resource::<TestSurface>();
    let (window, target) = (surface.window, surface.target.clone());
    let mut image = Image::new_target_texture(width, height, TextureFormat::Bgra8UnormSrgb, None);
    image.texture_descriptor.usage |= TextureUsages::COPY_SRC;
    app.world_mut().resource_mut::<Assets<Image>>().insert(target.id(), image).unwrap();
    app.world_mut().get_mut::<Window>(window).unwrap().resolution.set_physical_resolution(width, height);
    app.world_mut().resource_mut::<UiScale>().0 = scale;
    frames(app, 5);
}

fn clear_recovery_request(app: &mut App) {
    // 本夹具只核对正式按钮产生的请求，不安装退役系统或触碰真实场景与资产。
    let mut recovery = app.world_mut().resource_mut::<SceneLoadingRecovery>();
    recovery.request = None;
    recovery.epoch = recovery.epoch.wrapping_add(1);
}

#[test]
#[ignore = "显式执行真实GPU加载底栏与鼠标恢复入口；不加载场景、不推进回收事务"]
fn status_bar_gpu_loading_progress_failure_and_recovery_remain_accessible() {
    let mut app = gpu_page("loading");
    let viewport = entity::<TestViewport>(&mut app);
    let footer = entity::<StatusFooter>(&mut app);
    let content = entity::<StatusFooterContent>(&mut app);
    let panel = entity::<SceneEditorSceneLoadingPanel>(&mut app);
    let blocker = entity::<SceneEditorSceneLoadingInputBlocker>(&mut app);
    let author_button = entity::<TestWorkbenchAction>(&mut app);
    let original = (bounds(&app, viewport), bounds(&app, footer));
    let world = app.world_mut();
    let node_count = world.query::<&Node>().iter(world).count();
    let map = feathrise_scene_content::SceneId::parse("MAP-gpu-loading").unwrap();
    let target_name = "用于加载底栏验收的中文场景".repeat(4);
    let transition = PendingSceneTransition::editor_scene(ScenePhase::Active, target_name.clone());
    let mut progress = LoadingProgress::for_transition(&transition);
    progress.stage = LoadingStage::CriticalAssets;
    progress.completed = 76;
    progress.total = 100;
    progress.label = "关键资源准备 · 76 / 100".into();
    {
        let mut editor = app.world_mut().resource_mut::<SceneEditorState>();
        editor.selected_scene_id = Some(map.clone());
        editor.scene_transition_in_progress = true;
    }
    app.insert_resource(progress);
    frames(&mut app, 5);
    assert_eq!(app.world().get::<Node>(content).unwrap().display, Display::None);
    assert_eq!(app.world().get::<Node>(panel).unwrap().display, Display::Flex);
    assert!(app.world().get::<InteractionButton>(blocker).is_none(), "纯输入门不得触发普通按钮的整片背景反馈");
    let fill = entity::<SceneEditorSceneLoadingFill>(&mut app);
    let percent = entity::<SceneEditorSceneLoadingPercent>(&mut app);
    assert_eq!(app.world().get::<Node>(fill).unwrap().width, bevy::ui::Val::Percent(58.0));
    assert!(app.world().get::<Text>(percent).unwrap().starts_with("58%"));
    assert_eq!((bounds(&app, viewport), bounds(&app, footer)), original);
    let cancel = recovery_button(&mut app, SceneLoadingRecoveryButton::Cancel);
    let retry = recovery_button(&mut app, SceneLoadingRecoveryButton::Retry);
    assert_eq!(app.world().get::<Node>(retry).unwrap().display, Display::None);
    let author_position = bounds(&app, author_button).center();
    pointer(&mut app, author_position);
    assert_eq!(app.world().get::<UiInteraction>(author_button), Some(&UiInteraction::None));
    mouse(&mut app, ButtonState::Pressed);
    assert_eq!(app.world().get::<UiInteraction>(blocker), Some(&UiInteraction::Pressed));
    assert_eq!(app.world().get::<UiInteraction>(author_button), Some(&UiInteraction::None));
    for theme in [EditorColorTheme::NeutralGray, EditorColorTheme::GraphiteBlue, EditorColorTheme::WarmCopper] {
        app.world_mut().resource_mut::<EditorSettings>().editor_color_theme = theme;
        frames(&mut app, 5);
        snapshot(&mut app, &format!("editor-loading-58-{theme:?}.png"));
    }
    mouse(&mut app, ButtonState::Released);
    frames(&mut app, 2);
    let toggle = button(&mut app, StatusAction::Toggle);
    let close = button(&mut app, StatusAction::Close);
    click(&mut app, toggle);
    assert!(app.world().resource::<EditorStatusBarState>().popup_open);
    let detail = &app.world().resource::<EditorStatusBarState>().detail;
    assert!(detail.contains(&target_name) && detail.contains("关键资源准备") && detail.contains("58%"));
    assert_eq!((bounds(&app, viewport), bounds(&app, footer)), original);
    snapshot(&mut app, "editor-loading-58-details.png");
    click(&mut app, close);
    click(&mut app, cancel);
    let request = app.world().resource::<SceneLoadingRecovery>().request.as_ref().unwrap();
    assert_eq!(request.scene_id, map);
    assert!(!request.retry && !request.returning);
    assert!(app.world().resource::<SceneEditorState>().dirty);
    assert_eq!((bounds(&app, viewport), bounds(&app, footer)), original);
    clear_recovery_request(&mut app);
    let failure = format!("地形资源加载失败：{}\n完整尾部证据：草稿已保留", "很长的中文资产目录/terrain.glb\n".repeat(40));
    {
        let mut progress = app.world_mut().resource_mut::<LoadingProgress>();
        progress.stage = LoadingStage::Failed;
        progress.label = failure.clone();
    }
    frames(&mut app, 4);
    assert_eq!(app.world().get::<Node>(retry).unwrap().display, Display::Flex);
    click(&mut app, toggle);
    assert!(app.world().resource::<EditorStatusBarState>().popup_open);
    assert!(app.world().resource::<EditorStatusBarState>().detail.contains(&failure));
    snapshot(&mut app, "editor-loading-failed-details.png");
    click(&mut app, close);
    click(&mut app, retry);
    let request = app.world().resource::<SceneLoadingRecovery>().request.as_ref().unwrap();
    assert_eq!(request.scene_id, map);
    assert!(request.retry && !request.returning);
    clear_recovery_request(&mut app);
    resize(&mut app, 640, 360, 1.5);
    snapshot(&mut app, "editor-loading-failed-narrow-bar-150.png");
    let narrow = (bounds(&app, viewport), bounds(&app, footer));
    click(&mut app, toggle);
    assert!(app.world().resource::<EditorStatusBarState>().popup_open);
    assert_eq!((bounds(&app, viewport), bounds(&app, footer)), narrow);
    snapshot(&mut app, "editor-loading-failed-narrow-150.png");
    click(&mut app, close);
    click(&mut app, retry);
    assert!(app.world().resource::<SceneLoadingRecovery>().request.as_ref().unwrap().retry);
    clear_recovery_request(&mut app);
    {
        let mut progress = app.world_mut().resource_mut::<LoadingProgress>();
        progress.stage = LoadingStage::CriticalAssets;
        progress.label = "关键资源准备 · 76 / 100".into();
    }
    frames(&mut app, 4);
    snapshot(&mut app, "editor-loading-58-narrow-150.png");
    click(&mut app, cancel);
    assert!(!app.world().resource::<SceneLoadingRecovery>().request.as_ref().unwrap().retry);
    assert_eq!((bounds(&app, viewport), bounds(&app, footer)), narrow);
    app.world_mut().resource_mut::<SceneEditorState>().scene_transition_in_progress = false;
    app.world_mut().remove_resource::<LoadingProgress>();
    frames(&mut app, 4);
    assert_eq!(app.world().get::<Node>(content).unwrap().display, Display::Flex);
    assert_eq!(app.world().get::<Node>(panel).unwrap().display, Display::None);
    assert_eq!(app.world().get::<Node>(blocker).unwrap().display, Display::None);
    assert_eq!((bounds(&app, viewport), bounds(&app, footer)), narrow);
    let world = app.world_mut();
    assert_eq!(world.query::<&Node>().iter(world).count(), node_count);
    assert!(world.resource::<SceneEditorState>().dirty);
    assert!(!world.resource::<SceneEditorState>().save_requested);
}

#[test]
#[ignore = "离屏检查删除等待中的正式底栏和详情，不运行文件事务"]
fn status_bar_gpu_pending_scene_deletion() {
    use crate::resources::SceneDeletionTask;
    use crate::types::{SceneDeletionMode, SceneDeletionPlan, SceneDeletionRequest};
    use feathrise_editor_core::EditorLocalePreference::{Chinese, English};
    let mut app = gpu_page("deletion");
    let target = feathrise_scene_content::SceneId::parse("SCENE-1234567890123").unwrap();
    let editor = &mut *app.world_mut().resource_mut::<SceneEditorState>();
    editor.dirty = false;
    // 上次成功和当前等待来自两个不同目标，回执不能冒充这次任务已经完成。
    editor.status = "场景“旧场景” [SCENE-previous]已直接删除；文件不可恢复".into();
    editor.record_operation_result(
        crate::types::EditorStatusOperation::SceneDelete,
        &crate::types::EditorStatusTarget::new("SCENE-previous", "旧场景"),
        crate::types::EditorStatusKind::Success,
    );
    editor.status = "正在等待场景资源退出".into();
    app.insert_resource(SceneDeletionTask {
        pending_start: Some(SceneDeletionPlan {
            request: SceneDeletionRequest { scene_id: target.clone(), display_name: "1 副本".into(), folder: format!("scenes/{target}") },
            safe_active_scene_id: None, mode: SceneDeletionMode::Permanent,
        }),
        ..default()
    });
    for (locale, language) in [(Chinese, "zh"), (English, "en")] {
        app.world_mut().resource_mut::<EditorSettings>().ui_locale = locale;
        for (width, height) in [(1920, 1080), (960, 640)] {
            resize(&mut app, width, height, 1.);
            snapshot(&mut app, &format!("{language}-{width}.png"));
            // 文本实体可以超出父节点并被硬裁。以实际排版宽度对照承担裁切的栏位。
            let world = app.world_mut();
            let mut columns = 0;
            for (role, text, layout, parent) in world.query::<(&StatusText, &Text, &bevy::text::TextLayoutInfo, &ChildOf)>().iter(world) {
                use super::types::StatusTextRole::{Summary, Task};
                if !matches!(role.0, Summary | Task) { continue; }
                let available = world.get::<ComputedNode>(parent.parent()).unwrap().size().x;
                assert!(layout.size.x > 0. && layout.size.x <= available + 1., "{language} {width} {}: {} > {available}", text.as_str(), layout.size.x);
                if role.0 == Task {
                    assert!(text.contains("1 副本") && !text.contains("SCENE-"));
                }
                columns += 1;
            }
            assert_eq!(columns, 2);
            let toggle = button(&mut app, StatusAction::Toggle);
            click(&mut app, toggle);
            let state = app.world().resource::<EditorStatusBarState>();
            assert!(state.popup_open && state.task.contains(target.as_str()));
            assert!(state.detail.contains("SCENE-previous") && state.detail.contains(target.as_str()));
            if language == "en" {
                assert!(state.detail.contains("Permanently deleted") && state.detail.contains("Delete permanently"), "{}", state.detail);
            }
            snapshot(&mut app, &format!("{language}-{width}-details.png"));
            let close = button(&mut app, StatusAction::Close);
            click(&mut app, close);
            // 同一笔操作进入后台仍须辨明直接删除和放入回收站。此处仅投影任务，不操作文件。
            let mut deletion = app.world_mut().resource_mut::<SceneDeletionTask>();
            let plan = deletion.pending_start.take().unwrap();
            deletion.feedback_target = Some((plan.mode, crate::types::EditorStatusTarget::new(
                plan.request.scene_id.as_str(), &plan.request.display_name,
            )));
            deletion.task = Some(super::feedback_tests::ready_result((1, Err("仅测试任务投影".into()))));
            app.world_mut().resource_mut::<SceneEditorState>().status = "正在后台执行直接删除：场景“1 副本”".into();
            snapshot(&mut app, &format!("{language}-{width}-running.png"));
            let state = app.world().resource::<EditorStatusBarState>();
            let action = if language == "en" { "Delete permanently" } else { "直接删除" };
            assert!(state.task.starts_with(action) && state.task.contains(target.as_str()), "{}", state.task);
            assert!(state.task_summary.as_ref().unwrap().contains("1 副本"));
            app.insert_resource(SceneDeletionTask { pending_start: Some(plan), ..default() });
            app.world_mut().resource_mut::<SceneEditorState>().status = "正在等待场景资源退出".into();
        }
    }
}

#[test]
#[ignore = "显式执行离屏底栏与详情画面；不启动原生窗口或操作系统剪贴板"]
fn status_bar_gpu_official_pointer_three_themes_and_narrow_scale() {
    let mut app = gpu_page("details");
    let window = app.world().resource::<TestSurface>().window;
    let viewport = entity::<TestViewport>(&mut app);
    let footer = entity::<StatusFooter>(&mut app);
    let original = (bounds(&app, viewport), bounds(&app, footer));
    let world = app.world_mut();
    let node_count = world.query::<&Node>().iter(world).count();
    let error = format!(
        "场景保存失败：无法写入中文路径\n{}\n完整尾部证据：原草稿保留",
        "目录/包含空格的文件节点\n".repeat(40)
    );
    app.world_mut()
        .resource_mut::<SceneEditorState>()
        .cancel_close_with_error(error.clone());
    frames(&mut app, 3);
    let toggle = button(&mut app, StatusAction::Toggle);
    click(&mut app, toggle);
    assert!(app.world().resource::<EditorStatusBarState>().popup_open);
    assert!(
        app.world()
            .resource::<EditorStatusBarState>()
            .detail
            .contains(&error)
    );
    assert_eq!((bounds(&app, viewport), bounds(&app, footer)), original);
    for theme in [
        EditorColorTheme::NeutralGray,
        EditorColorTheme::GraphiteBlue,
        EditorColorTheme::WarmCopper,
    ] {
        app.world_mut()
            .resource_mut::<EditorSettings>()
            .editor_color_theme = theme;
        frames(&mut app, 5);
        snapshot(&mut app, &format!("editor-status-{theme:?}.png"));
    }
    let body = entity::<StatusDetailScroll>(&mut app);
    let point = bounds(&app, body).center();
    pointer(&mut app, point);
    app.world_mut().write_message(MouseWheel {
        unit: MouseScrollUnit::Line,
        x: 0.0,
        y: -3.0,
        window,
        phase: bevy::input::touch::TouchPhase::Moved,
    });
    frames(&mut app, 2);
    assert!(app.world().get::<ScrollPosition>(body).unwrap().y > 0.0);
    assert!(
        app.world()
            .resource::<SceneEditorNumericScrubMouseGuard>()
            .blocked()
    );
    let scroll = app.world().get::<ScrollPosition>(body).unwrap().y;
    app.world_mut().resource_mut::<SceneEditorState>().status = "普通后台预览更新".into();
    frames(&mut app, 2);
    assert_eq!(app.world().get::<ScrollPosition>(body).unwrap().y, scroll);
    assert!(
        app.world()
            .resource::<EditorStatusBarState>()
            .retained
            .is_some()
    );
    let close = button(&mut app, StatusAction::Close);
    click(&mut app, close);
    assert!(!app.world().resource::<EditorStatusBarState>().popup_open);
    assert_eq!((bounds(&app, viewport), bounds(&app, footer)), original);
    resize(&mut app, 640, 360, 1.5);
    let original = (bounds(&app, viewport), bounds(&app, footer));
    click(&mut app, toggle);
    assert!(app.world().resource::<EditorStatusBarState>().popup_open);
    assert_eq!((bounds(&app, viewport), bounds(&app, footer)), original);
    snapshot(&mut app, "editor-status-narrow-150.png");
    let world = app.world_mut();
    assert_eq!(world.query::<&Node>().iter(world).count(), node_count);
    assert!(world.resource::<SceneEditorState>().dirty);
    assert!(!world.resource::<SceneEditorState>().save_requested);
}
