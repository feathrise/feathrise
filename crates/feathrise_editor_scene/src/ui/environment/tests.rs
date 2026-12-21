//! 使用真实环境页、公共数值控件和方案模拟参数验证作用域。

use bevy::app::{HierarchyPropagatePlugin, PropagateSet};
use bevy::camera::{ComputedCameraValues, RenderTargetInfo, Viewport};
use bevy::prelude::*;
use bevy::ui::{
    ComputedUiRenderTargetInfo, ComputedUiTargetCamera, ui_layout_system, ui_surface::UiSurface,
    update::propagate_ui_target_cameras,
};
use feathrise_atmosphere::{
    AuthoredSkyboxPhase, AuthoredSkyboxStatus, WeatherDebugOverride, WeatherState, WorldClock,
    WorldEnvironmentModifiers,
};
use feathrise_editor_ui::*;

use super::{
    EnvironmentPageState, handle_environment_library_buttons,
    library::{EnvironmentPage, LibraryButton, SourceChoice}, sync_editor_environment_text, sync_environment_library,
};
use feathrise_editor_scene_model::environment::panel::{EnvironmentMapControls, EnvironmentSidebarText, EnvironmentTextField};
use crate::authoring::*;
use crate::authoring::environment_library::EnvironmentLibraryEditRequest;
use crate::components::{SceneEditorActionButton, SceneEditorCamera, SceneEditorRightPanelScroll};
use crate::resources::SceneEditorState;
use crate::ui::sidebars::{EditorRightSidebarTab, SceneEditorSidebarState};
use crate::world_environment_controls::*;

#[derive(Resource)]
struct TestFont(Handle<Font>);

fn page() -> (App, Entity) {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin::default(),
        bevy::scene::ScenePlugin,
        bevy::text::TextPlugin,
        bevy::transform::TransformPlugin,
        EditorUiPlugin,
    ));
    app.init_resource::<UiSurface>()
        .insert_resource(UiScale(1.0))
        .init_resource::<feathrise_editor_core::EditorSettings>()
        .init_resource::<ButtonInput<KeyCode>>()
        .init_resource::<ButtonInput<MouseButton>>()
        .init_resource::<WorldClock>()
        .init_resource::<WorldEnvironmentModifiers>()
        .init_resource::<WeatherDebugOverride>()
        .init_resource::<WeatherState>()
        .init_resource::<CelestialNumericInputState>()
        .init_resource::<super::SharedEnvironment>()
        .init_asset::<Image>()
        .init_resource::<EnvironmentNumericInputState>()
        .init_resource::<GlobalEnvironmentSaveTask>()
        .init_resource::<SimulationInputState>()
        .init_resource::<EnvironmentPageState>()
        .add_message::<NumericInputSetValue>()
        .init_resource::<crate::ui::file_manager::FileManagerState>()
        .add_message::<EnvironmentLibraryEditRequest>();
    app.init_resource::<SceneEditorSidebarState>();
    app.world_mut()
        .resource_mut::<SceneEditorSidebarState>()
        .right = EditorRightSidebarTab::Environment;
    let mut draft = test_heightfield_draft(vec![0; 121].into());
    draft.manifest.display_name = "环境测试场景".into();
    draft.manifest.environment.skybox_path =
        Some("skyboxes/长中文目录/用于环境加载测试的天空Cube.ktx2".into());
    let scene_id = draft.scene_id.clone();
    app.insert_resource(SceneEditorState {
        open: true,
        selected_scene_id: Some(scene_id),
        ..default()
    })
    .insert_resource(EditorAuthoringSession {
        draft: Some(draft),
        ..default()
    })
    .insert_resource(GlobalEnvironmentAuthoringState {
        initialized: true,
        ..default()
    });
    app.world_mut().resource_mut::<WorldClock>().set_hour(12.0);
    {
        let mut global = app.world_mut().resource_mut::<GlobalEnvironmentAuthoringState>();
        global.draft.library = feathrise_scene_content::WorldEnvironmentLibrary::default()
            .with_legacy_default(&global.draft.celestial_lighting);
        global.selected_environment_id = Some(global.draft.library.default_profile_id.clone());
    }
    app.add_systems(Startup, super::scene::environment_page.spawn());
    app.add_systems(
        Update,
        (
            setup_environment_numeric_inputs,
            setup_celestial_numeric_inputs,
            setup_world_environment_controls,
            setup_world_environment_slider_layout,
            handle_environment_library_buttons,
            super::refresh_shared_environment,
            sync_environment_numeric_inputs,
            sync_library_sky_inputs,
            sync_celestial_controls,
            sync_world_environment_controls,
            sync_editor_environment_text,
            sync_environment_library,
            super::sync_inspector,
            super::sync_profile_cards,
        )
            .chain()
            .after(EditorUiSystemSet::NumericInput),
    );
    app.add_plugins((
        HierarchyPropagatePlugin::<ComputedUiTargetCamera>::new(PostUpdate),
        HierarchyPropagatePlugin::<ComputedUiRenderTargetInfo>::new(PostUpdate),
    ));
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
            ui_layout_system,
        )
            .chain(),
    );
    let font = app
        .world_mut()
        .resource_mut::<Assets<Font>>()
        .add(Font::from_bytes(
            feathrise_runtime::app::default_font::DEFAULT_FONT_BYTES.to_vec(),
        ));
    app.insert_resource(TestFont(font));
    app.world_mut().spawn((
        Camera2d,
        Camera {
            computed: ComputedCameraValues {
                target_info: Some(RenderTargetInfo {
                    physical_size: UVec2::splat(4096),
                    scale_factor: 1.0,
                }),
                ..default()
            },
            viewport: Some(Viewport {
                physical_size: UVec2::splat(4096),
                ..default()
            }),
            ..default()
        },
    ));
    app.update();
    let world = app.world_mut();
    let root = world
        .query_filtered::<Entity, With<SceneEditorRightPanelScroll>>()
        .single(world)
        .unwrap();
    let host = world
        .spawn(Node {
            width: px(340),
            height: px(400),
            min_width: px(0),
            flex_direction: FlexDirection::Column,
            ..default()
        })
        .id();
    world.entity_mut(root).insert(ChildOf(host));
    world.get_mut::<Node>(root).unwrap().display = Display::Flex;
    settle(&mut app);
    (app, host)
}

fn settle(app: &mut App) {
    for _ in 0..6 {
        app.update();
        let font = app.world().resource::<TestFont>().0.clone();
        let world = app.world_mut();
        for mut text in world.query::<&mut TextFont>().iter_mut(world) {
            if text.font != font.clone().into() {
                text.font = font.clone().into();
            }
        }
    }
    app.update();
}

fn text(app: &mut App, field: EnvironmentTextField) -> String {
    let world = app.world_mut();
    world
        .query::<(&EnvironmentSidebarText, &Text)>()
        .iter(world)
        .find(|(marker, _)| marker.0 == field)
        .unwrap()
        .1
        .0
        .clone()
}

fn scene_display(app: &mut App) -> Display {
    let world = app.world_mut();
    world
        .query_filtered::<&Node, With<EnvironmentMapControls>>()
        .single(world)
        .unwrap()
        .display
}

fn author(app: &App) -> (String, String, String, usize, usize, u64, u64, bool, bool) {
    let world = app.world();
    let session = world.resource::<EditorAuthoringSession>();
    let global = world.resource::<GlobalEnvironmentAuthoringState>();
    let settings = world.resource::<feathrise_editor_core::EditorSettings>();
    let settings_snapshot = format!(
        "{}|{}|{}|{}|{}",
        settings.environment.world_time_paused,
        settings
            .scene_editor_scrub_sensitivities
            .get(feathrise_editor_core::SceneEditorScrubField::SkyboxBrightness),
        settings
            .scene_editor_scrub_sensitivities
            .get(feathrise_editor_core::SceneEditorScrubField::EnvironmentDiffuseIntensity),
        settings
            .scene_editor_scrub_sensitivities
            .get(feathrise_editor_core::SceneEditorScrubField::EnvironmentSpecularIntensity),
        settings
            .scene_editor_scrub_sensitivities
            .get(feathrise_editor_core::SceneEditorScrubField::SkyboxYaw)
    );
    (
        serde_json::to_string(&session.draft.as_ref().map(|draft| &draft.manifest)).unwrap(),
        serde_json::to_string(&global.draft).unwrap(),
        settings_snapshot,
        session.undo.len(),
        session.redo.len(),
        session.revision,
        session.environment_revision,
        global.dirty,
        world.resource::<SceneEditorState>().dirty,
    )
}

#[test]
fn environment_skybox_confirmation_rechecks_project_scene_page_and_profile() {
    use crate::ui::file_manager::{PickedSkybox, SkyboxTarget};
    use feathrise_scene_content::SceneId;
    let (mut app, _) = page();
    app.add_message::<PickedSkybox>()
        .add_systems(Update, crate::authoring::environment_library::apply_picked_skybox.after(handle_environment_library_buttons));
    let scene = app.world().resource::<SceneEditorState>().selected_scene_id.clone().unwrap();
    let profile = app.world().resource::<GlobalEnvironmentAuthoringState>().selected_environment_id.clone().unwrap();
    let before = author(&app);
    let send = |app: &mut App, context, target| {
        app.world_mut().write_message(PickedSkybox { context, target, path: "sky/late.ktx2".into() });
        app.update();
    };
    send(&mut app, 1, SkyboxTarget::Scene(scene.clone())); // 已退役的工程。
    send(&mut app, 0, SkyboxTarget::Scene(SceneId("other-scene".into())));
    send(&mut app, 0, SkyboxTarget::Profile(profile)); // 已切回场景页。
    app.world_mut().resource_mut::<EnvironmentPageState>().page = EnvironmentPage::Library;
    send(&mut app, 0, SkyboxTarget::Scene(scene));
    send(&mut app, 0, SkyboxTarget::Profile("other-profile".into()));
    assert_eq!(author(&app), before);
}

#[test]
fn environment_domains_keep_one_scroll_host_and_original_controls() {
    let (mut app, _) = page();
    let before = author(&app);
    let world = app.world_mut();
    assert_eq!(
        world
            .query_filtered::<Entity, With<SceneEditorRightPanelScroll>>()
            .iter(world)
            .count(),
        1
    );
    assert_eq!(
        world
            .query_filtered::<Entity, With<NumericInputRoot>>()
            .iter(world)
            .count(),
        29
    );
    for label in [
        "场景环境",
        "当前使用：场景自身",
        "选择资源",
        "清除资源",
        "天空与环境光",
        "太阳与月光",
        "时间与天气",
        "背景风",
        "全局环境库",
        "工程方案",
    ] {
        assert_eq!(
            world
                .query::<&Text>()
                .iter(world)
                .filter(|text| text.as_str() == label)
                .count(),
            1
        );
    }
    assert_eq!(world.query::<(&EnvironmentSidebarText, &crate::ui::status_bar::PanelStatusText)>()
        .iter(world).filter(|(field, _)| field.0 == EnvironmentTextField::SceneFeedback).count(), 1,
        "原场景反馈实体保留，改由底栏统一呈现");
    for action in [
        crate::types::EditorAction::SkyModeDynamic,
        crate::types::EditorAction::SkyModeSkybox,
    ] {
        assert_eq!(
            world
                .query::<&SceneEditorActionButton>()
                .iter(world)
                .filter(|marker| marker.0 == action)
                .count(),
            1
        );
    }
    assert_eq!(scene_display(&mut app), Display::Flex);
    settle(&mut app);
    assert_eq!(author(&app), before);
}

#[test]
fn environment_source_text_and_selection_follow_the_effective_source() {
    use feathrise_scene_content::SceneEnvironmentSource as Source;
    use super::inspector::Caption;
    let (mut app, _) = page();
    let id = app.world().resource::<GlobalEnvironmentAuthoringState>().draft.library.default_profile_id.clone();
    // 同一个方案既能是工程默认，也能被场景直接引用，显示身份必须能区分这两种选择。
    let caption = |world: &mut World, field: fn(&Caption) -> bool| {
        world.query::<(&Caption, &Text, &ComputedNode)>().iter(world)
            .find(|(kind, _, node)| field(kind) && !node.is_empty()).unwrap().1.0.clone()
    };
    for (source, choice, scope) in [
        (Source::Legacy, SourceChoice::Scene, "日月未覆盖项沿用工程基准"),
        (Source::Local, SourceChoice::Scene, "可编辑 · 仅影响当前场景"),
        (Source::InheritDefault, SourceChoice::ProjectDefault, "只读 · 随工程默认方案更新"),
        (Source::Shared(id), SourceChoice::Shared, "只读 · 跟随所引用的方案"),
        (Source::Shared("missing".into()), SourceChoice::Scene, "只读 · 引用的方案已缺失"),
        (Source::InheritDefault, SourceChoice::Scene, "只读 · 工程默认方案缺失"),
    ] {
        if source == Source::InheritDefault && choice == SourceChoice::Scene {
            app.world_mut().resource_mut::<GlobalEnvironmentAuthoringState>().draft.library.default_profile_id = "missing".into();
        }
        app.world_mut().resource_mut::<EditorAuthoringSession>().draft.as_mut().unwrap().manifest.environment.source = source;
        settle(&mut app);
        let world = app.world_mut();
        assert_eq!(caption(world, |field| matches!(field, Caption::ActiveSource)), format!("当前使用：{}", choice.label()));
        assert_eq!(caption(world, |field| matches!(field, Caption::Scope)), scope);
        let selected: Vec<_> = world.query::<(&LibraryButton, &Node)>().iter(world).filter_map(|(button, node)| {
            if let LibraryButton::Source(value) = button { (node.border.bottom == px(3)).then_some(*value) } else { None }
        }).collect();
        assert_eq!(selected, [choice]);
    }
}

#[test]
fn environment_reference_picker_belongs_to_the_scene_that_opened_it() {
    use super::library::LibraryPanel;
    let (mut app, _) = page();
    let mut cursor = app.world().resource::<Messages<EnvironmentLibraryEditRequest>>().get_cursor_current();
    click(&mut app, |action| matches!(action, LibraryButton::Source(SourceChoice::Shared)));
    let other = feathrise_scene_content::SceneId("other-map".into());
    app.world_mut().resource_mut::<SceneEditorState>().selected_scene_id = Some(other.clone());
    app.world_mut().resource_mut::<EditorAuthoringSession>().draft.as_mut().unwrap().scene_id = other;
    // B 的草稿就绪与 A 的迟到点击发生在同一帧，不能将 A 的请求解释为 B 的新选择。
    click(&mut app, |action| matches!(action, LibraryButton::UseShared(_)));
    assert_eq!(cursor.read(app.world().resource::<Messages<EnvironmentLibraryEditRequest>>()).count(), 0);
    let world = app.world_mut();
    assert!(world.query::<(&LibraryPanel, &Node)>().iter(world)
        .any(|(panel, node)| matches!(panel, LibraryPanel::SharedPicker) && node.display == Display::None));
    click(&mut app, |action| matches!(action, LibraryButton::Source(SourceChoice::Shared)));
    click(&mut app, |action| matches!(action, LibraryButton::UseShared(_)));
    assert!(cursor.read(app.world().resource::<Messages<EnvironmentLibraryEditRequest>>())
        .any(|request| matches!(request, EnvironmentLibraryEditRequest::UseShared(_))));
}

fn click(app: &mut App, matches: fn(&LibraryButton) -> bool) {
    let world = app.world_mut();
    let entity = world.query::<(Entity, &LibraryButton)>().iter(world)
        .find_map(|(entity, action)| matches(action).then_some(entity)).unwrap();
    world.entity_mut(entity).insert(EditorButtonClick::triggered());
    app.update();
}

#[test]
fn environment_tabs_keep_scene_and_library_distinct() {
    use super::library::LibraryPanel;
    let (mut app, _) = page();
    let before = author(&app);
    let page_visible = |app: &mut App, page| {
        let world = app.world_mut();
        world.query::<(&LibraryPanel, &Node)>().iter(world)
            .any(|(panel, node)| matches!(panel, LibraryPanel::Page(id) if *id == page) && node.display == Display::Flex)
    };
    assert!(page_visible(&mut app, EnvironmentPage::Scene));
    assert!(!page_visible(&mut app, EnvironmentPage::Library));

    let mut cursor = app.world().resource::<Messages<EnvironmentLibraryEditRequest>>().get_cursor_current();
    click(&mut app, |action| matches!(action, LibraryButton::Source(SourceChoice::Shared)));
    click(&mut app, |action| matches!(action, LibraryButton::Source(SourceChoice::Scene)));
    assert_eq!(cursor.read(app.world().resource::<Messages<EnvironmentLibraryEditRequest>>()).count(), 0,
        "重选已生效的场景自身不应转换旧配置");
    click(&mut app, |action| matches!(action, LibraryButton::MakeLocal));
    assert!(cursor.read(app.world().resource::<Messages<EnvironmentLibraryEditRequest>>()).any(|edit| matches!(edit, EnvironmentLibraryEditRequest::MakeLocal)));
    click(&mut app, |action| matches!(action, LibraryButton::Source(SourceChoice::Shared)));
    click(&mut app, |action| matches!(action, LibraryButton::UseShared(_)));
    let requests = app.world().resource::<Messages<EnvironmentLibraryEditRequest>>();
    assert!(cursor.read(requests).any(|request| matches!(request, EnvironmentLibraryEditRequest::UseShared(_))));

    click(&mut app, |action| matches!(action, LibraryButton::Page(EnvironmentPage::Library)));
    assert!(page_visible(&mut app, EnvironmentPage::Library));
    assert!(!page_visible(&mut app, EnvironmentPage::Scene));
    click(&mut app, |action| matches!(action, LibraryButton::Select(_)));
    let requests = app.world().resource::<Messages<EnvironmentLibraryEditRequest>>();
    assert!(cursor.read(requests).any(|request| matches!(request, EnvironmentLibraryEditRequest::Select(_))));
    // 打开或取消命名不会提前写入；复制时提交选择的稳定 ID 与用户确认的名称。
    click(&mut app, |action| matches!(action, LibraryButton::Duplicate));
    click(&mut app, |action| matches!(action, LibraryButton::CancelName));
    assert_eq!(cursor.read(app.world().resource::<Messages<EnvironmentLibraryEditRequest>>()).count(), 0);
    click(&mut app, |action| matches!(action, LibraryButton::Duplicate));
    click(&mut app, |action| matches!(action, LibraryButton::ConfirmName));
    let global = app.world().resource::<GlobalEnvironmentAuthoringState>();
    let requests = app.world().resource::<Messages<EnvironmentLibraryEditRequest>>();
    assert!(cursor.read(requests).any(|request| matches!(request,
        EnvironmentLibraryEditRequest::Create { name, copy_from } if copy_from == &global.selected_environment_id && name.ends_with("副本"))));
    assert_eq!(author(&app), before); // 此夹具只捕获提交意图，导航不会直接写草稿。
}

#[test]
fn environment_link_opens_the_effective_profile_and_shows_its_read_only_sky() {
    use feathrise_scene_content::SceneEnvironmentSource;
    let (mut app, _) = page();
    let mut global = app.world_mut().resource_mut::<GlobalEnvironmentAuthoringState>();
    let active = global.draft.library.default_profile_id.clone();
    let other = global.draft.library.profiles[&active].clone();
    global.draft.library.profiles_mut().insert("other".into(), other);
    global.draft.library.profiles_mut().get_mut(&active).unwrap().appearance.environment_diffuse_intensity = 312.;
    global.selected_environment_id = Some("other".into());
    let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
    let env = &mut session.draft.as_mut().unwrap().manifest.environment;
    env.source = SceneEnvironmentSource::Shared(active.clone());
    env.environment_diffuse_intensity = 17.;
    settle(&mut app);
    let world = app.world_mut();
    let (_, children) = world.query::<(&EnvironmentNumericInputSlot, &Children)>().iter(world)
        .find(|(slot, _)| slot.0 == EnvironmentNumericKind::EnvironmentDiffuseIntensity).unwrap();
    let root = children[0];
    assert!(world.get::<NumericInputDisabled>(root).is_some());
    assert_eq!(world.get::<NumericInputValue>(root).unwrap().0.as_f32(), Some(312.));
    let button = world.query::<(Entity, &LibraryButton)>().iter(world)
        .find(|(_, b)| matches!(b, LibraryButton::OpenLinked)).unwrap().0;
    assert!(!world.get::<ComputedNode>(button).unwrap().is_empty());
    world.entity_mut(button).insert(EditorButtonClick::triggered());
    app.update();
    assert!(app.world().resource::<EnvironmentPageState>().page == EnvironmentPage::Library);
    let messages = app.world().resource::<Messages<EnvironmentLibraryEditRequest>>();
    assert!(messages.get_cursor().read(messages).any(|request| matches!(request, EnvironmentLibraryEditRequest::Select(id) if id == &active)));
}

#[test]
fn environment_numeric_properties_share_brightness_sensitivity_without_capping_typed_lux() {
    use feathrise_editor_core::{EditorSettings, SceneEditorScrubField};

    let (mut app, _) = page();
    app.world_mut().resource_mut::<EditorSettings>().scene_editor_scrub_sensitivities
        .set(SceneEditorScrubField::SkyboxBrightness, 2.5);
    app.update();
    let world = app.world_mut();
    let mut observed = 0;
    for (scene, global, light, children) in world.query::<(
        Option<&EnvironmentNumericInputSlot>, Option<&GlobalEnvironmentNumericInputSlot>,
        Option<&CelestialNumericInputSlot>, &Children,
    )>().iter(world) {
        let brightness = scene.is_some_and(|slot| slot.0 == EnvironmentNumericKind::SkyboxBrightness)
            || global.is_some_and(|slot| slot.0 == EnvironmentNumericKind::SkyboxBrightness);
        let lux = light.is_some_and(|slot| slot.0.field == CelestialValueField::DayIlluminance);
        if !brightness && !lux { continue; }
        let root = children.iter().find(|child| world.get::<NumericInputRoot>(*child).is_some()).unwrap();
        let scrub = world.get::<NumericInputScrubConfig>(root).unwrap();
        assert_eq!(scrub.sensitivity, 2.5);
        assert!(world.get::<NumericInputScrubSettingsKey>(root).is_none());
        let spec = world.get::<NumericInputConfig>(root).unwrap().0;
        if lux {
            let typed = NumericValue::F32(scrub.maximum * 2.0);
            assert_eq!(normalize_numeric_value(typed, spec), typed, "照度的拖动上限不能截断精确值");
        } else {
            assert_eq!(spec.max, Some(NumericValue::F32(scrub.maximum)));
        }
        observed += 1;
    }
    assert_eq!(observed, 4, "场景和全局套装各有天空亮度与日间照度");
}

#[test]
fn environment_simulation_inputs_require_local_scene_or_library_scope() {
    use bevy::ui::RelativeCursorPosition;
    use feathrise_scene_content::{EnvironmentSimulation, SceneEnvironmentSource};

    let (mut app, _) = page();
    app.add_systems(Update, handle_world_environment_controls.after(handle_environment_library_buttons));
    let world = app.world_mut();
    let id = world.resource::<GlobalEnvironmentAuthoringState>().draft.library.default_profile_id.clone();
    world.resource_mut::<EditorAuthoringSession>().draft.as_mut().unwrap().manifest.environment.source =
        SceneEnvironmentSource::Shared(id.clone());
    let before = author(&app);

    let world = app.world_mut();
    let tracks = world.query::<(Entity, &Node, &RelativeCursorPosition)>().iter(world)
        .filter(|(_, node, _)| node.height == px(SliderVisual::default().track_height))
        .map(|(entity, _, _)| entity).collect::<Vec<_>>();
    assert_eq!(tracks.len(), 4);
    world.resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
    for track in tracks {
        world.entity_mut(track).insert((UiInteraction::Pressed, RelativeCursorPosition {
            cursor_over: true, normalized: Some(Vec2::new(0.25, 0.0)),
        }));
    }
    // 故意绕过拾取投影，把隐藏轨道的按压交给业务层，确认共享来源仍被拒绝。
    world.run_schedule(Update);
    assert_eq!(author(&app), before);

    let world = app.world_mut();
    world.resource_mut::<EditorAuthoringSession>().draft.as_mut().unwrap().manifest.environment.source =
        SceneEnvironmentSource::Local;
    world.resource_mut::<EditorAuthoringSession>().draft.as_mut().unwrap().manifest.environment.simulation =
        Some(EnvironmentSimulation::default());
    world.run_schedule(Update);
    let simulation = world.resource::<EditorAuthoringSession>().draft.as_ref().unwrap().manifest.environment.simulation.unwrap();
    assert!(simulation.hour > 12.0 && simulation.weather_mode_index > 0);
    assert!(simulation.weather_transition < 1.0);
    assert_eq!(simulation.wind_grade, None);
    world.resource_mut::<ButtonInput<MouseButton>>().release(MouseButton::Left);
    world.run_schedule(Update);
    assert_eq!(world.resource::<EditorAuthoringSession>().undo.len(), 1);
    assert_eq!(world.resource::<GlobalEnvironmentAuthoringState>().draft.library.profiles[&id].appearance.simulation, EnvironmentSimulation::default());
}

#[test]
fn environment_empty_loading_and_stale_scenes_hide_old_parameters() {
    let (mut app, _) = page();
    app.world_mut()
        .resource_mut::<SceneEditorState>()
        .selected_scene_id = None;
    settle(&mut app);
    assert_eq!(
        text(&mut app, EnvironmentTextField::SceneContext),
        "未进入场景"
    );
    assert_eq!(scene_display(&mut app), Display::None);
    assert!(!text(&mut app, EnvironmentTextField::SceneSource).contains("Cube.ktx2"));
    assert!(text(&mut app, EnvironmentTextField::GlobalFeedback).contains("全局来源已同步"));

    app.world_mut()
        .resource_mut::<SceneEditorState>()
        .selected_scene_id = Some(feathrise_scene_content::SceneId("other-map".into()));
    settle(&mut app);
    assert_eq!(
        text(&mut app, EnvironmentTextField::SceneContext),
        "等待场景草稿"
    );
    assert_eq!(scene_display(&mut app), Display::None);
    app.world_mut()
        .resource_mut::<SceneEditorState>()
        .scene_transition_in_progress = true;
    settle(&mut app);
    assert_eq!(
        text(&mut app, EnvironmentTextField::SceneContext),
        "场景加载中"
    );
    assert!(!text(&mut app, EnvironmentTextField::SceneFeedback).contains("已就绪"));
}

#[test]
fn environment_fixed_scenes_do_not_offer_dynamic_overrides() {
    let (mut app, _) = page();
    app.world_mut()
        .resource_mut::<EditorAuthoringSession>()
        .draft
        .as_mut()
        .unwrap()
        .manifest
        .runtime_scene = "KaifengScene".into();
    let before = author(&app);
    settle(&mut app);
    assert_eq!(scene_display(&mut app), Display::None);
    assert!(text(&mut app, EnvironmentTextField::SceneHint).contains("固定场景"));
    assert!(text(&mut app, EnvironmentTextField::CurrentValues).is_empty());
    assert_eq!(author(&app), before);
}

#[test]
fn environment_inherited_simulation_is_read_only_and_refreshes_with_profile() {
    use feathrise_scene_content::{EnvironmentSimulation, SceneEnvironmentSource};
    let (mut app, _) = page();
    let id = app.world().resource::<GlobalEnvironmentAuthoringState>().draft.library.default_profile_id.clone();
    app.world_mut().resource_mut::<GlobalEnvironmentAuthoringState>().draft.library.profiles_mut()
        .get_mut(&id).unwrap().appearance.simulation = EnvironmentSimulation {
            hour: 18.25, month: 7, day: 15, paused: true,
            weather_mode_index: 3, weather_transition: 0.5, wind_grade: Some(12.34),
        };
    app.world_mut().resource_mut::<EditorAuthoringSession>().draft.as_mut().unwrap()
        .manifest.environment.source = SceneEnvironmentSource::InheritDefault;
    let before = author(&app);
    settle(&mut app);
    let summary = text(&mut app, EnvironmentTextField::CurrentValues);
    assert!(summary.contains("18:15 · 7月15日"));
    assert!(summary.contains("时间暂停 开 · 天气 小雨 · 过渡 50%"));
    assert!(summary.contains("背景风  自定义 12.34 级"));
    assert_eq!(scene_display(&mut app), Display::None);
    assert_eq!(author(&app), before);

    let mut global = app.world_mut().resource_mut::<GlobalEnvironmentAuthoringState>();
    global.draft.library.profiles_mut().get_mut(&id).unwrap().appearance.simulation.hour = 8.5;
    global.revision += 1;
    let before = author(&app);
    settle(&mut app);
    assert!(text(&mut app, EnvironmentTextField::CurrentValues).contains("08:30"));
    assert_eq!(author(&app), before);
}

#[test]
fn environment_modes_separate_sources_computed_values_and_loader_evidence() {
    let (mut app, _) = page();
    assert!(text(&mut app, EnvironmentTextField::SceneSource).contains("场景气候（只读）"));
    assert!(text(&mut app, EnvironmentTextField::SceneSource).contains("亮度仅为切换保留"));
    assert!(text(&mut app, EnvironmentTextField::CurrentValues).contains("昼夜与天气计算值"));
    assert!(!text(&mut app, EnvironmentTextField::CurrentValues).contains("天空盒 "));
    app.world_mut()
        .resource_mut::<EditorAuthoringSession>()
        .draft
        .as_mut()
        .unwrap()
        .manifest
        .environment
        .sky_mode = feathrise_scene_content::SceneSkyMode::Skybox;
    settle(&mut app);
    assert!(text(&mut app, EnvironmentTextField::SceneSource).contains("主Cube"));
    assert!(text(&mut app, EnvironmentTextField::CurrentValues).contains("天空盒 "));
    assert!(!text(&mut app, EnvironmentTextField::SceneFeedback).contains("已就绪"));
}

#[test]
fn environment_ibl_phases_require_current_path_and_revision() {
    let (mut app, _) = page();
    let session = app.world().resource::<EditorAuthoringSession>();
    let path = session
        .draft
        .as_ref()
        .unwrap()
        .manifest
        .environment
        .skybox_path
        .clone();
    let revision = session.environment_revision;
    let camera = app
        .world_mut()
        .spawn((
            SceneEditorCamera,
            AuthoredSkyboxStatus {
                phase: AuthoredSkyboxPhase::Loading,
                asset_path: path,
                revision,
                detail: "等待两张环境纹理".into(),
                ..default()
            },
        ))
        .id();
    for (phase, detail) in [
        (AuthoredSkyboxPhase::Loading, "等待两张环境纹理"),
        (AuthoredSkyboxPhase::Ready, "正式资源组已完整采用"),
        (
            AuthoredSkyboxPhase::Failed,
            "缺少完整中文路径的_specular.ktx2",
        ),
    ] {
        let mut status = app
            .world_mut()
            .get_mut::<AuthoredSkyboxStatus>(camera)
            .unwrap();
        status.phase = phase;
        status.detail = detail.into();
        settle(&mut app);
        let value = text(&mut app, EnvironmentTextField::SceneFeedback);
        assert!(value.contains(phase.display_name()));
        assert!(value.contains(detail));
    }
    app.world_mut()
        .get_mut::<AuthoredSkyboxStatus>(camera)
        .unwrap()
        .revision = revision.wrapping_add(1);
    settle(&mut app);
    assert!(text(&mut app, EnvironmentTextField::SceneFeedback).contains("等待当前请求"));
    assert!(!text(&mut app, EnvironmentTextField::SceneFeedback).contains("缺少"));
    let mut status = app
        .world_mut()
        .get_mut::<AuthoredSkyboxStatus>(camera)
        .unwrap();
    status.revision = revision;
    status.asset_path = Some("skyboxes/other.ktx2".into());
    settle(&mut app);
    assert!(!text(&mut app, EnvironmentTextField::SceneFeedback).contains("失败"));
}

#[test]
fn environment_global_errors_and_dirty_saving_feedback_keep_separate_scope() {
    let (mut app, _) = page();
    let mut global = app
        .world_mut()
        .resource_mut::<GlobalEnvironmentAuthoringState>();
    global.initialized = false;
    settle(&mut app);
    assert!(text(&mut app, EnvironmentTextField::GlobalFeedback).contains("暂用安全默认值"));
    let mut global = app
        .world_mut()
        .resource_mut::<GlobalEnvironmentAuthoringState>();
    global.load_error = Some("全局环境文件损坏，保留安全默认值".into());
    global.dirty = true;
    app.world_mut()
        .resource_mut::<EditorAuthoringSession>()
        .draft
        .as_mut()
        .unwrap()
        .environment_dirty = true;
    settle(&mut app);
    assert!(text(&mut app, EnvironmentTextField::GlobalFeedback).contains("文件损坏"));
    assert!(text(&mut app, EnvironmentTextField::GlobalFeedback).contains("全局环境库未保存"));
    assert!(text(&mut app, EnvironmentTextField::SceneFeedback).contains("场景环境未保存"));
    assert!(!text(&mut app, EnvironmentTextField::SceneFeedback).contains("全局环境文件"));
    app.world_mut()
        .resource_mut::<EditorAuthoringSession>()
        .saving = true;
    settle(&mut app);
    assert!(text(&mut app, EnvironmentTextField::GlobalFeedback).contains("正在保存全局"));
    assert!(text(&mut app, EnvironmentTextField::SceneFeedback).contains("正在保存场景"));
}

#[derive(Resource, Default)]
struct Writes(usize);

fn observe_writes(
    mut writes: ResMut<Writes>,
    texts: Query<
        Entity,
        (
            With<EnvironmentSidebarText>,
            Or<(Changed<Text>, Changed<Node>, Changed<TextColor>)>,
        ),
    >,
    controls: Query<Entity, (With<EnvironmentMapControls>, Changed<Node>)>,
) {
    writes.0 += texts.iter().count() + controls.iter().count();
}

#[test]
fn environment_stable_clock_and_unrelated_editor_changes_do_not_rewrite_fields() {
    let (mut app, _) = page();
    app.init_resource::<Writes>()
        .add_systems(Last, observe_writes);
    app.update();
    app.world_mut().resource_mut::<Writes>().0 = 0;
    let before = author(&app);
    app.world_mut().resource_mut::<SceneEditorState>().status = "其他工具的光标状态".into();
    app.world_mut()
        .resource_mut::<WorldClock>()
        .set_hour(12.000_01);
    app.update();
    app.update();
    assert_eq!(app.world().resource::<Writes>().0, 0);
    assert_eq!(author(&app), before);
    app.world_mut()
        .resource_mut::<EditorAuthoringSession>()
        .draft
        .as_mut()
        .unwrap()
        .manifest
        .environment
        .celestial_overrides
        .day_base_illuminance_lux = Some(12345.0);
    app.update();
    assert_eq!(app.world().resource::<Writes>().0, 0); // 天体数值变化不进入来源摘要的签名。
    app.world_mut().resource_mut::<WorldClock>().set_hour(0.0);
    app.update();
    assert!(app.world().resource::<Writes>().0 > 0);
    assert!(text(&mut app, EnvironmentTextField::CurrentValues).contains("环境昼夜系数 0%"));
}

#[test]
fn environment_hidden_page_defers_readonly_feedback_until_reactivated() {
    let (mut app, _) = page();
    let previous = text(&mut app, EnvironmentTextField::SceneContext);
    app.world_mut()
        .resource_mut::<SceneEditorSidebarState>()
        .right = EditorRightSidebarTab::Assets;
    app.world_mut()
        .resource_mut::<SceneEditorState>()
        .selected_scene_id = None;
    let before = author(&app);
    app.update();
    assert_eq!(text(&mut app, EnvironmentTextField::SceneContext), previous);
    app.world_mut()
        .resource_mut::<SceneEditorSidebarState>()
        .right = EditorRightSidebarTab::Environment;
    app.update();
    assert_eq!(
        text(&mut app, EnvironmentTextField::SceneContext),
        "未进入场景"
    );
    assert_eq!(author(&app), before);
}

#[path = "layout_tests.rs"]
mod layout_tests;
