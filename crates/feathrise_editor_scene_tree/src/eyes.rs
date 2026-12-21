//! 普通 GLB 眼睛只改变当前实例的渲染叶片，场景预览器继续管理加载、动画和单体模式。

use bevy::{camera::visibility::VisibilitySystems, prelude::*};
use feathrise_editor_animation_model::surface::{PrimitiveIdentity, SurfaceChange, SurfaceGroupKind, SurfaceIdentity};
use feathrise_editor_animation_model::media::{
    AssetPreviewContent, AssetPreviewModelSession, AssetPreviewPhase, AssetPreviewState, SceneEditorOwnedEntity,
};
use feathrise_editor_scene_model::tree::{asset::AssetTreeView as TreeView, eyes::*};

const VISIBILITY_STEPS_PER_FRAME: usize = 256;

pub(super) fn install(app: &mut App) {
    app.init_resource::<AssetTreeEyes>().add_systems(PostUpdate,
        sync.in_set(ApplyTreeVisibility).before(VisibilitySystems::VisibilityPropagate));
}

#[derive(Component)]
struct VisibilityGate;

#[derive(Default)]
struct Gate {
    entity: Option<Entity>,
    root: Option<Entity>,
}

impl Gate {
    fn sync(&mut self, hide: bool, root: Option<Entity>, commands: &mut Commands,
        gates: &mut Query<&mut Visibility, With<VisibilityGate>>,
    ) {
        let Some(root) = root.filter(|_| hide) else {
            if let Some(gate) = self.entity && let Ok(mut visibility) = gates.get_mut(gate) {
                visibility.set_if_neq(Visibility::Inherited);
            }
            return;
        };
        let gate = if let Some(gate) = self.entity && let Ok(mut visibility) = gates.get_mut(gate) {
            visibility.set_if_neq(Visibility::Hidden);
            gate
        } else {
            // 独立的祖先门避免接管加载器、动画及单体切换对原 Scene0 根的控制。
            let gate = commands.spawn((VisibilityGate, Visibility::Hidden, Transform::IDENTITY,
                SceneEditorOwnedEntity)).id();
            self.entity = Some(gate);
            self.root = None;
            gate
        };
        if self.root != Some(root) {
            commands.entity(root).try_insert(ChildOf(gate));
            self.root = Some(root);
        }
    }
}

type Drawables<'w, 's> = Query<'w, 's, &'static mut Visibility, (Without<VisibilityGate>,
    Or<(With<Mesh3d>, With<DirectionalLight>, With<PointLight>, With<SpotLight>, With<RectLight>)>)>;

type Hierarchy<'w, 's> = (
    Query<'w, 's, &'static Children>,
    SurfaceIdentity<'w, 's>,
);

fn sync(
    view: TreeView, preview: Res<AssetPreviewState>, mut eyes: ResMut<AssetTreeEyes>,
    mut gate: Local<Gate>, mut commands: Commands,
    mut gates: Query<&mut Visibility, With<VisibilityGate>>, mut drawables: Drawables,
    hierarchy: Hierarchy,
    mut changes: MessageReader<SurfaceChange>,
    mut removed_candidates: RemovedComponents<feathrise_editor_animation_model::surface::CandidateSource>,
) {
    let Some(owner) = eyes.owner else { changes.clear(); return; };
    let Some(model) = preview.model.as_ref().filter(|model| model.generation == owner.model_generation
        && preview.scene_root() == Some(owner.root) && preview.external_preview.is_none()) else {
        let revision = eyes.revision.wrapping_add(1);
        *eyes = AssetTreeEyes { revision, ..default() };
        gate.sync(false, None, &mut commands, &mut gates);
        return;
    };

    for entity in removed_candidates.read() {
        eyes.revision = eyes.revision.wrapping_add(1);
        if let Some(original) = eyes.masked.remove(&entity)
            && let Ok(mut visibility) = drawables.get_mut(entity) { visibility.set_if_neq(original); }
    }

    let active = view.eye_source() == Some(owner.tree_generation);
    if !active {
        eyes.replace(false);
    } else if preview.current_model_root() != Some(owner.root)
        || !matches!(preview.content, AssetPreviewContent::Model { phase: AssetPreviewPhase::Ready, .. })
    {
        return; // 单体模式使用另一根，Scene0 的局部规则留待切回时继续。
    }

    for change in changes.read() {
        if !active { continue; }
        eyes.revision = eyes.revision.wrapping_add(1);
        let (entity, candidate) = match *change {
            SurfaceChange::Primitive(entity) => (entity, false),
            SurfaceChange::Candidate(entity) => (entity, true),
        };
        let Some(identity) = hierarchy.1.resolve(entity) else { continue; };
        if !model.scene_nodes.get(&identity.node_index).is_some_and(|node| node.entity == identity.node) { continue; }
        let Some(raw) = view.eye_row(identity.node_index) else { continue; };
        if candidate { eyes.adopt_candidate(entity, identity); }
        // 层级换位只影响该图元；祖先规则从树索引计算，避免整棵模型反复重扫。
        let visible = !eyes.mixed() || eyes.visible(view.state(), raw, false);
        eyes.apply_visibility(entity, visible, &mut drawables);
    }

    let mut budget = VISIBILITY_STEPS_PER_FRAME;
    if let Some(mut batch) = eyes.batch.take() {
        while batch.cursor < batch.rows.len() && budget > 0 {
            let raw = batch.rows[batch.cursor];
            if let Some((raw, node)) = view.eye_node(raw) && model.scene_nodes.contains_key(&node) {
                eyes.set_rule(&view, raw, node, batch.visible);
            }
            batch.cursor += 1;
            budget -= 1;
        }
        if batch.cursor < batch.rows.len() {
            eyes.batch = Some(batch);
        } else if eyes.mixed() {
            let visible = !eyes.root_hidden;
            eyes.scan.push(Visit::new(owner.root, visible, None));
        }
    }

    // 批量规则和图元遮罩完全落地后一次显示，避免分帧暴露半更新的模型。
    if eyes.batch.is_none() {
        if eyes.mixed() {
            for _ in 0..budget {
                if !eyes.visit(model, &hierarchy, &mut drawables) { break; }
            }
        } else {
            for _ in 0..budget {
                let Some((entity, original)) = eyes.masked.pop_first() else { break; };
                if let Ok(mut visibility) = drawables.get_mut(entity) { visibility.set_if_neq(original); }
            }
        }
    }

    let pending = eyes.batch.is_some() || !eyes.scan.is_empty()
        || !eyes.mixed() && !eyes.masked.is_empty();
    gate.sync(pending || !eyes.mixed() && eyes.root_hidden, Some(owner.root), &mut commands, &mut gates);
    if !active && !pending { eyes.owner = None; }
}

trait ApplyMasks {
    fn adopt_candidate(&mut self, entity: Entity, identity: PrimitiveIdentity);
    fn apply_visibility(&mut self, entity: Entity, visible: bool, drawables: &mut Drawables);
    fn visit(&mut self, model: &AssetPreviewModelSession, hierarchy: &Hierarchy,
        drawables: &mut Drawables,
    ) -> bool;
}

impl ApplyMasks for AssetTreeEyes {
    fn adopt_candidate(&mut self, entity: Entity, identity: PrimitiveIdentity) {
        // 候选可能复制到树眼临时写入的 Hidden，继承原图元的遮罩前状态才能正确恢复。
        if let Some(original) = self.masked.get(&identity.original).copied() {
            self.masked.entry(entity).or_insert(original);
        }
    }

    fn apply_visibility(&mut self, entity: Entity, visible: bool, drawables: &mut Drawables) {
        if let Ok(mut visibility) = drawables.get_mut(entity) {
            if visible {
                if let Some(original) = self.masked.remove(&entity) { visibility.set_if_neq(original); }
            } else if *visibility != Visibility::Hidden {
                self.masked.entry(entity).or_insert(*visibility);
                visibility.set_if_neq(Visibility::Hidden);
            }
        }
    }

    fn visit(&mut self, model: &AssetPreviewModelSession, hierarchy: &Hierarchy,
        drawables: &mut Drawables,
    ) -> bool {
        let (children, identities) = hierarchy;
        let Some(visit) = self.scan.last_mut() else { return false; };
        if let Some(index) = visit.child {
            if let Some(child) = children.get(visit.entity).ok().and_then(|children| children.get(index)).copied() {
                visit.child = Some(index + 1);
                let child = Visit::new(child, visit.visible, visit.source);
                self.scan.push(child);
            } else {
                self.scan.pop();
            }
            return true;
        }

        let source = identities.node_index(visit.entity).filter(|node| model.scene_nodes.get(node)
            .is_some_and(|indexed| indexed.entity == visit.entity));
        let owned = match visit.source {
            Some(SurfaceParent::Node(_)) => true,
            Some(SurfaceParent::Original(group) | SurfaceParent::Candidate(group)) =>
                identities.parent(visit.entity) == Some(group) && identities.resolve(visit.entity).is_some(),
            None => false,
        };
        if owned && let Ok(mut visibility) = drawables.get_mut(visit.entity) {
            // 只遮罩真实节点直接拥有的图元，以及核验归属后的公共表面图元。
            if visit.visible {
                if let Some(original) = self.masked.remove(&visit.entity) { visibility.set_if_neq(original); }
            } else if *visibility != Visibility::Hidden {
                self.masked.entry(visit.entity).or_insert(*visibility);
                visibility.set_if_neq(Visibility::Hidden);
            }
        }
        visit.source = if source.is_some() { Some(SurfaceParent::Node(visit.entity)) }
            else if let Some(SurfaceParent::Node(node)) = visit.source {
                identities.group_kind(visit.entity, node).map(|kind| match kind {
                    SurfaceGroupKind::Original => SurfaceParent::Original(visit.entity),
                    SurfaceGroupKind::Candidate => SurfaceParent::Candidate(visit.entity),
                })
            } else { None };
        if let Some(rule) = source.and_then(|node| {
            if self.show.contains(&node) { Some(true) }
            else if self.hide.contains(&node) { Some(false) }
            else { None }
        }) {
            visit.visible = rule;
        }
        visit.child = Some(0);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::system::SystemState;
    use feathrise_editor_animation_model::{
        media::AssetPreviewSceneNode,
        surface::{CandidateSource, NodeSurfaceCandidate, NodeSurfaceGroup},
        types::{EmbeddedNodeIndex, EmbeddedPrimitive},
    };

    #[test]
    fn visibility_stamp_waits_for_the_whole_batch_and_changes_on_new_intent() {
        let mut eyes = AssetTreeEyes::default();
        let original = eyes.visibility_stamp().unwrap();
        eyes.replace(true);
        let hidden = eyes.visibility_stamp().unwrap();
        assert_ne!(hidden, original);
        eyes.scan.push(Visit::new(Entity::PLACEHOLDER, false, None));
        assert!(eyes.visibility_stamp().is_none());
        eyes.scan.clear();
        assert_eq!(eyes.visibility_stamp(), Some(hidden));
        eyes.replace(false);
        assert_ne!(eyes.visibility_stamp(), Some(hidden));
    }

    fn scan(world: &mut World, eyes: &mut AssetTreeEyes, model: &AssetPreviewModelSession, root: Entity) {
        eyes.scan = vec![Visit::new(root, true, None)];
        let mut state = SystemState::<(Hierarchy, Drawables)>::new(world);
        let (hierarchy, mut drawables) = state.get_mut(world).unwrap();
        while eyes.visit(model, &hierarchy, &mut drawables) {}
    }

    #[test]
    fn surface_groups_preserve_tree_masks_and_restore_candidate_source_visibility() {
        let mut world = World::new();
        let node = world.spawn(EmbeddedNodeIndex(7)).id();
        let original = world.spawn((Mesh3d::default(), Visibility::Inherited,
            EmbeddedPrimitive { index: 0, material: None, inverted: false }, ChildOf(node))).id();
        let hidden = world.spawn((Mesh3d::default(), Visibility::Hidden,
            EmbeddedPrimitive { index: 1, material: None, inverted: false }, ChildOf(node))).id();
        let mut model = AssetPreviewModelSession::new(1, Handle::default());
        model.scene_nodes.insert(7, AssetPreviewSceneNode { entity: node, local_bounds: None });
        let mut eyes = AssetTreeEyes::default();
        eyes.hide.insert(7);
        scan(&mut world, &mut eyes, &model, node);
        assert_eq!(world.get::<Visibility>(original), Some(&Visibility::Hidden));

        let originals = world.spawn((NodeSurfaceGroup { node }, ChildOf(node))).id();
        world.entity_mut(original).insert(ChildOf(originals));
        world.entity_mut(hidden).insert(ChildOf(originals));
        let candidates = world.spawn((NodeSurfaceCandidate { node }, ChildOf(node))).id();
        // 候选真实地复制被树眼隐藏后的状态；恢复时必须取原图元的遮罩前状态。
        let candidate = world.spawn((Mesh3d::default(), Visibility::Hidden, ChildOf(candidates),
            CandidateSource { group: candidates, original })).id();
        let hidden_candidate = world.spawn((Mesh3d::default(), Visibility::Hidden, ChildOf(candidates),
            CandidateSource { group: candidates, original: hidden })).id();
        let foreign = world.spawn((Mesh3d::default(), Visibility::Inherited, ChildOf(candidates))).id();
        {
            let mut state = SystemState::<Hierarchy>::new(&mut world);
            let hierarchy = state.get_mut(&mut world).unwrap();
            for entity in [candidate, hidden_candidate] {
                let identity = hierarchy.1.resolve(entity).unwrap();
                eyes.adopt_candidate(entity, identity);
            }
        }
        scan(&mut world, &mut eyes, &model, node);
        assert_eq!(world.get::<Visibility>(candidate), Some(&Visibility::Hidden));
        assert_eq!(world.get::<Visibility>(foreign), Some(&Visibility::Inherited));

        eyes.hide.clear();
        scan(&mut world, &mut eyes, &model, node);
        assert_eq!(world.get::<Visibility>(original), Some(&Visibility::Inherited));
        assert_eq!(world.get::<Visibility>(candidate), Some(&Visibility::Inherited));
        assert_eq!(world.get::<Visibility>(hidden), Some(&Visibility::Hidden));
        assert_eq!(world.get::<Visibility>(hidden_candidate), Some(&Visibility::Hidden));
        assert!(eyes.masked.is_empty());
    }

    #[test]
    fn surface_group_with_wrong_owner_does_not_receive_tree_mask() {
        let mut world = World::new();
        let node = world.spawn(EmbeddedNodeIndex(7)).id();
        let other = world.spawn_empty().id();
        let group = world.spawn((NodeSurfaceGroup { node: other }, ChildOf(node))).id();
        let foreign = world.spawn((Mesh3d::default(), Visibility::Inherited,
            EmbeddedPrimitive { index: 0, material: None, inverted: false }, ChildOf(group))).id();
        let mut model = AssetPreviewModelSession::new(1, Handle::default());
        model.scene_nodes.insert(7, AssetPreviewSceneNode { entity: node, local_bounds: None });
        let mut eyes = AssetTreeEyes::default();
        eyes.hide.insert(7);
        scan(&mut world, &mut eyes, &model, node);
        assert_eq!(world.get::<Visibility>(foreign), Some(&Visibility::Inherited));
        assert!(eyes.masked.is_empty());
    }
}
