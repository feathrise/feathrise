//! 用真实树选中态驱动工作台，核对整件轮廓、颜色及切换文档时的撤销。

use super::*;
use crate::{
    authoring::{EditorAuthoringSession, mesh_edit::MeshEditState},
    ui::terrain_objects::TerrainObjectsEditorState,
    viewport::{
        LayerCandidateState, SelectedPlacementViewportState,
        components::{DocumentCanvas, ViewportCamera, ViewportCanvas, ViewportHost},
        selection_outline, tool_preview::AuthorToolFrame,
    },
};
use bevy::camera::primitives::Aabb;
use feathrise_author_tools::AuthorTool;
use feathrise_editor_animation_model::{
    media::{AssetPreviewContent, AssetPreviewModelSession, AssetPreviewPhase, AssetPreviewSceneNode, ExpandedAssetPreview},
    surface::{CandidateSource, NodeSurfaceCandidate, NodeSurfaceGroup},
    types::{EmbeddedNodeIndex, EmbeddedPrimitive},
};
use feathrise_editor_core::{EditorSelectionColor, EditorSettings};
use feathrise_scene::author_view::SelectionOutline;

#[test]
fn click_cube_without_follow_selects_the_object_and_outlines_the_displayed_surface() {
    use bevy::{ui::RelativeCursorPosition, window::PrimaryWindow};
    use feathrise_editor_ui::UiInteraction;
    let mut app = App::new();
    app.init_resource::<EditorAuthoringSession>().init_resource::<MeshEditState>()
        .init_resource::<LayerCandidateState>().init_resource::<SelectedPlacementViewportState>()
        .init_resource::<TerrainObjectsEditorState>().init_resource::<AuthorToolFrame>()
        .init_resource::<Assets<Mesh>>().init_resource::<Assets<StandardMaterial>>()
        .init_resource::<VegetationPresetEditorState>().init_resource::<EditorSettings>()
        .insert_resource(SceneEditorState { open: true, ..default() });
    app.init_resource::<SceneEditorSidebarState>().init_resource::<SceneEditorNumericScrubMouseGuard>()
        .init_resource::<GlbTreeSelection>().init_resource::<ButtonInput<MouseButton>>();
    super::super::model_selection::install(&mut app);
    selection_outline::install(&mut app);
    let path = "model.glb";
    let docs = DocumentState::default();
    let source = Source::new(docs.asset_root(), path, 1, None);
    // 用真正的文件索引和立方体射线从文件根选中对象，不能预先填好选中行。
    let cancel = AtomicBool::new(false);
    let index = data::decode(br#"{
        "scenes":[{"nodes":[0]}], "nodes":[{"mesh":0,"name":"Cube"}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}]
    }"#, &cancel).unwrap();
    let mut rows = data::Tree::new(Arc::new(index), &cancel).unwrap();
    rows.set_compact(true);
    let world = app.world_mut();
    world.insert_resource(docs);
    world.insert_resource(TreeState { last_central_glb: Some(4), selected: Some(source.clone()),
        complete: Some((source, Ok(rows))), root_collapsed: true, ..default() });
    world.insert_resource(AssetPreviewWorkspace { expanded: Some(ExpandedAssetPreview {
        id: 4, path: path.into(), return_tab: PresetWorkspaceTab::Scene,
        view: default(), image: default(), framed: true, target: default(), audio_position: 0.0,
    }), ..default() });
    world.resource_mut::<VegetationPresetEditorState>().active_tab = PresetWorkspaceTab::AssetPreview;
    let mut sidebar = world.resource_mut::<SceneEditorSidebarState>();
    sidebar.navigator = EditorNavigatorTab::Assets;
    sidebar.scene_tree.follow_selection = false;
    sidebar.scene_tree.compact = true;
    world.spawn((Window::default(), PrimaryWindow));
    let canvas = world.spawn((DocumentCanvas, ViewportCanvas(ViewportHost::Asset),
        ComputedNode { size: Vec2::splat(400.0), inverse_scale_factor: 1.0, ..default() },
        RelativeCursorPosition { cursor_over: true, normalized: Some(Vec2::new(0.04, 0.01)) },
        UiInteraction::Pressed)).id();
    let pose = Transform::from_xyz(0.0, 0.0, 3.0);
    let camera = world.spawn((ViewportCamera(ViewportHost::Asset), Camera::default(),
        Projection::default(), pose, GlobalTransform::from(pose))).id();
    let node = world.spawn(EmbeddedNodeIndex(0)).id();
    let mut model = AssetPreviewModelSession::new(1, Handle::default());
    model.scene_nodes.insert(0, AssetPreviewSceneNode { entity: node, local_bounds: None });
    world.insert_resource(AssetPreviewState { selected_path: Some(path.into()), selected_tab: Some(4),
        camera: Some(camera), render_visible: true, model: Some(model),
        content: AssetPreviewContent::Model { handle: Handle::default(), root: node, phase: AssetPreviewPhase::Ready },
        ..default() });
    let mesh = world.resource_mut::<Assets<Mesh>>().add(Cuboid::default());
    let material = world.resource_mut::<Assets<StandardMaterial>>().add(StandardMaterial::default());
    let surface = || (Mesh3d(mesh.clone()), MeshMaterial3d(material.clone()), InheritedVisibility::VISIBLE,
        Aabb::from_min_max(Vec3::NEG_ONE, Vec3::ONE));
    let original = world.spawn((surface(), ChildOf(node), EmbeddedPrimitive { index: 0, material: None, inverted: false })).id();
    world.entity_mut(original).insert(ViewVisibility::VISIBLE);
    let child = world.spawn((EmbeddedNodeIndex(8), ChildOf(node))).id();
    world.spawn((surface(), ChildOf(child), EmbeddedPrimitive { index: 0, material: None, inverted: false }));
    let selected = |app: &App, entity, color| {
        let expected = SelectionOutline::new(vec![entity]).with_color(selection_outline::outline_color(color));
        assert!(app.world().get::<SelectionOutline>(camera) == Some(&expected));
        assert!(app.world().resource::<AuthorToolFrame>().preview.items.is_empty());
        assert_eq!(app.world().get::<MeshMaterial3d<StandardMaterial>>(entity).unwrap().0, material);
    };
    world.resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
    app.update();
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().reset_all();
    let state = app.world().resource::<TreeState>();
    assert!(state.root_collapsed);
    assert_eq!(state.selected_row, Some(1));
    let selection = app.world().resource::<GlbTreeSelection>();
    assert_eq!(selection.item, Some(ContentItem { kind: feathrise_editor_animation_model::data::ContentKind::Node, id: 0 }));
    assert!(selection.properties.as_ref().unwrap().local.is_some());
    let sidebar = app.world().resource::<SceneEditorSidebarState>();
    assert!(sidebar.assets_browser_visible());
    assert_eq!(sidebar.right, EditorRightSidebarTab::Assets);
    selected(&app, original, EditorSelectionColor::Orange);
    app.world_mut().resource_mut::<EditorSettings>().editor_selection_color = EditorSelectionColor::Violet;
    app.world_mut().resource_mut::<TreeState>().selected_row = Some(2);
    app.update();
    selected(&app, original, EditorSelectionColor::Violet);

    // 建模表面交接后只描正在展示的候选，原件和同名子对象均不可混入。
    let world = app.world_mut();
    let originals = world.spawn((NodeSurfaceGroup { node }, ChildOf(node))).id();
    world.entity_mut(original).insert((ChildOf(originals), InheritedVisibility::HIDDEN));
    let group = world.spawn((NodeSurfaceCandidate { node }, ChildOf(node))).id();
    let candidate = world.spawn((surface(), ChildOf(group), CandidateSource { group, original })).id();
    app.update();
    selected(&app, candidate, EditorSelectionColor::Violet);
    app.world_mut().entity_mut(canvas).insert(ViewportCanvas(ViewportHost::Scene));
    app.update();
    assert!(app.world().get::<SelectionOutline>(camera).is_none());
    app.world_mut().entity_mut(canvas).insert(ViewportCanvas(ViewportHost::Asset));
    app.world_mut().resource_mut::<Assets<StandardMaterial>>().get_mut(&material).unwrap().alpha_mode = AlphaMode::Blend;
    app.update();
    assert!(app.world().get::<SelectionOutline>(camera).is_none());
    let tools = app.world().resource::<AuthorToolFrame>();
    assert!(matches!(tools.preview.items.as_slice(), [AuthorTool::Selection(border)]
        if border.color == selection_outline::outline_color(EditorSelectionColor::Violet).to_f32_array()));
}
