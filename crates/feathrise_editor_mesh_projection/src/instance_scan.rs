//! 场景来源适配：按预算捕获实例中的真实节点与图元，不建立另一套显示组。

use bevy::{asset::LoadContext, ecs::{entity_disabling::Disabled, storage::SparseSetIndex},
    gltf::{extensions::{ErasedGltfExtensionHandler, GltfExtensionHandler, GltfExtensionHandlers}, gltf},
    mesh::{morph::MeshMorphWeights, skinning::SkinnedMesh}, prelude::*};
use feathrise_editor_animation_model::types::{EmbeddedNodeIndex, EmbeddedPrimitive};
use feathrise_editor_mesh_projection_model::{SceneMember, instance_scan::*};
use feathrise_scene_core::placement::ScenePlacementPrimitiveVisual;

/// 标准 Bevy 只公开实例成员迭代器。在加载线程登记源实体，实例化时由 WorldAsset 的真实映射填写目标。
struct RecordSceneMembers;

impl GltfExtensionHandler for RecordSceneMembers {
    fn dyn_clone(&self) -> Box<dyn ErasedGltfExtensionHandler> { Box::new(Self) }

    fn on_scene_completed(&mut self, _: &mut LoadContext<'_>, scene: &gltf::Scene, root: Entity, world: &mut World) {
        if scene.index() != 0 { return; }
        let source_world = world.id().sparse_set_index();
        let entities = world.query::<Entity>().iter(world).collect::<Vec<_>>();
        world.insert_batch(entities.into_iter().map(|source| (source, SceneMember {
            source_world, source, root, mapped: None,
        })));
    }
}

impl Plugin for RecordSceneMembers {
    fn build(&self, app: &mut App) {
        app.init_resource::<GltfExtensionHandlers>().register_type::<SceneMember>();
        app.world().resource::<GltfExtensionHandlers>().0.try_write()
            .expect("加载前登记 GLB 实例来源").push(Box::new(RecordSceneMembers));
    }
}

pub fn install_instance_origins(app: &mut App) {
    if !app.is_plugin_added::<RecordSceneMembers>() { app.add_plugins(RecordSceneMembers); }
}

/// 返回 None 表示等待下一帧；在途层级改变或身份不完整时不发布捕获。
pub(super) fn advance(scan: &mut InstanceNodeScan, world: &mut World, budget: usize) -> Result<Option<CapturedNode>, String> {
    for _ in 0..budget {
        if world.resource::<HierarchyWatch>().scene(scan.watch).invalidated() { return Err("场景实例祖先在扫描后换绑".into()); }
        let Some(frame) = scan.stack.back_mut() else {
            let (entity, transform, children_tick) = scan.node.ok_or("实例缺少选中的源节点")?;
            let expected = match scan.kind {
                NodeKind::Embedded | NodeKind::DirectMesh { .. } => scan.expected_primitives,
                NodeKind::Direct { primitive, .. } if primitive < scan.expected_primitives => 1,
                NodeKind::Direct { .. } => return Err("直接图元索引不属于来源网格".into()),
            };
            if scan.primitives.len() != expected {
                return Err("实例图元数量与来源不一致".into());
            }
            let captured = CapturedNode { root: scan.root, entity, world: transform,
                primitives: std::mem::take(&mut scan.primitives), source_primitive_count: scan.expected_primitives,
                kind: scan.kind, children_tick };
            if !captured.matches(world, scan.target) { return Err("源节点在扫描后发生变化".into()); }
            return Ok(Some(captured));
        };
        if !frame.visited { world.resource_mut::<HierarchyWatch>().scene_mut(scan.watch).watch(frame.entity); }
        let entity = world.get_entity(frame.entity).map_err(|_| "实例层级在扫描时已失效")?;
        if !frame.visited {
            if entity.contains::<Disabled>() {
                let disabled = frame.entity;
                scan.stack.pop_back();
                world.resource_mut::<HierarchyWatch>().scene_mut(scan.watch).unwatch(disabled);
                continue; // 只跳过已停用的子树；其他同源兄弟不应使当前实例失败。
            }
            frame.visited = true;
            frame.children_tick = entity.get_ref::<Children>().map(|children| children.last_changed());
            let is_node = match scan.kind {
                NodeKind::Embedded => entity.get::<EmbeddedNodeIndex>().is_some_and(|node| node.0 == scan.target),
                NodeKind::Direct { .. } | NodeKind::DirectMesh { .. } => frame.entity == scan.root,
            };
            if is_node {
                if scan.node.is_some() { return Err("实例包含重复的源节点索引".into()); }
                let transform = entity.get::<GlobalTransform>().ok_or("源节点缺少世界姿态")?.to_matrix();
                if !transform.is_finite() || !transform.inverse().is_finite() { return Err("源节点世界姿态无效".into()); }
                scan.node = Some((frame.entity, transform, frame.children_tick));
            }
            let belongs = scan.node.is_some_and(|(node, _, _)| {
                let parent = if matches!(scan.kind, NodeKind::DirectMesh { .. }) {
                    PublishedMeshGroup::parent(world, node)
                } else { Some(node) };
                entity.get::<ChildOf>().is_some_and(|child| Some(child.parent()) == parent)
            });
            let marker = match scan.kind {
                NodeKind::Embedded => entity.get_ref::<EmbeddedPrimitive>().map(|marker|
                    (marker.index, marker.material, marker.inverted, PrimitiveMarker::Embedded(marker.last_changed()))),
                NodeKind::Direct { primitive, .. } => entity.get_ref::<ScenePlacementPrimitiveVisual>()
                    .map(|marker| (primitive, None, false, PrimitiveMarker::Direct(marker.last_changed()))),
                NodeKind::DirectMesh { .. } => match (entity.get_ref::<ScenePlacementPrimitiveVisual>(), entity.get_ref::<EmbeddedPrimitive>()) {
                    (Some(visual), Some(marker)) => Some((marker.index, marker.material, marker.inverted,
                        PrimitiveMarker::DirectMesh { visual: visual.last_changed(), embedded: marker.last_changed() })),
                    (None, None) => None,
                    _ if belongs =>
                        return Err("主场景图元的来源标记不完整".into()),
                    _ => None,
                },
            };
            if let Some((index, material_index, inverted, marker)) = marker && belongs {
                if index >= scan.expected_primitives || scan.primitives.contains_key(&index) {
                    return Err("实例图元索引无效或重复".into());
                }
                if let Some(materials) = &scan.direct_materials
                    && (materials.as_slice().len() != scan.expected_primitives
                        || materials.as_slice().get(index).copied().flatten().map(|value| value as usize) != material_index
                        || inverted)
                { return Err("主场景图元材质或方向与来源不一致".into()); }
                if entity.contains::<SkinnedMesh>() || entity.contains::<MeshMorphWeights>() {
                    return Err(crate::mesh_equivalence::DYNAMIC_MESH_GUIDANCE.into());
                }
                scan.primitives.insert(index, CapturedPrimitive::capture(entity, index, material_index, inverted, marker)?);
                world.resource_mut::<HierarchyWatch>().scene_mut(scan.watch).watch_surface(frame.entity);
            }
            continue;
        }
        let children = entity.get_ref::<Children>();
        if children.as_ref().map(DetectChanges::last_changed) != frame.children_tick {
            return Err("实例子级在扫描时发生变化".into());
        }
        let child = children.as_ref().and_then(|children| children.get(frame.next_child)).copied();
        if let Some(child) = child {
            frame.next_child += 1;
            scan.stack.push_back(Frame { entity: child, visited: false, next_child: 0, children_tick: None,
                may_be_ancestor: scan.node.is_none() });
        } else {
            let frame = scan.stack.pop_back().expect("当前扫描帧仍在栈中");
            if scan.node.is_none() || !frame.may_be_ancestor {
                world.resource_mut::<HierarchyWatch>().scene_mut(scan.watch).unwatch(frame.entity);
            }
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use feathrise_editor_mesh_projection_model::NodeSurfaces;
    use feathrise_scene_content::SceneMeshMaterials;

    fn watched_world() -> World {
        let mut world = World::new();
        crate::hierarchy_watch::install_hierarchy_watch(&mut world);
        world.insert_resource(crate::operations());
        world
    }

    #[test]
    fn residency_parking_invalidates_only_its_captured_surface() {
        let mut world = watched_world();
        acquire_primitive_watch(&mut world);
        let mut primitives = Vec::new();
        let mut roots = Vec::new();
        for _ in 0..2 {
            let root = world.spawn_empty().id();
            let node = world.spawn((EmbeddedNodeIndex(5), GlobalTransform::IDENTITY, ChildOf(root))).id();
            let primitive = world.spawn((EmbeddedPrimitive { index: 0, material: None, inverted: false },
                Mesh3d::default(), MeshMaterial3d::<StandardMaterial>::default(),
                Visibility::Inherited, ChildOf(node))).id();
            roots.push(root);
            primitives.push(primitive);
        }
        let mut foreground = InstanceNodeScan::new(SceneWatch::Foreground, roots[0], 5, 1);
        let mut background = InstanceNodeScan::new(SceneWatch::Background, roots[1], 5, 1);
        // 每次只推进一个节点，前后台交错执行也只能登记到创建时的监听槽。
        loop {
            let a = foreground.advance(&mut world, 1).unwrap();
            let b = background.advance(&mut world, 1).unwrap();
            assert_eq!(a.is_some(), b.is_some());
            if a.is_some() { break; }
        }
        // 与驻留系统一致：先原位隐藏，再插入 Disabled；只撤销对应实例的证明。
        *world.get_mut::<Visibility>(primitives[0]).unwrap() = Visibility::Hidden;
        world.entity_mut(primitives[0]).insert(Disabled);
        let watch = world.resource::<HierarchyWatch>();
        assert!(watch.scene(SceneWatch::Foreground).invalidated());
        assert!(!watch.scene(SceneWatch::Background).invalidated());
        world.entity_mut(primitives[1]).insert(Disabled);
        assert!(world.resource::<HierarchyWatch>().scene(SceneWatch::Background).invalidated());
    }

    #[test]
    fn already_disabled_unrelated_subtree_does_not_block_the_selected_instance() {
        let mut world = watched_world();
        let root = world.spawn_empty().id();
        world.spawn((Disabled, ChildOf(root)));
        let node = world.spawn((EmbeddedNodeIndex(7), GlobalTransform::IDENTITY, ChildOf(root))).id();
        world.spawn((EmbeddedPrimitive { index: 0, material: None, inverted: false },
            Mesh3d::default(), MeshMaterial3d::<StandardMaterial>::default(), ChildOf(node)));
        let mut scan = InstanceNodeScan::new(SceneWatch::Foreground, root, 7, 1);
        let captured = loop { if let Some(result) = scan.advance(&mut world, 4).unwrap() { break result; } };
        assert_eq!(captured.entity, node);
        assert!(!world.resource::<HierarchyWatch>().scene(SceneWatch::Foreground).invalidated());
    }

    #[test]
    fn captures_wide_instance_in_bounded_steps_and_checks_primitive_identity() {
        let mut world = watched_world();
        let root = world.spawn_empty().id();
        for _ in 0..300 { world.spawn(ChildOf(root)); }
        let node = world.spawn((EmbeddedNodeIndex(9), GlobalTransform::IDENTITY, ChildOf(root))).id();
        let primitive = world.spawn((EmbeddedPrimitive { index: 0, material: Some(1), inverted: false },
            Mesh3d::default(), MeshMaterial3d::<StandardMaterial>::default(), ChildOf(node))).id();
        let mut scan = InstanceNodeScan::new(SceneWatch::Foreground, root, 9, 1);
        let mut steps = 0;
        let result = loop { steps += 1; if let Some(result) = scan.advance(&mut world, 10).unwrap() { break result; } };
        assert!(steps > 60);
        assert_eq!((result.root, result.entity), (root, node));
        assert_eq!(result.primitives.get(&0).unwrap().entity, primitive);
    }

    #[test]
    fn rejects_hierarchy_changes_and_duplicate_primitive_indices() {
        let mut world = watched_world();
        let root = world.spawn_empty().id();
        let node = world.spawn((EmbeddedNodeIndex(1), GlobalTransform::IDENTITY, ChildOf(root))).id();
        for _ in 0..2 {
            world.spawn((EmbeddedPrimitive { index: 0, material: None, inverted: false },
                Mesh3d::default(), MeshMaterial3d::<StandardMaterial>::default(), ChildOf(node)));
        }
        let mut scan = InstanceNodeScan::new(SceneWatch::Foreground, root, 1, 2);
        assert!(scan.advance(&mut world, 100).is_err());
        let mut scan = InstanceNodeScan::new(SceneWatch::Foreground, root, 1, 2);
        assert!(scan.advance(&mut world, 1).unwrap().is_none());
        world.increment_change_tick();
        world.spawn(ChildOf(root));
        assert!(scan.advance(&mut world, 1).is_err());
    }

    #[test]
    fn captured_instance_revokes_identity_when_primitive_or_pose_changes() {
        let mut world = watched_world();
        let root = world.spawn_empty().id();
        let node = world.spawn((EmbeddedNodeIndex(7), GlobalTransform::IDENTITY, ChildOf(root))).id();
        let primitive = world.spawn((EmbeddedPrimitive { index: 0, material: Some(2), inverted: false },
            Mesh3d::default(), MeshMaterial3d::<StandardMaterial>::default(), Transform::IDENTITY,
            Visibility::Inherited, ChildOf(node))).id();
        let mut scan = InstanceNodeScan::new(SceneWatch::Foreground, root, 7, 1);
        let captured = loop { if let Some(result) = scan.advance(&mut world, 10).unwrap() { break result; } };
        assert!(captured.matches(&world, 7));
        let visual = captured.primitives.get(&0).unwrap();
        assert!(visual.matches(&world, node));

        // 仍是原句柄时可以重验整批。实际变换改变后必须拒绝重认领。
        world.increment_change_tick();
        world.get_mut::<Mesh3d>(primitive).unwrap().set_changed();
        assert!(!visual.matches(&world, node));
        assert!(visual.can_recapture(&world, node));
        world.entity_mut(primitive).insert(Transform::from_xyz(1.0, 0.0, 0.0));
        assert!(!visual.can_recapture(&world, node));
        world.entity_mut(node).insert(GlobalTransform::from(Transform::from_translation(Vec3::X)));
        assert!(!captured.matches_pose(&world, 7));
    }

    #[test]
    fn shared_surface_preserves_source_primitive_identity_and_restores_it() {
        let mut world = watched_world();
        let root = world.spawn_empty().id();
        let node = world.spawn((EmbeddedNodeIndex(3), GlobalTransform::IDENTITY, ChildOf(root))).id();
        let primitive = world.spawn((EmbeddedPrimitive { index: 0, material: None, inverted: false },
            Mesh3d::default(), MeshMaterial3d::<StandardMaterial>::default(), ChildOf(node))).id();
        let mut scan = InstanceNodeScan::new(SceneWatch::Foreground, root, 3, 1);
        let captured = loop { if let Some(result) = scan.advance(&mut world, 10).unwrap() { break result; } };
        let visual = captured.primitives.get(&0).unwrap();
        let mut surfaces = NodeSurfaces::begin(&mut world, node).unwrap();
        while !surfaces.wrap_step_with(&mut world, |world, child, wrap|
            with_owned_primitive_reparent(world, SceneWatch::Foreground, child, false, wrap)).unwrap() {}
        assert!(!world.resource::<HierarchyWatch>().scene(SceneWatch::Foreground).invalidated(), "公共表面移动图元不应撤销节点祖先身份");
        assert_eq!(surfaces.originals.get(&0), Some(&primitive));
        assert!(visual.matches_wrapped(&world, &surfaces));
        assert!(!visual.matches(&world, node));
        while !surfaces.unwrap_step_with(&mut world, |world, child, parent|
            with_owned_primitive_reparent(world, SceneWatch::Foreground, child, true, |world| {
                world.entity_mut(child).insert(ChildOf(parent));
                Ok(())
            })) {}
        assert!(!world.resource::<HierarchyWatch>().scene(SceneWatch::Foreground).invalidated());
        assert!(surfaces.restore_valid());
        assert_eq!(world.get::<ChildOf>(primitive).unwrap().parent(), node);
    }

    #[test]
    fn wrapped_primitive_reparented_by_another_system_revokes_the_batch() {
        let mut world = watched_world();
        let root = world.spawn_empty().id();
        let other = world.spawn_empty().id();
        let node = world.spawn((EmbeddedNodeIndex(3), GlobalTransform::IDENTITY, ChildOf(root))).id();
        let primitive = world.spawn((EmbeddedPrimitive { index: 0, material: None, inverted: false },
            Mesh3d::default(), MeshMaterial3d::<StandardMaterial>::default(), ChildOf(node))).id();
        let mut scan = InstanceNodeScan::new(SceneWatch::Foreground, root, 3, 1);
        while scan.advance(&mut world, 10).unwrap().is_none() {}
        let mut surfaces = NodeSurfaces::begin(&mut world, node).unwrap();
        while !surfaces.wrap_step_with(&mut world, |world, child, wrap|
            with_owned_primitive_reparent(world, SceneWatch::Foreground, child, false, wrap)).unwrap() {}
        assert!(!world.resource::<HierarchyWatch>().scene(SceneWatch::Foreground).invalidated());

        // 已完成核验的图元即使世界姿态不变，外部换父也必须撤销整批凭据。
        world.entity_mut(primitive).insert(ChildOf(other));
        assert!(world.resource::<HierarchyWatch>().scene(SceneWatch::Foreground).invalidated());
    }

    #[test]
    fn direct_surface_reparent_is_owned_but_external_reparent_revokes_capture() {
        let mut world = watched_world();
        let node = world.spawn(GlobalTransform::IDENTITY).id();
        let other = world.spawn_empty().id();
        let primitive = world.spawn((ScenePlacementPrimitiveVisual, Mesh3d::default(),
            MeshMaterial3d::<StandardMaterial>::default(), ChildOf(node))).id();
        let mut scan = InstanceNodeScan::new_direct(SceneWatch::Foreground, node, 0, 0, 1);
        while scan.advance(&mut world, 16).unwrap().is_none() {}
        let mut surfaces = NodeSurfaces::begin_direct(&mut world, node, primitive, 0).unwrap();
        while !with_owned_primitive_reparent(&mut world, SceneWatch::Foreground, primitive, false,
            |world| surfaces.wrap_step(world)).unwrap() {}
        assert!(!world.resource::<HierarchyWatch>().scene(SceneWatch::Foreground).invalidated());
        while !with_owned_primitive_reparent(&mut world, SceneWatch::Foreground, primitive, true,
            |world| Ok(surfaces.unwrap_step(world))).unwrap() {}
        assert!(!world.resource::<HierarchyWatch>().scene(SceneWatch::Foreground).invalidated());
        world.entity_mut(primitive).insert(ChildOf(other));
        assert!(world.resource::<HierarchyWatch>().scene(SceneWatch::Foreground).invalidated());
    }

    #[test]
    fn same_tick_in_place_display_change_revokes_primitive_proof() {
        let mut world = watched_world();
        let node = world.spawn(GlobalTransform::IDENTITY).id();
        let primitive = world.spawn((ScenePlacementPrimitiveVisual, Mesh3d::default(),
            MeshMaterial3d::<StandardMaterial>::default(), Transform::IDENTITY,
            Visibility::Inherited, ChildOf(node))).id();
        let mut scan = InstanceNodeScan::new_direct(SceneWatch::Foreground, node, 0, 0, 1);
        let captured = loop { if let Some(result) = scan.advance(&mut world, 16).unwrap() { break result; } };
        let visual = captured.primitives.get(&0).unwrap();
        assert!(visual.matches(&world, node));

        // 组件内原位赋值不触发生命周期事件，同一个 tick 也不能靠变更代次区分。
        world.entity_mut(primitive).get_mut::<Transform>().unwrap().translation = Vec3::X;
        assert!(!world.resource::<HierarchyWatch>().scene(SceneWatch::Foreground).invalidated());
        assert!(!visual.matches(&world, node));
    }

    #[test]
    fn wrapped_visible_primitive_keeps_capture_until_ownership_changes() {
        let mut world = watched_world();
        let node = world.spawn(GlobalTransform::IDENTITY).id();
        let primitive = world.spawn((ScenePlacementPrimitiveVisual, Mesh3d::default(),
            MeshMaterial3d::<StandardMaterial>::default(), Transform::IDENTITY,
            Visibility::Visible, ChildOf(node))).id();
        let mut scan = InstanceNodeScan::new_direct(SceneWatch::Foreground, node, 0, 0, 1);
        let captured = loop { if let Some(result) = scan.advance(&mut world, 16).unwrap() { break result; } };
        let visual = captured.primitives.get(&0).unwrap();
        let mut surfaces = NodeSurfaces::begin_direct(&mut world, node, primitive, 0).unwrap();
        while !surfaces.wrap_step_with(&mut world, |world, child, wrap|
            with_owned_primitive_reparent(world, SceneWatch::Foreground, child, false, wrap)).unwrap() {}
        assert_eq!(surfaces.display_visibility(), Visibility::Visible);
        assert!(visual.matches_wrapped(&world, &surfaces));

        world.increment_change_tick();
        *world.get_mut::<Visibility>(primitive).unwrap() = Visibility::Hidden;
        assert!(!visual.matches_wrapped(&world, &surfaces));
    }

    #[test]
    fn reparented_ancestor_revokes_a_captured_node_even_with_unchanged_world_pose() {
        let mut world = watched_world();
        let root = world.spawn_empty().id();
        let other_root = world.spawn_empty().id();
        let sibling = world.spawn(ChildOf(root)).id();
        let folder = world.spawn(ChildOf(root)).id();
        let node = world.spawn((EmbeddedNodeIndex(5), GlobalTransform::IDENTITY, ChildOf(folder))).id();
        world.spawn((EmbeddedPrimitive { index: 0, material: None, inverted: false },
            Mesh3d::default(), MeshMaterial3d::<StandardMaterial>::default(), ChildOf(node)));
        let mut scan = InstanceNodeScan::new(SceneWatch::Foreground, root, 5, 1);
        let captured = loop { if let Some(result) = scan.advance(&mut world, 2).unwrap() { break result; } };

        // 不相关的兄弟完成扫描后不再监听，避免其他对象操作打断本实例。
        world.entity_mut(sibling).insert(ChildOf(other_root));
        assert!(!world.resource::<HierarchyWatch>().scene(SceneWatch::Foreground).invalidated());
        world.entity_mut(folder).insert(ChildOf(other_root));
        assert!(captured.matches_pose(&world, 5), "世界姿态未变，原姿态检查无法发现换父级");
        assert!(world.resource::<HierarchyWatch>().scene(SceneWatch::Foreground).invalidated());
    }

    #[test]
    fn reparent_during_bounded_scan_aborts_the_old_request() {
        let mut world = watched_world();
        let root = world.spawn_empty().id();
        let other_root = world.spawn_empty().id();
        let folder = world.spawn(ChildOf(root)).id();
        let node = world.spawn((EmbeddedNodeIndex(5), GlobalTransform::IDENTITY, ChildOf(folder))).id();
        world.spawn((EmbeddedPrimitive { index: 0, material: None, inverted: false },
            Mesh3d::default(), MeshMaterial3d::<StandardMaterial>::default(), ChildOf(node)));
        let mut scan = InstanceNodeScan::new(SceneWatch::Foreground, root, 5, 1);
        assert!(scan.advance(&mut world, 3).unwrap().is_none());
        world.entity_mut(folder).insert(ChildOf(other_root));
        assert!(scan.advance(&mut world, 1).is_err());
    }

    #[test]
    fn removing_an_ancestor_revokes_the_batch_and_retirement_resets_the_watch() {
        let mut world = watched_world();
        let root = world.spawn_empty().id();
        let folder = world.spawn(ChildOf(root)).id();
        let node = world.spawn((EmbeddedNodeIndex(5), GlobalTransform::IDENTITY, ChildOf(folder))).id();
        world.spawn((EmbeddedPrimitive { index: 0, material: None, inverted: false },
            Mesh3d::default(), MeshMaterial3d::<StandardMaterial>::default(), ChildOf(node)));
        let mut scan = InstanceNodeScan::new(SceneWatch::Foreground, root, 5, 1);
        while scan.advance(&mut world, 4).unwrap().is_none() {}
        world.entity_mut(folder).remove::<ChildOf>();
        assert!(world.resource::<HierarchyWatch>().scene(SceneWatch::Foreground).invalidated());

        let retired = world.resource_mut::<HierarchyWatch>().scene_mut(SceneWatch::Foreground).retire();
        assert!(retired.invalidated() && retired.watched().0.contains_key(&folder));
        assert!(world.resource::<HierarchyWatch>().scene(SceneWatch::Foreground).watched().0.is_empty());
        world.entity_mut(folder).insert(ChildOf(root));
        assert!(!world.resource::<HierarchyWatch>().scene(SceneWatch::Foreground).invalidated());
    }

    #[test]
    fn an_earlier_instance_stays_watched_while_the_next_instance_is_scanned() {
        let mut world = watched_world();
        let root_a = world.spawn_empty().id();
        let root_b = world.spawn_empty().id();
        let other = world.spawn_empty().id();
        let folder = world.spawn(ChildOf(root_a)).id();
        for parent in [folder, root_b] {
            let node = world.spawn((EmbeddedNodeIndex(5), GlobalTransform::IDENTITY, ChildOf(parent))).id();
            world.spawn((EmbeddedPrimitive { index: 0, material: None, inverted: false },
                Mesh3d::default(), MeshMaterial3d::<StandardMaterial>::default(), ChildOf(node)));
        }
        let mut first = InstanceNodeScan::new(SceneWatch::Foreground, root_a, 5, 1);
        while first.advance(&mut world, 4).unwrap().is_none() {}
        let mut second = InstanceNodeScan::new(SceneWatch::Foreground, root_b, 5, 1);
        assert!(second.advance(&mut world, 1).unwrap().is_none());
        world.entity_mut(folder).insert(ChildOf(other));
        assert!(second.advance(&mut world, 1).is_err());
    }

    #[test]
    fn replacing_an_earlier_primitive_revokes_the_whole_batch_without_waiting_for_a_tick() {
        let mut world = watched_world();
        acquire_primitive_watch(&mut world);
        let first_root = world.spawn_empty().id();
        let next_root = world.spawn_empty().id();
        let first_node = world.spawn((EmbeddedNodeIndex(5), GlobalTransform::IDENTITY, ChildOf(first_root))).id();
        let first_primitive = world.spawn((EmbeddedPrimitive { index: 0, material: None, inverted: false },
            Mesh3d::default(), MeshMaterial3d::<StandardMaterial>::default(), ChildOf(first_node))).id();
        let next_node = world.spawn((EmbeddedNodeIndex(5), GlobalTransform::IDENTITY, ChildOf(next_root))).id();
        world.spawn((EmbeddedPrimitive { index: 0, material: None, inverted: false },
            Mesh3d::default(), MeshMaterial3d::<StandardMaterial>::default(), ChildOf(next_node)));
        let unrelated = world.spawn(Mesh3d::default()).id();
        let mut first = InstanceNodeScan::new(SceneWatch::Foreground, first_root, 5, 1);
        while first.advance(&mut world, 4).unwrap().is_none() {}
        let mut next = InstanceNodeScan::new(SceneWatch::Foreground, next_root, 5, 1);
        assert!(next.advance(&mut world, 1).unwrap().is_none());

        world.entity_mut(unrelated).insert(Mesh3d::default());
        assert!(!world.resource::<HierarchyWatch>().scene(SceneWatch::Foreground).invalidated());
        // 即使替换发生在同一 change tick，生命周期事件也不能让旧网格继续冒充已验证结果。
        world.entity_mut(first_primitive).insert(Mesh3d::default());
        assert!(world.resource::<HierarchyWatch>().scene(SceneWatch::Foreground).invalidated());
        assert!(next.advance(&mut world, 1).is_err());
    }

    #[test]
    fn public_single_geometry_swap_does_not_invalidate_its_own_capture() {
        use crate::geometry_swap::GeometrySwap;
        use feathrise_editor_mesh_projection_model::GeometryTransfer;
        use bevy::camera::primitives::Aabb;

        let mut world = watched_world();
        acquire_primitive_watch(&mut world);
        let meshes = Assets::<Mesh>::default();
        let previous = meshes.reserve_handle();
        let next = meshes.reserve_handle();
        let group = world.spawn(Visibility::Hidden).id();
        let old_bounds = Aabb::from_min_max(Vec3::ZERO, Vec3::ONE);
        let new_bounds = Aabb::from_min_max(-Vec3::ONE, Vec3::ONE);
        let primitive = world.spawn((Mesh3d(previous), old_bounds, ChildOf(group))).id();
        world.resource_mut::<HierarchyWatch>().scene_mut(SceneWatch::Foreground).watch_primitive(primitive);
        let mut transition = GeometrySwap::new(group, 1);
        transition.record(&world, primitive, next.clone(), new_bounds).unwrap();

        assert!(with_owned_primitive_write(&mut world, SceneWatch::Foreground, primitive, |world|
            transition.apply(world, 1)).unwrap());
        transition.verify(&world, true).unwrap();
        assert!(!world.resource::<HierarchyWatch>().scene(SceneWatch::Foreground).invalidated());
        assert_eq!(world.get::<Mesh3d>(primitive).unwrap().0, next);
        assert_eq!(*world.get::<Aabb>(primitive).unwrap(), new_bounds);
    }

    #[test]
    fn adding_a_skin_after_capture_revokes_the_static_primitive_proof() {
        let mut world = watched_world();
        acquire_primitive_watch(&mut world);
        let root = world.spawn_empty().id();
        let node = world.spawn((EmbeddedNodeIndex(1), GlobalTransform::IDENTITY, ChildOf(root))).id();
        let primitive = world.spawn((EmbeddedPrimitive { index: 0, material: None, inverted: false },
            Mesh3d::default(), MeshMaterial3d::<StandardMaterial>::default(), ChildOf(node))).id();
        let mut scan = InstanceNodeScan::new(SceneWatch::Foreground, root, 1, 1);
        while scan.advance(&mut world, 4).unwrap().is_none() {}

        world.entity_mut(primitive).insert(SkinnedMesh::default());
        assert!(world.resource::<HierarchyWatch>().scene(SceneWatch::Foreground).invalidated());
        let retired = world.resource_mut::<HierarchyWatch>().scene_mut(SceneWatch::Foreground).retire();
        assert!(retired.watched().1.contains(&primitive));
        assert!(world.resource::<HierarchyWatch>().scene(SceneWatch::Foreground).watched().1.is_empty());
    }

    #[test]
    fn direct_primitive_uses_the_same_scan_and_keeps_the_original_index() {
        let mut world = watched_world();
        let root = world.spawn(GlobalTransform::IDENTITY).id();
        for _ in 0..150 { world.spawn(ChildOf(root)); }
        let primitive = world.spawn((ScenePlacementPrimitiveVisual, Mesh3d::default(),
            MeshMaterial3d::<StandardMaterial>::default(), ChildOf(root))).id();
        let mut scan = InstanceNodeScan::new_direct(SceneWatch::Foreground, root, 8, 3, 4);
        let mut steps = 0;
        let captured = loop {
            steps += 1;
            if let Some(value) = scan.advance(&mut world, 8).unwrap() { break value; }
        };
        assert!(steps > 20);
        assert_eq!((captured.entity, captured.source_primitive_count), (root, 4));
        assert_eq!(captured.direct_primitive(), Some((primitive, 3)));
        assert!(captured.matches(&world, 8));
        assert!(!captured.matches_pose(&world, 9));
        assert!(captured.primitives.get(&3).unwrap().matches(&world, root));
        world.increment_change_tick();
        world.entity_mut(primitive).remove::<ScenePlacementPrimitiveVisual>();
        assert!(!captured.primitives.get(&3).unwrap().matches(&world, root));
        world.entity_mut(primitive).insert(ScenePlacementPrimitiveVisual);
        assert!(!captured.primitives[&3].matches(&world, root), "同实体重新挂载标记不能复活旧凭据");
    }

    #[test]
    fn direct_mesh_captures_all_original_indices_and_checks_both_markers() {
        let mut world = watched_world();
        let root = world.spawn(GlobalTransform::IDENTITY).id();
        let materials = SceneMeshMaterials::from(vec![None, Some(3), None]);
        let mut visuals = Vec::new();
        for (index, material) in [None, Some(3), None].into_iter().enumerate() {
            visuals.push(world.spawn((ScenePlacementPrimitiveVisual,
                EmbeddedPrimitive { index, material, inverted: false },
                Mesh3d::default(), MeshMaterial3d::<StandardMaterial>::default(), ChildOf(root))).id());
        }
        let mut scan = InstanceNodeScan::new_direct_mesh(SceneWatch::Foreground, root, 4, 3, materials);
        let mut steps = 0;
        let captured = loop {
            steps += 1;
            if let Some(value) = scan.advance(&mut world, 2).unwrap() { break value; }
        };
        assert!(steps > 1);
        assert_eq!((captured.root, captured.entity, captured.source_primitive_count), (root, root, 3));
        assert!(captured.matches(&world, 4));
        for (index, entity) in visuals.into_iter().enumerate() {
            assert_eq!(captured.primitives[&index].entity, entity);
            assert!(captured.primitives[&index].matches(&world, root));
        }
        let entity = captured.primitives[&1].entity;
        world.entity_mut(entity).remove::<ScenePlacementPrimitiveVisual>();
        assert!(!captured.primitives[&1].matches(&world, root));
    }

    #[test]
    fn direct_mesh_reuses_published_group_and_rejects_reparenting() {
        let mut world = watched_world();
        let root = world.spawn(GlobalTransform::IDENTITY).id();
        let group = world.spawn((feathrise_editor_mesh_projection_model::NodeSurfaceGroup { node: root },
            ChildOf(root), Visibility::Inherited, Transform::IDENTITY)).id();
        for index in 0..2 {
            world.spawn((ScenePlacementPrimitiveVisual, EmbeddedPrimitive { index, material: None, inverted: false },
                Mesh3d::default(), MeshMaterial3d::<StandardMaterial>::default(), ChildOf(group)));
        }
        let scan = || InstanceNodeScan::new_direct_mesh(SceneWatch::Foreground, root, 4, 2,
            SceneMeshMaterials::from(vec![None, None]));
        assert!(scan().advance(&mut world, 32).is_err(), "未发布的组不能认领");
        world.entity_mut(root).insert(PublishedMeshGroup(group));
        let captured = scan().advance(&mut world, 32).unwrap().unwrap();
        let mut surfaces = NodeSurfaces::begin(&mut world, root).unwrap();
        assert_eq!(surfaces.group, group);
        assert!(surfaces.wrap_step(&mut world).unwrap());
        assert_eq!(surfaces.originals.len(), 2);
        assert!(captured.primitives.values().all(|p| p.matches_wrapped(&world, &surfaces)));
        assert!(surfaces.unwrap_step(&mut world));
        assert_eq!(world.get::<Children>(group).unwrap().len(), 2);
        let foreign = world.spawn_empty().id();
        world.entity_mut(group).insert(ChildOf(foreign));
        assert!(!captured.primitives[&0].matches(&world, root));
        assert!(NodeSurfaces::begin(&mut world, root).is_none());
    }

    #[test]
    fn direct_mesh_rejects_wrong_material_or_incomplete_source_marker() {
        for missing in [false, true] {
            let mut world = watched_world();
            let root = world.spawn(GlobalTransform::IDENTITY).id();
            let mut visual = world.spawn((ScenePlacementPrimitiveVisual,
                EmbeddedPrimitive { index: 0, material: Some(7), inverted: false },
                Mesh3d::default(), MeshMaterial3d::<StandardMaterial>::default(), ChildOf(root)));
            if missing { visual.remove::<EmbeddedPrimitive>(); }
            let mut scan = InstanceNodeScan::new_direct_mesh(SceneWatch::Foreground, root, 4, 1, SceneMeshMaterials::from(vec![Some(2)]));
            assert!(scan.advance(&mut world, 20).is_err());
        }
    }

    #[test]
    fn direct_scan_rejects_duplicate_visuals_and_out_of_range_indices() {
        let mut world = watched_world();
        let root = world.spawn(GlobalTransform::IDENTITY).id();
        for _ in 0..2 {
            world.spawn((ScenePlacementPrimitiveVisual, Mesh3d::default(),
                MeshMaterial3d::<StandardMaterial>::default(), ChildOf(root)));
        }
        let mut duplicate = InstanceNodeScan::new_direct(SceneWatch::Foreground, root, 1, 0, 1);
        assert!(duplicate.advance(&mut world, 100).is_err());
        let other = world.spawn(GlobalTransform::IDENTITY).id();
        let mut invalid = InstanceNodeScan::new_direct(SceneWatch::Foreground, other, 1, 2, 2);
        assert!(invalid.advance(&mut world, 100).is_err());
    }
}
