//! 场景树真实输入回归，验证类型图标和箭头开合、名称选择。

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
        orphaned_water_binding: false, empty_source_folder: false,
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
        yaw_degrees: 0.0, scale: [1.0; 3], water_surfaces: Vec::new(),
    };
    let [first_clip, second_clip] = {
        let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
        let draft = session.draft.as_mut().unwrap();
        draft.placement_glb_hash = Some("测试主场景".into());
        draft.placements.placements = vec![record("主模型", ""), record("分组模型", "摆放组")];
        let path = draft.placements_path();
        let bytes = feathrise_scene_content::write_scene_placements_glb(&draft.placements, &path, None).unwrap();
        let path = std::path::Path::new(&path);
        let standard = AnimationDocument::from_glb_bytes(path, bytes).unwrap();
        let mut foreign = Clip { name: "导入动画".into(), source_index: 0, channels: Vec::new() };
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
        .add_systems(Update, (spawn_gltf_browser_rows, sync_gltf_browser_rows, sync_root_row,
            super::super::sync_gltf_row_toggles, super::super::bind_scene_menu_rows)
            .chain().in_set(crate::SceneEditorSystemSet::Presentation));
    for _ in 0..5 { app.update(); }

    let row_at = |app: &mut App, index| {
        let world = app.world_mut();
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
    let model = row_at(&mut app, 0);
    let group = row_at(&mut app, 1);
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
    let group = row_at(&mut app, 1);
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
    let model = row_at(&mut app, 0);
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
    assert!(slot(first) < slot(second) && slot(second) < slot(read_only) && slot(read_only) < slot(model));
    assert_eq!(app.world().get::<Text>(row_name(&app, read_only)).unwrap().as_str(), "导入动画");
    assert!(app.world().get::<SceneObjectRow>(read_only).is_some_and(|target| target.0.is_none()),
        "只读片段没有右键编辑目标");
    let animation_icon = type_icon(&app, first, "icons/editor/tree_file.png");
    click(&mut app, window, animation_icon, MouseButton::Left);
    let state = app.world().resource::<EditorGltfBrowserState>();
    assert_eq!(state.selected_scene_animation(&scene), Some(first_clip.as_str()));
    assert_eq!(state.selected_placement_id.as_deref(), Some("主模型"), "选择动画仍保留原视口姿势目标");
    let motion = &app.world().resource::<EditorAuthoringSession>().draft.as_ref().unwrap().motion;
    assert_eq!(motion.active_clip_id(), Some(second_clip.as_str()), "单击只选树行，保留正在编辑的片段");
    click_name(&mut app, second);
    assert_eq!(app.world().resource::<EditorGltfBrowserState>().selected_scene_animation(&scene), Some(second_clip.as_str()));
    click_name(&mut app, read_only);
    assert_eq!(app.world().resource::<EditorGltfBrowserState>().selected_scene_animation(&scene), Some(second_clip.as_str()));
    click_name(&mut app, model);
    assert!(app.world().resource::<EditorGltfBrowserState>().selected_main_row.is_none());
    let session = app.world().resource::<EditorAuthoringSession>();
    assert!(session.undo.is_empty());
    assert!(!app.world().resource::<SceneEditorState>().dirty);
}

#[test]
fn scene_tree_click_switches_root_and_mesh_rows_without_changing_the_viewport_tool() {
    for (mode, kind) in [
        (ViewportMode::Move, EditorGltfBrowserEntryKind::Placement {
            placement_id: "asset-b".into(),
            collapsed: true,
            expandable: false,
            glb: true,
        }),
        (ViewportMode::Rotate, EditorGltfBrowserEntryKind::Mesh),
        (ViewportMode::Scale, EditorGltfBrowserEntryKind::MissingWaterBinding),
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
            .add_systems(Update, handle_gltf_browser_input);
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
        assert_eq!(app.world().resource::<ViewportModeState>().mode, mode);
        let editor = app.world().resource::<SceneEditorState>();
        assert!(editor.placement_transform_enabled);
        assert!(!editor.dirty);
    }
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
            record.water_surfaces.clear();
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
