//! GLB 只需解析当前节点的直接图元和建模表面组，不把子对象或隐藏的备用实例选进来。

use super::super::placement_selection::{LOOKUP_OPERATIONS_PER_FRAME, MAX_SELECTED_PRIMITIVES};
use bevy::{ecs::{change_detection::Tick, system::SystemParam}, prelude::*};
use feathrise_editor_animation_model::{media::AssetPreviewSceneNode, surface::{SurfaceGroupKind, SurfaceIdentity}};

#[derive(Default)]
struct Lookup {
    parents: Vec<(Entity, Option<Tick>)>,
    parent: usize,
    child: usize,
    sources: Vec<Entity>,
}

#[derive(SystemParam)]
pub(super) struct SelectedNodeMeshes<'w, 's> {
    children: Query<'w, 's, Ref<'static, Children>>,
    meshes: Query<'w, 's, (), With<Mesh3d>>,
    nodes: Query<'w, 's, (&'static GlobalTransform, Option<&'static InheritedVisibility>)>,
    identities: SurfaceIdentity<'w, 's>,
    lookup: Local<'s, Lookup>,
}

impl SelectedNodeMeshes<'_, '_> {
    pub(super) fn project(
        &mut self, selected: &AssetPreviewSceneNode, meshes: &super::SelectionMeshes, outline: &mut Vec<Entity>,
    ) -> Option<super::PlacementSelectionFrame> {
        let sources = self.sources(&selected.entity)?;
        if sources.len() <= MAX_SELECTED_PRIMITIVES {
            return meshes.project(sources.iter().copied(), None, false, outline).ok().flatten();
        }
        // 超出精确遮罩预算时采用节点已经汇总的完整范围，不截取部分图元冒充完整选择。
        let (global, visibility) = self.nodes.get(selected.entity).ok()?;
        if visibility.is_some_and(|visible| !visible.get()) { return None; }
        let bounds = selected.local_bounds?;
        Some(super::transformed_placement_bounds(global, &super::Aabb::from_min_max(bounds.minimum, bounds.maximum)).frame())
    }

    fn sources<'a>(&'a mut self, node: &'a Entity) -> Option<&'a [Entity]> {
        if self.meshes.contains(*node) { return Some(std::slice::from_ref(node)); }
        let lookup = &mut *self.lookup;
        // 切换动作前台实例、重载、表面重挂都会使旧索引失效。宽节点复用场景的查询预算。
        let stamp = |entity| self.children.get(entity).ok().map(|children| children.last_changed());
        if lookup.parents.first().map(|entry| entry.0) != Some(*node)
            || lookup.parents.iter().any(|&(entity, tick)| stamp(entity) != tick)
        {
            *lookup = Lookup::default();
            lookup.parents.push((*node, stamp(*node)));
        }
        for _ in 0..LOOKUP_OPERATIONS_PER_FRAME {
            if lookup.sources.len() > MAX_SELECTED_PRIMITIVES { return Some(&lookup.sources); }
            let Some(&(parent, _)) = lookup.parents.get(lookup.parent) else { break; };
            let Some(child) = self.children.get(parent).ok().and_then(|list| list.get(lookup.child).copied()) else {
                lookup.parent += 1;
                lookup.child = 0;
                continue;
            };
            lookup.child += 1;
            if parent == *node && self.identities.group_kind(child, *node) == Some(SurfaceGroupKind::Original) {
                lookup.parents.push((child, stamp(child)));
            } else if self.meshes.contains(child)
                && self.identities.resolve(child).is_some_and(|identity| identity.node == *node)
            {
                lookup.sources.push(child);
            }
        }
        (lookup.parent == lookup.parents.len() && !lookup.sources.is_empty())
            .then_some(lookup.sources.as_slice())
    }
}
