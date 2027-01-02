use crate::ui::gltf_browser::mounted::MountedRow;
use feathrise_scene_content::ScenePlacementAssetTarget;

use super::*;
use crate::ui::gltf_browser::{CachedGltfAsset, EditorGltfMeshSelection, PlacementSignature};

fn placement_signature(index: usize) -> PlacementSignature {
    PlacementSignature {
        editor: Default::default(),
        placement_id: format!("instance-{index}"),
        asset_path: format!("gltf/{index}.glb"),
        asset_target: Default::default(), // 展开预算夹具全部使用历史Scene0。
    }
}

#[test]
fn new_placement_reveals_its_published_row_once_after_a_budgeted_build() {
    use bevy::{ecs::system::RunSystemOnce, math::Affine2, prelude::*};
    use super::super::SceneEditorGltfBrowserRow;
    let mut browser = EditorGltfBrowserState { signature: (0..600).map(placement_signature).collect(), ..Default::default() };
    browser.reveal_created(CreatedItem::Placement("instance-582".into()), None, 0);
    request_visible_entries_rebuild(&mut browser);
    assert!(!advance_visible_entries_build(&mut browser));
    assert!(browser.created_row.as_ref().unwrap().index.is_none());
    while !advance_visible_entries_build(&mut browser) {}
    assert_eq!(browser.created_row.as_ref().unwrap().index, Some(582));
    let revision = browser.published_entries_revision;
    let mut world = World::new();
    world.insert_resource(browser);
    let geometry = |y, height| (ComputedNode { size: Vec2::new(200., height), content_size: Vec2::splat(800.),
        inverse_scale_factor: 0.5, ..default() }, UiGlobalTransform::from(Affine2::from_translation(Vec2::new(100., y))));
    let view = world.spawn((crate::ui::scene_inspector::InspectorTree, ScrollPosition::default(), geometry(100., 200.))).id();
    let slot = world.spawn((SceneEditorGltfBrowserRow { slot: 6, entry_index: Some(582), entries_revision: revision - 1,
        main_glb: None }, geometry(260., 40.))).id();
    world.run_system_once(super::super::organize::reveal_created_row).unwrap();
    assert_eq!(world.get::<ScrollPosition>(view).unwrap().y, 0.);
    world.get_mut::<SceneEditorGltfBrowserRow>(slot).unwrap().entries_revision = revision;
    world.run_system_once(super::super::organize::reveal_created_row).unwrap();
    assert_eq!(world.get::<ScrollPosition>(view).unwrap().y, 40.);
    world.get_mut::<ScrollPosition>(view).unwrap().y = 11.;
    world.run_system_once(super::super::organize::reveal_created_row).unwrap();
    assert_eq!(world.get::<ScrollPosition>(view).unwrap().y, 11.);
}

#[test]
fn main_glb_prefix_preserves_original_group_membership() {
    let main_glb = "scenes/MAP-local/scene.glb";
    let mut signature = (0..8).map(placement_signature).collect::<Vec<_>>();
    for index in [1, 3, 6] {
        signature[index].asset_path.clear();
        signature[index].asset_target = ScenePlacementAssetTarget::DEFAULT_CUBOID;
    }
    for index in [2, 4, 7] {
        signature[index].asset_target = ScenePlacementAssetTarget::Primitive {
            mesh: 0, primitive: 0, material: None, collision: false,
        };
    }
    for index in [2, 4] {
        signature[index].asset_path = main_glb.to_owned();
    }
    for (index, group) in [(3, "内嵌组"), (4, "内嵌组"), (5, "混合组"), (6, "混合组")] {
        std::sync::Arc::make_mut(&mut signature[index].editor).group = group.into();
    }
    let mut state = EditorGltfBrowserState {
        main_glb_path: Some(main_glb.into()),
        placement_group_names: ["内嵌组".into(), "混合组".into()].into(),
        expanded_groups: ["内嵌组".into(), "混合组".into()].into_iter().collect(),
        signature,
        ..Default::default()
    };

    request_visible_entries_rebuild(&mut state);
    assert!(advance_visible_entries_build(&mut state));

    let rows = state.entries.iter().map(|entry| {
        let (identity, glb) = match &entry.kind {
            EditorGltfBrowserEntryKind::Placement { placement_id, glb, .. } =>
                (placement_id.as_str(), *glb),
            EditorGltfBrowserEntryKind::Group { name, .. } => (name.as_str(), false),
            _ => panic!("此夹具没有网格子行"),
        };
        (identity, entry.depth, glb)
    }).collect::<Vec<_>>();
    assert_eq!(state.main_glb_entry_count, 5);
    assert_eq!(rows[..state.main_glb_entry_count], [
        ("instance-1", 0, false), ("instance-2", 0, false), ("内嵌组", 0, false),
        ("instance-3", 1, false), ("instance-4", 1, false),
    ]);
    assert_eq!(rows[state.main_glb_entry_count..], [
        ("instance-0", 0, true), ("instance-7", 0, true), ("混合组", 0, false),
        ("instance-5", 1, true), ("instance-6", 1, false),
    ]);
    assert!(matches!(
        state.entries[7].kind, EditorGltfBrowserEntryKind::Group { first_member: Some(5), count: 2, .. }
    ));
}

/// 用真节点和网格构造深路径或宽树，覆盖编辑器实际读取的 glTF 索引。
fn mesh_document(paths: impl IntoIterator<Item = Vec<String>>) -> serde_json::Value {
    use serde_json::json;
    let mut nodes = Vec::new();
    let mut meshes = Vec::new();
    let mut roots = Vec::new();
    for path in paths {
        roots.push(nodes.len());
        let mut names = path.into_iter().peekable();
        while let Some(name) = names.next() {
            if names.peek().is_some() {
                nodes.push(json!({"name":name,"children":[nodes.len()+1]}));
            } else {
                nodes.push(json!({"name":name,"mesh":meshes.len()}));
                meshes.push(json!({"name":format!("mesh-{}",meshes.len()),"primitives":[]}));
            }
        }
    }
    json!({"scenes":[{"nodes":roots}],"nodes":nodes,"meshes":meshes})
}

#[test]
fn standalone_and_two_placements_show_the_same_content_and_fold_independently() {
    use crate::ui::gltf_browser::content::{Kind, Tree};
    use serde_json::json;
    use std::sync::atomic::AtomicBool;
    let first = placement_signature(0);
    let path = first.asset_path.clone();
    let mut second = placement_signature(1);
    second.asset_path = path.clone();
    let asset = CachedGltfAsset::test_file(&path, json!({
        "animations":[{"name":"往返"},{"name":"往返"}],
        "scenes":[{"nodes":[0]}], "nodes":[{"name":"角色","children":[1],"mesh":0,"skin":0},{"name":"Hips"}],
        "skins":[{"joints":[1]}], "meshes":[{"name":"身体","primitives":[{}]}],
        "materials":[{"name":"布料"}], "textures":[{}], "images":[{}], "cameras":[{}]
    }));
    let file = asset.file.as_ref().unwrap().clone();
    let mut standalone = Tree::new(file.index.clone(), &AtomicBool::new(false)).unwrap();
    let mut state = EditorGltfBrowserState { signature: vec![first, second], ..Default::default() };
    // 正式签名同时发布实例到源路径的映射，折叠只作用于当前已采用的文件。
    state.placement_asset_paths.extend(state.signature.iter().map(|record| (record.placement_id.clone(), record.asset_path.clone())));
    state.expanded_placements.extend(["instance-0".into(), "instance-1".into()]);
    state.assets.insert(path, asset);
    request_visible_entries_rebuild(&mut state);
    assert!(advance_visible_entries_build(&mut state));
    let shown = |state: &EditorGltfBrowserState, id: &str| -> Vec<usize> {
        state.entries.iter().filter_map(|entry| match &entry.kind {
            EditorGltfBrowserEntryKind::FileContent(row) if row.instance.as_deref() == Some(id) => {
                assert!(std::sync::Arc::ptr_eq(&row.file, &file));
                assert_eq!(entry.depth, file.index.tree_depth(row.raw).unwrap() + 1);
                Some(row.raw)
            }
            _ => None,
        }).collect()
    };
    let visible = |tree: &Tree| (0..tree.visible_len()).map(|i| tree.visible_at(i).unwrap()).collect::<Vec<_>>();
    assert_eq!(shown(&state, "instance-0"), visible(&standalone));
    assert_eq!(shown(&state, "instance-1"), visible(&standalone));
    for clip in 0..2 {
        let row = file.index.get(clip).unwrap();
        assert_eq!((row.kind, row.index, row.name.as_str()), (Kind::Animation, clip, "往返"));
    }
    assert!(visible(&standalone).iter().any(|&i| file.index.get(i).unwrap().kind == Kind::Joint));
    let raw = file.index.node_row(0).unwrap();
    let index = state.entries.iter().position(|entry| matches!(&entry.kind, EditorGltfBrowserEntryKind::FileContent(row)
        if row.instance.as_deref() == Some("instance-0") && row.raw == raw)).unwrap();
    state.toggle_tree_branch(index);
    assert!(advance_visible_entries_build(&mut state));
    assert_eq!(shown(&state, "instance-1"), visible(&standalone));
    standalone.toggle(raw);
    assert_eq!(shown(&state, "instance-0"), visible(&standalone));
    assert_ne!(shown(&state, "instance-0"), shown(&state, "instance-1"));
}

#[test]
fn compact_scene_hides_loose_branches_but_the_standalone_glb_keeps_them() {
    use crate::ui::gltf_browser::{content::{Kind, Tree}, main_file::MainFile};
    use serde_json::json;
    use std::sync::atomic::AtomicBool;

    let source = placement_signature(0);
    let source_path = source.asset_path.clone();
    let main_path = "scenes/MAP-local/scene.glb";
    let json = json!({
        "scenes":[{"nodes":[0,1,2]}], "nodes":[
            {"name":"Feathrise","extras":{"feathrise_scene_id":"map-local","feathrise_scene_version":feathrise_scene_content::SCENE_SCHEMA_VERSION}},
            {"name":"Feathrise"}, {"name":"组","children":[3]}, {"name":"网格","mesh":0},
            {"name":"已移除","children":[5]}, {"name":"下级","mesh":0}],
        "meshes":[{"primitives":[{}]}]
    });
    let main = CachedGltfAsset::test_file(main_path, json.clone()).file.unwrap();
    let mut state = EditorGltfBrowserState {
        main_glb_path: Some(main_path.into()), main_file: Some(MainFile::new(main.clone(), &Default::default())),
        placement_asset_paths: [(source.placement_id.clone(), source_path.clone())].into(),
        expanded_placements: [source.placement_id.clone()].into_iter().collect(),
        signature: vec![source], compact_tree: true, ..Default::default()
    };
    state.assets.insert(source_path.clone(), CachedGltfAsset::test_file(&source_path, json));
    request_visible_entries_rebuild(&mut state);
    assert!(advance_visible_entries_build(&mut state));
    let visible = |state: &EditorGltfBrowserState, instance: Option<&str>| {
        state.entries.iter().filter_map(|entry| {
            let EditorGltfBrowserEntryKind::FileContent(row) = &entry.kind else { return None; };
            let node = row.file.index.get(row.raw)?;
            (row.instance.as_deref() == instance && node.kind == Kind::Node).then_some(node.index)
        }).collect::<Vec<_>>()
    };
    for instance in [None, Some("instance-0")] {
        assert_eq!(visible(&state, instance), [1, 2, 3]);
    }
    state.compact_tree = false;
    request_visible_entries_rebuild(&mut state);
    state.retirement.advance_frame();
    assert!(advance_visible_entries_build(&mut state));
    for instance in [None, Some("instance-0")] {
        assert_eq!(visible(&state, instance), [1, 2, 3, 4, 5]);
    }
    let standalone = Tree::new(main.index.clone(), &AtomicBool::new(false)).unwrap();
    let marker = standalone.node_row(0).unwrap();
    assert!(standalone.visible_position(marker).is_some());
    assert_eq!(standalone.get(marker).unwrap().name, "Feathrise");
    assert_eq!(standalone.parent(standalone.node_row(3).unwrap()), standalone.node_row(2));
    assert!(standalone.scene_mesh_row(3).is_some());
    assert!(standalone.visible_position(standalone.node_row(5).unwrap()).is_some());
}

#[test]
fn builtin_geometry_keeps_its_rows_folds_and_selection_when_glb_indices_change() {
    use super::super::{main_file::MainFile, mounted::BuiltinPart, placement_toggle_record};
    use crate::authoring::{EditorAuthoringSession, test_heightfield_draft};
    use serde_json::json;

    let path = "scenes/test/scene.glb";
    let draft = CachedGltfAsset::test_file(path, json!({"scenes":[{"nodes":[]}]})).file.unwrap();
    let mut signature = (0..3).map(placement_signature).collect::<Vec<_>>();
    for placement in &mut signature {
        placement.asset_path.clear();
        placement.asset_target = ScenePlacementAssetTarget::DEFAULT_CUBOID;
    }
    let mut state = EditorGltfBrowserState {
        main_glb_path: Some(path.into()),
        main_file: Some(MainFile::new(draft, &Default::default())),
        placement_record_indices: signature.iter().enumerate().map(|(i, entry)| (entry.placement_id.clone(), i)).collect(),
        signature,
        ..Default::default()
    };
    let publish = |state: &mut EditorGltfBrowserState| {
        state.retirement.advance_frame();
        assert!(advance_visible_entries_build(state));
    };
    let part = |state: &EditorGltfBrowserState, id: &str, part| {
        state.entries.iter().position(|entry| matches!(&entry.kind, EditorGltfBrowserEntryKind::FileContent(file)
            if file.builtin.as_ref().is_some_and(|(owner, role)| owner == id && *role == part)))
    };
    let object = BuiltinPart::Object;
    let mesh = BuiltinPart::Mesh;
    let primitive = BuiltinPart::Primitive;
    let id = "instance-0";
    let compact_roundtrip = |state: &mut EditorGltfBrowserState| {
        state.compact_tree = true;
        request_visible_entries_rebuild(state);
        publish(state);
        assert_eq!(part(state, id, mesh), None);
        assert_eq!(part(state, id, primitive), None);
        let owner = |id| {
            let entry = part(state, id, object).unwrap();
            let EditorGltfBrowserEntryKind::FileContent(row) = &state.entries[entry].kind else { unreachable!() };
            row
        };
        let selected = state.picked_file.as_ref().unwrap();
        assert_eq!(selected.builtin.as_ref().map(|(owner, part)| (owner.as_str(), *part)), Some((id, primitive)));
        assert_eq!(owner(id).collapsed, None);
        assert!(selected.compact_selects_owner(owner(id)));
        assert!(!selected.compact_selects_owner(owner("instance-1")));

        state.compact_tree = false;
        request_visible_entries_rebuild(state);
        publish(state);
        assert_eq!(part(state, id, mesh), Some(1));
        assert_eq!(part(state, id, primitive), Some(2));
    };
    let mut scene = test_heightfield_draft(vec![0; 121].into());
    let mut record = crate::viewport::placement_move::interaction_tests::record();
    record.id = id.into();
    record.asset_path.clear();
    record.asset_target = ScenePlacementAssetTarget::DEFAULT_CUBOID;
    scene.placements.placements.push(record);
    let session = EditorAuthoringSession { draft: Some(scene), ..Default::default() };
    let toggle_record = |state: &EditorGltfBrowserState, raw: usize| {
        placement_toggle_record(state, &session, &state.entries[raw].kind).map(|(index, _)| index)
    };
    request_visible_entries_rebuild(&mut state);
    publish(&mut state);
    assert_eq!(state.entries.len(), 3);
    assert_eq!(part(&state, id, object), Some(0));

    state.toggle_tree_branch(0);
    publish(&mut state);
    assert_eq!(part(&state, id, mesh), Some(1));
    assert_eq!(part(&state, id, primitive), None);
    state.toggle_tree_branch(1);
    publish(&mut state);
    assert_eq!(part(&state, id, primitive), Some(2));
    assert_eq!([toggle_record(&state, 0), toggle_record(&state, 1), toggle_record(&state, 2)], [Some(0), None, None]);
    let old_object = state.entries[0].kind.clone();
    let EditorGltfBrowserEntryKind::FileContent(picked) = &state.entries[2].kind else { unreachable!() };
    let picked = picked.clone();
    assert!(picked.content_item().is_none());
    assert!(picked.properties(&state).unwrap().action.is_none());
    state.select_file_row(&picked, None);
    compact_roundtrip(&mut state);

    // 两个相同立方体共用资源网格 1。跨版本必须按摆放 ID 接回图元，而非取第一个同编号的网格。
    let file = CachedGltfAsset::test_file(path, json!({
        "scene":1, "scenes":[{"nodes":[1,2]},{"nodes":[0,1,2]}],
        "nodes":[{"name":"OtherSceneOnly"},{"name":"instance-0","mesh":1},{"name":"instance-1","mesh":1}],
        "meshes":[{"primitives":[{}]},{"primitives":[{}]}]
    })).file.unwrap();
    let saved = MainFile::new(file, &[(0, "instance-2".into()), (1, id.into()), (2, "instance-1".into())].into());
    assert!(state.set_main_file(Some(&saved)));
    assert!(placement_toggle_record(&state, &session, &old_object).is_none());
    let rebound = picked.reloaded(&state, false).unwrap();
    assert_eq!(rebound.builtin, picked.builtin);
    assert_eq!(rebound.file.index.get(rebound.raw).unwrap().kind, super::super::content::Kind::Primitive { mesh: 1 });
    assert!(rebound.properties(&state).unwrap().action.is_some());
    state.select_file_row(&rebound, None);
    request_visible_entries_rebuild(&mut state);
    publish(&mut state);
    assert_eq!(part(&state, id, object), Some(0));
    assert_eq!(part(&state, "instance-1", mesh), None);
    // 保存后仍由对象行操作同一摆放；资源子行不能切换整个对象的作者状态。
    assert_eq!([toggle_record(&state, 0), toggle_record(&state, 1), toggle_record(&state, 2)], [Some(0), None, None]);
    let rows = &state.entries[..3];
    assert_eq!(rows.iter().map(|entry| (entry.depth, entry.display_name.as_str())).collect::<Vec<_>>(),
        [(0, "instance-0"), (1, "网格 (1 图元)"), (2, "图元 0")]);
    assert!(state.entries.iter().all(|entry| !entry.display_name.contains("OtherSceneOnly")
        && entry.kind.placement_id(&state) != Some("instance-2")));
    let EditorGltfBrowserEntryKind::FileContent(published) = &rows[2].kind else { unreachable!() };
    assert!(published.same_row(state.picked_file.as_ref().unwrap()));
    compact_roundtrip(&mut state);
}

#[test]
fn edited_cube_tree_toggles_follow_the_object_not_its_name_or_mesh() {
    use super::super::{main_file::MainFile, placement_toggle_record};
    use crate::authoring::{EditorAuthoringSession, test_heightfield_draft};

    let path = "scenes/test/scene.glb";
    let file = CachedGltfAsset::test_file(path, serde_json::json!({
        "scenes":[{"nodes":[0,1]}], "nodes":[{"name":"立方体","mesh":0},{"name":"立方体","mesh":1}],
        "meshes":[{"primitives":[{}]},{"primitives":[{}]}]
    })).file.unwrap();
    // 两个同名立方体的树序与草稿相反，树中第一个已编辑为主文件图元。
    let mut signature = vec![placement_signature(0), placement_signature(1)];
    signature[0].asset_path.clear();
    signature[0].asset_target = ScenePlacementAssetTarget::DEFAULT_CUBOID;
    signature[1].asset_path = path.into();
    signature[1].asset_target = ScenePlacementAssetTarget::Primitive {
        mesh: 0, primitive: 0, material: None, collision: false,
    };
    let mut draft = test_heightfield_draft(vec![0; 121].into());
    for item in &signature {
        let mut record = crate::viewport::placement_move::interaction_tests::record();
        record.id = item.placement_id.clone();
        record.asset_path = item.asset_path.clone();
        record.asset_target = item.asset_target.clone();
        draft.placements.placements.push(record);
    }
    let session = EditorAuthoringSession { draft: Some(draft), ..Default::default() };
    let main = MainFile::new(file, &[(0, "instance-1".into()), (1, "instance-0".into())].into());
    let mut state = EditorGltfBrowserState {
        main_glb_path: Some(path.into()), main_file: Some(main.clone()),
        placement_record_indices: signature.iter().enumerate().map(|(i, p)| (p.placement_id.clone(), i)).collect(),
        signature, ..Default::default()
    };
    let kind = |raw| EditorGltfBrowserEntryKind::FileContent(FileRow::at(&main.file, None, raw, &state));
    let edited = main.raw_for_placement("instance-1").unwrap();
    let rows = [main.raw_for_placement("instance-0").unwrap(), edited, edited + 1, edited + 2].map(kind);
    let target = |state: &EditorGltfBrowserState, row| placement_toggle_record(state, &session, row).map(|(i, _)| i);
    assert_eq!(rows.each_ref().map(|row| target(&state, row)), [Some(0), Some(1), None, None]);
    state.main_file = None;
    assert_eq!(target(&state, &rows[1]), None);
}

#[test]
fn rect_light_keeps_its_node_and_toggles_across_save() {
    use super::super::{content::Kind, main_file::MainFile, placement_toggle_record};
    use crate::authoring::{EditorAuthoringSession, local_lights, test_heightfield_draft};
    use serde_json::json;

    if !local_lights::RECT_AVAILABLE { return; }
    let mut placement = placement_signature(0);
    placement.asset_path.clear();
    placement.asset_target = local_lights::new(local_lights::Shape::DEFAULT_RECT).unwrap();
    std::sync::Arc::make_mut(&mut placement.editor).name = "矩形面光源.001".into();
    let id = placement.placement_id.clone();
    let path = "scenes/test/scene.glb";
    let main_file = |document, nodes| {
        MainFile::new(CachedGltfAsset::test_file(path, document).file.unwrap(), &nodes)
    };
    let mut state = EditorGltfBrowserState {
        main_glb_path: Some(path.into()),
        main_file: Some(main_file(json!({"scenes":[{"nodes":[0]}], "nodes":[{"name":"原场景节点"}]}), Default::default())),
        placement_record_indices: [(id.clone(), 0)].into(),
        signature: vec![placement.clone()],
        ..Default::default()
    };
    let mut draft = test_heightfield_draft(vec![0; 121].into());
    let mut record = crate::viewport::placement_move::interaction_tests::record();
    record.id = id.clone();
    record.asset_target = placement.asset_target;
    record.editor = placement.editor;
    record.asset_path.clear();
    draft.placements.placements.push(record);
    let session = EditorAuthoringSession { draft: Some(draft), ..Default::default() };

    let publish_light_row = |state: &mut EditorGltfBrowserState| {
        request_visible_entries_rebuild(state);
        state.retirement.advance_frame();
        assert!(advance_visible_entries_build(state));
        assert_eq!(state.entries.len(), 2, "面光源只占一个节点行");
        let entry = &state.entries[1];
        assert_eq!(entry.display_name, "矩形面光源.001");
        assert_eq!(entry.depth, 0);
        let EditorGltfBrowserEntryKind::FileContent(row) = &entry.kind else { panic!("面光源应使用节点行"); };
        assert_eq!(row.file.index.get(row.raw).unwrap().kind, Kind::Node);
        assert_eq!(row.collapsed, None);
        assert_eq!(placement_toggle_record(state, &session, &entry.kind).map(|(_, record)| record.id.as_str()), Some(id.as_str()));
        row.clone()
    };
    let before = publish_light_row(&mut state);
    let saved = main_file(json!({"scenes":[{"nodes":[0,1]}],
        "nodes":[{"name":"原场景节点"},{"name":"矩形面光源.001"}]}), [(1, id.clone())].into());
    assert!(state.set_main_file(Some(&saved)));
    let after = publish_light_row(&mut state);
    assert!(before.reloaded(&state, false).unwrap().same_row(&after));
}

fn mesh_entry(index: usize) -> EditorGltfBrowserEntry {
    EditorGltfBrowserEntry {
        kind: EditorGltfBrowserEntryKind::Placement {
            placement_id: format!("placement-{index}"), collapsed: false, expandable: false, glb: true,
        },
        display_name: format!("旧河流网格-{index}"), // 每行独立拥有显示字符串。
        depth: 5,                               // 视觉缩进不影响退役路径深度。
        selection: Some(EditorGltfMeshSelection {
            placement_id: format!("placement-{index}"), // 每行独立实例身份。
            node_path: (0..16).map(|depth| format!("节点-{depth}")).collect(), // 深路径确保析构预算可见。
            mesh_name: format!("WaterSurface-{index}"),                        // 独立网格名分配。
            mesh_index: Some(index as u32),                                    // 非权威诊断索引。
            node_index: None,
            valid: true,                   // 模拟当前Ready选择。
            empty_source_folder: false,
        }),
    }
}

#[test]
fn replacing_4096_deep_rows_retires_old_tree_over_multiple_frames() {
    let mut state = EditorGltfBrowserState {
        initialized: true, // 模拟已经发布旧活动树。
        entries: (0..4_096)
            .map(mesh_entry)
            .collect(), // 大量深子行用于验证旧树分帧释放。
        observation: super::super::BrowserSessionObservation {
            scene_objects_revision: Default::default(),
            draft_available: true,                            // 完整草稿已存在。
            draft_scene_id: Some("MAP-retire-rows".to_owned()), // 当前结构稳定场景身份。
            source_placement_count: 0,                        // 新树可以为空。
            placement_structure_revision: 7,                  // 与新草稿身份一致。
        },
        entries_revision: 11, // 与下方构建冻结修订一致。
        ..Default::default()
    };
    let build = BrowserEntriesBuild::new(&state); // 完整空新树代表全部旧行被移除。

    assert!(publish_completed_entries(&mut state, build).is_ok()); // 新树一次原子发布。
    assert!(state.entries.is_empty()); // 固定行池同帧不再观察旧行。
    assert_eq!(state.retirement.generation_count(), 1); // 旧4096行整体移入唯一正常代。

    let mut second = BrowserEntriesBuild::new(&state); // 退役期间仍可发布无需替换旧行的最新完整树。
    second.entries.push(mesh_entry(9_000)); // 建立一条新的活动行。
    assert!(publish_completed_entries(&mut state, second).is_ok());
    let mut newest = BrowserEntriesBuild::new(&state); // 下一次更新需要换下这一条活动行。
    newest.entries.push(mesh_entry(9_001)); // 最新请求保持在调用方唯一草稿中。
    let newest = publish_completed_entries(&mut state, newest)
        .expect_err("上一代尚未清空时必须背压新的拥有型替换");
    assert_eq!(newest.entries.len(), 1); // 背压返回完整最新草稿，不丢失也不创建新代。
    assert_eq!(
        state.entries[0]
            .selection
            .as_ref()
            .and_then(|selection| selection.mesh_index),
        Some(9_000)
    ); // 活动树继续保持上一份完整结果。
    assert_eq!(state.retirement.generation_count(), 1); // 连续换代没有积累第二正常代。

    state.retirement.advance_frame();
    assert_eq!(state.retirement.generation_count(), 1); // 一帧不能析构全部深行。

    let mut frames = 1usize;
    while !state.retirement.is_empty() {
        state.retirement.advance_frame();
        frames += 1;
        assert!(frames < 300, "4096条深子行应按固定预算在有限帧内收口");
    }
    assert!(frames > 2); // 锁定替换后的跨帧释放行为。
}

#[test]
fn collapsed_roots_beyond_the_old_limit_are_built_over_multiple_updates() {
    let count = 8_193;
    let mut state = EditorGltfBrowserState {
        initialized: true,
        draft_available: true,
        observation: super::super::BrowserSessionObservation {
            scene_objects_revision: Default::default(),
            draft_available: true,
            draft_scene_id: Some("MAP-roots".to_owned()),
            source_placement_count: count,
            placement_structure_revision: 4,
        },
        signature: (0..count)
            .map(placement_signature)
            .collect(),
        source_placement_count: count,
        ..Default::default()
    };

    request_visible_entries_rebuild(&mut state);
    assert!(!advance_visible_entries_build(&mut state));
    let first = state.entries_build.as_ref().expect("首帧后仍在构建");
    assert_eq!(first.placement_index, MAX_GLTF_ENTRY_ROWS_PER_FRAME);
    assert_eq!(first.entries.len(), MAX_GLTF_ENTRY_ROWS_PER_FRAME); // 单Update只复制256个根行。
    assert!(state.entries.is_empty()); // 半成品不会泄漏到固定UI行池。

    let mut frames = 1usize;
    while state.entries_build.is_some() {
        advance_visible_entries_build(&mut state);
        frames += 1;
        assert!(frames <= 33, "分帧完成全部根行");
    }

    assert_eq!(frames, 33); // 最后一帧发布第8193条根行及完整树。
    assert_eq!(state.entries.len(), count);
    assert!(matches!(
        &state.entries[count - 1].kind,
        EditorGltfBrowserEntryKind::Placement { placement_id, .. }
            if placement_id == "instance-8192"
    ));
}

#[test]
fn primitive_placement_is_a_labeled_non_expandable_root() {
    let asset_path = "gltf/plant.glb".to_owned();
    let mut state = EditorGltfBrowserState {
        initialized: true,
        draft_available: true,
        observation: super::super::BrowserSessionObservation {
            scene_objects_revision: Default::default(),
            draft_available: true,
            draft_scene_id: Some("MAP-primitive-root".to_owned()),
            source_placement_count: 1,
            placement_structure_revision: 6,
        },
        signature: vec![PlacementSignature {
            editor: Default::default(),
            placement_id: "leaf-1".to_owned(),
            asset_path: asset_path.clone(),
            asset_target: ScenePlacementAssetTarget::Primitive {
                mesh: 6,
                primitive: 0,
                material: Some(2),
                collision: false,
            },
        }],
        source_placement_count: 1,
        ..Default::default()
    };
    state.expanded_placements.insert("leaf-1".to_owned()); // 旧Scene0展开偏好不得让子资产生成完整树。
    let file = CachedGltfAsset::test_file(&asset_path, mesh_document([vec!["完整场景对象".into()]]));
    state.assets.insert(asset_path, file);

    request_visible_entries_rebuild(&mut state);
    while state.entries_build.is_some() {
        advance_visible_entries_build(&mut state);
    }

    assert_eq!(state.entries.len(), 1); // 同路径即使已有Scene0缓存也只显示当前primitive根。
    assert!(state.entries[0].display_name.contains("Mesh6/Primitive0"));
    assert!(matches!(
        state.entries[0].kind,
        EditorGltfBrowserEntryKind::Placement {
            collapsed: true,
            expandable: false,
            glb: true,
            ..
        }
    ));
}

#[test]
fn builtin_cuboid_is_a_mesh_row_with_the_original_object_identity_and_no_glb_load_summary() {
    let mut cube = placement_signature(0);
    cube.asset_path.clear();
    cube.asset_target = ScenePlacementAssetTarget::DEFAULT_CUBOID;
    cube.editor = std::sync::Arc::new(feathrise_scene_content::ScenePlacementEditorMetadata {
        name: "白模墙".into(), hidden: true, locked: true, ..Default::default()
    });
    let mut state = EditorGltfBrowserState {
        initialized: true,
        draft_available: true,
        source_placement_count: 2,
        signature: vec![cube, placement_signature(1)],
        ..Default::default()
    };
    state.expanded_placements.insert("instance-0".into()); // 旧展开偏好不能为内置网格制造GLB需求。
    request_visible_entries_rebuild(&mut state);
    while state.entries_build.is_some() { advance_visible_entries_build(&mut state); }
    assert_eq!(state.entries.len(), 2);
    assert_eq!(state.entries[0].display_name, "白模墙 · 网格 · 立方体 · 隐藏 · 锁定");
    assert!(matches!(&state.entries[0].kind,
        EditorGltfBrowserEntryKind::Placement { placement_id, expandable: false, collapsed: true, glb: false }
        if placement_id == "instance-0")); // 视觉分类改变后仍由原稳定ID处理选择、右键和历史。
    assert!(state.entries[0].selection.is_none());
    assert!(state.assets.is_empty());
    assert!(state.asset_demand_counts.is_empty());
    assert_eq!(state.status, "场景对象2"); // 同时计入内置与外部对象，未请求外部文件时不显示伪加载门。
}

#[test]
fn placement_beyond_the_old_limit_can_expand_and_publish_a_selectable_mesh() {
    let count = 8_193;
    let mut state = EditorGltfBrowserState {
        initialized: true,
        draft_available: true,
        observation: super::super::BrowserSessionObservation {
            scene_objects_revision: Default::default(),
            draft_available: true,
            draft_scene_id: Some("MAP-last-root".to_owned()),
            source_placement_count: count,
            placement_structure_revision: 5,
        },
        signature: (0..count)
            .map(placement_signature)
            .collect(),
        source_placement_count: count,
        ..Default::default()
    };
    let placement_id = "instance-8192".to_owned();
    let asset_path = "gltf/8192.glb".to_owned();
    state.expanded_placements.insert(placement_id.clone());
    let file = CachedGltfAsset::test_file(&asset_path, mesh_document([vec!["RiverObject".into()]]));
    state.assets.insert(asset_path, file);

    request_visible_entries_rebuild(&mut state);
    let mut frames = 0usize;
    while state.entries_build.is_some() {
        advance_visible_entries_build(&mut state);
        frames += 1;
        assert!(frames <= 34, "尾部展开实例应在根扫描预算后完成");
    }

    let selection = state
        .entries
        .iter()
        .filter_map(|entry| entry.selection.as_ref())
        .find(|selection| selection.placement_id == placement_id)
        .expect("第8193个摆放的网格必须可选");
    assert_eq!(selection.node_path, ["RiverObject"]);
    assert_eq!(selection.mesh_name, "mesh-0");
}

#[test]
fn one_large_ready_asset_obeys_the_per_update_row_budget() {
    let mesh_count = 4_097;
    let asset_path = "gltf/large.glb".to_owned();
    let mut state = EditorGltfBrowserState {
        initialized: true,
        draft_available: true,
        observation: super::super::BrowserSessionObservation {
            scene_objects_revision: Default::default(),
            draft_available: true,
            draft_scene_id: Some("MAP-large".to_owned()),
            source_placement_count: 1,
            placement_structure_revision: 9,
        },
        signature: vec![PlacementSignature {
            editor: Default::default(),
            placement_id: "large-instance".to_owned(),
            asset_path: asset_path.clone(),
            asset_target: Default::default(), // 大网格缓存测试需要可展开Scene0。
        }],
        source_placement_count: 1,
        ..Default::default()
    };
    state
        .expanded_placements
        .insert("large-instance".to_owned());
    let file = CachedGltfAsset::test_file(&asset_path, mesh_document((0..mesh_count).map(|index| vec![format!("node-{index}")])));
    state.assets.insert(asset_path, file);

    request_visible_entries_rebuild(&mut state);
    let mut previous_rows = 0usize;
    let mut frames = 0usize;
    while state.entries_build.is_some() {
        advance_visible_entries_build(&mut state);
        frames += 1;
        if let Some(build) = state.entries_build.as_ref() {
            assert!(
                build.entries.len().saturating_sub(previous_rows) <= MAX_GLTF_ENTRY_ROWS_PER_FRAME
            );
            previous_rows = build.entries.len();
        }
        assert!(
            frames <= 34,
            "超过旧子行预算的网格仍按每帧行及路径预算完整物化"
        );
    }

    assert!(frames > 1); // 展开一个大GLB也不允许同步重组全部网格行。
    assert_eq!(state.entries.len(), 1 + mesh_count * 2); // 摆放根下直接列出 Scene0 的节点和网格。
}

fn ready_state_with_mesh_paths(paths: Vec<Vec<String>>) -> EditorGltfBrowserState {
    let asset_path = "gltf/path-budget.glb".to_owned();
    let mut state = EditorGltfBrowserState {
        initialized: true,     // 直接构造稳定活动签名。
        draft_available: true, // 状态摘要不是“等待草稿”。
        observation: super::super::BrowserSessionObservation {
            scene_objects_revision: Default::default(),
            draft_available: true,                             // 完整草稿可用。
            draft_scene_id: Some("MAP-entry-budget".to_owned()), // 固定场景身份。
            source_placement_count: 1,                         // 只有一个展开实例。
            placement_structure_revision: 13,                  // 行草稿身份。
        },
        signature: vec![PlacementSignature {
            editor: Default::default(),
            placement_id: "budget-instance".to_owned(), // 唯一稳定实例ID。
            asset_path: asset_path.clone(),             // 命中下方Ready缓存。
            asset_target: Default::default(),           // 路径预算测试需要展开Scene0。
        }],
        source_placement_count: 1, // 状态摘要显示一个实例。
        ..Default::default()
    };
    state
        .expanded_placements
        .insert("budget-instance".to_owned()); // 显式请求网格子行。
    let file = CachedGltfAsset::test_file(&asset_path, mesh_document(paths));
    state.assets.insert(asset_path, file);
    state
}

#[test]
fn deep_and_long_mesh_rows_obey_path_and_string_budgets() {
    for (depth, segment, count) in [(64, "骨".to_owned(), 18), (16, "水".repeat(256), 18)] {
        let paths = (0..count).map(|i| {
            let mut path = vec![segment.clone(); depth];
            path[0].push_str(&i.to_string());
            path
        }).collect();
        let mut state = ready_state_with_mesh_paths(paths);
        request_visible_entries_rebuild(&mut state);
        let mut previous = 0;
        while state.entries_build.is_some() {
            advance_visible_entries_build(&mut state);
            let next = state.entries_build.as_ref().map_or(state.entries.as_slice(), |build| build.entries.as_slice());
            let added = &next[previous..];
            let segments = added.iter().filter_map(|e| e.selection.as_ref()).map(|s| s.node_path.len()).sum::<usize>();
            let bytes = added.iter().filter_map(|e| e.selection.as_ref()).map(|s| path_string_bytes(&s.node_path) + s.mesh_name.len()).sum::<usize>();
            assert!(segments <= MAX_GLTF_ENTRY_PATH_SEGMENTS_PER_FRAME && bytes <= MAX_GLTF_ENTRY_STRING_BYTES_PER_FRAME);
            previous = next.len();
        }
        assert_eq!(previous, 1 + count * (depth + 1)); // 摆放根、完整节点路径与每条路径末端的网格。
    }
}
