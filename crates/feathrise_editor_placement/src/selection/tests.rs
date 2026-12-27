//! 用真实的 Bevy 层级和世界实例票据验证精确查找，不依赖场景会话。
use bevy::ecs::system::SystemState; // 真实只读查询状态验证运行时层级身份。
use bevy::world_serialization::WorldAsset; // 取得合法不可伪造InstanceId用于解析游标。
use bevy::world_serialization::WorldInstanceSpawner;
use feathrise_editor_animation_model::types::{EmbeddedNodeIndex, EmbeddedPrimitive};
use feathrise_editor_scene_model::tree::EditorGltfMeshSelection;
use feathrise_scene_content::SceneId; // 构造完整稳定场景选择身份。

use super::*; // 回归直接锁定固定预算解析和完整路径门。

#[test] // 同Mesh名的其他对象必须被路径拒绝，同一目标对象的全部primitive必须共同采用。
fn lookup_matches_complete_object_path_and_all_target_primitives() {
    let mut world = World::new(); // 手工建立与WorldAsset实例一致的Scene根、对象和primitive层级。
    let root = world
        .spawn(WorldAssetRoot(Handle::<WorldAsset>::default()))
        .id();
    let scene = world.spawn((Name::new("Scene"), ChildOf(root))).id(); // 顶层Scene名称不属于作者node_path。
    // 嵌套源文件名称和层级均由资产决定。分帧核对每段，不得因长路径拒绝实际对象。
    let mut node_path = vec!["branch".repeat(50); LOOKUP_OPERATIONS_PER_FRAME / 3];
    let parent = node_path.iter().fold(scene, |parent, name| {
        world.spawn((Name::new(name.clone()), ChildOf(parent))).id()
    });
    node_path.extend(["tree".to_owned(), "leaves".to_owned()]);
    let target_group = world.spawn((Name::new("tree"), ChildOf(parent))).id();
    let target_object = world
        .spawn((Name::new("leaves"), ChildOf(target_group)))
        .id();
    let first = world
        .spawn((
            Mesh3d::default(),
            GltfMeshName("leaf_mesh".to_owned()),
            ChildOf(target_object),
        ))
        .id();
    let surface_group = world
        .spawn((
            NodeSurfaceGroup {
                node: target_object,
            },
            ChildOf(target_object),
        ))
        .id();
    let temporary = world
        .spawn((
            NodeSurfaceCandidate {
                node: target_object,
            },
            ChildOf(target_object),
        ))
        .id();
    world.spawn((
        Mesh3d::default(),
        GltfMeshName("leaf_mesh".to_owned()),
        ChildOf(temporary),
    ));
    let second = world
        .spawn((
            Mesh3d::default(),
            GltfMeshName("leaf_mesh".to_owned()),
            ChildOf(surface_group),
        ))
        .id(); // 多材质对象导出的第二个primitive也必须命中。
    let other_group = world.spawn((Name::new("rock"), ChildOf(scene))).id();
    let other_object = world
        .spawn((Name::new("leaves"), ChildOf(other_group)))
        .id();
    let same_mesh_wrong_path = world
        .spawn((
            Mesh3d::default(),
            GltfMeshName("leaf_mesh".to_owned()),
            ChildOf(other_object),
        ))
        .id(); // 只按Mesh名会误高亮的反例。
    let anonymous = [5, 6].map(|index| {
        let node = world
            .spawn((
                Name::new("FixtureSurface"),
                EmbeddedNodeIndex(index),
                ChildOf(scene),
            ))
            .id();
        world.spawn((Mesh3d::default(), ChildOf(node))); // 同节点下的辅助网格不属于源文件。
        world
            .spawn((
                Mesh3d::default(),
                ChildOf(node),
                EmbeddedPrimitive {
                    index: 0,
                    material: None,
                    inverted: false,
                },
            ))
            .id()
    });

    let mut spawner = WorldInstanceSpawner::default();
    let instance_id = spawner.spawn(Handle::<WorldAsset>::default()); // 公开API生成合法轻量票据，不实际生成第二棵树。
    let identity = SelectedPlacementMeshIdentity {
        scene_id: SceneId::parse("MAP-placement-lookup").expect("测试场景ID合法"),
        placement_id: "tree-placement".to_owned(),
        node_path,
        mesh_name: "leaf_mesh".to_owned(),
        whole_instance: false, // 原精确路径回归。
        unnamed_mesh: None,
    };
    let mut lookup = PlacementMeshLookup::new(identity, root, 1, Some(instance_id), false);
    let mut query_state: SystemState<(
        Query<&Children>,
        Query<(), With<WorldAssetRoot>>,
        SourcePrimitives,
        SourceNodes,
        Query<(&NodeSurfaceGroup, Option<&ChildOf>)>,
        Query<(&NodeSurfaceCandidate, Option<&ChildOf>)>,
    )> = SystemState::new(&mut world);
    let (children, world_roots, primitives, nodes, groups, surface_candidates) = query_state
        .get(&world)
        .expect("四组只读测试查询应能同时借用World");
    let advance = |lookup: &mut PlacementMeshLookup| {
        advance_lookup(
            lookup,
            &children,
            &world_roots,
            &primitives,
            &nodes,
            &groups,
            &surface_candidates,
        )
        .unwrap()
    };
    assert!(!advance(&mut lookup), "深层级不能突破单帧预算");
    assert!((0..4).any(|_| advance(&mut lookup)), "跨帧继续核对完整父链");
    assert_eq!(lookup.matches.len(), 2); // 同一对象的两个primitive必须原子共同发布。
    assert!(lookup.matches.contains(&first));
    assert!(lookup.matches.contains(&second));
    assert!(!lookup.matches.contains(&same_mesh_wrong_path)); // 完整路径隔离同名Mesh。

    let mut identity = lookup.identity;
    identity.unnamed_mesh = Some((5, 0));
    identity.mesh_name.clear();
    identity.node_path = vec!["FixtureSurface".into()];
    let mut lookup = PlacementMeshLookup::new(identity, root, 1, Some(instance_id), false);
    assert!((0..4).any(|_| advance(&mut lookup)));
    assert_eq!(lookup.matches, [anonymous[0]]); // 同路径同空名，只高亮当前节点下的真实原图元。
    let scene = lookup.identity.scene_id.clone();
    let mut selection = EditorGltfMeshSelection {
        placement_id: lookup.identity.placement_id.clone(),
        node_path: lookup.identity.node_path.clone(),
        mesh_name: String::new(),
        node_index: Some(5),
        mesh_index: Some(0),
        valid: false,
        empty_source_folder: false,
    };
    let mut state = SelectedPlacementViewportState {
        resolved_identity: Some(lookup.identity.clone()),
        root_entity: Some(root),
        ..default()
    };
    adopt_lookup(&mut state, lookup);
    assert_eq!(
        state.exact_primitive(&scene, &selection),
        Some(anonymous[0])
    );
    selection.mesh_index = Some(1);
    assert!(state.exact_primitive(&scene, &selection).is_none());
    selection.mesh_index = Some(0);
    selection.node_index = Some(6);
    assert!(state.exact_primitive(&scene, &selection).is_none());
}
#[test] // 整实例跨网格名、支持无GLTF名字的直接Primitive。
fn whole_instance_lookup_collects_all_meshes_with_bounded_resume() {
    let mut world = World::new(); // 不需要加载GLB即可验证生产DFS。
    let root = world.spawn_empty().id(); // 直接Primitive根没有World票据。
    let trunk = world
        .spawn((
            Mesh3d::default(),
            GltfMeshName("trunk".to_owned()),
            ChildOf(root),
        ))
        .id(); // 树干。
    let leaves = world
        .spawn((
            Mesh3d::default(),
            GltfMeshName("leaves".to_owned()),
            ChildOf(root),
        ))
        .id(); // 树叶。
    let primitive = world.spawn((Mesh3d::default(), ChildOf(root))).id(); // 无Scene0名称的单独子资产。
    for _ in 0..LOOKUP_OPERATIONS_PER_FRAME {
        world.spawn(ChildOf(root)); // 足够节点证明不会单帧同步完整遍历。
    }
    let identity = SelectedPlacementMeshIdentity {
        scene_id: SceneId::parse("MAP-whole-placement").unwrap(), // 合法场景身份。
        placement_id: "tree".to_owned(),                          // 整实例目标。
        node_path: Vec::new(),                                    // 不伪造对象路径。
        mesh_name: String::new(),                                 // 不按命中网格限制。
        whole_instance: true,                                     // 整实例语义。
        unnamed_mesh: None,
    };
    let mut lookup = PlacementMeshLookup::new(identity, root, 1, None, false); // 无World票据也能有界解析。
    let mut query_state: SystemState<(
        Query<&Children>,
        Query<(), With<WorldAssetRoot>>,
        SourcePrimitives,
        SourceNodes,
        Query<(&NodeSurfaceGroup, Option<&ChildOf>)>,
        Query<(&NodeSurfaceCandidate, Option<&ChildOf>)>,
    )> = SystemState::new(&mut world); // 与生产查询一致。
    let (children, roots, primitives, nodes, groups, surface_candidates) =
        query_state.get(&world).unwrap(); // 只读World。
    assert!(
        !advance_lookup(
            &mut lookup,
            &children,
            &roots,
            &primitives,
            &nodes,
            &groups,
            &surface_candidates,
        )
        .unwrap()
    ); // 第一帧不得超预算完成。
    let mut completed = false; // 下一帧沿用游标而非重扫。
    for _ in 0..8 {
        if advance_lookup(
            &mut lookup,
            &children,
            &roots,
            &primitives,
            &nodes,
            &groups,
            &surface_candidates,
        )
        .unwrap()
        {
            completed = true; // 只有完整结果可发布。
            break;
        }
    }
    assert!(completed); // 小型固定测试在有限帧内完成。
    assert_eq!(lookup.matches, vec![trunk, leaves, primitive]); // 整实例的全部部件共同参与边框计算。
}

#[test]
fn precise_node_lookup_accepts_more_than_sixty_four_primitives() {
    // 多材质导入对象仍是一个作者节点；分帧解析不能把图元数量当作建模门槛。
    let mut world = World::new();
    let root = world
        .spawn(WorldAssetRoot(Handle::<WorldAsset>::default()))
        .id();
    let scene = world.spawn((Name::new("Scene"), ChildOf(root))).id();
    let object = world.spawn((Name::new("Object"), ChildOf(scene))).id();
    let expected: Vec<_> = (0..129)
        .map(|_| {
            world
                .spawn((
                    Mesh3d::default(),
                    GltfMeshName("mesh".into()),
                    ChildOf(object),
                ))
                .id()
        })
        .collect();
    let identity = SelectedPlacementMeshIdentity {
        scene_id: SceneId::parse("MAP-many-primitives").unwrap(),
        placement_id: "model".into(),
        node_path: vec!["Object".into()],
        mesh_name: "mesh".into(),
        whole_instance: false,
        unnamed_mesh: None,
    };
    let mut lookup = PlacementMeshLookup::new(identity.clone(), root, 1, None, false);
    let selection = EditorGltfMeshSelection {
        placement_id: identity.placement_id.clone(),
        node_path: identity.node_path.clone(),
        mesh_name: identity.mesh_name.clone(),
        mesh_index: Some(0),
        node_index: Some(1),
        valid: true,
        empty_source_folder: false,
    };
    let mut state = SelectedPlacementViewportState {
        resolved_identity: Some(identity.clone()),
        root_entity: Some(root),
        resolution: PlacementMeshResolution::Resolving,
        ..default()
    };
    let mut queries: SystemState<(
        Query<&Children>,
        Query<(), With<WorldAssetRoot>>,
        SourcePrimitives,
        SourceNodes,
        Query<(&NodeSurfaceGroup, Option<&ChildOf>)>,
        Query<(&NodeSurfaceCandidate, Option<&ChildOf>)>,
    )> = SystemState::new(&mut world);
    let (children, roots, primitives, nodes, groups, surface_candidates) =
        queries.get(&world).unwrap();
    let mut complete = false;
    assert!(state.exact_node(&identity.scene_id, &selection).is_none()); // 私有游标不得提前泄露节点票据。
    for _ in 0..16 {
        if advance_lookup(
            &mut lookup,
            &children,
            &roots,
            &primitives,
            &nodes,
            &groups,
            &surface_candidates,
        )
        .unwrap()
        {
            complete = true;
            break;
        }
    }
    assert!(complete);
    assert_eq!(lookup.matches, expected[..MAX_SELECTED_PRIMITIVES]);
    assert!(lookup.presentation_overflow);
    assert_eq!(lookup.matched_object_node, Some(object));
    adopt_lookup(&mut state, lookup);
    assert!(matches!(
        state.resolution,
        PlacementMeshResolution::ReadyWithoutOutline(_)
    ));
    assert!(state.source_entities.is_empty()); // 不完整的高亮列表不得对外发布。
    assert_eq!(
        state.exact_node(&identity.scene_id, &selection),
        Some(object)
    );
    assert_eq!(
        state.exact_primitive(&identity.scene_id, &selection),
        Some(expected[0])
    );
    assert_eq!(state.exact_root(&identity.scene_id, &selection), Some(root));
    let mut other_selection = selection.clone();
    other_selection.node_path.push("different".into());
    assert!(
        state
            .exact_node(&identity.scene_id, &other_selection)
            .is_none()
    );
    state.reset_resolution(
        Some(identity.clone()),
        PlacementMeshResolution::WaitingForWorld,
    );
    assert!(state.exact_node(&identity.scene_id, &selection).is_none()); // World换代立即撤销旧票据。
}

#[test]
fn direct_mesh_entry_keeps_a_witness_after_the_highlight_budget_is_exhausted() {
    let mut world = World::new();
    let root = world.spawn_empty().id();
    let meshes: Vec<_> = (0..129)
        .map(|_| world.spawn((Mesh3d::default(), ChildOf(root))).id())
        .collect();
    let scene = SceneId::parse("MAP-many-primitives").unwrap();
    let identity = SelectedPlacementMeshIdentity {
        scene_id: scene.clone(),
        placement_id: "direct".into(),
        node_path: vec![],
        mesh_name: String::new(),
        whole_instance: true,
        unnamed_mesh: None,
    };
    let mut lookup = PlacementMeshLookup::new(identity.clone(), root, 1, None, false);
    let mut queries: SystemState<(
        Query<&Children>,
        Query<(), With<WorldAssetRoot>>,
        SourcePrimitives,
        SourceNodes,
        Query<(&NodeSurfaceGroup, Option<&ChildOf>)>,
        Query<(&NodeSurfaceCandidate, Option<&ChildOf>)>,
    )> = SystemState::new(&mut world);
    let (children, roots, primitives, nodes, groups, candidates) = queries.get(&world).unwrap();
    let mut state = SelectedPlacementViewportState {
        resolved_identity: Some(identity),
        root_entity: Some(root),
        resolution: PlacementMeshResolution::Resolving,
        ..default()
    };
    assert!(
        !advance_lookup(
            &mut lookup,
            &children,
            &roots,
            &primitives,
            &nodes,
            &groups,
            &candidates
        )
        .unwrap()
    );
    assert!(state.direct_mesh_witness(&scene, "direct").is_none());
    assert!(
        advance_lookup(
            &mut lookup,
            &children,
            &roots,
            &primitives,
            &nodes,
            &groups,
            &candidates
        )
        .unwrap()
    );
    adopt_lookup(&mut state, lookup);
    assert!(state.source_entities.is_empty(), "不得发布不完整的高亮列表");
    assert_eq!(
        state.direct_mesh_witness(&scene, "direct"),
        Some((root, meshes[0]))
    );
    assert!(state.exact_direct_primitive(&scene, "direct").is_none());
    assert!(state.mesh_entry_error(&scene, "direct", None).is_none());
    state.reset_resolution(
        state.resolved_identity.clone(),
        PlacementMeshResolution::Failed("根冲突".into()),
    );
    assert_eq!(
        state.mesh_entry_error(&scene, "direct", None),
        Some("根冲突")
    );
    assert_eq!(state.mesh_entry_error(&scene, "other", None), None);
}

#[test]
fn excessive_primitives_still_scan_for_ambiguous_node_paths() {
    let mut world = World::new();
    let root = world
        .spawn(WorldAssetRoot(Handle::<WorldAsset>::default()))
        .id();
    let scene = world.spawn((Name::new("Scene"), ChildOf(root))).id();
    let object = world.spawn((Name::new("Object"), ChildOf(scene))).id();
    for _ in 0..129 {
        world.spawn((
            Mesh3d::default(),
            GltfMeshName("mesh".into()),
            ChildOf(object),
        ));
    }
    let duplicate = world.spawn((Name::new("Object"), ChildOf(scene))).id();
    world.spawn((
        Mesh3d::default(),
        GltfMeshName("mesh".into()),
        ChildOf(duplicate),
    ));
    let identity = SelectedPlacementMeshIdentity {
        scene_id: SceneId::parse("MAP-ambiguous-primitives").unwrap(),
        placement_id: "model".into(),
        node_path: vec!["Object".into()],
        mesh_name: "mesh".into(),
        whole_instance: false,
        unnamed_mesh: None,
    };
    let mut lookup = PlacementMeshLookup::new(identity, root, 1, None, false);
    let mut queries: SystemState<(
        Query<&Children>,
        Query<(), With<WorldAssetRoot>>,
        SourcePrimitives,
        SourceNodes,
        Query<(&NodeSurfaceGroup, Option<&ChildOf>)>,
        Query<(&NodeSurfaceCandidate, Option<&ChildOf>)>,
    )> = SystemState::new(&mut world);
    let (children, roots, primitives, nodes, groups, surface_candidates) =
        queries.get(&world).unwrap();
    let mut failure = None;
    for _ in 0..16 {
        match advance_lookup(
            &mut lookup,
            &children,
            &roots,
            &primitives,
            &nodes,
            &groups,
            &surface_candidates,
        ) {
            Ok(false) => {}
            Ok(true) => panic!("同路径不同节点不能发布精确票据"),
            Err(error) => {
                failure = Some(error);
                break;
            }
        }
    }
    assert!(lookup.presentation_overflow);
    assert!(failure.is_some_and(|error| error.contains("多个对象")));
}

#[test]
fn surface_group_must_remain_a_child_of_its_marked_node() {
    let mut world = World::new();
    let node = world.spawn_empty().id();
    let wrong = world.spawn_empty().id();
    let good = world.spawn((NodeSurfaceGroup { node }, ChildOf(node))).id();
    let broken = world
        .spawn((NodeSurfaceGroup { node }, ChildOf(wrong)))
        .id();
    let mut queries: SystemState<Query<(&NodeSurfaceGroup, Option<&ChildOf>)>> =
        SystemState::new(&mut world);
    let groups = queries.get(&world).unwrap();
    assert_eq!(primitive_source_node(node, &groups), Some(node));
    assert_eq!(primitive_source_node(good, &groups), Some(node));
    assert!(primitive_source_node(broken, &groups).is_none());
}
