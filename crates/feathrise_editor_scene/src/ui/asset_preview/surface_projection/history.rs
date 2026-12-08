//! 节点几何历史分帧准备图元组，保留原节点、材质、动画和骨架实体。

use super::*;
use super::candidate_asset::{self, MeshCandidateAsset, PreparedMeshAsset};
use super::instance_transition::InstanceTransition;
#[cfg(test)]
use super::instance_transition::rebind_morph;
use feathrise_editor_animation_model::{
    media::{AssetPreviewModelBounds, AssetPreviewModelCatalog, DisplayedModelDocument},
    resources::MeshGeometryTransition,
};

pub(super) type Prepared = (PreparedMeshAsset, Option<PreparedMeshAsset>);

pub(super) struct History {
    transition: MeshGeometryTransition,
    node_entity: Entity,
    task: Option<Task<Result<Prepared, String>>>,
    full: Option<MeshCandidateAsset>,
    static_asset: Option<MeshCandidateAsset>,
    bounds: Vec<Aabb>,
    instance: InstanceTransition,
    static_view: bool,
    was_active: bool,
    published: bool,
    failed: bool,
    old_visible: Option<Visible>,
    old_baseline: Option<Visible>,
}

fn same_transition(a: &MeshGeometryTransition, b: &MeshGeometryTransition) -> bool {
    a.source == b.source && a.node == b.node && a.root == b.root && a.generation == b.generation
        && Arc::ptr_eq(&a.before, &b.before) && Arc::ptr_eq(&a.after, &b.after)
}

fn current(world: &World, history: &History) -> bool {
    let Some(editor) = world.get_resource::<AnimationEditorState>() else { return false; };
    let transition = &history.transition;
    if editor.active.as_ref() != Some(&transition.source)
        || editor.mesh_geometry_transition.as_ref().is_none_or(|value| !same_transition(value, transition))
        || editor.current().is_none_or(|session| session.source_changed || !Arc::ptr_eq(&session.document, &transition.after))
    { return false; }
    let Some(preview) = world.get_resource::<AssetPreviewState>() else { return false; };
    let Some(displayed) = preview.modeling_base_document(&transition.before) else { return false; };
    displayed.root == transition.root.unwrap_or(Entity::PLACEHOLDER)
        && Some(displayed.generation) == transition.generation
        && preview.model.as_ref().and_then(|model| model.scene_nodes.get(&transition.node))
            .is_some_and(|node| node.entity == history.node_entity)
        && world.get_entity(history.node_entity).is_ok()
}

fn release_ticket(world: &mut World, history: &History, error: Option<String>) {
    if let Some(mut editor) = world.get_resource_mut::<AnimationEditorState>()
        && editor.mesh_geometry_transition.as_ref().is_some_and(|value| same_transition(value, &history.transition))
    {
        editor.mesh_geometry_transition = None;
        if let Some(error) = error { editor.structure_feedback = Some(format!("网格画面未更新：{error}")); }
    }
}

fn fail(world: &mut World, surface: &mut SurfaceProjection, history: &mut History, error: String) {
    release_ticket(world, history, Some(error.clone()));
    surface.failed_document = Some(FailedVersion { document: history.transition.after.clone(),
        root: history.transition.root, generation: history.transition.generation });
    if let Some(mut preview) = world.get_resource_mut::<AssetPreviewState>() {
        preview.status = format!("网格画面未更新：{error}");
    }
    history.failed = true;
}

fn restore_failed_view(world: &mut World, surface: &mut SurfaceProjection, conflicted: bool) {
    if conflicted {
        // 显示实际原图元并撤销旧文档凭据；外部改写不能被当成已核对的草稿。
        show_original(world, surface);
        if let Some(mut preview) = world.get_resource_mut::<AssetPreviewState>() {
            if let Some(displayed) = preview.displayed_document.as_mut() { displayed.valid = false; }
            preview.status = "原图元已被其他操作改变，保留其当前内容并等待重新核验".into();
        }
    } else {
        show_rest(world, surface);
    }
}

/// 每帧只推进一个有界阶段；任何资源错误都保留旧画面并释放历史票据。
pub(super) fn prepare(world: &mut World, surface: &mut SurfaceProjection) -> bool {
    if surface.history.is_none() {
        let Some(transition) = world.get_resource::<AnimationEditorState>()
            .and_then(|editor| editor.mesh_geometry_transition.clone()) else { return false; };
        // 失败后撤销可能正好回到仍然可见的原文档，无需重新加载。
        if world.get_resource::<AssetPreviewState>().is_some_and(|preview|
            preview.modeling_base_document(&transition.after).is_some()) {
            let mut editor = world.resource_mut::<AnimationEditorState>();
            editor.mesh_geometry_transition = None;
            surface.failed_document = None;
            return false;
        }
        let Some(node_entity) = world.get_resource::<AssetPreviewState>()
            .and_then(|preview| preview.model.as_ref())
            .and_then(|model| model.scene_nodes.get(&transition.node)).map(|node| node.entity) else {
            surface.failed_document = Some(FailedVersion { document: transition.after.clone(),
                root: transition.root, generation: transition.generation });
            world.resource_mut::<AnimationEditorState>().mesh_geometry_transition = None;
            if let Some(mut preview) = world.get_resource_mut::<AssetPreviewState>() {
                preview.status = "网格画面未更新：原节点已失效".into();
            }
            return false;
        };
        let was_active = surface.identity.as_ref().is_some_and(|identity|
            Arc::ptr_eq(&identity.document, &transition.before) && identity.node == transition.node
                && identity.entity == node_entity);
        let instance = InstanceTransition::new(transition.node, node_entity);
        surface.history = Some(History { transition, node_entity, task: None, full: None,
            static_asset: None, bounds: Vec::new(), instance,
            static_view: false, was_active,
            published: false, failed: false, old_visible: None, old_baseline: None });
    }
    let mut history = surface.history.take().expect("几何历史已初始化");
    if !history.published && !history.failed && !current(world, &history) {
        fail(world, surface, &mut history, "目标、来源或草稿版本已变化".into());
    }
    if history.failed && history.instance.revealed() && !history.instance.rolled_back() {
        match history.instance.rollback(world, BUDGET) {
            Ok(()) => {},
            Err(error) => {
                if world.get_entity(history.node_entity).is_err() { history.instance.abandon_missing_node(); }
                else if let Some(base) = surface.base.as_ref()
                    && base.owns_group(world) && world.get::<Transform>(base.group) == Some(&Transform::IDENTITY)
                    && let Some(mut visibility) = world.get_mut::<Visibility>(base.group) {
                    // 只有原组仍归本事务且姿态未改时才能恢复隐藏，再继续有界回滚。
                    *visibility = Visibility::Hidden;
                } else if let Some(mut preview) = world.get_resource_mut::<AssetPreviewState>() {
                    preview.status = format!("原图元组已失效，保留完整候选画面：{error}");
                }
            }
        }
        surface.history = Some(history);
        return true;
    }
    if history.published || history.failed && !history.instance.revealed() {
        let done = cleanup(world, surface, &mut history);
        if !done { surface.history = Some(history); }
        else { surface.retired = Some(Retired { history: Some(history), ..default() }); }
        return true;
    }
    if surface.retired.is_some() || surface.slot.retiring() {
        surface.history = Some(history);
        return true;
    }
    // 手势的编码和加载由同一候选持有，先进入有界回收，再开始历史交接。
    if surface.slot.loading().is_some() {
        retire_loading(world, surface);
        surface.history = Some(history);
        return true;
    }
    if surface.base.as_ref().is_some_and(|base| base.node != history.node_entity) {
        show_original(world, surface);
        if surface.slot.visible().is_some() { retire_visible(world, surface); }
        else if surface.baseline.is_some() { retire_baseline(world, surface); }
        else if let Some(base) = surface.base.as_mut() && base.unwrap_step(world) {
            surface.retired = Some(Retired { base: surface.base.take(), identity: surface.identity.take(), ..default() });
        }
        surface.history = Some(history);
        return true;
    }
    if surface.base.is_none() {
        surface.base = NodeSurfaces::begin(world, history.node_entity);
        if surface.base.is_none() { fail(world, surface, &mut history, "原节点已失效".into()); }
        surface.history = Some(history);
        return true;
    }
    match surface.base.as_mut().unwrap().wrap_step(world) {
        Ok(false) => { surface.history = Some(history); return true; }
        Err(error) => { fail(world, surface, &mut history, error); surface.history = Some(history); return true; }
        Ok(true) => {}
    }
    let base = surface.base.as_ref().unwrap();
    if history.task.is_none() && history.full.is_none() {
        let document = history.transition.after.clone();
        let node = history.transition.node;
        let unskinned = base.requires_unskinned && history.was_active;
        history.static_view = unskinned;
        history.task = Some(AsyncComputeTaskPool::get().spawn(async move {
            let bytes = document.encode_self_contained_preview()?;
            let base = if unskinned { Some(candidate_asset::prepare(bytes.clone(), node, true)?) } else { None };
            let full = candidate_asset::prepare(bytes, node, false)?;
            Ok((full, base))
        }));
    }
    if let Some(result) = history.task.as_mut().and_then(check_ready) {
        history.task = None;
        match result {
            Ok((full, base)) if full.bounds.len() == surface.base.as_ref().unwrap().originals.len()
                && !full.bounds.is_empty() && base.as_ref().is_none_or(|base| base.bounds.len() == full.bounds.len()) => {
                history.bounds = full.bounds;
                history.full = Some(MeshCandidateAsset::register(world.resource::<EmbeddedAssetRegistry>(),
                    world.resource::<AssetServer>(), full.bytes));
                history.static_asset = base.map(|base| MeshCandidateAsset::register(world.resource::<EmbeddedAssetRegistry>(),
                    world.resource::<AssetServer>(), base.bytes));
            }
            Ok(prepared) => {
                surface.retired = Some(Retired { prepared: Some(prepared), ..default() });
                fail(world, surface, &mut history, "候选图元数量与原节点不一致".into());
            }
            Err(error) => fail(world, surface, &mut history, error),
        }
    }
    if history.failed || history.full.is_none() { surface.history = Some(history); return true; }
    let result = if history.instance.revealed() && !history.instance.patched() {
        history.instance.apply(world, BUDGET)
    } else {
        history.instance.prepare(world, surface.base.as_ref().expect("已准备原表面"),
            history.full.as_ref().expect("已加载完整候选"), history.static_asset.as_ref(),
            &history.bounds, history.static_view, BUDGET)
    };
    if let Err(error) = result { fail(world, surface, &mut history, error); }
    surface.history = Some(history);
    true
}

/// 先完整显示候选组，再分帧更新隐藏原组；就绪后原子公开版本。
pub(super) fn adopt(world: &mut World, surface: &mut SurfaceProjection) {
    let Some(mut history) = surface.history.take() else { return; };
    if history.failed && history.instance.revealed() && history.instance.rolled_back() {
        history.instance.hide_candidate(world);
        restore_failed_view(world, surface, history.instance.conflicted());
    }
    if !history.instance.ready() || history.failed || history.published || !current(world, &history)
        || surface.retired.is_some() || surface.slot.retiring() {
        surface.history = Some(history);
        return;
    }
    let active = history.was_active;
    let needs_static = active && surface.base.as_ref().is_some_and(|base| base.requires_unskinned);
    if needs_static != history.static_view {
        fail(world, surface, &mut history, "网格编辑姿态在准备期间改变".into());
        surface.history = Some(history);
        return;
    }
    let base_group = surface.base.as_ref().unwrap().group;
    let Some(candidate_group) = history.instance.group() else {
        fail(world, surface, &mut history, "候选表面已失效".into());
        surface.history = Some(history);
        return;
    };
    if world.get::<Visibility>(base_group).is_none() || world.get::<Visibility>(candidate_group).is_none() {
        fail(world, surface, &mut history, "原表面或候选表面已失效".into());
        surface.history = Some(history);
        return;
    }
    if !history.instance.revealed() {
        if active && surface.identity.as_ref().is_some_and(|identity| world.get::<GlobalTransform>(identity.entity)
            .is_none_or(|transform| transform.to_matrix() != identity.world)) {
            fail(world, surface, &mut history, "网格编辑姿态在准备期间改变".into());
            surface.history = Some(history);
            return;
        }
        // 已显示的两个临时组也要同时认领；否则不能在新候选出现时隐藏其他所有者的画面。
        let old_owned = [surface.slot.visible().and_then(Visible::group), surface.baseline.as_ref().and_then(Visible::group)]
            .into_iter().flatten().all(|group|
                world.get::<NodeSurfaceCandidate>(group).is_some_and(|marker| marker.node == history.node_entity)
                    && world.get::<ChildOf>(group).map(ChildOf::parent) == Some(history.node_entity)
                    && world.get::<Transform>(group) == Some(&Transform::IDENTITY)
                    && world.get::<Visibility>(group).is_some());
        if !old_owned {
            fail(world, surface, &mut history, "旧候选表面已被接管".into());
        } else if let Err(error) = history.instance.reveal(world, base_group) {
            fail(world, surface, &mut history, error);
        } else {
            // 候选取得发布权后才收起旧画面；校验失败不能留下两个组都隐藏的空视口。
            if let Some(group) = surface.slot.visible().and_then(Visible::group)
                && let Some(mut visibility) = world.get_mut::<Visibility>(group) { *visibility = Visibility::Hidden; }
            if let Some(group) = surface.baseline.as_ref().and_then(Visible::group)
                && let Some(mut visibility) = world.get_mut::<Visibility>(group) { *visibility = Visibility::Hidden; }
        }
        surface.history = Some(history);
        return;
    }
    if !history.instance.patched() { surface.history = Some(history); return; }
    if let Err(error) = history.instance.finish(world, base_group, needs_static) {
        fail(world, surface, &mut history, error);
        surface.history = Some(history);
        return;
    }
    history.old_visible = surface.slot.take_visible();
    history.old_baseline = surface.baseline.take();
    if needs_static && let Some(group) = history.instance.take_group() {
        let asset = history.static_asset.take().expect("基础表面有候选资产");
        surface.baseline = Some(Visible::from_visible(None, asset, group, history.node_entity, ()));
    }
    let asset = history.full.take().unwrap();
    let gltf = asset.gltf.clone();
    let global = world.get::<GlobalTransform>(history.node_entity).copied();
    let mut preview = world.resource_mut::<AssetPreviewState>();
    let model = preview.model.as_mut().unwrap();
    let (local_min, local_max) = history.instance.bounds();
    let local_bounds = Aabb::from_min_max(local_min, local_max);
    if let Some(node) = model.scene_nodes.get_mut(&history.transition.node) {
        node.local_bounds = Some(AssetPreviewModelBounds { minimum: local_min, maximum: local_max });
    }
    if let Some(global) = global {
        let (mut min, mut max) = model.scene_bounds.map_or(
            (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)),
            |bounds| (bounds.minimum, bounds.maximum));
        super::super::model::include_transformed_aabb(&mut min, &mut max, &global, &local_bounds);
        model.scene_bounds = Some(AssetPreviewModelBounds { minimum: min, maximum: max });
    }
    let old_catalog = std::mem::replace(&mut model.catalog, AssetPreviewModelCatalog::new(gltf.clone()));
    model.hot_reload_armed = false;
    let scene_bounds = model.scene_bounds;
    preview.model_bounds = scene_bounds;
    let old_displayed = preview.displayed_document.replace(DisplayedModelDocument {
        document: history.transition.after.clone(), root: history.transition.root.unwrap(),
        generation: history.transition.generation.unwrap(), gltf, valid: true, complete_root: false,
    });
    preview.displayed_gesture = None;
    if let Some(identity) = surface.identity.as_mut() {
        identity.document = history.transition.after.clone();
        if active { preview.modeling_surface = Some(DisplayedModelingBase { document: identity.document.clone(),
            node: identity.node, entity: identity.entity, world: identity.world }); }
    }
    preview.status = "GLB 网格画面已更新".into();
    drop(preview);
    surface.retired = Some(Retired { catalog: Some(old_catalog), displayed: old_displayed, ..default() });
    history.published = true;
    surface.failed_document = None;
    if let Some(previous) = surface.history_asset.replace(asset) { history.full = Some(previous); }
    release_ticket(world, &history, None);
    surface.history = Some(history);
}

fn cleanup(world: &mut World, surface: &mut SurfaceProjection, history: &mut History) -> bool {
    // 不能覆盖正在分帧回收的候选，否则会丢失仍在使用的资产和实体。
    if surface.retired.is_some() || surface.slot.retiring() { return false; }
    if let Some(task) = history.task.as_mut() {
        let Some(result) = check_ready(task) else { return false; };
        history.task = None;
        surface.retired = Some(Retired { prepared: result.ok(), ..default() });
        return false;
    }
    if let Some(group) = history.instance.group() {
        // 历史组与手势候选共用退休流程；资源可能仍被正式画面持有，因此复制共享票据。
        let asset = if history.static_view { history.static_asset.as_ref() }
            else if history.published { surface.history_asset.as_ref() } else { history.full.as_ref() };
        let Some(asset) = asset.cloned() else {
            if let Some(mut preview) = world.get_resource_mut::<AssetPreviewState>() {
                preview.status = "历史候选资产已失效，保留现有表面".into();
            }
            return false;
        };
        if world.get::<NodeSurfaceCandidate>(group).is_some_and(|marker| marker.node == history.node_entity)
            && world.get::<ChildOf>(group).map(ChildOf::parent) == Some(history.node_entity)
            && world.get::<Transform>(group) == Some(&Transform::IDENTITY)
            && let Some(mut visible) = world.get_mut::<Visibility>(group) { *visible = Visibility::Hidden; }
        history.instance.take_group();
        let result = surface.slot.retire_owned(Visible::from_visible(None, asset, group, history.node_entity, ()));
        debug_assert!(result.is_ok(), "已确认退休槽空闲");
        return false;
    }
    if let Some(visible) = history.old_visible.take().or_else(|| history.old_baseline.take()) {
        if let Err(visible) = retire_owned_visible(world, surface, visible) {
            history.old_visible = Some(visible); // 若退休槽被占用，继续保留候选直到下次可回收。
        }
        return false;
    }
    if let Some(asset) = history.static_asset.take().or_else(|| history.full.take()) {
        surface.retired = Some(Retired { asset: Some(asset.retire(world.resource::<EmbeddedAssetRegistry>())), ..default() });
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multi_primitive_swap_preserves_skin_and_live_morph_weights() {
        let mut world = World::new();
        let meshes = Assets::<Mesh>::default();
        let old = meshes.reserve_handle();
        let new = meshes.reserve_handle();
        let joint = world.spawn_empty().id();
        let node = world.spawn(MorphWeights::new(vec![0.25, 0.75], Some(old.clone())).unwrap()).id();
        let group = world.spawn((Visibility::Hidden, ChildOf(node))).id();
        let source = world.spawn((Mesh3d(old.clone()), SkinnedMesh { joints: vec![joint], ..default() },
            MeshMorphWeights::Reference(node), ChildOf(group))).id();
        let second = world.spawn((Mesh3d(old.clone()), ChildOf(group))).id();
        let bounds = Aabb::from_min_max(Vec3::ZERO, Vec3::ONE);
        let mut swap = GeometrySwap::new(group, 2);
        swap.record(&world, source, new.clone(), bounds).unwrap();
        swap.record(&world, second, new.clone(), bounds).unwrap();
        assert!(!swap.apply(&mut world, 1).unwrap());
        assert_eq!(world.get::<Mesh3d>(second).unwrap().0, old);
        assert!(swap.apply(&mut world, 1).unwrap());
        rebind_morph(&mut world, node, &old, &new).unwrap();
        assert_eq!(world.get::<Mesh3d>(source).unwrap().0, new);
        assert_eq!(world.get::<Mesh3d>(second).unwrap().0, new);
        assert_eq!(world.get::<SkinnedMesh>(source).unwrap().joints, vec![joint]);
        let weights = world.get::<MorphWeights>(node).unwrap();
        assert_eq!(weights.weights(), &[0.25, 0.75]);
        assert_eq!(weights.first_mesh(), Some(&new));
        assert!(world.get::<bevy::camera::visibility::NoFrustumCulling>(source).is_some());
    }

    #[test]
    fn stale_morph_binding_does_not_change_the_original() {
        let mut world = World::new();
        let meshes = Assets::<Mesh>::default();
        let old = meshes.reserve_handle();
        let other = meshes.reserve_handle();
        let new = meshes.reserve_handle();
        let node = world.spawn(MorphWeights::new(vec![0.5], Some(other)).unwrap()).id();
        assert!(rebind_morph(&mut world, node, &old, &new).is_err());
        assert_eq!(world.get::<MorphWeights>(node).unwrap().weights(), &[0.5]);
    }

    #[test]
    fn failed_swap_returns_to_actual_originals_and_invalidates_the_receipt() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../feathrise_editor_animation/tests/fixtures/animation_preview/skinned_rig.glb");
        let document = Arc::new(AnimationDocument::load(&path).unwrap());
        let mut world = World::new();
        let node = world.spawn_empty().id();
        let original_group = world.spawn((NodeSurfaceGroup { node }, Transform::IDENTITY, Visibility::Hidden, ChildOf(node))).id();
        let baseline = world.spawn((NodeSurfaceCandidate { node }, Transform::IDENTITY, Visibility::Hidden, ChildOf(node))).id();
        let candidate = world.spawn((NodeSurfaceCandidate { node }, Transform::IDENTITY, Visibility::Inherited, ChildOf(node))).id();
        let meshes = Assets::<Mesh>::default();
        let external = meshes.reserve_handle();
        let primitive = world.spawn((Mesh3d(external.clone()), ChildOf(original_group))).id();
        let mut preview = AssetPreviewState::default();
        preview.displayed_document = Some(DisplayedModelDocument { document, root: node, generation: 1,
            gltf: Handle::default(), valid: true, complete_root: true });
        world.insert_resource(preview);
        let mut surface = SurfaceProjection {
            base: Some(NodeSurfaces { node, direct: None, group: original_group, group_index: 0, group_search: 0,
                cursor: 0, restore: default(), restore_invalid: false,
                originals: [(0, primitive)].into_iter().collect(), requires_unskinned: false }),
            baseline: Some(Visible::from_visible(None, MeshCandidateAsset::test_asset(), baseline, node, ())),
            slot: PreviewSlot { visible: Some(Visible::from_visible(None, MeshCandidateAsset::test_asset(), candidate, node, ())), ..default() },
            ..default()
        };
        restore_failed_view(&mut world, &mut surface, true);
        assert_eq!(world.get::<Mesh3d>(primitive).unwrap().0, external);
        assert_eq!(world.get::<Visibility>(original_group), Some(&Visibility::Inherited));
        assert_eq!(world.get::<Visibility>(baseline), Some(&Visibility::Hidden));
        assert_eq!(world.get::<Visibility>(candidate), Some(&Visibility::Hidden));
        assert!(!world.resource::<AssetPreviewState>().displayed_document.as_ref().unwrap().valid);
    }

    #[test]
    fn history_cleanup_waits_for_the_existing_candidate_retirement() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../feathrise_editor_animation/tests/fixtures/animation_preview/skinned_rig.glb");
        let document = Arc::new(AnimationDocument::load(&path).unwrap());
        let mut world = World::new();
        let node = world.spawn_empty().id();
        let retiring_group = world.spawn_empty().id();
        let old_group = world.spawn_empty().id();
        let retiring = Visible::from_visible(None, MeshCandidateAsset::test_asset(), retiring_group, node, ());
        let old = Visible::from_visible(None, MeshCandidateAsset::test_asset(), old_group, node, ());
        let mut surface = SurfaceProjection::default();
        assert!(surface.slot.retire_owned(retiring).is_ok());
        let transition = MeshGeometryTransition { source: path, before: document.clone(), after: document,
            node: 0, root: Some(node), generation: Some(1) };
        let mut history = History { transition, node_entity: node, task: None, full: None, static_asset: None,
            bounds: Vec::new(), instance: InstanceTransition::new(0, node), static_view: false,
            was_active: false, published: true, failed: false, old_visible: Some(old), old_baseline: None };

        assert!(!cleanup(&mut world, &mut surface, &mut history));
        assert_eq!(surface.slot.retiring.as_ref().and_then(Visible::group), Some(retiring_group));
        assert_eq!(history.old_visible.as_ref().and_then(Visible::group), Some(old_group));
    }
}
