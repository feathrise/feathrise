//! 真实检查器、原结构索引和公共数值根的回归；只使用内存草稿，不写用户配置。

use feathrise_editor_scene_glb::motion::SceneMotionGlb;
use bevy::app::{HierarchyPropagatePlugin, PropagateSet};
use bevy::camera::{ComputedCameraValues, RenderTargetInfo, Viewport};
use bevy::prelude::*;
use bevy::ui::{
    ComputedUiRenderTargetInfo, ComputedUiTargetCamera, ui_layout_system, ui_surface::UiSurface,
    update::propagate_ui_target_cameras,
};
use bevy::world_serialization::WorldAsset;
use feathrise_editor_ui::*;
use feathrise_scene_content::{SceneId, ScenePlacementHeightMode, ScenePlacementRecord};

use super::{components::*, sync_scene_inspector, types::*};
use crate::authoring::EditorAuthoringSession;
use crate::components::SceneEditorRightPanelScroll;
use crate::resources::SceneEditorState;
use crate::ui::gltf_browser::*;
use crate::ui::placement_transform::*;
use crate::ui::placement_instances::PlacementInstanceIndex;

#[derive(Resource)]
struct TestFont(Handle<Font>);

fn placement(index: usize) -> ScenePlacementRecord {
    ScenePlacementRecord {
        collision_layer: Default::default(), mesh_lod: None,
        terrain_binding: None,
        editor: Default::default(),
        id: format!("instance-{index}"),
        asset_path: "gltf/用于检查长中文来源路径的目录/场景中的测试资产.glb".into(),
        asset_target: default(),
        building_preset_id: None,
        courtyard: None,
        terrain_patch: None,
        translation: [1.0, 2.0, 3.0],
        height_mode: ScenePlacementHeightMode::FixedHeight,
        terrain_offset: 0.0,
        yaw_degrees: 45.0,
        scale: [1.0; 3],
    }
}

pub(crate) fn page(count: usize) -> (App, Entity) {
    page_with_placements((0..count).map(placement).collect())
}

fn page_with_placements(placements: Vec<ScenePlacementRecord>) -> (App, Entity) {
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
        .init_resource::<ActiveNumericInput>()
        .init_resource::<ActiveNumericInputScrub>()
        .init_resource::<ButtonInput<KeyCode>>()
        .init_resource::<ButtonInput<MouseButton>>()
        .init_resource::<PlacementTransformInputState>()
        .insert_resource({
            let mut sidebar = crate::ui::sidebars::SceneEditorSidebarState::default();
            sidebar.navigator = crate::ui::sidebars::EditorNavigatorTab::SceneTree;
            sidebar
        })
        .init_resource::<crate::viewport::content_selection::LayerCandidateState>()
        .init_resource::<crate::game_authoring::scene_interaction::SceneInteractionState>()
        .init_resource::<EditorGltfBrowserState>()
        .init_resource::<PlacementInstanceIndex>()
        .init_resource::<feathrise_scene::ScenePlacementRuntimeStatus>()
        .init_asset::<Image>() // 对齐真实编辑器的图像资产注册，场景配置箭头沿用原树图标。
        .init_asset::<WorldAsset>()
        .add_message::<NumericInputSetValue>();
    let mut draft = crate::authoring::test_heightfield_draft(vec![0; 121].into());
    draft.manifest.display_name = "检查器测试场景".into();
    draft.placements.placements = placements;
    let scene_id = draft.scene_id.clone();
    app.insert_resource(SceneEditorState {
        open: true,
        selected_scene_id: Some(scene_id),
        ..default()
    })
    .insert_resource(EditorAuthoringSession {
        draft: Some(draft),
        ..default()
    });
    app.world_mut().spawn_scene(crate::ui::sidebars::scene_page(
        bsn! { Node::default() }, (feathrise_editor_animation::scenes().material_slots)())).unwrap();
    app.insert_resource(tree_row_bindings());
    app.add_systems(Startup, crate::ui::sidebars::scene_tree_page.spawn());
    app.add_systems(
        Update,
        (
            feathrise_editor_scene_tree::setup_rows_for_test,
            setup_placement_transform_numeric_inputs,
            refresh_gltf_browser_cache,
            sync_placement_transform_panel,
            crate::ui::sidebars::sync_editor_sidebar_context,
            crate::ui::sidebars::sync_scene_config_presentation,
            sync_gltf_browser_rows,
            sync_scene_inspector,
            crate::ui::sidebars::sync_editor_sidebar_presentation,
        )
            .chain()
            .after(EditorUiSystemSet::NumericInput),
    ); // 使用正式唯一控件运行时消费权威赋值；不在测试中替造输入协议。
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
        .query::<(Entity, &crate::ui::sidebars::SceneEditorSidebarPage)>()
        .iter(world)
        .find(|(_, page)| page.0 == crate::ui::sidebars::EditorSidebarTab::Right(crate::ui::sidebars::EditorRightSidebarTab::Scene))
        .unwrap().0;
    let tree = world.query::<(Entity, &crate::ui::sidebars::SceneEditorSidebarPage)>().iter(world)
        .find(|(_, page)| page.0 == crate::ui::sidebars::EditorSidebarTab::Navigator(crate::ui::sidebars::EditorNavigatorTab::SceneTree)).unwrap().0;
    // 属性布局矩阵只测右栏；左侧真实树独立保留，不叠在属性上参与排版。
    let tree_host = world.spawn(Node { display: Display::None, width: px(340), height: px(350), flex_direction: FlexDirection::Column, ..default() }).id();
    world.entity_mut(tree).insert(ChildOf(tree_host));
    let host = world
        .spawn(Node {
            width: px(340),
            height: px(350),
            min_width: px(0),
            flex_direction: FlexDirection::Column,
            ..default()
        })
        .id();
    world.entity_mut(root).insert(ChildOf(host));
    settle(&mut app);
    (app, host)
}

pub(crate) fn settle(app: &mut App) {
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

fn select(app: &mut App, mesh: bool) {
    let mut browser = app.world_mut().resource_mut::<EditorGltfBrowserState>();
    browser.selected_placement_id = Some("instance-0".into());
    browser.selection = mesh.then(|| EditorGltfMeshSelection {
        placement_id: "instance-0".into(),
        node_path: vec!["根节点".into(), "河面".into()],
        mesh_name: "河面网格".into(),
        mesh_index: Some(0),
        node_index: None,
        valid: true,
        empty_source_folder: false,
    });
    settle(app);
}

fn text(app: &mut App, field: SceneInspectorField) -> String {
    let world = app.world_mut();
    world
        .query::<(&SceneInspectorText, &Text)>()
        .iter(world)
        .find(|(marker, _)| marker.0 == field)
        .unwrap()
        .1
        .0
        .clone()
}

fn properties_display(app: &mut App) -> Display {
    let world = app.world_mut();
    world
        .query_filtered::<&Node, With<SceneInspectorProperties>>()
        .single(world)
        .unwrap()
        .display
}

/// 场景页沿用共享概览及场景专属容器。只允许当前选区的业务属性域占用这些容器。
fn assert_scene_properties(app: &mut App, expected: Option<InspectorSection>) {
    let world = app.world_mut();
    let mut found = 0;
    for (section, node) in world.query::<(&InspectorSection, &Node)>().iter(world) {
        let context = matches!(section, InspectorSection::Overview | InspectorSection::SceneOnly);
        let selected = Some(*section) == expected;
        assert_eq!(node.display, if context || selected { Display::Flex } else { Display::None });
        found += usize::from(selected);
    }
    assert_eq!(found, usize::from(expected.is_some()));
}

#[test]
fn formal_selection_routes_one_property_domain_and_does_not_follow_cached_placement() {
    let (mut app, _) = page(1);
    // 独立编辑器只提供扩展挂点。放入一个最小插件区段，连同内置属性一起验证显隐路由。
    let world = app.world_mut();
    let host = world.query_filtered::<Entity, With<crate::game_authoring::DomainInspectorHost>>().single(world).unwrap();
    world.spawn((ChildOf(host), InspectorSection::Domain, Node { display: Display::None, ..default() }));
    select(&mut app, false);
    let before = author(&app);
    for (target, expected) in [
        (crate::viewport::LayerTarget::TerrainObject("mesh-a".into()), InspectorSection::Terrain),
        (crate::viewport::LayerTarget::Water(crate::types::WaterAuthoringFeatureKind::StillWater, "pond".into()), InspectorSection::Water),
        (crate::viewport::LayerTarget::Domain("guard".into()), InspectorSection::Domain),
        (crate::viewport::LayerTarget::Vegetation("grass".into()), InspectorSection::Vegetation),
        (crate::viewport::LayerTarget::Subscene("village".into()), InspectorSection::Subscene),
    ] {
        app.world_mut().resource_mut::<crate::viewport::LayerCandidateState>().selected = Some(target);
        app.update();
        assert_eq!(properties_display(&mut app), Display::None);
        assert_scene_properties(&mut app, Some(expected));
    }
    assert_eq!(author(&app), before);
}

#[test]
fn selecting_scene_animation_replaces_terrain_properties_and_keeps_pose_target() {
    let (mut app, _) = page(1);
    select(&mut app, false);
    let (scene, selected_clip) = {
        let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
        let draft = session.draft.as_mut().unwrap();
        draft.placement_glb_hash = Some("测试主场景".into());
        let path = draft.placements_path();
        let bytes = feathrise_scene_glb::write_scene_placements_glb(&draft.placements, &path, None).unwrap();
        draft.motion = crate::authoring::scene_motion::SceneMotionDocument::from_glb(
            std::path::Path::new(&path), bytes, &draft.placements,
        ).unwrap();
        let scene = draft.scene_id.clone();
        let selected = session.new_scene_motion_clip("场景动画验收").unwrap();
        session.new_scene_motion_clip("另一个活动片段").unwrap();
        (scene, selected)
    };
    let terrain = crate::viewport::LayerTarget::TerrainObject("mesh-a".into());
    app.world_mut().resource_mut::<crate::viewport::LayerCandidateState>().selected = Some(terrain.clone());
    app.update();
    assert_scene_properties(&mut app, Some(InspectorSection::Terrain));

    let before = author(&app);
    app.world_mut().resource_mut::<EditorGltfBrowserState>().selected_main_row =
        Some((scene, MainSceneSelection::Animation(selected_clip)));
    app.update();
    assert_scene_properties(&mut app, None);
    assert_eq!(properties_display(&mut app), Display::Flex, "保留动画编辑入口所在面板");
    assert_eq!(text(&mut app, SceneInspectorField::Name), "场景动画验收");
    let world = app.world();
    assert_eq!(world.resource::<crate::viewport::LayerCandidateState>().selected.as_ref(), Some(&terrain));
    assert_eq!(world.resource::<EditorGltfBrowserState>().selected_placement_id.as_deref(), Some("instance-0"));
    assert_eq!(author(&app), before);
}

#[test]
fn multiple_selection_shows_management_and_hides_single_object_transform() {
    let (mut app, _) = page(2);
    select(&mut app, false);
    let session = app.world().resource::<EditorAuthoringSession>();
    let mut set = crate::viewport::multi_select::PlacementSelectionSet::default();
    set.scene_id = session.draft.as_ref().map(|draft| draft.scene_id.clone());
    set.author_revision = session.revision;
    set.structure_revision = session.placement_structure_revision;
    set.ready = true;
    set.members = std::sync::Arc::new((0..2).map(|index| crate::viewport::multi_select::SelectedMember {
            id: format!("instance-{index}"), index, position: Vec3::ZERO,
        }).collect());
    app.insert_resource(set);
    app.update();
    assert_eq!(properties_display(&mut app), Display::None);
    assert!(text(&mut app, SceneInspectorField::Name).contains("2 个对象"));
    assert_scene_properties(&mut app, Some(InspectorSection::ObjectManagement));
    let footer = |world: &mut World| world.query_filtered::<&Node, With<SceneInspectorMetadata>>()
        .single(world).unwrap().display;
    assert_eq!(footer(app.world_mut()), Display::None);
    app.world_mut().resource_mut::<crate::viewport::multi_select::PlacementSelectionSet>().clear();
    app.update();
    assert_eq!(footer(app.world_mut()), Display::Flex);
}

fn author(app: &App) -> (String, u64, usize, usize, bool) {
    let session = app.world().resource::<EditorAuthoringSession>();
    (
        serde_json::to_string(&session.draft.as_ref().unwrap().placements.placements).unwrap(),
        session.revision,
        session.undo.len(),
        session.redo.len(),
        app.world().resource::<SceneEditorState>().dirty,
    )
}

#[test]
fn inspector_overview_separates_identity_and_keeps_original_mesh_diagnostics() {
    let (mut app, _) = page(1);
    let mut weights = app.world_mut().query::<&feathrise_editor_weights_model::components::Entry>();
    assert!(weights.iter(app.world()).next().is_none(), "场景属性页不能直接进入模型权重编辑");
    let before = author(&app);
    assert_eq!(text(&mut app, SceneInspectorField::Name), "场景 · 检查器测试场景");
    assert_eq!(properties_display(&mut app), Display::None);
    select(&mut app, false);
    assert_eq!(text(&mut app, SceneInspectorField::Title), "对象属性");
    assert_eq!(text(&mut app, SceneInspectorField::Scope), "仅此摆放");
    assert!(text(&mut app, SceneInspectorField::Warning).is_empty());
    assert_eq!(text(&mut app, SceneInspectorField::Name), "场景中的测试资产.glb");
    assert_eq!(text(&mut app, SceneInspectorField::Source), "来源信息\ngltf/用于检查长中文来源路径的目录/场景中的测试资产.glb");
    let details = text(&mut app, SceneInspectorField::Details);
    assert!(details.contains("普通摆放实例") && details.contains("instance-0"));
    assert!(details.contains("gltf/") && !details.contains("位置"));
    assert_eq!(properties_display(&mut app), Display::Flex);
    select(&mut app, true);
    assert_eq!(text(&mut app, SceneInspectorField::Name), "河面网格");
    assert!(text(&mut app, SceneInspectorField::Source).ends_with("场景中的测试资产.glb"));
    assert!(text(&mut app, SceneInspectorField::Details).contains("根节点 / 河面"));
    app.world_mut()
        .resource_mut::<EditorGltfBrowserState>()
        .selection
        .as_mut()
        .unwrap()
        .valid = false;
    app.update();
    assert!(text(&mut app, SceneInspectorField::Hint).contains("名称不稳定"));
    assert_eq!(author(&app), before);
}

#[test]
fn source_scope_follows_the_transform_target_and_keeps_the_authored_file_name() {
    let (mut app, _) = page(1);
    select(&mut app, true);
    let before = author(&app);
    app.world_mut().resource_mut::<EditorGltfBrowserState>().selection.as_mut().unwrap().node_index = Some(1);
    settle(&mut app);
    assert_eq!(text(&mut app, SceneInspectorField::Scope), "源节点");
    assert_eq!(text(&mut app, SceneInspectorField::Warning), "变换写回 场景中的测试资产.glb，影响该源节点的全部引用。");
    app.insert_resource(feathrise_editor_ui::localization::EditorLocale::English);
    settle(&mut app);
    assert_eq!(text(&mut app, SceneInspectorField::Scope), "Source Node");
    assert!(text(&mut app, SceneInspectorField::Warning).contains("场景中的测试资产.glb"));
    select(&mut app, false);
    assert_eq!(text(&mut app, SceneInspectorField::Scope), "This Placement Only");
    assert!(text(&mut app, SceneInspectorField::Warning).is_empty());
    assert_eq!(author(&app), before);
}

#[test]
fn inspector_no_scene_loading_and_stale_scene_never_show_old_object_properties() {
    let (mut app, _) = page(1);
    select(&mut app, false);
    let before = author(&app);
    app.world_mut()
        .resource_mut::<SceneEditorState>()
        .selected_scene_id = None;
    app.update();
    assert_eq!(text(&mut app, SceneInspectorField::Name), "未进入场景");
    assert_eq!(properties_display(&mut app), Display::None);
    app.world_mut()
        .resource_mut::<SceneEditorState>()
        .selected_scene_id = Some(SceneId::parse("OTHER").unwrap());
    app.update();
    assert_eq!(text(&mut app, SceneInspectorField::Name), "等待场景草稿");
    assert!(!text(&mut app, SceneInspectorField::Details).contains("instance-0"));
    let mut editor = app.world_mut().resource_mut::<SceneEditorState>();
    editor.scene_transition_in_progress = true;
    editor.status = "加载失败：实际GLB文件不存在".into();
    app.update();
    assert_eq!(text(&mut app, SceneInspectorField::Name), "场景加载中");
    assert_eq!(app.world().resource::<SceneEditorState>().status, "加载失败：实际GLB文件不存在"); // 实际失败仍供全局底栏显示。
    assert_eq!(properties_display(&mut app), Display::None);
    assert_eq!(author(&app), before);
}

#[test]
fn scene_overview_tracks_failure_retry_and_cancel_without_reusing_old_properties() {
    use feathrise_editor_ui::localization::EditorLocale;
    use feathrise_scene_core::state::{LoadingProgress, LoadingStage};

    let (mut app, _) = page(1);
    select(&mut app, true);
    let before = author(&app);
    app.world_mut().resource_mut::<SceneEditorState>().scene_transition_in_progress = true;
    app.insert_resource(LoadingProgress::default());
    let check = |app: &mut App, title: &str| {
        app.update();
        assert_eq!(text(app, SceneInspectorField::Name), title);
        assert_eq!(properties_display(app), Display::None);
        assert_scene_properties(app, None);
        for field in [SceneInspectorField::Title, SceneInspectorField::Source, SceneInspectorField::Warning] {
            assert!(text(app, field).is_empty());
        }
    };
    check(&mut app, "场景加载中");
    // 不换场景、草稿或选择，只更新正式进度，检查器也必须刷新。
    let mut progress = app.world_mut().resource_mut::<LoadingProgress>();
    progress.stage = LoadingStage::Failed;
    progress.label = "内部原因：场景文件损坏".into();
    check(&mut app, "场景加载失败，请查看底栏详情");
    assert!(text(&mut app, SceneInspectorField::Hint).is_empty());
    assert!(!text(&mut app, SceneInspectorField::Details).contains("内部原因"));
    app.insert_resource(EditorLocale::English);
    check(&mut app, "Scene load failed. See the status bar.");
    app.world_mut().resource_mut::<LoadingProgress>().stage = LoadingStage::CriticalAssets;
    check(&mut app, "Loading scene…");
    app.world_mut().resource_mut::<crate::viewport::LayerCandidateState>().selected =
        Some(crate::viewport::LayerTarget::TerrainObject("previous".into()));
    check(&mut app, "Loading scene…");
    // 取消后旧事务仍可残留一帧，不能盖住空场景。
    app.world_mut().resource_mut::<LoadingProgress>().stage = LoadingStage::Failed;
    let mut editor = app.world_mut().resource_mut::<SceneEditorState>();
    editor.scene_transition_in_progress = false;
    editor.selected_scene_id = None;
    check(&mut app, "No Scene Loaded");
    assert_eq!(author(&app), before);
}

#[test]
fn inspector_invalid_structure_index_hides_fields_until_original_index_is_ready() {
    let (mut app, _) = page(1);
    select(&mut app, false);
    app.world_mut()
        .resource_mut::<EditorGltfBrowserState>()
        .selected_placement_id = Some("deleted-instance".into());
    app.update();
    assert_eq!(
        text(&mut app, SceneInspectorField::Name),
        "所选对象暂不可用"
    );
    assert_eq!(properties_display(&mut app), Display::None);
    let world = app.world_mut();
    let mut session = world.resource_mut::<EditorAuthoringSession>();
    session
        .draft
        .as_mut()
        .unwrap()
        .placements
        .placements
        .push(placement(0)); // 重复ID由原结构构建拒绝，不猜测首条。
    session.placement_structure_revision += 1;
    select(&mut app, false);
    assert_eq!(properties_display(&mut app), Display::None);
}

#[test]
fn inspector_scene_and_building_use_distinct_read_only_summary() {
    let (mut app, _) = page(1);
    let before = author(&app);
    assert_eq!(text(&mut app, SceneInspectorField::Name), "场景 · 检查器测试场景");
    assert_eq!(properties_display(&mut app), Display::None);
    assert_eq!(author(&app), before);
    let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
    session.draft.as_mut().unwrap().placements.placements[0].building_preset_id =
        Some("courtyard-gate".into());
    session.revision += 1;
    select(&mut app, false);
    assert!(text(&mut app, SceneInspectorField::Details).contains("建筑预设实例"));
    assert!(text(&mut app, SceneInspectorField::Hint).contains("90°"));
    let world = app.world_mut();
    for (_, disabled) in world
        .query::<(&PlacementTransformField, Has<NumericInputDisabled>)>()
        .iter(world)
    {
        assert!(disabled); // 建筑仍沿用原任意变换禁用门，不能因排版重新开放。
    }
    for action in [PlacementTransformAction::RotateQuarterTurn, PlacementTransformAction::Relocate] {
        let (_, node) = world.query::<(&SceneEditorPlacementTransformActionButton, &Node)>()
            .iter(world).find(|(marker, _)| marker.0 == action).unwrap();
        assert_eq!(node.display, Display::Flex); // 建筑继续提供经后台校验的旋转和地基落点。
    }
}

#[test]
fn inspector_points_to_scene_tree_actions_without_changing_tool_or_selection() {
    let (mut app, _) = page(1);
    select(&mut app, false);
    let before = author(&app);
    let world = app.world_mut();
    world.resource_mut::<SceneEditorState>().tool = crate::types::EditorTool::Portal;
    app.update();
    assert!(text(&mut app, SceneInspectorField::Hint).contains("场景树右键"));
    assert_eq!(
        app.world()
            .resource::<EditorGltfBrowserState>()
            .selected_placement_id
            .as_deref(),
        Some("instance-0")
    );
    assert_eq!(
        app.world().resource::<SceneEditorState>().tool,
        crate::types::EditorTool::Portal
    );
    app.world_mut().resource_mut::<SceneEditorState>().tool = crate::types::EditorTool::Inspect;
    select(&mut app, true);
    app.world_mut()
        .resource_mut::<EditorGltfBrowserState>()
        .selection
        .as_mut()
        .unwrap()
        .mesh_name
        .clear();
    app.world_mut()
        .resource_mut::<EditorGltfBrowserState>()
        .selection
        .as_mut()
        .unwrap()
        .valid = false;
    app.update();
    assert_eq!(text(&mut app, SceneInspectorField::Name), "未命名网格");
    assert!(text(&mut app, SceneInspectorField::Source).contains("gltf/"));
    app.world_mut()
        .resource_mut::<EditorAuthoringSession>()
        .saving = true;
    app.update();
    assert!(text(&mut app, SceneInspectorField::Hint).contains("场景保存中"));
    assert_eq!(author(&app), before);
}

#[derive(Resource, Default)]
struct InspectorChanges {
    texts: usize,
    nodes: usize,
}

fn observe_changes(
    texts: Query<Ref<Text>, With<SceneInspectorText>>,
    nodes: Query<Ref<Node>, Or<(With<SceneInspectorText>, With<SceneInspectorProperties>)>>,
    mut changes: ResMut<InspectorChanges>,
) {
    changes.texts = texts.iter().filter(|text| text.is_changed()).count();
    changes.nodes = nodes.iter().filter(|node| node.is_changed()).count();
}

#[test]
fn inspector_stable_frames_and_global_status_do_not_rewrite_properties_or_layout() {
    let (mut app, _) = page(1);
    select(&mut app, false);
    app.init_resource::<InspectorChanges>()
        .add_systems(Update, observe_changes.after(sync_scene_inspector));
    app.update();
    app.update();
    assert_eq!(app.world().resource::<InspectorChanges>().texts, 0);
    assert_eq!(app.world().resource::<InspectorChanges>().nodes, 0);
    app.world_mut().resource_mut::<SceneEditorState>().status = "保存失败：写入被拒绝".into();
    app.update();
    assert_eq!(app.world().resource::<InspectorChanges>().texts, 0);
    assert_eq!(app.world().resource::<InspectorChanges>().nodes, 0);
    let world = app.world_mut();
    assert!(world.query_filtered::<&Text, With<SceneInspectorText>>().iter(world)
        .all(|text| !text.as_str().contains("最近操作") && !text.as_str().contains("保存失败")));
    app.world_mut().resource_mut::<SceneEditorState>().status = "保存失败：写入被拒绝".into();
    app.update();
    assert_eq!(app.world().resource::<InspectorChanges>().texts, 0);
}

#[test]
fn inspector_builtin_cuboid_exposes_shape_fields_and_hides_glb_terrain_actions() {
    let (mut app, _) = page(1);
    {
        let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
        let record = &mut session.draft.as_mut().unwrap().placements.placements[0];
        record.asset_path.clear();
        record.asset_target = feathrise_scene_content::ScenePlacementAssetTarget::DEFAULT_CUBOID;
        session.placement_structure_revision += 1;
    }
    select(&mut app, false);
    let world = app.world_mut();
    let fields = world.query::<(&PlacementTransformField, Has<NumericInputDisabled>, &ComputedNode)>().iter(world)
        .filter(|(field, ..)| field.is_cuboid()).collect::<Vec<_>>();
    assert_eq!(fields.len(), 7);
    assert!(fields.iter().all(|(_, disabled, computed)| !disabled && computed.size().y > 0.0));
    for (button, node) in world.query::<(&SceneEditorPlacementTransformActionButton, &Node)>().iter(world) {
        match button.0 {
            PlacementTransformAction::ToggleTerrainPatch | PlacementTransformAction::ToggleTerrainCutout => assert_eq!(node.display, Display::None),
            PlacementTransformAction::Relocate => assert_eq!(node.display, Display::None),
            PlacementTransformAction::ToggleCuboidCollision => assert_eq!(node.display, Display::Flex),
            _ => {}
        }
    }
    assert!(text(&mut app, SceneInspectorField::Name).contains("立方体"));
    let details = text(&mut app, SceneInspectorField::Details);
    assert!(details.contains("类型  网格\n来源  内置立方体"));
    assert!(!details.contains("摆放"));
    assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
}

#[test]
fn builtin_mesh_properties_keep_continuous_capability_groups_and_reuse_the_existing_inputs() {
    let (mut app, _) = page(1);
    // 完整摆放的自定义组件由正式系统动态挂载。未连接工程时也应显示标题和连接提示。
    app.init_resource::<bevy::input_focus::InputFocus>()
        .add_systems(Update, custom_components::edit.after(sync_placement_transform_panel));
    {
        let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
        let record = &mut session.draft.as_mut().unwrap().placements.placements[0];
        record.asset_path.clear();
        record.asset_target = feathrise_scene_content::ScenePlacementAssetTarget::DEFAULT_CUBOID;
        session.placement_structure_revision += 1;
    }
    select(&mut app, false);
    let world = app.world_mut();
    let panel = world.query_filtered::<Entity, With<SceneEditorPlacementTransformPanel>>().single(world).unwrap();
    let groups = world.get::<Children>(panel).unwrap().iter()
        .filter_map(|entity| world.get::<PlacementPropertiesSection>(entity).map(|section| (entity, *section)))
        .collect::<Vec<_>>();
    assert_eq!(groups.iter().map(|(_, section)| *section).collect::<Vec<_>>(), [
        PlacementPropertiesSection::Transform, PlacementPropertiesSection::Height, PlacementPropertiesSection::Geometry,
        PlacementPropertiesSection::Material, PlacementPropertiesSection::Collision, PlacementPropertiesSection::Controller,
        PlacementPropertiesSection::Components, PlacementPropertiesSection::DisplayLod, PlacementPropertiesSection::CollisionLod,
    ]);
    for &(entity, section) in &groups {
        let visible = section != PlacementPropertiesSection::Controller;
        assert_eq!(world.get::<Node>(entity).unwrap().display == Display::Flex, visible);
        assert_eq!(world.get::<ComputedNode>(entity).unwrap().size().y > 0.0, visible);
    }
    let fields = world.query::<(Entity, &PlacementTransformField)>().iter(world)
        .map(|(entity, field)| (entity, *field)).collect::<Vec<_>>();
    for &(entity, field) in &fields {
        let expected = match field {
            PlacementTransformField::CuboidSizeX | PlacementTransformField::CuboidSizeY | PlacementTransformField::CuboidSizeZ => PlacementPropertiesSection::Geometry,
            PlacementTransformField::CuboidColorR | PlacementTransformField::CuboidColorG | PlacementTransformField::CuboidColorB | PlacementTransformField::CuboidRoughness => PlacementPropertiesSection::Material,
            field if field.is_cutout() => PlacementPropertiesSection::Geometry,
            PlacementTransformField::LodScreenError | PlacementTransformField::LodHysteresis => PlacementPropertiesSection::DisplayLod,
            PlacementTransformField::LodSafeNear | PlacementTransformField::LodCollisionError => PlacementPropertiesSection::CollisionLod,
            _ => PlacementPropertiesSection::Transform,
        };
        let mut ancestor = entity;
        loop {
            if let Some(actual) = world.get::<PlacementPropertiesSection>(ancestor) {
                assert_eq!(*actual, expected);
                break;
            }
            ancestor = world.get::<ChildOf>(ancestor).unwrap().parent();
        }
    }
    {
        let mut session = world.resource_mut::<EditorAuthoringSession>();
        let record = &mut session.draft.as_mut().unwrap().placements.placements[0];
        record.asset_path = "gltf/external.glb".into();
        record.asset_target = default();
        session.placement_structure_revision += 1;
    }
    select(&mut app, false);
    let world = app.world_mut();
    let supports_scene_collision = crate::authoring::mesh_collision_enabled(
        &feathrise_scene_content::ScenePlacementAssetTarget::Scene0,
    ).is_some();
    for (entity, section) in groups {
        let expected = match section {
            PlacementPropertiesSection::Material => Display::None,
            PlacementPropertiesSection::Collision if !supports_scene_collision => Display::None,
            _ => Display::Flex,
        };
        assert_eq!(world.get::<Node>(entity).unwrap().display, expected);
    }
    for (entity, field) in fields {
        assert_eq!(world.get::<PlacementTransformField>(entity), Some(&field)); // 换能力只改显隐，不重建专业数字输入。
    }
    let dimension = world.query_filtered::<&Node, With<SceneEditorCuboidGeometryRow>>().single(world).unwrap();
    assert_eq!(dimension.display, Display::None);
    assert!(world.resource::<EditorAuthoringSession>().undo.is_empty());
}

#[path = "layout_tests.rs"]
mod layout_tests;
