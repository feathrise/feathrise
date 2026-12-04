//! 普通 GLB 眼睛只改变当前实例的渲染叶片，场景预览器继续管理加载、动画和单体模式。

use super::{
    AssetPreviewState, gltf_tree::TreeView, model::reveal_asset_preview,
    types::{AssetPreviewContent, AssetPreviewModelSession, AssetPreviewPhase},
};
use bevy::{camera::visibility::VisibilitySystems, prelude::*};
use feathrise_editor_animation_model::types::EmbeddedNodeIndex;
use std::{collections::{BTreeMap, BTreeSet}, sync::Arc};

const VISIBILITY_STEPS_PER_FRAME: usize = 256;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Owner {
    root: Entity,
    model_generation: u64,
    tree_generation: u64,
}

struct Batch {
    rows: Arc<Vec<usize>>,
    cursor: usize,
    visible: bool,
}

#[derive(Resource, Default)]
pub(crate) struct AssetTreeEyes {
    owner: Option<Owner>,
    root_hidden: bool,
    show: BTreeSet<usize>,
    hide: BTreeSet<usize>,
    masked: BTreeMap<Entity, Visibility>,
    scan: Vec<Visit>,
    batch: Option<Batch>,
}

impl AssetTreeEyes {
    pub(crate) fn root_state(&self, view: &TreeView, preview: &AssetPreviewState) -> Option<(bool, bool)> {
        let (owner, _) = current(view, preview)?;
        if self.owner != Some(owner) { return Some((true, false)); }
        self.batch.is_none().then(|| (!self.root_hidden, self.mixed()))
    }

    pub(crate) fn row_state(&self, view: &TreeView, preview: &AssetPreviewState, raw: usize) -> Option<bool> {
        let (owner, model) = current(view, preview)?;
        let (node, id) = view.eye_node(raw)?;
        (self.batch.is_none() && model.scene_nodes.contains_key(&id)).then(|| {
            self.owner != Some(owner) || self.visible(view, node, false)
        })
    }

    pub(crate) fn selection_available(&self, view: &TreeView, preview: &AssetPreviewState, rows: &[usize]) -> bool {
        self.batch.is_none() && current(view, preview).is_some_and(|(_, model)| has_selected_node(view, model, rows))
    }

    fn mixed(&self) -> bool {
        if self.root_hidden { !self.show.is_empty() } else { !self.hide.is_empty() }
    }

    fn rule(&self, node: usize) -> Option<bool> {
        if self.show.contains(&node) { Some(true) }
        else if self.hide.contains(&node) { Some(false) }
        else { None }
    }

    fn visible(&self, view: &TreeView, raw: usize, parent: bool) -> bool {
        view.eye_ancestors(raw).skip(usize::from(parent)).find_map(|id| self.rule(id)).unwrap_or(!self.root_hidden)
    }

    fn set_rule(&mut self, view: &TreeView, raw: usize, node: usize, visible: bool) {
        self.show.remove(&node);
        self.hide.remove(&node);
        if visible != self.visible(view, raw, true) {
            if visible { self.show.insert(node); } else { self.hide.insert(node); }
        }
    }

    pub(crate) fn apply(&mut self, view: &TreeView, preview: &AssetPreviewState, raw: Option<usize>, solo: bool) -> bool {
        let Some((owner, model)) = current(view, preview) else { return false; };
        self.adopt(owner);
        if self.batch.is_some() { return false; }
        let Some(raw) = raw else {
            // 部分可见时根眼恢复整组显示，整组已显示时才全部隐藏。
            self.replace(!solo && !self.root_hidden && !self.mixed());
            return true;
        };
        let Some((raw, id)) = view.eye_node(raw) else { return false; };
        let Some(node) = model.scene_nodes.get(&id) else { return false; };
        let full = solo || !self.scan.is_empty() || !self.mixed() && (self.root_hidden || !self.masked.is_empty());
        let visible = solo || !self.visible(view, raw, false);
        if solo { self.replace(true); }
        self.set_rule(view, raw, id, visible);
        self.scan.clear();
        if self.mixed() {
            let (start, visible) = if full { (owner.root, !self.root_hidden) } else { (node.entity, visible) };
            self.scan.push(Visit::new(start, visible, false));
        }
        true
    }

    pub(crate) fn set_selection(&mut self, view: &TreeView, preview: &AssetPreviewState, rows: &Arc<Vec<usize>>, visible: bool) {
        let Some((owner, model)) = current(view, preview) else { return; };
        self.adopt(owner);
        if self.batch.is_none() && has_selected_node(view, model, rows) {
            self.batch = Some(Batch { rows: Arc::clone(rows), cursor: 0, visible });
            self.scan.clear();
        }
    }

    fn replace(&mut self, hidden: bool) {
        self.root_hidden = hidden;
        self.show.clear();
        self.hide.clear();
        self.scan.clear();
        self.batch = None;
    }

    fn adopt(&mut self, owner: Owner) {
        if self.owner == Some(owner) { return; }
        if self.owner.is_some_and(|old| !same_model(old, owner)) { self.masked.clear(); }
        self.replace(false);
        self.owner = Some(owner);
    }
}

fn has_selected_node(view: &TreeView, model: &AssetPreviewModelSession, rows: &[usize]) -> bool {
    view.selection_eye_nodes(rows).any(|node| model.scene_nodes.contains_key(&node))
}

fn same_model(a: Owner, b: Owner) -> bool {
    a.root == b.root && a.model_generation == b.model_generation
}

fn current<'a>(view: &TreeView, preview: &'a AssetPreviewState) -> Option<(Owner, &'a AssetPreviewModelSession)> {
    let model = preview.model.as_ref()?;
    let root = preview.scene_root()?;
    let tree_generation = view.eye_source()?;
    (preview.external_preview.is_none() && preview.current_model_root() == Some(root)
        && preview.preview_rendering() && matches!(preview.content,
            AssetPreviewContent::Model { phase: AssetPreviewPhase::Ready, .. }))
        .then_some((Owner { root, model_generation: model.generation, tree_generation }, model))
}

pub(crate) fn install(app: &mut App) {
    app.init_resource::<AssetTreeEyes>().add_systems(PostUpdate,
        sync.after(reveal_asset_preview).before(VisibilitySystems::VisibilityPropagate));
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
                crate::components::SceneEditorOwnedEntity)).id();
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

struct Visit {
    entity: Entity,
    visible: bool,
    source_node: bool,
    child: Option<usize>,
}

impl Visit {
    fn new(entity: Entity, visible: bool, source_node: bool) -> Self {
        Self { entity, visible, source_node, child: None }
    }
}

type Drawables<'w, 's> = Query<'w, 's, &'static mut Visibility, (Without<VisibilityGate>,
    Or<(With<Mesh3d>, With<DirectionalLight>, With<PointLight>, With<SpotLight>, With<RectLight>)>)>;

fn sync(
    view: TreeView, preview: Res<AssetPreviewState>, mut eyes: ResMut<AssetTreeEyes>,
    mut gate: Local<Gate>, mut commands: Commands,
    mut gates: Query<&mut Visibility, With<VisibilityGate>>, mut drawables: Drawables,
    hierarchy: (Query<&Children>, Query<&EmbeddedNodeIndex>),
) {
    let Some(owner) = eyes.owner else { return; };
    let Some(model) = preview.model.as_ref().filter(|model| model.generation == owner.model_generation
        && preview.scene_root() == Some(owner.root) && preview.external_preview.is_none()) else {
        *eyes = AssetTreeEyes::default();
        gate.sync(false, None, &mut commands, &mut gates);
        return;
    };

    let active = view.eye_source() == Some(owner.tree_generation);
    if !active {
        eyes.replace(false);
    } else if preview.current_model_root() != Some(owner.root)
        || !matches!(preview.content, AssetPreviewContent::Model { phase: AssetPreviewPhase::Ready, .. })
    {
        return; // 单体模式使用另一根，Scene0 的局部规则留待切回时继续。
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
            eyes.scan.push(Visit::new(owner.root, visible, false));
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

    let pending = eyes.batch.is_some() || !eyes.scan.is_empty() || !eyes.mixed() && !eyes.masked.is_empty();
    gate.sync(pending || !eyes.mixed() && eyes.root_hidden, Some(owner.root), &mut commands, &mut gates);
    if !active && !pending { eyes.owner = None; }
}

impl AssetTreeEyes {
    fn visit(&mut self, model: &AssetPreviewModelSession, (children, nodes): &(Query<&Children>, Query<&EmbeddedNodeIndex>),
        drawables: &mut Drawables,
    ) -> bool {
        let Some(visit) = self.scan.last_mut() else { return false; };
        if let Some(index) = visit.child {
            if let Some(child) = children.get(visit.entity).ok().and_then(|children| children.get(index)).copied() {
                visit.child = Some(index + 1);
                let child = Visit::new(child, visit.visible, visit.source_node);
                self.scan.push(child);
            } else {
                self.scan.pop();
            }
            return true;
        }

        let source = nodes.get(visit.entity).ok().filter(|node| model.scene_nodes.get(&node.0)
            .is_some_and(|indexed| indexed.entity == visit.entity));
        if visit.source_node && let Ok(mut visibility) = drawables.get_mut(visit.entity) {
            // 只遮罩 GLB 节点直接拥有的 Mesh/灯光。祖先和关节继续正常继承。
            if visit.visible {
                if let Some(original) = self.masked.remove(&visit.entity) { visibility.set_if_neq(original); }
            } else if *visibility != Visibility::Hidden {
                self.masked.entry(visit.entity).or_insert(*visibility);
                visibility.set_if_neq(Visibility::Hidden);
            }
        }
        visit.source_node = source.is_some();
        if let Some(rule) = source.and_then(|node| {
            if self.show.contains(&node.0) { Some(true) }
            else if self.hide.contains(&node.0) { Some(false) }
            else { None }
        }) {
            visit.visible = rule;
        }
        visit.child = Some(0);
        true
    }
}
