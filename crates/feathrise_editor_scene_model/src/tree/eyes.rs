//! GLB 显隐意图和分批扫描状态。视口拾取、权重工具和树行都以完整的可见性修订为准。

use super::asset::{AssetTreeView as TreeView, TreeState};
use bevy::prelude::*;
use feathrise_editor_animation_model::media::{
    AssetPreviewContent, AssetPreviewModelSession, AssetPreviewPhase, AssetPreviewState,
};
use std::{collections::{BTreeMap, BTreeSet}, sync::Arc};

#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ApplyTreeVisibility;

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Owner {
    pub root: Entity,
    pub model_generation: u64,
    pub tree_generation: u64,
}

pub struct Batch {
    pub rows: Arc<Vec<usize>>,
    pub cursor: usize,
    pub visible: bool,
}

#[derive(Resource, Default)]
pub struct AssetTreeEyes {
    /// 眼睛意图和候选显隐换代必须让在途可见性拾取失效。
    pub revision: u64,
    pub owner: Option<Owner>,
    pub root_hidden: bool,
    pub show: BTreeSet<usize>,
    pub hide: BTreeSet<usize>,
    pub masked: BTreeMap<Entity, Visibility>,
    pub scan: Vec<Visit>,
    pub batch: Option<Batch>,
}

pub struct Visit {
    pub entity: Entity,
    pub visible: bool,
    pub source: Option<SurfaceParent>,
    pub child: Option<usize>,
}

#[derive(Clone, Copy)]
pub enum SurfaceParent {
    Node(Entity),
    Original(Entity),
    Candidate(Entity),
}

impl Visit {
    pub fn new(entity: Entity, visible: bool, source: Option<SurfaceParent>) -> Self {
        Self { entity, visible, source, child: None }
    }
}

impl AssetTreeEyes {
    /// 分批显隐尚未落地时，不能把半成品当作某个完整画面。
    pub fn visibility_stamp(&self) -> Option<u64> {
        (self.batch.is_none() && self.scan.is_empty() && (self.mixed() || self.masked.is_empty()))
            .then_some(self.revision)
    }

    pub fn root_state(&self, view: &TreeView, preview: &AssetPreviewState) -> Option<(bool, bool)> {
        let (owner, _) = current(view, preview)?;
        if self.owner != Some(owner) { return Some((true, false)); }
        self.batch.is_none().then(|| (!self.root_hidden, self.mixed()))
    }

    pub fn row_state(&self, view: &TreeView, preview: &AssetPreviewState, raw: usize) -> Option<bool> {
        let (owner, model) = current(view, preview)?;
        let (node, id) = view.eye_node(raw)?;
        (self.batch.is_none() && model.scene_nodes.contains_key(&id)).then(|| {
            self.owner != Some(owner) || self.visible(view.state(), node, false)
        })
    }

    pub fn selection_available(&self, view: &TreeView, preview: &AssetPreviewState, rows: &[usize]) -> bool {
        self.batch.is_none() && current(view, preview).is_some_and(|(_, model)| has_selected_node(view, model, rows))
    }

    pub fn mixed(&self) -> bool {
        if self.root_hidden { !self.show.is_empty() } else { !self.hide.is_empty() }
    }

    fn rule(&self, node: usize) -> Option<bool> {
        if self.show.contains(&node) { Some(true) }
        else if self.hide.contains(&node) { Some(false) }
        else { None }
    }

    pub fn node_visible(&self, state: &TreeState, root: Entity, generation: u64, raw: usize) -> bool {
        self.owner.is_none_or(|owner| owner.root != root || owner.model_generation != generation)
            || self.visible(Some(state), raw, false)
    }

    pub fn visible(&self, state: Option<&TreeState>, raw: usize, parent: bool) -> bool {
        if !self.mixed() { return !self.root_hidden; }
        state.into_iter().flat_map(|tree| tree.eye_ancestors(raw))
            .skip(usize::from(parent)).find_map(|id| self.rule(id)).unwrap_or(!self.root_hidden)
    }

    pub fn set_rule(&mut self, view: &TreeView, raw: usize, node: usize, visible: bool) {
        self.show.remove(&node);
        self.hide.remove(&node);
        if visible != self.visible(view.state(), raw, true) {
            if visible { self.show.insert(node); } else { self.hide.insert(node); }
        }
    }

    pub fn apply(&mut self, view: &TreeView, preview: &AssetPreviewState, raw: Option<usize>, solo: bool) -> bool {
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
        self.revision = self.revision.wrapping_add(1);
        let full = solo || !self.scan.is_empty() || !self.mixed() && (self.root_hidden || !self.masked.is_empty());
        let visible = solo || !self.visible(view.state(), raw, false);
        if solo { self.replace(true); }
        self.set_rule(view, raw, id, visible);
        self.scan.clear();
        if self.mixed() {
            let (start, visible) = if full { (owner.root, !self.root_hidden) } else { (node.entity, visible) };
            self.scan.push(Visit::new(start, visible, None));
        }
        true
    }

    pub fn set_selection(&mut self, view: &TreeView, preview: &AssetPreviewState, rows: &Arc<Vec<usize>>, visible: bool) {
        let Some((owner, model)) = current(view, preview) else { return; };
        self.adopt(owner);
        if self.batch.is_none() && has_selected_node(view, model, rows) {
            self.revision = self.revision.wrapping_add(1);
            self.batch = Some(Batch { rows: Arc::clone(rows), cursor: 0, visible });
            self.scan.clear();
        }
    }

    pub fn replace(&mut self, hidden: bool) {
        self.revision = self.revision.wrapping_add(1);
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
