//! 活动 World 实例的固定预算解析。层级遍历完成时才一次发布选中图元和唯一源节点。
use bevy::{gltf::GltfMeshName, prelude::*, world_serialization::WorldAssetRoot};
use feathrise_editor_animation_model::surface::{NodeSurfaceCandidate, NodeSurfaceGroup};
use feathrise_editor_scene_model::placement::selection::*;

pub const LOOKUP: PlacementLookup = PlacementLookup(resolve);

/// 树行和射线共享这一判断。无名图元还须属于当前 GLB 的真实源节点，拒绝辅助可视实体。
fn matches_primitive(
    identity: &SelectedPlacementMeshIdentity,
    (name, parent, embedded): (Option<&GltfMeshName>, &ChildOf, bool),
    nodes: &SourceNodes,
    groups: &Query<(&NodeSurfaceGroup, Option<&ChildOf>)>,
) -> bool {
    if identity.whole_instance {
        return true;
    }
    if name.map_or("", |name| name.0.as_str()) != identity.mesh_name {
        return false;
    }
    identity.unnamed_mesh.is_none_or(|(index, _)| {
        embedded
            && primitive_source_node(parent.parent(), groups)
                .and_then(|node| nodes.get(node).ok()?.2)
                .is_some_and(|source| source.0 == index)
    })
}

/// 高亮缓存有预算，网格编辑没有图元数门槛。超预算后继续分帧核实完整实例和节点唯一性。
fn record_match(lookup: &mut PlacementMeshLookup, entity: Entity) {
    if lookup.matches.len() < MAX_SELECTED_PRIMITIVES {
        lookup.matches.push(entity);
    } else {
        lookup.presentation_overflow = true;
    }
}

/// 每帧共享固定层级操作预算推进当前World实例的DFS或候选父链路径。
fn advance_lookup(
    lookup: &mut PlacementMeshLookup,
    children: &Query<&Children>,
    world_roots: &Query<(), With<WorldAssetRoot>>,
    primitives: &SourcePrimitives,
    nodes: &SourceNodes,
    groups: &Query<(&NodeSurfaceGroup, Option<&ChildOf>)>,
    surface_candidates: &Query<(&NodeSurfaceCandidate, Option<&ChildOf>)>,
) -> Result<bool, String> {
    let mut budget = LOOKUP_OPERATIONS_PER_FRAME; // 完整场景规模只影响完成帧数，不影响单帧上限。
    while budget > 0 {
        budget -= 1; // 路径一段、DFS一个子节点或一个完成帧弹出都计一次操作。
        if let Some(mut pending) = lookup.pending_path.take() {
            if pending.current == lookup.root {
                if pending.remaining == 0 {
                    if lookup
                        .matched_object_node
                        .is_some_and(|entity| entity != pending.object_node)
                    {
                        return Err(format!(
                            "节点路径{}在当前实例中对应多个对象",
                            lookup.identity.node_path.join("/")
                        )); // 重名对象路径歧义时不能任选一项。
                    }
                    lookup.matched_object_node = Some(pending.object_node); // 同对象的多材质primitive共同高亮。
                    record_match(lookup, pending.entity);
                }
                continue; // 同名但路径不同的候选按稳定身份忽略。
            }
            let (name, parent, _) = nodes
                .get(pending.current)
                .map_err(|_| format!("网格对象节点{:?}缺少Name或ChildOf", pending.current))?;
            let parent_entity = parent.parent();
            if parent_entity == lookup.root {
                pending.current = lookup.root; // WorldAsset顶层Scene根不进入Blender作者路径。
                lookup.pending_path = Some(pending);
                continue;
            }
            // 直接对照选中路径，无需为每个同名图元复制父链，也不限制作者层级深度。
            let Some(index) = pending.remaining.checked_sub(1) else {
                continue;
            };
            if name.as_str() != lookup.identity.node_path[index] {
                continue;
            }
            pending.remaining = index;
            pending.current = parent_entity;
            lookup.pending_path = Some(pending); // 下一预算操作继续向World根恢复路径。
            continue;
        }

        let Some(frame) = lookup.frames.last_mut() else {
            return Ok(true); // 只有完整DFS结束后调用方才原子发布全部命中项。
        };
        let Ok(items) = children.get(frame.parent) else {
            lookup.frames.pop(); // 叶节点完成也计本次层级操作。
            continue;
        };
        let Some(entity) = items.get(frame.next_child).copied() else {
            lookup.frames.pop(); // 当前父节点全部子项已完成。
            continue;
        };
        frame.next_child = frame.next_child.saturating_add(1); // 后续帧不重复读取当前子项。
        if world_roots.contains(entity) {
            continue; // 嵌套World拥有独立身份边界，不能穿透或冒充当前placement内容。
        }
        if let Ok((candidate, parent)) = surface_candidates.get(entity) {
            if parent.is_none_or(|parent| parent.parent() != candidate.node) {
                return Err("候选表面组的源节点或父级已变化".into());
            }
            continue; // 双缓冲临时组不是源实例，整组跳过而非重复认领其图元。
        }
        if !lookup.visited.insert(entity) {
            continue; // 同一实体只访问一次，合法后代数由实际层级决定。
        }
        lookup.frames.push(PlacementHierarchyFrame {
            parent: entity, // 下一操作才读取其Children，保持固定预算。
            next_child: 0,
        });
        let Ok(primitive @ (_, parent, _)) = primitives.get(entity) else {
            continue; // 非primitive节点只参与层级DFS。
        };
        if lookup.identity.whole_instance {
            record_match(lookup, entity);
            continue; // 整实例无需恢复对象路径。
        }
        if !matches_primitive(&lookup.identity, primitive, nodes, groups) {
            continue; // Mesh名快筛失败时不构造父链路径。
        }
        let object_node = primitive_source_node(parent.parent(), groups)
            .ok_or("原始图元表面组的源节点或父级已变化")?;
        lookup.pending_path = Some(PendingPlacementCandidatePath {
            entity,               // 完整路径匹配后才进入私有命中桶。
            object_node,          // 同一对象的多材质primitive允许共同采用。
            current: object_node, // 下一预算操作读取第一段对象路径。
            remaining: lookup.identity.node_path.len(),
        });
    }
    Ok(false) // 本帧预算耗尽，保留轻量游标供下一帧继续。
}

/// 完整扫描后分别发布精确节点身份和受预算约束的旧版视觉覆盖。
fn adopt_lookup(state: &mut SelectedPlacementViewportState, lookup: PlacementMeshLookup) {
    state.exact_object_node = lookup.matched_object_node;
    state.lookup = None;
    state.frame = None;
    if lookup.presentation_overflow {
        state.source_entities.clear(); // 不把截断的图元列表冒充完整视觉覆盖。
        state.resolution = PlacementMeshResolution::ReadyWithoutOutline(lookup.matches[0]);
    } else {
        state.source_entities = lookup.matches;
        state.resolution = PlacementMeshResolution::Ready;
    }
}

/// 单帧读取同一份只读层级；实例失效或原根原地换源时立即撤回旧的几何凭据。
fn resolve(
    state: &mut SelectedPlacementViewportState,
    target: LookupTarget,
    sources: LookupSources,
) {
    let LookupTarget {
        identity,
        root,
        author_preview,
        scene_instance,
    } = target;
    let LookupSources {
        instance_spawner,
        world_instances,
        children,
        world_roots,
        primitives,
        nodes,
        groups,
        surface_candidates,
    } = sources;
    // 完整 GLB 仍需等待 World 票据就绪。
    let instance_id = world_instances.get(root).ok().map(|instance| **instance);
    if scene_instance && instance_id.is_none_or(|id| !instance_spawner.instance_is_ready(id)) {
        state.reset_if_changed(Some(identity), PlacementMeshResolution::WaitingForWorld);
        state.root_entity = Some(root); // 未Ready不遍历未完成层级。
        state.instance_id = instance_id; // 票据变化立即淘汰旧缓存。
        return;
    }
    let generation_changed = state.root_entity != Some(root)
        || state.instance_id != instance_id
        || state.source_is_author_preview != author_preview;
    if generation_changed {
        state.reset_resolution(Some(identity.clone()), PlacementMeshResolution::Resolving);
        state.root_entity = Some(root);
        state.instance_id = instance_id;
        state.source_is_author_preview = author_preview;
        state.lookup = Some(PlacementMeshLookup::new(
            identity.clone(),
            root,
            instance_id,
            author_preview,
        )); // 新一代从根开始按预算构造私有完整结果。
    }

    if let Some(cached) = state.resolved_primitives() {
        // 超出轮廓预算的节点同样复查首个图元。原根下更换图元时通过已有分帧查找重新认领。
        // 实体仍在但已移到另一节点时也要重查。整份 Scene0 可以包含多个源节点。
        let expected = state
            .exact_object_node
            .or((!scene_instance).then_some(root));
        let cached_valid = !cached.is_empty()
            && cached.iter().all(|&entity| {
                primitives
                    .get(entity)
                    .is_ok_and(|primitive @ (_, parent, _)| {
                        expected.is_none_or(|node| {
                            primitive_source_node(parent.parent(), &groups) == Some(node)
                        }) && matches_primitive(&identity, primitive, &nodes, &groups)
                    })
            });
        if cached_valid {
            return;
        }
        state.source_entities.clear(); // 当前票据内异常失效也必须撤销旧覆盖信用。
        state.exact_object_node = None;
        state.frame = None;
        state.resolution = PlacementMeshResolution::Resolving;
        state.lookup = Some(PlacementMeshLookup::new(
            identity.clone(),
            root,
            instance_id,
            author_preview,
        ));
    }
    if matches!(
        state.resolution,
        PlacementMeshResolution::Missing
            | PlacementMeshResolution::Invalid
            | PlacementMeshResolution::Failed(_)
    ) {
        return; // 同一完整World票据的终局结论稳定保留到身份或实例换代。
    }
    if state.lookup.is_none() {
        state.resolution = PlacementMeshResolution::Resolving;
        state.lookup = Some(PlacementMeshLookup::new(
            identity.clone(),
            root,
            instance_id,
            author_preview,
        )); // 防御Commands边界或资源恢复导致的缺失游标。
    }

    let Some(mut lookup) = state.lookup.take() else {
        return; // 上方已经保证存在，仅作防御性失败关闭。
    };
    if lookup.identity != identity
        || lookup.root != root
        || lookup.instance_id != instance_id
        || lookup.author_preview != author_preview
    {
        state.reset_resolution(Some(identity), PlacementMeshResolution::WaitingForWorld); // 私有游标身份与当前完成票据不一致时拒收迟到结果。
        return;
    }
    match advance_lookup(
        &mut lookup,
        &children,
        &world_roots,
        &primitives,
        &nodes,
        &groups,
        &surface_candidates,
    ) {
        Ok(false) => {
            state.lookup = Some(lookup); // 预算耗尽，下一帧从精确游标继续。
            state.resolution = PlacementMeshResolution::Resolving;
        }
        Ok(true) if lookup.matches.is_empty() => {
            state.lookup = None; // 完整实例确实没有该稳定网格身份。
            state.source_entities.clear();
            state.frame = None;
            state.resolution = PlacementMeshResolution::Missing;
        }
        Ok(true) => {
            adopt_lookup(state, lookup); // 唯一节点和完整视觉覆盖均只在扫描完成后发布。
        }
        Err(detail) => {
            state.lookup = None; // 错误游标及其半成品命中全部丢弃。
            state.source_entities.clear();
            state.frame = None;
            state.resolution = PlacementMeshResolution::Failed(detail);
        }
    }
}

#[cfg(test)]
mod tests;
