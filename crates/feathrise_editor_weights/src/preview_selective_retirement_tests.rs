//! 真实预览更新遇到祖先重挂时，分批保护新所有者并恢复不相关的原图元。

use super::*;
use feathrise_editor_mesh_projection_model::instance_scan::{
    HierarchyWatch, begin_weight_hierarchy_watch, end_weight_hierarchy_watch,
};
use feathrise_editor_mesh_projection::test_glb::install_hierarchy_watch;

#[test]
fn preview_retirement_restores_unaffected_parts_after_another_branch_is_reparented() {
    let (mut world, session) = preview_test_world();
    install_hierarchy_watch(&mut world);
    let root = session.owner.root;
    let moved = world.spawn((EmbeddedNodeIndex(0), ChildOf(root))).id();
    let stable = world.spawn((EmbeddedNodeIndex(1), ChildOf(root))).id();
    let other = world.spawn_empty().id();
    let meshes = Assets::<Mesh>::default();
    let original = meshes.reserve_handle();
    let edited = meshes.reserve_handle();
    let materials = Assets::<StandardMaterial>::default();
    let original_material = materials.reserve_handle();
    let heat = materials.reserve_handle();
    let mut entries = Vec::new();
    for surface in 0..(NODES_PER_FRAME * 2 + 2) {
        let parent = if surface < 65 { moved } else { stable };
        let entity = world
            .spawn((
                ChildOf(parent),
                Mesh3d(original.clone()),
                MeshMaterial3d(original_material.clone()),
            ))
            .id();
        let before = Part {
            entity,
            root,
            parent: Some(parent),
            lease: 3,
            surface,
            original_mesh: original.clone(),
            original_material: Some(original_material.clone()),
            source_mesh_tick: world
                .entity(entity)
                .get_ref::<Mesh3d>()
                .unwrap()
                .last_changed(),
            source_material_tick: world
                .entity(entity)
                .get_ref::<MeshMaterial3d<StandardMaterial>>()
                .map(|value| value.last_changed()),
            current_mesh: original.clone(),
            current_material: Some(original_material.clone()),
        };
        let mut after = before.clone();
        after.current_mesh = edited.clone();
        after.current_material = Some(heat.clone());
        entries.push((before, after));
    }
    let ticket = begin_weight_hierarchy_watch(&mut world).unwrap();
    {
        let mut watch = world.resource_mut::<HierarchyWatch>();
        for node in [root, moved, stable] {
            assert!(watch.watch_weight_ancestor(ticket, node));
        }
        for (part, _) in &entries {
            assert!(watch.watch_weight_ancestor(ticket, part.entity));
            assert!(watch.watch_weight_primitive(ticket, part.entity));
        }
    }
    let mut draw = WeightPreview {
        key: Some(session.key.clone()),
        roots: [Some(root), None, None],
        hierarchy: Some(ticket),
        applied: Some((1, true, false)),
        ..default()
    };
    for (before, after) in entries {
        world.increment_change_tick();
        assert!(apply_part(&mut world, &before, &after));
        world.increment_change_tick();
        draw.parts.push(after, NODES_PER_FRAME);
    }
    let affected: Vec<_> = draw
        .parts
        .iter()
        .filter(|part| part.parent == Some(moved))
        .map(|part| part.entity)
        .collect();
    let unaffected: Vec<_> = draw
        .parts
        .iter()
        .filter(|part| part.parent == Some(stable))
        .map(|part| part.entity)
        .collect();
    world.insert_resource(draw);
    world.run_system_once(update).unwrap();
    let restored = |world: &World| {
        unaffected
            .iter()
            .filter(|&&entity| {
                world
                    .get::<Mesh3d>(entity)
                    .is_some_and(|mesh| mesh.0 == original)
            })
            .count()
    };
    let mut previous = restored(&world);
    assert!(previous <= NODES_PER_FRAME, "首帧只应退休固定预算");
    world.entity_mut(moved).insert(ChildOf(other));
    assert!(!world.resource::<HierarchyWatch>().weight_current(ticket));

    for _ in 0..100 {
        world.run_system_once(update).unwrap();
        let current = restored(&world);
        assert!(current - previous <= NODES_PER_FRAME, "恢复超过本帧预算");
        previous = current;
        if current == unaffected.len()
            && world
                .resource::<WeightPreview>()
                .retiring_hierarchy
                .is_none()
        {
            break;
        }
    }
    assert_eq!(previous, unaffected.len(), "未换父的路径仍须恢复原网格");
    for entity in affected {
        assert_eq!(
            world.get::<Mesh3d>(entity).unwrap().0,
            edited,
            "不能覆盖重挂分支"
        );
        assert_eq!(
            world
                .get::<MeshMaterial3d<StandardMaterial>>(entity)
                .unwrap()
                .0,
            heat
        );
    }
    assert!(unaffected.iter().all(|&entity| {
        world
            .get::<MeshMaterial3d<StandardMaterial>>(entity)
            .is_some_and(|material| material.0 == original_material)
    }));
    let next = begin_weight_hierarchy_watch(&mut world).expect("完整退休后应释放共享票据");
    assert!(end_weight_hierarchy_watch(&mut world, next));
}

#[test]
fn deferred_retirement_revalidates_after_an_unrelated_ancestor_changes() {
    use bevy::ecs::system::{IntoSystem, System};

    let (mut world, session) = preview_test_world();
    install_hierarchy_watch(&mut world);
    let root = session.owner.root;
    let stable = world.spawn(ChildOf(root)).id();
    let moved = world.spawn(ChildOf(root)).id();
    let other = world.spawn_empty().id();
    let meshes = Assets::<Mesh>::default();
    let original = meshes.reserve_handle();
    let edited = meshes.reserve_handle();
    let materials = Assets::<StandardMaterial>::default();
    let source_material = materials.reserve_handle();
    let heat = materials.reserve_handle();
    let entity = world
        .spawn((
            ChildOf(stable),
            Mesh3d(original.clone()),
            MeshMaterial3d(source_material.clone()),
        ))
        .id();
    let ticket = begin_weight_hierarchy_watch(&mut world).unwrap();
    {
        let mut watch = world.resource_mut::<HierarchyWatch>();
        for node in [root, stable, moved, entity] {
            assert!(watch.watch_weight_ancestor(ticket, node));
        }
        assert!(watch.watch_weight_primitive(ticket, entity));
    }
    let before = Part {
        entity,
        root,
        parent: Some(stable),
        lease: 4,
        surface: 0,
        original_mesh: original.clone(),
        original_material: Some(source_material.clone()),
        source_mesh_tick: world
            .entity(entity)
            .get_ref::<Mesh3d>()
            .unwrap()
            .last_changed(),
        source_material_tick: world
            .entity(entity)
            .get_ref::<MeshMaterial3d<StandardMaterial>>()
            .map(|value| value.last_changed()),
        current_mesh: original.clone(),
        current_material: Some(source_material.clone()),
    };
    let mut after = before.clone();
    after.current_mesh = edited.clone();
    after.current_material = Some(heat);
    world.increment_change_tick();
    assert!(apply_part(&mut world, &before, &after));
    world.insert_resource(WeightPreview {
        key: Some(session.key.clone()),
        hierarchy: Some(ticket),
        parts: vec![after].into(),
        applied: Some((1, true, false)),
        ..default()
    });

    // 真实系统先排队恢复；在 Bevy 提交延迟命令之前，另一条分支发生换父。
    let mut system = IntoSystem::into_system(update);
    system.initialize(&mut world);
    system
        .run_without_applying_deferred((), &mut world)
        .unwrap();
    world.entity_mut(moved).insert(ChildOf(other));
    system.apply_deferred(&mut world);
    assert!(
        !world.resource::<HierarchyWatch>().weight_current(ticket),
        "换父必须使原组失效"
    );

    for _ in 0..20 {
        world.run_system_once(update).unwrap();
        if world.get::<Mesh3d>(entity).unwrap().0 == original {
            break;
        }
    }
    assert_eq!(
        world.get::<Mesh3d>(entity).unwrap().0,
        original,
        "无关路径复核后必须继续恢复"
    );
    assert_eq!(
        world
            .get::<MeshMaterial3d<StandardMaterial>>(entity)
            .unwrap()
            .0,
        source_material
    );
    let next = begin_weight_hierarchy_watch(&mut world).expect("延期复核结束后必须释放旧票据");
    assert!(end_weight_hierarchy_watch(&mut world, next));
}

#[test]
fn rejected_preview_batch_stops_later_queued_batches() {
    use bevy::ecs::world::CommandQueue;

    for same_batch in [true, false] {
        let mut world = World::new();
        install_hierarchy_watch(&mut world);
        let root = world.spawn_empty().id();
        let meshes = Assets::<Mesh>::default();
        let original = meshes.reserve_handle();
        let edited = meshes.reserve_handle();
        let foreign = meshes.reserve_handle();
        let materials = Assets::<StandardMaterial>::default();
        let source_material = materials.reserve_handle();
        let heat = materials.reserve_handle();
        let entities: Vec<_> = (0..2)
            .map(|_| {
                world
                    .spawn((
                        ChildOf(root),
                        Mesh3d(original.clone()),
                        MeshMaterial3d(source_material.clone()),
                    ))
                    .id()
            })
            .collect();
        let ticket = begin_weight_hierarchy_watch(&mut world).unwrap();
        {
            let mut watch = world.resource_mut::<HierarchyWatch>();
            for entity in [root, entities[0], entities[1]] {
                assert!(watch.watch_weight_ancestor(ticket, entity));
            }
            for &entity in &entities {
                assert!(watch.watch_weight_primitive(ticket, entity));
            }
        }
        let parts: Vec<_> = entities
            .iter()
            .enumerate()
            .map(|(surface, &entity)| {
                let before = Part {
                    entity,
                    root,
                    parent: Some(root),
                    lease: 2,
                    surface,
                    original_mesh: original.clone(),
                    original_material: Some(source_material.clone()),
                    source_mesh_tick: world
                        .entity(entity)
                        .get_ref::<Mesh3d>()
                        .unwrap()
                        .last_changed(),
                    source_material_tick: world
                        .entity(entity)
                        .get_ref::<MeshMaterial3d<StandardMaterial>>()
                        .map(|value| value.last_changed()),
                    current_mesh: original.clone(),
                    current_material: Some(source_material.clone()),
                };
                let mut after = before.clone();
                after.current_mesh = edited.clone();
                after.current_material = Some(heat.clone());
                (before, after)
            })
            .collect();
        world.insert_resource(WeightPreview {
            hierarchy: Some(ticket),
            lease_revision: 2,
            applied: Some((1, true, false)),
            ..default()
        });
        let mut queue = CommandQueue::default();
        let mut commands = Commands::new(&mut queue, &world);
        if same_batch {
            queue_apply_batch(&mut commands, parts.clone(), (1, true, false));
        } else {
            queue_apply_batch(&mut commands, vec![parts[0].clone()], (1, true, false));
            queue_apply_batch(&mut commands, vec![parts[1].clone()], (1, true, false));
        }
        drop(commands);
        world
            .entity_mut(entities[0])
            .insert(Mesh3d(foreign.clone()));
        queue.apply(&mut world);
        assert_eq!(world.get::<Mesh3d>(entities[0]).unwrap().0, foreign);
        assert_eq!(
            world.get::<Mesh3d>(entities[1]).unwrap().0,
            original,
            "第一批已失效，后续批次不能继续发布部分画面"
        );
        assert_eq!(
            world
                .get::<MeshMaterial3d<StandardMaterial>>(entities[1])
                .unwrap()
                .0,
            source_material
        );
        assert!(world.resource::<WeightPreview>().applied.is_none());
        assert!(end_weight_hierarchy_watch(&mut world, ticket));
    }
}

#[test]
fn retirement_stops_material_write_when_mesh_observer_reparents_ancestor() {
    let (mut world, session) = preview_test_world();
    install_hierarchy_watch(&mut world);
    let root = session.owner.root;
    let node = world.spawn(ChildOf(root)).id();
    let other = world.spawn_empty().id();
    let meshes = Assets::<Mesh>::default();
    let original = meshes.reserve_handle();
    let edited = meshes.reserve_handle();
    let materials = Assets::<StandardMaterial>::default();
    let source_material = materials.reserve_handle();
    let heat = materials.reserve_handle();
    let entity = world
        .spawn((
            ChildOf(node),
            Mesh3d(original.clone()),
            MeshMaterial3d(source_material.clone()),
        ))
        .id();
    let ticket = begin_weight_hierarchy_watch(&mut world).unwrap();
    {
        let mut watch = world.resource_mut::<HierarchyWatch>();
        for item in [root, node, entity] {
            assert!(watch.watch_weight_ancestor(ticket, item));
        }
        assert!(watch.watch_weight_primitive(ticket, entity));
    }
    let before = Part {
        entity,
        root,
        parent: Some(node),
        lease: 4,
        surface: 0,
        original_mesh: original.clone(),
        original_material: Some(source_material.clone()),
        source_mesh_tick: world
            .entity(entity)
            .get_ref::<Mesh3d>()
            .unwrap()
            .last_changed(),
        source_material_tick: world
            .entity(entity)
            .get_ref::<MeshMaterial3d<StandardMaterial>>()
            .map(|value| value.last_changed()),
        current_mesh: original,
        current_material: Some(source_material),
    };
    let mut after = before.clone();
    after.current_mesh = edited;
    after.current_material = Some(heat.clone());
    world.increment_change_tick();
    assert!(apply_part(&mut world, &before, &after));
    world
        .entity_mut(entity)
        .observe(move |_: On<Insert<Mesh3d>>, mut commands: Commands| {
            commands.entity(node).insert(ChildOf(other));
        });
    world.flush();
    world.insert_resource(WeightPreview {
        key: Some(session.key.clone()),
        hierarchy: Some(ticket),
        parts: vec![after].into(),
        applied: Some((1, true, false)),
        ..default()
    });
    world.run_system_once(update).unwrap();
    assert_eq!(world.get::<ChildOf>(node).unwrap().parent(), other);
    assert_eq!(
        world
            .get::<MeshMaterial3d<StandardMaterial>>(entity)
            .unwrap()
            .0,
        heat,
        "网格写入回调已经接管祖先时不能继续覆盖材质"
    );
    assert!(world.get::<PreviewLease>(entity).is_none());
}

#[test]
fn synchronous_mesh_callback_stops_the_current_material_and_later_part() {
    use bevy::ecs::world::CommandQueue;

    let mut world = World::new();
    install_hierarchy_watch(&mut world);
    let root = world.spawn_empty().id();
    let first_parent = world.spawn(ChildOf(root)).id();
    let second_parent = world.spawn(ChildOf(root)).id();
    let other = world.spawn_empty().id();
    let meshes = Assets::<Mesh>::default();
    let original = meshes.reserve_handle();
    let edited = meshes.reserve_handle();
    let materials = Assets::<StandardMaterial>::default();
    let source_material = materials.reserve_handle();
    let heat = materials.reserve_handle();
    let entities: Vec<_> = [first_parent, second_parent]
        .into_iter()
        .map(|parent| {
            world
                .spawn((
                    ChildOf(parent),
                    Mesh3d(original.clone()),
                    MeshMaterial3d(source_material.clone()),
                ))
                .id()
        })
        .collect();
    let ticket = begin_weight_hierarchy_watch(&mut world).unwrap();
    {
        let mut watch = world.resource_mut::<HierarchyWatch>();
        for entity in [root, first_parent, second_parent, entities[0], entities[1]] {
            assert!(watch.watch_weight_ancestor(ticket, entity));
        }
        for &entity in &entities {
            assert!(watch.watch_weight_primitive(ticket, entity));
        }
    }
    let parts: Vec<_> = entities
        .iter()
        .enumerate()
        .map(|(surface, &entity)| {
            let parent = [first_parent, second_parent][surface];
            let before = Part {
                entity,
                root,
                parent: Some(parent),
                lease: 9,
                surface,
                original_mesh: original.clone(),
                original_material: Some(source_material.clone()),
                source_mesh_tick: world
                    .entity(entity)
                    .get_ref::<Mesh3d>()
                    .unwrap()
                    .last_changed(),
                source_material_tick: world
                    .entity(entity)
                    .get_ref::<MeshMaterial3d<StandardMaterial>>()
                    .map(|value| value.last_changed()),
                current_mesh: original.clone(),
                current_material: Some(source_material.clone()),
            };
            let mut after = before.clone();
            after.current_mesh = edited.clone();
            after.current_material = Some(heat.clone());
            (before, after)
        })
        .collect();
    world
        .entity_mut(entities[0])
        .observe(move |_: On<Insert<Mesh3d>>, mut commands: Commands| {
            commands.entity(second_parent).insert(ChildOf(other));
        });
    world.flush();
    world.insert_resource(WeightPreview {
        hierarchy: Some(ticket),
        lease_revision: 9,
        applied: Some((1, true, false)),
        ..default()
    });
    let mut queue = CommandQueue::default();
    queue_apply_batch(
        &mut Commands::new(&mut queue, &world),
        parts,
        (1, true, false),
    );
    queue.apply(&mut world);
    assert_eq!(world.get::<ChildOf>(second_parent).unwrap().parent(), other);
    assert_eq!(
        world
            .get::<MeshMaterial3d<StandardMaterial>>(entities[0])
            .unwrap()
            .0,
        source_material,
        "网格回调已撤销组身份，不能继续写当前材质"
    );
    assert_eq!(
        world.get::<Mesh3d>(entities[1]).unwrap().0,
        original,
        "被重挂分支不能继续采用同批候选"
    );
    assert!(world.resource::<WeightPreview>().applied.is_none());
    assert!(end_weight_hierarchy_watch(&mut world, ticket));
}

#[test]
fn ancestor_change_during_a_long_path_restarts_the_retirement_proof() {
    let (mut world, session) = preview_test_world();
    install_hierarchy_watch(&mut world);
    let root = session.owner.root;
    let other = world.spawn_empty().id();
    let unrelated = world.spawn(ChildOf(root)).id();
    let mut parent = root;
    let mut chain = Vec::new();
    for _ in 0..(NODES_PER_FRAME * 2 + 4) {
        parent = world.spawn(ChildOf(parent)).id();
        chain.push(parent);
    }
    let meshes = Assets::<Mesh>::default();
    let original = meshes.reserve_handle();
    let edited = meshes.reserve_handle();
    let materials = Assets::<StandardMaterial>::default();
    let source_material = materials.reserve_handle();
    let heat = materials.reserve_handle();
    let entity = world
        .spawn((
            ChildOf(parent),
            Mesh3d(original.clone()),
            MeshMaterial3d(source_material.clone()),
        ))
        .id();
    let ticket = begin_weight_hierarchy_watch(&mut world).unwrap();
    {
        let mut watch = world.resource_mut::<HierarchyWatch>();
        for item in [root, unrelated, entity]
            .into_iter()
            .chain(chain.iter().copied())
        {
            assert!(watch.watch_weight_ancestor(ticket, item));
        }
        assert!(watch.watch_weight_primitive(ticket, entity));
    }
    let before = Part {
        entity,
        root,
        parent: Some(parent),
        lease: 10,
        surface: 0,
        original_mesh: original.clone(),
        original_material: Some(source_material.clone()),
        source_mesh_tick: world
            .entity(entity)
            .get_ref::<Mesh3d>()
            .unwrap()
            .last_changed(),
        source_material_tick: world
            .entity(entity)
            .get_ref::<MeshMaterial3d<StandardMaterial>>()
            .map(|value| value.last_changed()),
        current_mesh: original,
        current_material: Some(source_material),
    };
    let mut after = before.clone();
    after.current_mesh = edited.clone();
    after.current_material = Some(heat.clone());
    world.increment_change_tick();
    assert!(apply_part(&mut world, &before, &after));
    world.insert_resource(WeightPreview {
        key: Some(session.key.clone()),
        hierarchy: Some(ticket),
        parts: vec![after].into(),
        applied: Some((1, true, false)),
        ..default()
    });
    // 先让组失效，但未触及待恢复图元的路径，迫使系统分帧向上验证。
    world.entity_mut(unrelated).insert(ChildOf(other));
    world.run_system_once(update).unwrap();
    assert_eq!(
        world.get::<Mesh3d>(entity).unwrap().0,
        edited,
        "长父链不能在一帧全部验证"
    );
    // 已验证过的祖先此时被接管，旧的部分路径不能与新代次拼接。
    let previous = world
        .resource::<HierarchyWatch>()
        .weight_revision(ticket)
        .unwrap();
    world.entity_mut(chain[200]).insert(ChildOf(other));
    assert_ne!(
        world.resource::<HierarchyWatch>().weight_revision(ticket),
        Some(previous)
    );
    for _ in 0..20 {
        world.run_system_once(update).unwrap();
        if world
            .resource::<WeightPreview>()
            .retiring_hierarchy
            .is_none()
        {
            break;
        }
    }
    assert_eq!(world.get::<Mesh3d>(entity).unwrap().0, edited);
    assert_eq!(
        world
            .get::<MeshMaterial3d<StandardMaterial>>(entity)
            .unwrap()
            .0,
        heat
    );
    assert!(world.get::<PreviewLease>(entity).is_none());
    let next = begin_weight_hierarchy_watch(&mut world).expect("旧父链处理完成后应归还票据");
    assert!(end_weight_hierarchy_watch(&mut world, next));
}
