//! 权重和场景共用生命周期观察器，但各自持有实例层级票据。

use super::*;

fn watched_world() -> World {
    let mut world = World::new();
    world.init_resource::<HierarchyWatch>();
    world.add_observer(observe_parent_insert);
    world.add_observer(observe_parent_remove);
    world.add_observer(observe_weight_parent_discard);
    world.add_observer(observe_disabled_insert);
    world.add_observer(observe_disabled_remove);
    world.add_observer(observe_primitive_insert);
    world.add_observer(observe_primitive_remove);
    world
}

#[test]
fn model_history_ancestry_is_independent_and_late_reparent_invalidates() {
    for change in 0..4 {
        let mut world = watched_world();
        let root = world.spawn_empty().id();
        let parent = world.spawn(ChildOf(root)).id();
        let node = world.spawn(ChildOf(parent)).id();
        let other = world.spawn_empty().id();
        let weight_root = world.spawn_empty().id();
        let (model, weight) = {
            let mut watch = world.resource_mut::<HierarchyWatch>();
            let model = watch.begin_model_history().unwrap();
            for entity in [node, parent, root] { assert!(watch.watch_model_ancestor(model, entity)); }
            let weight = watch.begin_weight().unwrap();
            assert!(watch.watch_weight_ancestor(weight, weight_root));
            (model, weight)
        };
        // 历史交接创建源节点下的临时子组，不改变节点到根的路径。
        world.spawn(ChildOf(node));
        assert!(world.resource::<HierarchyWatch>().model_history_current(model));
        match change {
            0 => { world.entity_mut(parent).insert(ChildOf(other)); }
            1 => { world.entity_mut(node).insert(ChildOf(other)); }
            2 => { world.entity_mut(root).insert(Disabled); }
            _ => { world.despawn(node); }
        }
        let watch = world.resource::<HierarchyWatch>();
        assert!(!watch.model_history_current(model), "父链换绑、停放或实体消失均须撤销来源证明");
        assert!(watch.weight_current(weight), "无关权重槽不得受历史来源影响");
        let mut watch = world.resource_mut::<HierarchyWatch>();
        assert!(watch.take_model_history(model).is_some());
        let next = watch.begin_model_history().unwrap();
        assert_ne!(model, next);
        assert!(!watch.model_history_current(model), "旧任务不能认领重开的新槽");
    }
}

#[test]
fn unseen_child_moves_in_or_out_of_a_watched_parent_invalidate_the_scan() {
    for operation in 0..4 {
        let mut world = watched_world();
        let watched = world.spawn_empty().id();
        let other = world.spawn_empty().id();
        let third = world.spawn_empty().id();
        let child = world.spawn(ChildOf(if operation == 0 || operation == 3 { other } else { watched })).id();
        let ticket = {
            let mut state = world.resource_mut::<HierarchyWatch>();
            let ticket = state.begin_weight().unwrap();
            assert!(state.watch_weight_ancestor(ticket, watched));
            ticket
        };
        match operation {
            0 => { world.entity_mut(child).insert(ChildOf(watched)); }
            1 => { world.entity_mut(child).insert(ChildOf(other)); }
            2 => { world.entity_mut(child).remove::<ChildOf>(); }
            _ => { world.entity_mut(child).insert(ChildOf(third)); }
        }
        assert_eq!(world.resource::<HierarchyWatch>().weight_current(ticket), operation == 3,
            "新挂入、替换旧父和移除均须失效，不相关父链不能误伤");
    }
}

#[test]
fn weight_retirement_can_recover_unchanged_paths_but_not_late_reparents() {
    let mut world = watched_world();
    let root = world.spawn_empty().id();
    let first = world.spawn(ChildOf(root)).id();
    let second = world.spawn(ChildOf(root)).id();
    let first_primitive = world.spawn((Mesh3d::default(), ChildOf(first))).id();
    let second_primitive = world.spawn((Mesh3d::default(), ChildOf(second))).id();
    let other = world.spawn_empty().id();
    let ticket = {
        let mut watch = world.resource_mut::<HierarchyWatch>();
        let ticket = watch.begin_weight().unwrap();
        for entity in [root, first, second] { assert!(watch.watch_weight_ancestor(ticket, entity)); }
        for entity in [first_primitive, second_primitive] { assert!(watch.watch_weight_primitive(ticket, entity)); }
        ticket
    };

    // 一棵子树整体被接管后，只能按路径放弃它，另一棵旧分支仍可恢复。
    world.entity_mut(first).insert(ChildOf(other));
    let watch = world.resource::<HierarchyWatch>();
    assert!(!watch.weight_current(ticket));
    assert!(!watch.weight_node_unchanged(ticket, first));
    assert!(watch.weight_node_unchanged(ticket, first_primitive));
    assert!([root, second, second_primitive].into_iter().all(|entity| watch.weight_node_unchanged(ticket, entity)));
    let checked = watch.weight_revision(ticket).unwrap();

    // 即使已经为另一条路径完成扫描，延迟命令执行前再次换父也必须撤销该路径回执。
    world.entity_mut(second).insert(ChildOf(other));
    let watch = world.resource::<HierarchyWatch>();
    assert_ne!(watch.weight_revision(ticket), Some(checked));
    assert!(!watch.weight_node_unchanged(ticket, second));
    assert!(watch.weight_node_unchanged(ticket, root));
    world.entity_mut(second).insert(ChildOf(root));
    assert!(!world.resource::<HierarchyWatch>().weight_node_unchanged(ticket, second),
        "即使重新挂回旧父，也不能复活先前的路径证明");
}

#[test]
fn unvisited_child_invalidates_scan_without_marking_unchanged_existing_path() {
    let mut world = watched_world();
    let root = world.spawn_empty().id();
    let node = world.spawn(ChildOf(root)).id();
    let primitive = world.spawn((Mesh3d::default(), ChildOf(node))).id();
    let ticket = {
        let mut watch = world.resource_mut::<HierarchyWatch>();
        let ticket = watch.begin_weight().unwrap();
        assert!(watch.watch_weight_ancestor(ticket, root));
        assert!(watch.watch_weight_ancestor(ticket, node));
        assert!(watch.watch_weight_primitive(ticket, primitive));
        ticket
    };
    let before = world.resource::<HierarchyWatch>().weight_revision(ticket).unwrap();
    world.spawn(ChildOf(node)); // 新子节点不属于先前的权重来源清单。
    let watch = world.resource::<HierarchyWatch>();
    assert!(!watch.weight_current(ticket));
    assert_ne!(watch.weight_revision(ticket), Some(before));
    assert!([root, node, primitive].into_iter().all(|entity| watch.weight_node_unchanged(ticket, entity)),
        "新增子节点不能使没有换父的旧路径被误判成外部接管");
}

#[test]
fn weight_ancestry_and_primitive_invalidation_are_isolated() {
    for target in 0..4 {
        let mut world = watched_world();
        let root = world.spawn_empty().id();
        let node = world.spawn(ChildOf(root)).id();
        let primitive = world.spawn((Mesh3d::default(), ChildOf(node))).id();
        let other = world.spawn_empty().id();
        let unrelated = world.spawn_empty().id();
        let ticket = {
            let mut watch = world.resource_mut::<HierarchyWatch>();
            let ticket = watch.begin_weight().unwrap();
            assert!(watch.watch_weight_ancestor(ticket, root));
            assert!(watch.watch_weight_ancestor(ticket, node));
            assert!(watch.watch_weight_primitive(ticket, primitive));
            watch.scene_mut(SceneWatch::Foreground).watch(unrelated); // 场景前台只追踪另一棵树。
            ticket
        };

        // 不相干实体换父，及权重热图自身写入网格，不能撤销该层级票据。
        let outside = world.spawn_empty().id();
        world.entity_mut(outside).insert(ChildOf(other));
        world.entity_mut(primitive).insert(Mesh3d::default());
        assert!(world.resource::<HierarchyWatch>().weight_current(ticket));
        assert!(!world.resource::<HierarchyWatch>().scene(SceneWatch::Foreground).invalidated());

        match target {
            0 => { world.entity_mut(node).insert(ChildOf(other)); }
            1 => { world.entity_mut(primitive).insert(ChildOf(other)); }
            2 => { world.entity_mut(root).insert(Disabled); }
            _ => { world.entity_mut(primitive).insert(Disabled); }
        }
        let watch = world.resource::<HierarchyWatch>();
        assert!(!watch.weight_current(ticket), "祖先/图元换父和驻留停放必须失效");
        let changed = match target { 0 => node, 1 | 3 => primitive, _ => root };
        assert!(!watch.weight_node_unchanged(ticket, changed), "真正换父或停用的实体不能继续作为旧路径");
        assert!(!watch.scene(SceneWatch::Foreground).invalidated(), "不同实例的场景前台不能被权重来源误伤");
    }
}

#[test]
fn scene_owned_reparent_still_invalidates_weight_lease() {
    let mut world = watched_world();
    let root = world.spawn_empty().id();
    let node = world.spawn(ChildOf(root)).id();
    let primitive = world.spawn((Mesh3d::default(), ChildOf(node))).id();
    let candidate_parent = world.spawn(ChildOf(node)).id();
    let ticket = {
        let mut watch = world.resource_mut::<HierarchyWatch>();
        let scene = watch.scene_mut(SceneWatch::Foreground);
        scene.watch_primitive(primitive);
        scene.primitive_parents.insert(primitive);
        let ticket = watch.begin_weight().unwrap();
        assert!(watch.watch_weight_ancestor(ticket, node));
        assert!(watch.watch_weight_primitive(ticket, primitive));
        ticket
    };

    with_owned_primitive_reparent(&mut world, SceneWatch::Foreground, primitive, false, |world| {
        world.entity_mut(primitive).insert(ChildOf(candidate_parent));
        Ok(())
    }).unwrap();
    let watch = world.resource::<HierarchyWatch>();
    assert!(!watch.scene(SceneWatch::Foreground).invalidated(), "场景事务的受控换父不能撤销自己的写权");
    assert!(!watch.weight_current(ticket), "场景写权不能替权重预览豁免来源变化");
}

#[test]
fn old_weight_ticket_cannot_claim_or_retire_a_new_session() {
    let mut watch = HierarchyWatch::default();
    let node = Entity::from_raw_u32(11).unwrap();
    let old = watch.begin_weight().unwrap();
    assert!(watch.watch_weight_ancestor(old, node));
    assert!(watch.watch_weight_ancestor(old, node));
    assert!(watch.unwatch_weight_ancestor(old, node));
    assert_eq!(watch.weight.as_ref().unwrap().1.ancestors.get(&node), Some(&1));
    assert!(watch.begin_weight().is_none(), "旧预览尚未退休时不能抢占其唯一槽");
    assert!(watch.take_weight(old).is_some());
    let next = watch.begin_weight().unwrap();
    assert_ne!(old, next);
    assert!(!watch.watch_weight_ancestor(old, node));
    assert!(!watch.weight_current(old));
    assert_eq!(watch.weight_revision(old), None);
    assert!(!watch.weight_node_unchanged(old, node));
    assert!(watch.take_weight(old).is_none(), "迟到回执不能卸载新一代观察");
    assert!(watch.weight_current(next));
}
