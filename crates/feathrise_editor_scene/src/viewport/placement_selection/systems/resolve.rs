//! 当前Scene0网格活动根、World票据和primitive身份的固定预算解析。

use bevy::gltf::GltfMeshName; // 稳定网格身份必须匹配Blender Mesh datablock名。
use bevy::prelude::*; // Children、Name、Entity、Query与Resource。
use feathrise_editor_animation_model::types::{EmbeddedNodeIndex, EmbeddedPrimitive};
use bevy::world_serialization::{WorldAssetRoot, WorldInstance, WorldInstanceSpawner}; // 当前完整World票据和Ready门。
use feathrise_scene::ScenePlacementInstance; // 当前活动摆放根的稳定场景与记录身份。

use super::super::{
    LOOKUP_OPERATIONS_PER_FRAME,
    MAX_SELECTED_PRIMITIVES, PendingPlacementCandidatePath, PlacementHierarchyFrame,
    PlacementMeshLookup, PlacementMeshResolution, SelectedPlacementMeshIdentity,
    SelectedPlacementViewportState, selected_placement_mesh_info,
    primitive_source_node,
}; // 解析游标、稳定身份和选择快照由功能域根统一定义。
use crate::ui::asset_preview::surface_projection::{NodeSurfaceCandidate, NodeSurfaceGroup};
use crate::authoring::EditorAuthoringSession; // 当前草稿和未保存精确摆放预览根。
use crate::resources::SceneEditorState; // 关闭F12时撤销解析与定位请求。
use crate::types::EditorTool; // 只在选择模式应用候选悬停。
use crate::ui::gltf_browser::EditorGltfBrowserState; // 读取右栏公开稳定网格选择。
use crate::ui::placement_instances::PlacementInstanceIndex;
use crate::viewport::content_selection::LayerCandidateState; // 高亮解析消费统一候选的只读身份。 // 正式根按场景和稳定ID O(1)定位小集合。

/// 优先采用当前作者会话的未保存精确预览；否则只接受唯一活动正式根。
pub(crate) fn resolve_active_root(
    scene_id: &feathrise_scene_content::SceneId,
    placement_id: &str,
    session: &EditorAuthoringSession,
    root_index: &PlacementInstanceIndex,
    roots: &Query<(Entity, &ScenePlacementInstance)>,
) -> Result<Option<(Entity, bool)>, String> {
    if let Some(entity) = session
        .placement_previews
        .get(placement_id)
        .copied()
        && roots.get(entity).is_ok_and(|(_, instance)| {
            instance.scene_id() == scene_id
                && instance.id() == placement_id
                && instance.is_active()
        })
    {
        return Ok(Some((entity, true))); // 未保存作者预览与当前草稿一一对应，优先于旧正式版本。
    }

    let mut found = None; // 同图同ID正常情况下只存在一个活动正式根。
    let mut ambiguous = false; // 多个活动根时绝不猜测高亮哪一个空间实例。
    root_index.for_each_active_root(
        scene_id,
        placement_id,
        roots,
        |entity| {
            if found.replace(entity).is_some() {
                ambiguous = true; // 索引小集合内第二个活动根即构成运行时身份歧义。
            }
        },
    );
    if ambiguous {
        Err(format!(
            "摆放{}同时存在多个活动实例根",
            placement_id
        )) // 失败关闭，不发布任何一棵树的部分高亮。
    } else {
        Ok(found.map(|entity| (entity, false))) // 无作者预览时允许当前完整正式根提供空间参照。
    }
}

/// 只有身份或阶段真实变化时撤销旧解析，稳定失败/等待帧不反复清空缓存。
fn reset_if_changed(
    state: &mut SelectedPlacementViewportState,
    identity: Option<SelectedPlacementMeshIdentity>,
    resolution: PlacementMeshResolution,
) {
    if state.resolved_identity != identity || state.resolution != resolution {
        state.reset_resolution(identity, resolution); // 同身份重置会保留尚未完成的双击定位请求。
    }
}

type SourcePrimitives<'w, 's> = Query<'w, 's, (Option<&'static GltfMeshName>, &'static ChildOf, Has<EmbeddedPrimitive>), With<Mesh3d>>;
type SourceNodes<'w, 's> = Query<'w, 's, (&'static Name, &'static ChildOf, Option<&'static EmbeddedNodeIndex>)>;

/// 树行和射线共享这一判断。无名图元还须属于当前 GLB 的真实源节点，拒绝辅助可视实体。
fn matches_primitive(
    identity: &SelectedPlacementMeshIdentity, (name, parent, embedded): (Option<&GltfMeshName>, &ChildOf, bool),
    nodes: &SourceNodes, groups: &Query<(&NodeSurfaceGroup, Option<&ChildOf>)>,
) -> bool {
    if identity.whole_instance { return true; }
    if name.map_or("", |name| name.0.as_str()) != identity.mesh_name { return false; }
    identity.unnamed_mesh.is_none_or(|(index, _)| embedded && primitive_source_node(parent.parent(), groups)
        .and_then(|node| nodes.get(node).ok()?.2).is_some_and(|source| source.0 == index))
}

impl PlacementMeshLookup {
    /// 高亮缓存有预算，网格编辑没有图元数门槛。超预算后继续分帧核实完整实例和节点唯一性。
    fn record_match(&mut self, entity: Entity) {
        if self.matches.len() < MAX_SELECTED_PRIMITIVES {
            self.matches.push(entity);
        } else {
            self.presentation_overflow = true;
        }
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
                    lookup.record_match(pending.entity);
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
            let Some(index) = pending.remaining.checked_sub(1) else { continue };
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
            lookup.record_match(entity);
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

/// 选择或World票据换代后按固定预算解析全部精确primitive，稳定帧只做有限缓存核验。
#[allow(clippy::too_many_arguments)]
pub(crate) fn resolve_selected_placement_mesh(
    editor: Res<SceneEditorState>,
    browser: Res<EditorGltfBrowserState>,
    candidates: Res<LayerCandidateState>, // 只读悬停身份，不修改场景树正式选择。
    session: Res<EditorAuthoringSession>,
    root_index: Res<PlacementInstanceIndex>,
    instance_spawner: Res<WorldInstanceSpawner>,
    mut state: ResMut<SelectedPlacementViewportState>,
    pending: Query<(), With<crate::authoring::DirectMeshPreviewPending>>,
    roots: Query<(Entity, &ScenePlacementInstance)>,
    world_instances: Query<&WorldInstance>,
    children: Query<&Children>,
    world_roots: Query<(), With<WorldAssetRoot>>,
    primitives: SourcePrimitives,
    nodes: SourceNodes,
    groups: Query<(&NodeSurfaceGroup, Option<&ChildOf>)>,
    surface_candidates: Query<(&NodeSurfaceCandidate, Option<&ChildOf>)>,
) {
    state.previewing =
        editor.open && editor.tool == EditorTool::Inspect && candidates.hover.is_some() && !state.explicit_focus_pending(); // 只有显式取景优先于临时悬停。
    let Some(info) = selected_placement_mesh_info(&editor, &browser, &session, &candidates, state.explicit_focus_pending()) else {
        if !state.previewing {
            // 跨类别悬停只是隐藏旧覆盖，并未结束正式选择。
            state.clear_click_sequence(); // 关闭F12、换草稿或清空选择后双击必须重新开始。
        }
        reset_if_changed(&mut state, None, PlacementMeshResolution::WaitingForRoot);
        return;
    };
    if !info.valid {
        reset_if_changed(
            &mut state,
            Some(info.identity),
            PlacementMeshResolution::Invalid,
        ); // 无效选择只显示诊断，不伪造世界目标。
        return;
    }
    if state.resolved_identity.as_ref() != Some(&info.identity) {
        state.reset_resolution(
            Some(info.identity.clone()),
            PlacementMeshResolution::WaitingForRoot,
        ); // 新稳定身份完整撤销旧根、票据、primitive与范围信用。
    }

    let (root, author_preview) =
        match resolve_active_root(&info.identity.scene_id, &info.identity.placement_id, &session, &root_index, &roots) {
            Ok(Some(root)) => root,
            Ok(None) => {
                reset_if_changed(
                    &mut state,
                    Some(info.identity),
                    PlacementMeshResolution::WaitingForRoot,
                ); // 当前活动实例尚未生成，双击请求继续等待。
                return;
            }
            Err(detail) => {
                reset_if_changed(
                    &mut state,
                    Some(info.identity),
                    PlacementMeshResolution::Failed(detail),
                ); // 重复活动根失败关闭，绝不任选空间实例。
                return;
            }
        };
    // 直接网格先建根、再异步加载草稿。子图元完整发布前不能把空层级缓存成缺失。
    if pending.contains(root) {
        reset_if_changed(
            &mut state,
            Some(info.identity),
            PlacementMeshResolution::WaitingForWorld,
        );
        return;
    }
    // 完整 GLB 仍需等待 World 票据就绪。
    let instance_id = world_instances.get(root).ok().map(|instance| **instance);
    let scene_instance = roots.get(root).is_ok_and(|(_, instance)| instance.asset_target().is_scene0());
    if scene_instance && instance_id.is_none_or(|id| !instance_spawner.instance_is_ready(id)) {
        reset_if_changed(
            &mut state,
            Some(info.identity),
            PlacementMeshResolution::WaitingForWorld,
        );
        state.root_entity = Some(root); // 未Ready不遍历未完成层级。
        state.instance_id = instance_id; // 票据变化立即淘汰旧缓存。
        return;
    }
    let generation_changed = state.root_entity != Some(root)
        || state.instance_id != instance_id
        || state.source_is_author_preview != author_preview;
    if generation_changed {
        state.reset_resolution(
            Some(info.identity.clone()),
            PlacementMeshResolution::Resolving,
        );
        state.root_entity = Some(root);
        state.instance_id = instance_id;
        state.source_is_author_preview = author_preview;
        state.lookup = Some(PlacementMeshLookup::new(
            info.identity.clone(),
            root,
            instance_id,
            author_preview,
        )); // 新一代从根开始按预算构造私有完整结果。
    }

    if let Some(cached) = state.resolved_primitives() {
        // 超出轮廓预算的节点同样复查首个图元。原根下更换图元时通过已有分帧查找重新认领。
        // 实体仍在但已移到另一节点时也要重查。整份 Scene0 可以包含多个源节点。
        let expected = state.exact_object_node.or((!scene_instance).then_some(root));
        let cached_valid = !cached.is_empty() && cached.iter().all(|&entity| {
            primitives.get(entity).is_ok_and(|primitive @ (_, parent, _)| {
                expected.is_none_or(|node| primitive_source_node(parent.parent(), &groups) == Some(node))
                    && matches_primitive(&info.identity, primitive, &nodes, &groups)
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
            info.identity.clone(),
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
            info.identity.clone(),
            root,
            instance_id,
            author_preview,
        )); // 防御Commands边界或资源恢复导致的缺失游标。
    }

    let Some(mut lookup) = state.lookup.take() else {
        return; // 上方已经保证存在，仅作防御性失败关闭。
    };
    if lookup.identity != info.identity
        || lookup.root != root
        || lookup.instance_id != instance_id
        || lookup.author_preview != author_preview
    {
        state.reset_resolution(
            Some(info.identity),
            PlacementMeshResolution::WaitingForWorld,
        ); // 私有游标身份与当前完成票据不一致时拒收迟到结果。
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
            adopt_lookup(&mut state, lookup); // 唯一节点和完整视觉覆盖均只在扫描完成后发布。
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
mod tests {
    use bevy::ecs::system::SystemState; // 真实只读查询状态验证运行时层级身份。
    use bevy::world_serialization::WorldAsset; // 取得合法不可伪造InstanceId用于解析游标。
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
        let surface_group = world.spawn((NodeSurfaceGroup { node: target_object }, ChildOf(target_object))).id();
        let temporary = world.spawn((NodeSurfaceCandidate { node: target_object }, ChildOf(target_object))).id();
        world.spawn((Mesh3d::default(), GltfMeshName("leaf_mesh".to_owned()), ChildOf(temporary)));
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
            let node = world.spawn((Name::new("FixtureSurface"), EmbeddedNodeIndex(index), ChildOf(scene))).id();
            world.spawn((Mesh3d::default(), ChildOf(node))); // 同节点下的辅助网格不属于源文件。
            world.spawn((Mesh3d::default(), ChildOf(node),
                EmbeddedPrimitive { index: 0, material: None, inverted: false })).id()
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
        let mut lookup = PlacementMeshLookup::new(identity, root, Some(instance_id), false);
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
            advance_lookup(lookup, &children, &world_roots, &primitives, &nodes, &groups, &surface_candidates).unwrap()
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
        let mut lookup = PlacementMeshLookup::new(identity, root, Some(instance_id), false);
        assert!((0..4).any(|_| advance(&mut lookup)));
        assert_eq!(lookup.matches, [anonymous[0]]); // 同路径同空名，只高亮当前节点下的真实原图元。
        let scene = lookup.identity.scene_id.clone();
        let mut selection = crate::ui::gltf_browser::EditorGltfMeshSelection {
            placement_id: lookup.identity.placement_id.clone(), node_path: lookup.identity.node_path.clone(),
            mesh_name: String::new(), node_index: Some(5), mesh_index: Some(0),
            valid: false, empty_source_folder: false,
        };
        let mut state = SelectedPlacementViewportState {
            resolved_identity: Some(lookup.identity.clone()), root_entity: Some(root), ..default()
        };
        adopt_lookup(&mut state, lookup);
        assert_eq!(state.exact_primitive(&scene, &selection), Some(anonymous[0]));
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
            placement_id: "tree".to_owned(),                      // 整实例目标。
            node_path: Vec::new(),                                // 不伪造对象路径。
            mesh_name: String::new(),                             // 不按命中网格限制。
            whole_instance: true,                                 // 整实例语义。
            unnamed_mesh: None,
        };
        let mut lookup = PlacementMeshLookup::new(identity, root, None, false); // 无World票据也能有界解析。
        let mut query_state: SystemState<(
            Query<&Children>,
            Query<(), With<WorldAssetRoot>>,
            SourcePrimitives,
            SourceNodes,
            Query<(&NodeSurfaceGroup, Option<&ChildOf>)>,
            Query<(&NodeSurfaceCandidate, Option<&ChildOf>)>,
        )> = SystemState::new(&mut world); // 与生产查询一致。
        let (children, roots, primitives, nodes, groups, surface_candidates) = query_state.get(&world).unwrap(); // 只读World。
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
        let root = world.spawn(WorldAssetRoot(Handle::<WorldAsset>::default())).id();
        let scene = world.spawn((Name::new("Scene"), ChildOf(root))).id();
        let object = world.spawn((Name::new("Object"), ChildOf(scene))).id();
        let expected: Vec<_> = (0..129).map(|_| world.spawn((
            Mesh3d::default(), GltfMeshName("mesh".into()), ChildOf(object),
        )).id()).collect();
        let identity = SelectedPlacementMeshIdentity {
            scene_id: SceneId::parse("MAP-many-primitives").unwrap(),
            placement_id: "model".into(), node_path: vec!["Object".into()],
            mesh_name: "mesh".into(), whole_instance: false,
            unnamed_mesh: None,
        };
        let mut lookup = PlacementMeshLookup::new(identity.clone(), root, None, false);
        let selection = crate::ui::gltf_browser::EditorGltfMeshSelection {
            placement_id: identity.placement_id.clone(), node_path: identity.node_path.clone(),
            mesh_name: identity.mesh_name.clone(), mesh_index: Some(0), node_index: Some(1),
            valid: true, empty_source_folder: false,
        };
        let mut state = SelectedPlacementViewportState {
            resolved_identity: Some(identity.clone()), root_entity: Some(root),
            resolution: PlacementMeshResolution::Resolving, ..default()
        };
        let mut queries: SystemState<(
            Query<&Children>, Query<(), With<WorldAssetRoot>>,
            SourcePrimitives, SourceNodes,
            Query<(&NodeSurfaceGroup, Option<&ChildOf>)>,
            Query<(&NodeSurfaceCandidate, Option<&ChildOf>)>,
        )> = SystemState::new(&mut world);
        let (children, roots, primitives, nodes, groups, surface_candidates) = queries.get(&world).unwrap();
        let mut complete = false;
        assert!(state.exact_node(&identity.scene_id, &selection).is_none()); // 私有游标不得提前泄露节点票据。
        for _ in 0..16 {
            if advance_lookup(&mut lookup, &children, &roots, &primitives, &nodes, &groups, &surface_candidates).unwrap() {
                complete = true;
                break;
            }
        }
        assert!(complete);
        assert_eq!(lookup.matches, expected[..MAX_SELECTED_PRIMITIVES]);
        assert!(lookup.presentation_overflow);
        assert_eq!(lookup.matched_object_node, Some(object));
        adopt_lookup(&mut state, lookup);
        assert!(matches!(state.resolution, PlacementMeshResolution::ReadyWithoutOutline(_)));
        assert!(state.source_entities.is_empty()); // 不完整的高亮列表不得对外发布。
        assert_eq!(state.exact_node(&identity.scene_id, &selection), Some(object));
        assert_eq!(state.exact_primitive(&identity.scene_id, &selection), Some(expected[0]));
        assert_eq!(state.exact_root(&identity.scene_id, &selection), Some(root));
        let mut other_selection = selection.clone();
        other_selection.node_path.push("different".into());
        assert!(state.exact_node(&identity.scene_id, &other_selection).is_none());
        state.reset_resolution(Some(identity.clone()), PlacementMeshResolution::WaitingForWorld);
        assert!(state.exact_node(&identity.scene_id, &selection).is_none()); // World换代立即撤销旧票据。
    }

    #[test]
    fn direct_mesh_entry_keeps_a_witness_after_the_highlight_budget_is_exhausted() {
        let mut world = World::new();
        let root = world.spawn_empty().id();
        let meshes: Vec<_> = (0..129).map(|_| world.spawn((Mesh3d::default(), ChildOf(root))).id()).collect();
        let scene = SceneId::parse("MAP-many-primitives").unwrap();
        let identity = SelectedPlacementMeshIdentity {
            scene_id: scene.clone(), placement_id: "direct".into(), node_path: vec![],
            mesh_name: String::new(), whole_instance: true, unnamed_mesh: None,
        };
        let mut lookup = PlacementMeshLookup::new(identity.clone(), root, None, false);
        let mut queries: SystemState<(
            Query<&Children>, Query<(), With<WorldAssetRoot>>, SourcePrimitives, SourceNodes,
            Query<(&NodeSurfaceGroup, Option<&ChildOf>)>, Query<(&NodeSurfaceCandidate, Option<&ChildOf>)>,
        )> = SystemState::new(&mut world);
        let (children, roots, primitives, nodes, groups, candidates) = queries.get(&world).unwrap();
        let mut state = SelectedPlacementViewportState {
            resolved_identity: Some(identity), root_entity: Some(root),
            resolution: PlacementMeshResolution::Resolving, ..default()
        };
        assert!(!advance_lookup(&mut lookup, &children, &roots, &primitives, &nodes, &groups, &candidates).unwrap());
        assert!(state.direct_mesh_witness(&scene, "direct").is_none());
        assert!(advance_lookup(&mut lookup, &children, &roots, &primitives, &nodes, &groups, &candidates).unwrap());
        adopt_lookup(&mut state, lookup);
        assert!(state.source_entities.is_empty(), "不得发布不完整的高亮列表");
        assert_eq!(state.direct_mesh_witness(&scene, "direct"), Some((root, meshes[0])));
        assert!(state.exact_direct_primitive(&scene, "direct").is_none());
        assert!(state.mesh_entry_error(&scene, "direct", None).is_none());
        state.reset_resolution(state.resolved_identity.clone(), PlacementMeshResolution::Failed("根冲突".into()));
        assert_eq!(state.mesh_entry_error(&scene, "direct", None), Some("根冲突"));
        assert_eq!(state.mesh_entry_error(&scene, "other", None), None);
    }

    #[test]
    fn excessive_primitives_still_scan_for_ambiguous_node_paths() {
        let mut world = World::new();
        let root = world.spawn(WorldAssetRoot(Handle::<WorldAsset>::default())).id();
        let scene = world.spawn((Name::new("Scene"), ChildOf(root))).id();
        let object = world.spawn((Name::new("Object"), ChildOf(scene))).id();
        for _ in 0..129 {
            world.spawn((Mesh3d::default(), GltfMeshName("mesh".into()), ChildOf(object)));
        }
        let duplicate = world.spawn((Name::new("Object"), ChildOf(scene))).id();
        world.spawn((Mesh3d::default(), GltfMeshName("mesh".into()), ChildOf(duplicate)));
        let identity = SelectedPlacementMeshIdentity {
            scene_id: SceneId::parse("MAP-ambiguous-primitives").unwrap(),
            placement_id: "model".into(), node_path: vec!["Object".into()],
            mesh_name: "mesh".into(), whole_instance: false,
            unnamed_mesh: None,
        };
        let mut lookup = PlacementMeshLookup::new(identity, root, None, false);
        let mut queries: SystemState<(
            Query<&Children>, Query<(), With<WorldAssetRoot>>,
            SourcePrimitives, SourceNodes,
            Query<(&NodeSurfaceGroup, Option<&ChildOf>)>,
            Query<(&NodeSurfaceCandidate, Option<&ChildOf>)>,
        )> = SystemState::new(&mut world);
        let (children, roots, primitives, nodes, groups, surface_candidates) = queries.get(&world).unwrap();
        let mut failure = None;
        for _ in 0..16 {
            match advance_lookup(&mut lookup, &children, &roots, &primitives, &nodes, &groups, &surface_candidates) {
                Ok(false) => {},
                Ok(true) => panic!("同路径不同节点不能发布精确票据"),
                Err(error) => { failure = Some(error); break; },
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
        let broken = world.spawn((NodeSurfaceGroup { node }, ChildOf(wrong))).id();
        let mut queries: SystemState<Query<(&NodeSurfaceGroup, Option<&ChildOf>)>> = SystemState::new(&mut world);
        let groups = queries.get(&world).unwrap();
        assert_eq!(primitive_source_node(node, &groups), Some(node));
        assert_eq!(primitive_source_node(good, &groups), Some(node));
        assert!(primitive_source_node(broken, &groups).is_none());
    }
}
