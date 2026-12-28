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
fn document_selection_click_cube_without_follow_selects_the_object_and_outlines_the_displayed_surface() {
    use bevy::{ui::RelativeCursorPosition, window::PrimaryWindow};
    use feathrise_editor_ui::UiInteraction;
    use crate::viewport::{
        SelectedWaterViewportState, modes::{ViewportMode, ViewportModeState}, placement_move::interaction_tests,
        multi_select::{PlacementSelectionSet, advance_multi_selection, handle_multi_select_pointer},
        select_editor_viewport_content,
    };
    let (mut app, _, _) = interaction_tests::app();
    // 即使没有任何场景草稿，文件也必须走同一个手势、投影和几何拾取系统。
    app.insert_resource(EditorAuthoringSession::default()).init_resource::<MeshEditState>()
        .init_resource::<LayerCandidateState>().init_resource::<SelectedPlacementViewportState>()
        .init_resource::<TerrainObjectsEditorState>().init_resource::<AuthorToolFrame>()
        .init_resource::<Assets<Mesh>>().init_resource::<Assets<StandardMaterial>>()
        .init_resource::<PresetWorkspaceState>().init_resource::<EditorSettings>()
        .init_resource::<crate::resources::SceneCursorHit>()
        .insert_resource(SceneEditorState { open: true, ..default() });
    app.init_resource::<SceneEditorSidebarState>().init_resource::<SceneEditorNumericScrubMouseGuard>()
        .init_resource::<GlbTreeSelection>().init_resource::<ButtonInput<MouseButton>>();
    // 上个场景标签的水体筛选在文件标签不可见，不能阻断网格选择。
    let mut modes = ViewportModeState::default();
    modes.filter = crate::viewport::modes::SelectionFilter::Water;
    app.insert_resource(modes)
        .init_resource::<PlacementSelectionSet>()
        .init_resource::<SelectedWaterViewportState>()
        .init_resource::<crate::resources::EditorViewportSelectionState>()
        .init_resource::<crate::game_authoring::scene_interaction::SceneInteractionState>()
        .init_resource::<feathrise_scene::DynamicClipmapGroundSurface>()
        .init_resource::<crate::authoring::WaterBrushStroke>()
        .init_resource::<crate::authoring::WaterNetworkEditState>()
        .add_systems(Update, handle_multi_select_pointer
            .after(crate::viewport::placement_move::handle_placement_move)
            .before(crate::ui::numeric_scrub_mouse_guard::update_scene_editor_numeric_scrub_mouse_guard))
        .add_systems(Update, (advance_multi_selection, select_editor_viewport_content).chain()
            .after(crate::ui::numeric_scrub_mouse_guard::update_scene_editor_numeric_scrub_mouse_guard));
    selection_outline::install(&mut app);
    let path = "model.glb";
    let docs = DocumentState::default();
    let source = Source::new(docs.asset_root(), path, 1, None);
    // 用真正的文件索引和立方体射线从文件根选中对象，不能预先填好选中行。
    let cancel = AtomicBool::new(false);
    // 在同一目录中保留足够多的空节点，覆盖跨帧框选。空节点既没有表面也不能遮挡对象。
    let mut nodes = vec![serde_json::json!({"mesh":0,"name":"Cube"}),
        serde_json::json!({"mesh":0,"name":"Other"}), serde_json::json!({"mesh":0,"name":"Hidden"})];
    nodes.resize(130, serde_json::json!({}));
    let document = serde_json::json!({
        "asset":{"version":"2.0"},
        "scenes":[{"nodes":(0..nodes.len()).collect::<Vec<_>>()}], "nodes":nodes,
        "meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}]
    });
    use feathrise_editor_animation_model::data::{AnimationDocument, ContentKind, tests::test_scene};
    let doc = Arc::new(AnimationDocument::from_glb_bytes(&source.absolute, test_scene(&document).encode().unwrap()).unwrap());
    let index = data::decode(&serde_json::to_vec(&document).unwrap(), &cancel).unwrap();
    let mut rows = data::Tree::new(Arc::new(index), &cancel).unwrap();
    rows.set_compact(true);
    let other_row = rows.node_row(1).unwrap();
    let world = app.world_mut();
    world.insert_resource(docs);
    world.insert_resource(TreeState { last_central_glb: Some(4), selected: Some(source.clone()),
        complete: Some((source, Ok(rows))), root_collapsed: true, selection_document: Some(Arc::downgrade(&doc)), ..default() });
    world.insert_resource(AssetPreviewWorkspace { expanded: Some(ExpandedAssetPreview {
        id: 4, path: path.into(), return_tab: PresetWorkspaceTab::Scene,
        view: default(), image: default(), framed: true, target: default(), audio_position: 0.0,
    }), ..default() });
    world.resource_mut::<PresetWorkspaceState>().active_tab = PresetWorkspaceTab::AssetPreview;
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
    let node = world.spawn((EmbeddedNodeIndex(0), GlobalTransform::IDENTITY, InheritedVisibility::VISIBLE)).id();
    let other = world.spawn((EmbeddedNodeIndex(1), GlobalTransform::from_xyz(0.84, 0.0, 0.0), InheritedVisibility::VISIBLE)).id();
    let hidden = world.spawn((EmbeddedNodeIndex(2), GlobalTransform::IDENTITY, InheritedVisibility::HIDDEN)).id();
    let mut model = AssetPreviewModelSession::new(1, Handle::default());
    for (index, entity) in [node, other, hidden].into_iter().enumerate() {
        model.scene_nodes.insert(index, AssetPreviewSceneNode { entity, local_bounds: None });
    }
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
    let second = world.spawn((surface(), ChildOf(other), EmbeddedPrimitive { index: 0, material: None, inverted: false })).id();
    world.entity_mut(second).insert((GlobalTransform::from_xyz(0.84, 0.0, 0.0), ViewVisibility::VISIBLE));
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
    assert!(app.world().resource::<TreeState>().selected_row.is_none(), "按下时还不能区分单击和拖框");
    // 鼠标释放时 UI 会先撤掉按下反馈，已捕获的单击仍按起点选择对象。
    app.world_mut().entity_mut(canvas).insert(UiInteraction::None);
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().clear();
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().release(MouseButton::Left);
    app.update();
    app.world_mut().entity_mut(canvas).insert(UiInteraction::Pressed);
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
    // 折叠且关闭跟随时也能框选，隐藏项不参与。Shift 在按下时锁定。
    let rows = |app: &App| app.world().resource::<TreeState>().selected_rows.clone();
    let gesture = |app: &mut App, from: Vec2, to: Vec2, shift: bool| {
        let previous = rows(app);
        let step = |app: &mut App, point| {
            app.world_mut().get_mut::<RelativeCursorPosition>(canvas).unwrap().normalized = Some(point);
            app.update();
            app.world_mut().resource_mut::<ButtonInput<MouseButton>>().clear();
            app.world_mut().resource_mut::<ButtonInput<KeyCode>>().clear();
        };
        if shift { app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::ShiftLeft); }
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
        step(app, from);
        if shift { app.world_mut().resource_mut::<ButtonInput<KeyCode>>().release(KeyCode::ShiftLeft); }
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().release(MouseButton::Left);
        step(app, to);
        if from != to {
            assert!(app.world().resource::<PlacementSelectionSet>().box_busy());
            assert!(Arc::ptr_eq(&rows(app), &previous), "扫描中不能发布半个选集");
        }
        step(app, to); // 释放帧之后归还鼠标，第二批目录行扫描完整后再发布。
    };
    let blank = Vec2::splat(-0.4);
    gesture(&mut app, blank, blank, true);
    assert_eq!(rows(&app).as_slice(), &[1], "Shift 点空白保留原选区");
    gesture(&mut app, Vec2::ZERO, Vec2::ZERO, true);
    assert!(rows(&app).is_empty(), "再次 Shift 点击最后一项应清空选择");
    gesture(&mut app, Vec2::splat(-0.45), Vec2::splat(0.45), false);
    assert_eq!(rows(&app).as_slice(), &[1, other_row]);
    gesture(&mut app, Vec2::ZERO, Vec2::ZERO, true);
    assert_eq!(rows(&app).as_slice(), &[other_row]);
    assert_eq!(app.world().resource::<GlbTreeSelection>().properties.as_ref().unwrap().name, "Other");
    gesture(&mut app, Vec2::splat(-0.1), Vec2::splat(0.1), true);
    assert_eq!(rows(&app).as_slice(), &[1, other_row]);
    // 文件选择以隐藏节点起手。Ctrl+A 后减去 Other，行号快照却仍有 Other、没有 Cube。
    use bevy::ecs::system::RunSystemOnce;
    let click_tree = |app: &mut App, id, toggle| {
        app.world_mut().run_system_once(move |mut tree: TreeInput, mut editor: ResMut<SceneEditorState>,
            mut sidebar: ResMut<SceneEditorSidebarState>| {
            let state = tree.state.as_deref().unwrap();
            let revision = state.revision;
            let raw = state.search_index().unwrap().node_row(id).unwrap();
            assert!(tree.select_row(revision, raw, 0, &mut editor, &mut sidebar, TreeModifiers { toggle, range: false }));
        }).unwrap();
    };
    let check = |app: &mut App, first, outlined| {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while app.world().resource::<GlbTreeSelection>().projecting {
            app.world_mut().resource_scope(|world, mut tree: Mut<TreeState>| {
                tree.poll_rows(&mut world.resource_mut::<GlbTreeSelection>());
            });
            assert!(std::time::Instant::now() < until);
            std::thread::yield_now();
        }
        let pick = app.world().resource::<GlbTreeSelection>();
        let items = doc.resolve_content(&pick.document_spans(doc.source_path(), &doc)).unwrap();
        let expected = (0..130).filter(|&id| id != 1 && (id != 0 || first))
            .map(|id| ContentItem { kind: ContentKind::Node, id }).collect::<Vec<_>>();
        assert_eq!(items, expected, "不能带回 Other 或丢弃隐藏、未挂网格的原选择");
        assert_eq!(pick.visible_count(), Some(items.len()));
        let (count, markers, outline) = app.world_mut().run_system_once(|model: super::super::DisplayedModel|
            (model.selection_count(), model.marker_rows().flatten().collect::<Vec<_>>(), model.selected())).unwrap();
        assert_eq!(count, items.len());
        assert!(!markers.contains(&other_row) && markers.contains(&1) == first);
        assert_eq!(outline.map(|active| active.entity), outlined, "减选时撤下轮廓，框回后恢复命中对象的轮廓");
    };
    bevy::tasks::AsyncComputeTaskPool::get_or_init(bevy::tasks::TaskPool::new);
    click_tree(&mut app, 2, false);
    app.world_mut().resource_mut::<GlbTreeSelection>().all_in_document(&doc, ContentKind::Node);
    click_tree(&mut app, 1, true);
    check(&mut app, true, None);
    gesture(&mut app, Vec2::ZERO, Vec2::ZERO, true);
    check(&mut app, false, None);
    for _ in 0..2 {
        gesture(&mut app, Vec2::splat(-0.1), Vec2::splat(0.1), true);
        check(&mut app, true, Some(node));
    }
    gesture(&mut app, blank, blank, false);
    assert!(rows(&app).is_empty());
    gesture(&mut app, Vec2::ZERO, Vec2::ZERO, false);
    assert_eq!(rows(&app).as_slice(), &[1]);
    // 变换及姿势工具接管鼠标后，松手不能再触发对象选择。待发布的动作容器也不能误清选区。
    app.world_mut().resource_mut::<ViewportModeState>().mode = ViewportMode::Move;
    gesture(&mut app, blank, blank, false);
    assert_eq!(rows(&app).as_slice(), &[1]);
    app.world_mut().resource_mut::<ViewportModeState>().mode = ViewportMode::Select;
    use feathrise_editor_animation_model::{preview::PreviewRuntime, resources::AnimationEditorState};
    app.init_resource::<AnimationEditorState>();
    app.world_mut().resource_mut::<AnimationEditorState>().pose_mouse_owned = true;
    gesture(&mut app, blank, blank, false);
    assert_eq!(rows(&app).as_slice(), &[1]);
    app.world_mut().resource_mut::<AnimationEditorState>().pose_mouse_owned = false;
    app.init_resource::<PreviewRuntime>();
    app.world_mut().resource_mut::<PreviewRuntime>().in_place_hidden_scene = Some(node);
    gesture(&mut app, blank, blank, false);
    assert_eq!(rows(&app).as_slice(), &[1]);
    app.world_mut().resource_mut::<PreviewRuntime>().in_place_hidden_scene = None;
    assert!(!app.world().resource::<SceneEditorState>().dirty);
    // 按下空白后切页，旧画布收到松手也不能清除原来的选区。
    app.world_mut().get_mut::<RelativeCursorPosition>(canvas).unwrap().normalized = Some(Vec2::splat(-0.4));
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
    app.update();
    app.world_mut().resource_mut::<PresetWorkspaceState>().active_tab = PresetWorkspaceTab::Scene;
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().release(MouseButton::Left);
    app.update();
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().reset_all();
    app.world_mut().resource_mut::<PresetWorkspaceState>().active_tab = PresetWorkspaceTab::AssetPreview;
    assert_eq!(rows(&app).as_slice(), &[1]);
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
