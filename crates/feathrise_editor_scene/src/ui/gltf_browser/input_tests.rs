//! 场景树真实输入回归，验证类型图标和箭头开合、名称选择。

use feathrise_editor_scene_glb::motion::SceneMotionGlb;
use crate::ui::gltf_browser::mounted::MountedRow;
use super::super::{EditorGltfBrowserEntry, EditorGltfMeshSelection};
use super::*;
use crate::viewport::{LayerCandidateState, LayerTarget, modes::{ViewportMode, ViewportModeState}};

fn mesh(id: &str) -> EditorGltfMeshSelection {
    EditorGltfMeshSelection {
        placement_id: id.into(),
        node_path: vec!["对象".into()],
        mesh_name: "mesh".into(),
        mesh_index: Some(0),
        node_index: None,
        valid: true,
        empty_source_folder: false,
    }
}

#[test]
fn placement_arrows_and_icons_expand_while_names_select() {
    use crate::ui::{scene_context_menu::{SceneObjectKey, SceneObjectRow}, terrain_objects::page_tests::{click, page_without_tree_input}};
    use super::super::{SceneTreeContents, organize::sync_root_row, scene_tree_root_row};
    use bevy::world_serialization::WorldAsset;
    use feathrise_editor_animation_model::data::{AnimationDocument, Clip, Keyframe};
    use feathrise_scene_content::{ScenePlacementEditorMetadata, ScenePlacementHeightMode, ScenePlacementRecord};

    let (mut app, window) = page_without_tree_input();
    let record = |id: &str, group: &str| ScenePlacementRecord {
        editor: ScenePlacementEditorMetadata { name: id.into(), group: group.into(), ..default() }.into(),
        id: id.into(), asset_path: "gltf/scene-tree-input-fixture.glb".into(), asset_target: default(),
        collision_layer: Default::default(), mesh_lod: None, terrain_binding: None, building_preset_id: None, courtyard: None, terrain_patch: None,
        translation: [0.0; 3], height_mode: ScenePlacementHeightMode::FixedHeight, terrain_offset: 0.0,
        yaw_degrees: 0.0, scale: [1.0; 3],
    };
    let [first_clip, second_clip] = {
        let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
        let draft = session.draft.as_mut().unwrap();
        draft.placement_glb_hash = Some("测试主场景".into());
        draft.placements.placements = vec![record("主模型", ""), record("分组模型", "摆放组")];
        let path = draft.placements_path();
        let bytes = feathrise_scene_glb::write_scene_placements_glb(&draft.placements, &path, None).unwrap();
        let path = std::path::Path::new(&path);
        let standard = AnimationDocument::from_glb_bytes(path, bytes).unwrap();
        let mut foreign = Clip { name: "导入动画".into(), source_index: 0, channels: Vec::new(), events: Default::default() };
        // 标准通道指向场景根，场景工作台只编辑指向摆放对象的轨道。
        foreign.push_transform_channel(0, "场景根", "translation", vec![Keyframe {
            time: 0.0, value: vec![0.0; 3], in_tangent: Vec::new(), out_tangent: Vec::new(),
        }]).unwrap();
        let bytes = standard.encode_owned_clip(None, &foreign, serde_json::Value::Null, |_, _| Ok(())).unwrap();
        draft.motion = crate::authoring::scene_motion::SceneMotionDocument::from_glb(
            path, bytes, &draft.placements,
        ).unwrap();
        let first = session.new_scene_motion_clip("开门").unwrap();
        let second = session.new_scene_motion_clip("升降").unwrap();
        session.undo.clear();
        [first, second]
    };
    let contents = {
        let world = app.world_mut();
        let root = world.query_filtered::<Entity, With<feathrise_editor_ui::EditorThemeRoot>>().single(world).unwrap();
        for child in world.get::<Children>(root).unwrap().to_vec() {
            world.get_mut::<Node>(child).unwrap().display = Display::None;
        }
        let host = world.spawn((ChildOf(root), Node { width: px(500), flex_direction: FlexDirection::Column, ..default() })).id();
        world.spawn_scene(scene_tree_root_row()).unwrap().insert(ChildOf(host));
        let contents = world.spawn((ChildOf(host), SceneTreeContents, Node::default())).id();
        let list = world.spawn((ChildOf(contents), SceneEditorGltfBrowserList, ScrollPosition::default(),
            Node { width: px(500), overflow: Overflow::scroll_y(), ..default() })).id();
        world.spawn((ChildOf(list), SceneEditorGltfBrowserListContent, Node { width: percent(100), ..default() }));
        contents
    };
    app.init_asset::<WorldAsset>()
        .init_resource::<PlacementTreeDrag>()
        .init_resource::<crate::ui::scene_objects::SceneObjectState>()
        .init_resource::<SelectedPlacementViewportState>()
        .init_resource::<EditorViewportSelectionState>()
        .add_systems(Update, handle_gltf_browser_input.in_set(crate::SceneEditorSystemSet::Input))
        .add_systems(Update, super::super::refresh_gltf_browser_cache.in_set(crate::SceneEditorSystemSet::Tasks))
        .insert_resource(tree_row_bindings())
        .add_systems(Update, (feathrise_editor_scene_tree::setup_rows_for_test, sync_gltf_browser_rows, sync_root_row,
            super::super::sync_gltf_row_toggles, super::super::bind_scene_menu_rows)
            .chain().in_set(crate::SceneEditorSystemSet::Presentation));
    for _ in 0..5 { app.update(); }

    let row_at = |app: &mut App, group| {
        let world = app.world_mut();
        let index = world.resource::<EditorGltfBrowserState>().entries.iter().position(|entry| match &entry.kind {
            EditorGltfBrowserEntryKind::Group { name, .. } => group && name == "摆放组",
            EditorGltfBrowserEntryKind::Placement { placement_id, .. } => !group && placement_id == "主模型",
            _ => false,
        }).unwrap();
        world.query::<(Entity, &SceneEditorGltfBrowserRow)>().iter(world)
            .find_map(|(entity, row)| (row.entry_index == Some(index)).then_some(entity)).unwrap()
    };
    let caption = |app: &App, row| {
        app.world().get::<Children>(row).unwrap().iter()
            .find(|&child| app.world().get::<GltfRowCaption>(child).is_some()).unwrap()
    };
    let row_name = |app: &App, row| {
        app.world().get::<Children>(caption(app, row)).unwrap().iter()
            .find(|&child| app.world().get::<SceneEditorGltfBrowserRowText>(child).is_some()).unwrap()
    };
    let click_name = |app: &mut App, row| {
        let body = caption(app, row);
        let name = row_name(app, row);
        let world = app.world();
        let center_x = |entity| world.get::<UiGlobalTransform>(entity).unwrap().translation.x;
        let text_start = center_x(name) - world.get::<ComputedNode>(name).unwrap().size().x * 0.5;
        // 无窗口夹具中字体可能尚未布局，名称后的整行正文仍是实际选择区域。
        assert!(center_x(body) > text_start, "点击点须位于文字起点之后");
        click(app, window, body, MouseButton::Left);
    };
    let type_icon = |app: &App, row, path| {
        let world = app.world();
        let glyph = world.get::<Children>(caption(app, row)).unwrap().iter()
            .find(|&child| world.get::<crate::components::SceneEditorGltfBrowserRowGlyph>(child).is_some()).unwrap();
        let image = world.get::<ImageNode>(glyph).unwrap();
        assert_eq!(image.image.path().unwrap().path(), std::path::Path::new(path));
        glyph
    };
    let branch_arrow = |app: &App, row, path| {
        let world = app.world();
        let arrow = world.get::<Children>(row).unwrap().iter()
            .find(|&child| world.get::<PlacementTreeExpander>(child).is_some()).unwrap();
        assert_eq!(*world.get::<Visibility>(arrow).unwrap(), Visibility::Inherited);
        let glyph = *world.get::<Children>(arrow).unwrap().first().unwrap();
        let image = world.get::<ImageNode>(glyph).unwrap();
        assert_eq!(image.image.path().unwrap().path(), std::path::Path::new(path));
        let layout = world.get::<ComputedNode>(glyph).unwrap();
        assert!((layout.size() * layout.inverse_scale_factor()).abs_diff_eq(Vec2::splat(14.0), 1.1));
        let hit_target = world.get::<ComputedNode>(arrow).unwrap();
        assert!((hit_target.size() * hit_target.inverse_scale_factor()).abs_diff_eq(Vec2::new(39.0, 21.0), 1.1));
        let hit_right = world.get::<UiGlobalTransform>(arrow).unwrap().translation.x + hit_target.size().x * 0.5;
        let name = row_name(app, row);
        let name_left = world.get::<UiGlobalTransform>(name).unwrap().translation.x
            - world.get::<ComputedNode>(name).unwrap().size().x * 0.5;
        assert!((hit_right - name_left).abs() <= 1.1, "展开区在文字起点结束");
        glyph
    };
    let revision = app.world().resource::<EditorGltfBrowserState>().published_entries_revision;
    let model = row_at(&mut app, false);
    let group = row_at(&mut app, true);
    let caption_text = row_name(&app, group);
    use feathrise_editor_ui::localization::EditorLocale;
    for (locale, expected) in [(EditorLocale::English, "摆放组 (1)"), (EditorLocale::Chinese, "摆放组（1项）")] {
        app.insert_resource(locale);
        for _ in 0..2 {
            app.update();
            assert_eq!(app.world().get::<Text>(caption_text).unwrap().as_str(), expected);
        }
    }
    let model_icon = type_icon(&app, model, "icons/editor/tree_glb.png");
    click_name(&mut app, model);
    assert_eq!(app.world().resource::<EditorGltfBrowserState>().selected_placement_id.as_deref(), Some("主模型"));
    click_name(&mut app, group);
    {
        let state = app.world().resource::<EditorGltfBrowserState>();
        assert_eq!(state.selected_group.as_deref(), Some("摆放组"));
        assert_eq!(state.published_entries_revision, revision, "名称选择保留原树投影");
        assert!(state.expanded_groups.is_empty() && state.expanded_placements.is_empty());
        assert!(state.asset_demand_counts.is_empty(), "选择模型根无需请求Scene0");
    }
    branch_arrow(&app, model, "icons/editor/tree_expand.png");
    click(&mut app, window, model_icon, MouseButton::Left);
    let group = row_at(&mut app, true);
    let group_arrow = branch_arrow(&app, group, "icons/editor/tree_expand.png");
    click(&mut app, window, group_arrow, MouseButton::Left);
    {
        let state = app.world().resource::<EditorGltfBrowserState>();
        assert_eq!(state.selected_group.as_deref(), Some("摆放组"), "点击图标或箭头开合均保留原选择");
        assert!(state.expanded_placements.contains("主模型") && state.expanded_groups.contains("摆放组"));
        assert_eq!(state.asset_demand_counts.get("gltf/scene-tree-input-fixture.glb"), Some(&1));
        assert!(state.entries.iter().any(|entry| entry.depth == 1 && matches!(&entry.kind,
            EditorGltfBrowserEntryKind::Placement { placement_id, collapsed: true, .. } if placement_id == "分组模型")));
    }
    let main_glb = {
        let world = app.world_mut();
        world.query::<(Entity, &SceneEditorGltfBrowserRow)>().iter(world)
            .find_map(|(entity, row)| (row.main_glb == Some(MainSceneGlbRow::File)).then_some(entity)).unwrap()
    };
    assert!(matches!(app.world().get::<SceneObjectRow>(main_glb).unwrap().0.as_ref().unwrap().key, SceneObjectKey::MainSceneGlb));
    let root_icon = type_icon(&app, main_glb, "icons/editor/tree_glb.png");
    click_name(&mut app, main_glb);
    let scene = app.world().resource::<SceneEditorState>().selected_scene_id.clone().unwrap();
    let state = app.world().resource::<EditorGltfBrowserState>();
    assert!(state.is_main_glb_selected(&scene) && state.collapsed_main_glb.is_none());
    assert!(state.selected_group.is_none() && state.selected_placement_id.is_none());
    assert!(state.expanded_placements.contains("主模型") && state.expanded_groups.contains("摆放组"));
    let root_arrow = branch_arrow(&app, main_glb, "icons/editor/tree_collapse.png");
    click(&mut app, window, root_icon, MouseButton::Left);
    assert_eq!(app.world().get::<Node>(contents).unwrap().display, Display::None);
    assert!(app.world().resource::<EditorGltfBrowserState>().is_main_glb_selected(&scene));
    assert_eq!(app.world().get::<Node>(main_glb).unwrap().display, Display::Flex);
    click(&mut app, window, root_arrow, MouseButton::Left);
    assert_eq!(app.world().get::<Node>(contents).unwrap().display, Display::Flex);
    let model = row_at(&mut app, false);
    click_name(&mut app, model);
    let state = app.world().resource::<EditorGltfBrowserState>();
    assert!(state.selected_main_row.is_none());
    assert_eq!(state.selected_placement_id.as_deref(), Some("主模型"));
    let animation_by_id = |app: &mut App, expected: &str| {
        let world = app.world_mut();
        world.query::<(Entity, &SceneEditorGltfBrowserRow)>().iter(world)
            .find_map(|(entity, row)| {
                matches!(&row.main_glb, Some(MainSceneGlbRow::Animation { id, .. }) if id == expected).then_some(entity)
            }).unwrap()
    };
    let first = animation_by_id(&mut app, &first_clip);
    let second = animation_by_id(&mut app, &second_clip);
    assert_ne!(first, second, "同一主 GLB 的两个片段各有可见行");
    let read_only = {
        let world = app.world_mut();
        world.query::<(Entity, &SceneEditorGltfBrowserRow)>().iter(world)
            .find_map(|(entity, row)| (row.main_glb == Some(MainSceneGlbRow::ReadOnlyAnimation(0))).then_some(entity)).unwrap()
    };
    let slot = |row| app.world().get::<SceneEditorGltfBrowserRow>(row).unwrap().slot;
    assert!(slot(read_only) < slot(first) && slot(first) < slot(second) && slot(second) < slot(model));
    assert_eq!(app.world().get::<Text>(row_name(&app, read_only)).unwrap().as_str(), "导入动画");
    assert!(matches!(app.world().get::<SceneObjectRow>(read_only).unwrap().0.as_ref().unwrap().key,
        SceneObjectKey::MainFileAnimation(0)), "只读片段仍可双击进入文件时间轴");
    let animation_icon = type_icon(&app, first, "icons/editor/tree_animation.png");
    click(&mut app, window, animation_icon, MouseButton::Left);
    let state = app.world().resource::<EditorGltfBrowserState>();
    assert_eq!(state.selected_scene_animation(&scene), Some(first_clip.as_str()));
    assert_eq!(state.selected_placement_id.as_deref(), Some("主模型"), "选择动画仍保留原视口姿势目标");
    assert_eq!(state.transform_placement_id(), Some("主模型"));
    let motion = &app.world().resource::<EditorAuthoringSession>().draft.as_ref().unwrap().motion;
    assert_eq!(motion.active_clip_id(), Some(second_clip.as_str()), "单击只选树行，保留正在编辑的片段");
    click_name(&mut app, second);
    assert_eq!(app.world().resource::<EditorGltfBrowserState>().selected_scene_animation(&scene), Some(second_clip.as_str()));
    click_name(&mut app, read_only);
    assert!(app.world().resource::<EditorGltfBrowserState>().selected_scene_animation(&scene).is_none());
    click_name(&mut app, model);
    assert!(app.world().resource::<EditorGltfBrowserState>().selected_main_row.is_none());
    let session = app.world().resource::<EditorAuthoringSession>();
    assert!(session.undo.is_empty());
    assert!(!app.world().resource::<SceneEditorState>().dirty);
}

#[test]
fn scene_tree_click_switches_root_and_mesh_rows_without_changing_the_viewport_tool() {
    use crate::ui::sidebars::{EditorNavigatorTab, EditorRightSidebarTab, SceneEditorSidebarState};
    let path = crate::authoring::workspace_asset_root().join("gltf/test.glb");
    let file = super::super::CachedGltfAsset::test_file(path.to_str().unwrap(),
        serde_json::json!({"nodes":[{"name":"对象"}],"scenes":[{"nodes":[0]}]})).file.unwrap();
    let row = super::super::mounted::FileRow::at(&file, Some("asset-b".into()), 1, &Default::default());
    for (mode, kind) in [
        (ViewportMode::Move, EditorGltfBrowserEntryKind::Placement {
            placement_id: "asset-b".into(),
            collapsed: true,
            expandable: false,
            glb: true,
        }),
        (ViewportMode::Rotate, EditorGltfBrowserEntryKind::FileContent(row.clone())),
        (ViewportMode::Scale, EditorGltfBrowserEntryKind::FileContent(row)),
    ] {
        let mut editor = SceneEditorState { open: true, ..default() };
        let mut tools = ViewportModeState::default();
        crate::viewport::placement_move::set_placement_mode(&mut editor, Some(&mut tools), mode);
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(editor)
            .insert_resource(tools)
            .init_resource::<SceneEditorNumericScrubMouseGuard>()
            .init_resource::<EditorAuthoringSession>()
            .init_resource::<EditorGltfBrowserState>()
            .init_resource::<PlacementMoveState>()
            .init_resource::<SelectedPlacementViewportState>()
            .init_resource::<EditorViewportSelectionState>()
            .init_resource::<LayerCandidateState>()
            .init_resource::<SceneEditorSidebarState>()
            .add_systems(Update, handle_gltf_browser_input);
        app.world_mut().resource_mut::<SceneEditorSidebarState>().navigator = EditorNavigatorTab::SceneTree;
        app.world_mut().resource_mut::<LayerCandidateState>().selected = Some(LayerTarget::Placement("asset-a".into()));
        let old_mesh = mesh("asset-a");
        {
            let mut state = app.world_mut().resource_mut::<EditorGltfBrowserState>();
            state.selected_placement_id = Some("asset-a".into());
            state.selection = Some(old_mesh.clone());
            state
                .placement_asset_paths
                .insert("asset-b".into(), "gltf/test.glb".into());
            state.entries = vec![EditorGltfBrowserEntry {
                kind: kind.clone(),
                display_name: "B".into(),
                depth: 0,
                selection: Some(mesh("asset-b")),
            }];
        }
        let row = app
            .world_mut()
            .spawn((
                EditorButtonClick::triggered(),
                SceneEditorGltfBrowserRow {
                    slot: 0,
                    entry_index: Some(0),
                    entries_revision: 0,
                    main_glb: None,
                },
            ))
            .id();
        app.world_mut().resource_mut::<PlacementMoveState>().capture_mouse();
        app.update(); // 已经由手柄拥有的拖动不能被行接管。
        *app.world_mut().resource_mut::<PlacementMoveState>() = PlacementMoveState::default();
        app.update(); // 手势归还后不重放拖动期间的边沿。
        assert_eq!(
            app.world()
                .resource::<EditorGltfBrowserState>()
                .selected_placement_id
                .as_deref(),
            Some("asset-a")
        );
        app.world_mut().entity_mut(row).insert(EditorButtonClick::triggered());
        app.update();
        let state = app.world().resource::<EditorGltfBrowserState>();
        assert_eq!(state.selected_placement_id.as_deref(), Some("asset-b"));
        let expected_mesh = (!matches!(kind, EditorGltfBrowserEntryKind::Placement { .. })).then(|| mesh("asset-b"));
        assert_eq!(state.selection, expected_mesh);
        let right = if matches!(kind, EditorGltfBrowserEntryKind::FileContent(_)) { EditorRightSidebarTab::Assets } else { EditorRightSidebarTab::Scene };
        assert_eq!(app.world().resource::<SceneEditorSidebarState>().right, right);
        assert_eq!(app.world().resource::<ViewportModeState>().mode, mode);
        let editor = app.world().resource::<SceneEditorState>();
        assert!(editor.placement_transform_enabled);
        assert!(!editor.dirty);
    }
}

#[test]
fn scene_file_click_shows_author_fields_only_for_placement_and_bound_source_nodes() {
    use super::super::{CachedGltfAsset, content::Kind, main_file::MainFile, mounted::FileRow};
    use crate::ui::sidebars::{EditorNavigatorTab, EditorRightSidebarTab::{Assets, Scene}, SceneEditorSidebarState};
    use bevy::ecs::system::RunSystemOnce;
    use feathrise_editor_animation_model::request::GlbTreeSelection;

    let (mut app, _, viewport_node) = crate::viewport::placement_move::interaction_tests::app();
    let camera = crate::viewport::placement_move::interaction_tests::camera(&app);
    let origin = Vec3::from_array(crate::viewport::placement_move::interaction_tests::record().translation);
    let cursor = camera.project(origin + Vec3::X * camera.handle_length(origin).unwrap() * 0.65).unwrap();
    let world = app.world_mut();
    world.get_mut::<bevy::ui::RelativeCursorPosition>(viewport_node).unwrap().normalized = Some(cursor);
    world.init_resource::<SelectedPlacementViewportState>();
    world.init_resource::<EditorViewportSelectionState>();
    world.init_resource::<GlbTreeSelection>();
    world.init_resource::<crate::ui::scene_context_menu::SceneContextMenuState>();
    world.init_resource::<crate::viewport::multi_select::PlacementSelectionSet>();
    world.init_resource::<SceneEditorSidebarState>();
    world.resource_mut::<SceneEditorSidebarState>().navigator = EditorNavigatorTab::SceneTree;
    let source_path = "gltf/source.glb";
    let (main_path, placement) = {
        let mut session = world.resource_mut::<EditorAuthoringSession>();
        let draft = session.draft.as_mut().unwrap();
        draft.placement_glb_hash = Some("主场景".into());
        let mut source = crate::viewport::placement_move::interaction_tests::record();
        source.id = "引用实例".into();
        source.asset_path = source_path.into();
        draft.placements.placements.push(source);
        (draft.placements_path(), draft.placements.placements[0].id.clone())
    };
    let root = crate::authoring::workspace_asset_root();
    let load = |relative: &str| CachedGltfAsset::test_file(root.join(relative).to_str().unwrap(), serde_json::json!({
        "scenes":[{"nodes":[0]}], "nodes":[{"name":"对象","mesh":0,"children":[1,2,3,4,5]},
            {"name":"子节点","mesh":1},{"name":"作者文件夹","extras":{"feathrise_folder":true}},
            {"name":"普通空节点"},{"name":"带网格的骨骼","mesh":0},{"name":"无网格的骨骼"}],
        "meshes":[{"name":"身体","primitives":[{}]},{"name":"配件","primitives":[{}]}], "skins":[{"joints":[4,5]}],
        "animations":[{"name":"行走"}], "materials":[{"name":"蓝布"}]
    }));
    let main = load(&main_path).file.unwrap();
    let source_asset = load(source_path);
    let source = source_asset.file.clone().unwrap();
    {
        let revision = world.resource::<EditorAuthoringSession>().placement_structure_revision;
        let mut state = world.resource_mut::<EditorGltfBrowserState>();
        state.main_file = Some(MainFile::new(main.clone(), &[(0, placement.clone())].into()));
        state.placement_asset_paths.insert("引用实例".into(), source_path.into());
        state.select_indexed_test_placement(&placement, 0, revision);
        state.select_indexed_test_placement("引用实例", 1, revision);
        state.assets.insert(source_path.into(), source_asset);
    }
    let mut rows = Vec::new();
    let mut viewport_mesh = None;
    for (instance, kind, index, right) in [
        (None, Kind::Node, 0, Scene), (None, Kind::Mesh(1), 0, Assets),
        (None, Kind::Primitive { mesh: 0 }, 0, Assets), (None, Kind::Node, 1, Assets),
        (None, Kind::Material, 0, Assets),
        (Some("引用实例"), Kind::Node, 0, Scene), (Some("引用实例"), Kind::Node, 2, Scene),
        (Some("引用实例"), Kind::Node, 3, Assets), (Some("引用实例"), Kind::Joint, 4, Assets),
        (Some("引用实例"), Kind::Joint, 5, Assets), (Some("引用实例"), Kind::Animation, 0, Assets),
        (Some("引用实例"), Kind::Material, 0, Assets),
        (Some("引用实例"), Kind::Mesh(1), 0, Assets),
        (Some("引用实例"), Kind::Primitive { mesh: 0 }, 0, Assets),
    ] {
        let (file, relative) = if instance.is_some() { (&source, source_path) } else { (&main, main_path.as_str()) };
        let raw = (0..file.index.len()).find(|&raw| file.index.get(raw).is_some_and(|row| row.kind == kind && row.index == index)).unwrap();
        let mut state = world.resource_mut::<EditorGltfBrowserState>();
        let row = FileRow::at(file, instance.map(str::to_owned), raw, &state);
        let selection = row.mesh_selection(false);
        let slot = state.entries.len();
        state.entries.push(EditorGltfBrowserEntry { kind: EditorGltfBrowserEntryKind::FileContent(row),
            display_name: String::new(), depth: 0, selection: selection.clone() });
        if instance.is_none() { state.main_glb_entry_count += 1; }
        let entity = world.spawn((EditorButtonClick::triggered(), UiInteraction::None, Node::default(), BackgroundColor::default(),
            BorderColor::default(), SceneEditorGltfBrowserRow { slot, entry_index: Some(slot), entries_revision: 0, main_glb: None })).id();
        world.spawn(ChildOf(entity));
        world.run_system_once(handle_gltf_browser_input).unwrap();
        world.entity_mut(entity).remove::<EditorButtonClick>();
        assert_eq!(world.resource::<SceneEditorSidebarState>().right, right, "{instance:?} {kind:?}");
        let state = world.resource::<EditorGltfBrowserState>();
        // 主文件的全局材质没有所属摆放，引用模型的材质仍保留该实例身份。
        assert_eq!(state.selected_placement_id.as_deref(), instance.or_else(|| (!kind.is_material()).then_some(placement.as_str())));
        assert_eq!(state.selection, selection);
        if instance.is_some() {
            match (kind, index) {
                (Kind::Node, 2) => assert!(state.selection.as_ref().unwrap().is_source_folder()),
                (Kind::Node, 3) | (Kind::Joint, 5) | (Kind::Animation | Kind::Material, _) => assert!(state.selection.is_none()),
                _ => assert!(state.selection.as_ref().is_some_and(|mesh| mesh.valid && mesh.mesh_index == Some(0))),
            }
        }
        let inspection = world.resource::<GlbTreeSelection>();
        let properties = inspection.properties_for(&root, relative).unwrap();
        let expected = file.index.properties(raw).unwrap();
        assert_eq!(inspection.item, file.index.get(raw).unwrap().content_item());
        assert_eq!((&properties.name, properties.kind, properties.section, &properties.fields, properties.local, properties.action),
            (&expected.name, expected.kind, expected.section, &expected.fields, expected.local, expected.action));
        // 属性、视口工具和已聚焦的数值框复核同一作者对象。
        let editor = world.resource::<SceneEditorState>();
        let session = world.resource::<EditorAuthoringSession>();
        let placement_editable = instance.is_none() && kind == Kind::Node && index == 0;
        let source_editable = instance.is_some() && right == Scene;
        let viewport_target = crate::viewport::placement_move::selected_record(editor, session, state,
            world.resource::<LayerCandidateState>(), world.resource::<crate::resources::SceneEditorViewportState>());
        assert_eq!(viewport_target.map(|(_, record)| record.id.as_str()), placement_editable.then_some(placement.as_str()), "{instance:?} {kind:?}");
        assert_eq!(crate::ui::placement_transform::selected_target(state, session).is_some(), placement_editable);
        assert_eq!(crate::ui::scene_source_glb::selected_record(state, editor, session).is_some(), source_editable);
        if kind.is_material() {
            use crate::ui::scene_context_menu::{SceneMenuAction, SceneObjectKey, SceneObjectRow};
            world.run_system_once(super::super::bind_scene_menu_rows).unwrap();
            let target = world.get::<SceneObjectRow>(entity).unwrap().0.as_ref().unwrap();
            let SceneObjectKey::GlbMaterials { file, placement } = &target.key else { panic!("材质误绑定为场景对象") };
            let session = world.resource::<EditorAuthoringSession>();
            assert_eq!(file.material_path(*placement, session.draft.as_ref().unwrap()).as_deref(), Some(relative));
            assert!(target.allows(SceneMenuAction::CleanUnusedMaterials));
            assert!(!target.allows(SceneMenuAction::Delete) && !target.allows(SceneMenuAction::RenameSourceNode));
            let mut locked = target.clone();
            locked.locked = true;
            assert!(!locked.allows(SceneMenuAction::CleanUnusedMaterials));
        }
        if instance.is_some() && selection.is_some() {
            use crate::ui::scene_context_menu::{SceneMenuAction, SceneObjectKey, SceneObjectRow};
            world.run_system_once(super::super::bind_scene_menu_rows).unwrap();
            let target = world.get::<SceneObjectRow>(entity).unwrap().0.as_ref().unwrap();
            assert_eq!(target.allows(SceneMenuAction::RenameSourceNode), source_editable);
            assert!(target.allows(SceneMenuAction::RevealGlb));
            if !source_editable {
                assert!(matches!(target.key, SceneObjectKey::SourceGlbData { .. }));
                assert!(target.allows(SceneMenuAction::EditSourceGlbAnimation) && target.allows(SceneMenuAction::Focus));
                assert!(!target.allows(SceneMenuAction::Delete) && !target.allows(SceneMenuAction::NewSourceFolder));
                let target = target.clone();
                world.resource_mut::<crate::ui::scene_context_menu::SceneContextMenuState>().ready =
                    Some(crate::ui::scene_context_menu::SceneObjectRequest { target, action: SceneMenuAction::Focus, name: String::new() });
                world.resource_mut::<EditorGltfBrowserState>().clear_viewport_selection();
                world.resource_mut::<GlbTreeSelection>().clear();
                world.run_system_once(crate::ui::scene_context_menu::select_target_for_tests).unwrap();
                let focused = world.resource::<EditorGltfBrowserState>();
                assert!(focused.transform_source_node().is_none() && focused.transform_placement_id().is_none());
                assert_eq!(world.resource::<GlbTreeSelection>().properties.as_ref().unwrap().kind, expected.kind);
                assert_eq!(world.resource::<SceneEditorSidebarState>().right, Assets);
            }
        }
        if right == Assets {
            world.resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
            world.run_system_once(crate::viewport::placement_move::handle_placement_move).unwrap();
            assert!(!world.resource::<PlacementMoveState>().owns_mouse(), "浏览 {kind:?} 时不能接住所属摆放的移动轴");
            world.resource_mut::<ButtonInput<MouseButton>>().reset_all();
            assert!(world.resource::<EditorAuthoringSession>().undo.is_empty());
        }
        world.resource_mut::<ViewportModeState>().mode = ViewportMode::Select;
        world.run_system_once(crate::viewport::multi_select::advance_multi_selection).unwrap();
        assert_eq!(world.resource::<crate::viewport::multi_select::PlacementSelectionSet>().members.len(),
            usize::from(placement_editable), "Shift 追加只继承明确选中的完整摆放 {instance:?} {kind:?}");
        world.resource_mut::<ViewportModeState>().mode = ViewportMode::Move;
        if instance.is_some() && matches!(kind, Kind::Mesh(_)) { viewport_mesh = selection; }
        rows.push((entity, placement_editable, instance.is_some() && kind == Kind::Node && index == 0));
    }
    // 跟随只影响滚动和展开。相同的网格命中在两种树模式下均应高亮所属对象，不能跳到只读数据行。
    for (hit_mesh, follow, compact) in [
        (false, false, false), (true, false, false), (true, true, false), (true, false, true), (true, true, true),
    ] {
        world.resource_mut::<SceneEditorSidebarState>().scene_tree.follow_selection = follow;
        let mut state = world.resource_mut::<EditorGltfBrowserState>();
        state.compact_tree = compact;
        if hit_mesh { state.select_mesh_from_viewport(viewport_mesh.clone().unwrap()); }
        else { state.select_primitive_placement_from_viewport(placement.clone()); }
        world.run_system_once(sync_gltf_browser_rows).unwrap();
        for &(entity, main_placement, source_node) in &rows {
            let selected = if hit_mesh { source_node } else { main_placement };
            assert_eq!(world.get::<BackgroundColor>(entity).unwrap().0, tree_row_colors(selected, false, UiInteraction::None).0);
        }
    }
    world.resource_mut::<EditorGltfBrowserState>().compact_tree = false;
    // 主文件内的原生摆放和外部引用根都属于场景摆放选集。Ctrl 增减不把只读资源收入选集。
    let native = rows[0].0;
    let mut state = world.resource_mut::<EditorGltfBrowserState>();
    let slot = state.entries.len();
    state.entries.push(EditorGltfBrowserEntry { kind: EditorGltfBrowserEntryKind::Placement {
        placement_id: "引用实例".into(), collapsed: true, expandable: true, glb: true,
    }, display_name: String::new(), depth: 0, selection: None });
    let reference = world.spawn(SceneEditorGltfBrowserRow { slot, entry_index: Some(slot), entries_revision: 0, main_glb: None }).id();
    world.init_resource::<ButtonInput<KeyCode>>();
    let click = |world: &mut World, row: Entity| {
        world.entity_mut(row).insert(EditorButtonClick::triggered());
        world.run_system_once(handle_gltf_browser_input).unwrap();
        world.entity_mut(row).remove::<EditorButtonClick>();
    };
    click(world, native);
    world.resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::ControlLeft);
    click(world, reference);
    assert_eq!(world.resource::<crate::viewport::multi_select::PlacementSelectionSet>().members.len(), 2);
    click(world, native);
    let selection = world.resource::<crate::viewport::multi_select::PlacementSelectionSet>();
    assert_eq!(selection.members.len(), 1);
    assert_eq!(selection.members[0].id, "引用实例");
}

#[test]
fn static_patch_selection_scene_tree_click_publishes_world_anchor_and_rejects_disabled_source() {
    use crate::viewport::multi_select::PlacementSelectionSet;
    use bevy::ecs::system::RunSystemOnce;
    use feathrise_scene_content::{ScenePlacementTerrainPatch, SceneTerrainDescriptor, SceneTerrainKind, SceneTerrainObject, TerrainId, TerrainObjectTransform};
    for enabled in [true, false] {
        let (mut app, _, _) = crate::viewport::placement_move::interaction_tests::app();
        app.init_resource::<PlacementSelectionSet>()
            .init_resource::<SelectedPlacementViewportState>()
            .init_resource::<EditorViewportSelectionState>();
        app.world_mut().resource_mut::<SceneEditorState>().placement_transform_enabled = false;
        let source = SceneTerrainObject {
            clipmap_stitches: default(), mesh_lod: None,
            id: TerrainId::parse("tree-selection-source").unwrap(), display_name: "场景树选择夹具".into(), enabled,
            transform: TerrainObjectTransform { translation: [31.0, 8.0, -23.0], yaw_degrees: 37.0,
                pitch_degrees: 17.0, roll_degrees: -11.0, scale: [2.0, 3.0, 4.0] },
            world_min: [0.0; 2], world_max: [64.0; 2],
            terrain: SceneTerrainDescriptor { kind: SceneTerrainKind::SparseClipmap, ..SceneTerrainDescriptor::empty() },
            voxel: None, surface_path: None, vegetation_path: None, water_path: None, puddles: None,
        };
        let (id, world) = {
            let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
            let draft = session.draft.as_mut().unwrap();
            let record = &mut draft.placements.placements[0];
            record.terrain_patch = Some(ScenePlacementTerrainPatch { terrain_id: Some(source.id.clone()), ..default() });
            let world = source.transform.as_transform().transform_point(Vec3::from_array(record.translation));
            let id = record.id.clone();
            draft.manifest.terrains = Some(vec![source].into());
            (id, world)
        };
        {
            let mut browser = app.world_mut().resource_mut::<EditorGltfBrowserState>();
            browser.placement_asset_paths.insert(id.clone(), "gltf/test.glb".into());
            browser.entries = vec![EditorGltfBrowserEntry { kind: EditorGltfBrowserEntryKind::Placement {
                placement_id: id.clone(), collapsed: true, expandable: false, glb: true,
            }, display_name: "三维地形".into(), depth: 0, selection: None }];
        }
        app.world_mut().spawn((EditorButtonClick::triggered(), SceneEditorGltfBrowserRow { slot: 0, entry_index: Some(0), entries_revision: 0, main_glb: None }));
        app.world_mut().run_system_once(handle_gltf_browser_input).unwrap();
        let selection = app.world().resource::<PlacementSelectionSet>();
        let browser = app.world().resource::<EditorGltfBrowserState>();
        if enabled {
            assert_eq!(selection.members.len(), 1);
            assert!(selection.members[0].position.abs_diff_eq(world, 0.0001));
            assert_eq!(browser.selected_placement_id.as_deref(), Some(id.as_str()));
        } else {
            assert!(selection.members.is_empty());
            assert!(browser.selected_placement_id.is_none(), "禁用来源不能通过真实场景树点击重新取得编辑资格");
        }
        assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
    }
}
