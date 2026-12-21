//! 骨架目标索引由真实来源扫描逐帧建立，不能跨根或跨换代沿用。

use super::*;

#[test]
fn preview_scan_indexes_all_surface_instances_in_order_and_retires_them_on_reparent() {
    let (mut world, mut session) = preview_test_world();
    feathrise_editor_mesh_projection::test_glb::install_hierarchy_watch(&mut world);
    let root = session.owner.root;
    let key = session.key.clone();
    let gltf = session.gltf.clone();
    let source_count = session.doc.surface_count() + session.doc.rigid_count();
    session.original = true;
    session.heat = false;
    let skin = world.query::<&SkinnedMesh>().iter(&world).next().unwrap().clone();
    let meshes = Assets::<Mesh>::default();
    let mesh = meshes.reserve_handle();
    let node = world.spawn((EmbeddedNodeIndex(0), ChildOf(root))).id();
    // 同一个作者图元重复出现时保留全部实例，且保持原扫描顺序。
    let entities: Vec<_> = (0..257).map(|_| world.spawn((
        Mesh3d(mesh.clone()), skin.clone(),
        EmbeddedPrimitive { index: 0, material: None, inverted: false }, ChildOf(node),
    )).id()).collect();
    let ticket = begin_weight_hierarchy_watch(&mut world).unwrap();
    let mut draw = WeightPreview {
        key: Some(key.clone()), source_gltf: Some(gltf), baseline_key: Some(key.clone()),
        roots: [Some(root), None, None], source_cursor: source_count, hierarchy: Some(ticket), ..default()
    };
    draw.baseline.insert(0, mesh.clone());
    draw.sources.insert((Some(0), 0, mesh.id()), Geometry::Skin(0));
    draw.stack.push((AssetPreviewScanStep::Visit(root), root), NODES_PER_FRAME);
    world.insert_resource(draw);
    world.resource_mut::<WeightEditor>().session = Some(session);

    let mut complete = false;
    for _ in 0..16 {
        let previous = world.resource::<WeightPreview>().parts.len();
        world.run_system_once(update).unwrap();
        let draw = world.resource::<WeightPreview>();
        assert!(draw.parts.len() - previous <= NODES_PER_FRAME);
        assert_eq!(draw.surface_entities.len(), draw.parts.len());
        if draw.applied.is_some() { complete = true; break; }
    }
    assert!(complete, "真实节点扫描应跨预算完成");
    let draw = world.resource::<WeightPreview>();
    assert_eq!(draw.surface_entities(&key, 0, root).collect::<Vec<_>>(), entities);
    assert_eq!(draw.surface_entities(&key, 1, root).count(), 0);
    assert_eq!(draw.surface_entities(&key, 0, Entity::PLACEHOLDER).count(), 0);
    let mut wrong_key = key.clone();
    wrong_key.tab += 1;
    assert_eq!(draw.surface_entities(&wrong_key, 0, root).count(), 0);

    let other = world.spawn_empty().id();
    world.entity_mut(node).insert(ChildOf(other));
    assert!(!world.resource::<HierarchyWatch>().weight_current(ticket));
    world.run_system_once(update).unwrap();
    assert_eq!(world.resource::<WeightPreview>().surface_entities(&key, 0, root).count(), 0,
        "旧根退休时必须同步撤销骨架目标索引");
}
