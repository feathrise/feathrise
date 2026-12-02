//! 场景树的跟随与查找共用一次性定位。先展开真实祖先，再让原行池和滚动区域采用同一个稳定目标。

use super::{EditorGltfBrowserEntryKind, EditorGltfBrowserState, EditorGltfMeshSelection, SceneTreePanel,
    entries::request_visible_entries_rebuild};
use crate::{SceneEditorSystemSet, authoring::EditorAuthoringSession, components::SceneEditorLeftPanelScroll,
    resources::SceneEditorState, ui::{asset_preview::{AssetViewportTreeSelection, gltf_tree::{Slot, TreeState, TreeView}}, scene_context_menu::{SceneObjectKey, SceneObjectRow},
        sidebars::SceneEditorSidebarState}, viewport::content_selection::{LayerCandidateState, LayerTarget}};
use bevy::prelude::*;
use feathrise_editor_ui::button_input::EditorButtonClick;
use feathrise_scene_content::SceneId;

#[derive(Clone, Debug)]
pub(crate) enum TreeTarget {
    Placement { id: String, mesh: Option<EditorGltfMeshSelection> },
    Folder(String),
    Object(SceneObjectKey),
    MainAnimation { id: String, index: usize },
    Asset { path: String, revision: u64, raw: usize },
}

impl TreeTarget {
    fn matches_row(&self, row: &crate::ui::scene_context_menu::SceneObjectTarget) -> bool {
        match (self, &row.key) {
            (Self::Placement { id, mesh }, SceneObjectKey::Placement { id: found, mesh: actual, .. }) =>
                id == found && matches_mesh(mesh.as_ref(), actual.as_ref()),
            (Self::Folder(name), SceneObjectKey::PlacementFolder { .. } | SceneObjectKey::Group { .. }) => name == &row.name,
            (Self::Object(key), actual) => matches_object(key, actual),
            (Self::MainAnimation { id, .. }, SceneObjectKey::MainSceneAnimation(actual)) => id == actual,
            _ => false,
        }
    }
}

pub(crate) fn matches_object(wanted: &SceneObjectKey, actual: &SceneObjectKey) -> bool {
    match (wanted, actual) {
        (SceneObjectKey::Terrain { id, .. }, SceneObjectKey::Terrain { id: found, .. }) => id == found,
        (SceneObjectKey::Subscene { id, .. }, SceneObjectKey::Subscene { id: found, .. }) => id == found,
        (SceneObjectKey::Water { id, kind, terrain, .. }, SceneObjectKey::Water { id: found, kind: found_kind, terrain: source, .. }) =>
            id == found && kind == found_kind && terrain == source,
        (SceneObjectKey::Vegetation { id, terrain, output, .. }, SceneObjectKey::Vegetation { id: found, terrain: source, output: derived, .. }) =>
            id == found && terrain == source && output == derived,
        (SceneObjectKey::Domain { id, kind, .. }, SceneObjectKey::Domain { id: found, kind: found_kind, .. }) => id == found && kind == found_kind,
        _ => wanted == actual,
    }
}

fn matches_mesh(wanted: Option<&EditorGltfMeshSelection>, actual: Option<&EditorGltfMeshSelection>) -> bool {
    match (wanted, actual) {
        (Some(wanted), Some(actual)) => wanted.node_path == actual.node_path && wanted.mesh_name == actual.mesh_name
            && (wanted.node_index.is_none() || actual.node_index.is_none() || wanted.node_index == actual.node_index),
        (None, None) => true,
        _ => false,
    }
}

struct Pending {
    scene: Option<SceneId>,
    target: TreeTarget,
    viewport_ticket: Option<u64>,
    projection: u64,
    cursor: usize,
    inner: Option<usize>,
    ancestors: Option<Ancestor>,
}

enum Ancestor { Start, Folder(String) }

#[derive(Resource, Default)]
pub(crate) struct TreeReveal {
    pending: Option<Pending>,
    activation: Option<(Entity, Option<SceneId>, TreeTarget)>,
    search_click: Option<Entity>,
}

impl TreeReveal {
    fn request(&mut self, scene: Option<SceneId>, target: TreeTarget, viewport_ticket: Option<u64>) {
        self.pending = Some(Pending { scene, target, viewport_ticket, projection: 0, cursor: 0, inner: None,
            ancestors: Some(Ancestor::Start) });
        self.activation = None; // 新的正式选择取代尚未送达的旧定位。
    }

    pub(super) fn find(&mut self, scene: Option<SceneId>, target: TreeTarget) { self.request(scene, target, None); }

    pub(super) fn search_click(&self) -> Option<Entity> { self.search_click }

    pub(crate) fn object(&self) -> Option<(&SceneId, &SceneObjectKey)> {
        let pending = self.pending.as_ref()?;
        if let TreeTarget::Object(key) = &pending.target { Some((pending.scene.as_ref()?, key)) } else { None }
    }

    pub(super) fn inner_index(&self) -> Option<usize> { self.pending.as_ref()?.inner }

    pub(super) fn scene_inner_index(&self, main_rows: usize) -> Option<usize> {
        let pending = self.pending.as_ref()?;
        pending.inner.map(|index| if matches!(pending.target, TreeTarget::MainAnimation { .. }) { index } else { index + main_rows })
    }
}

pub(super) fn install(app: &mut App) {
    app.init_resource::<TreeReveal>()
        .add_systems(Update, activate_result.after(feathrise_editor_ui::EditorUiSystemSet::NumericInput)
            .before(SceneEditorSystemSet::Input))
        .add_systems(Update, prepare.after(crate::viewport::apply_layer_candidate)
            .after(crate::viewport::multi_select::advance_multi_selection)
            .after(super::refresh_gltf_browser_cache).in_set(SceneEditorSystemSet::Tasks))
        .add_systems(PostUpdate, finish.after(bevy::ui::UiSystems::PostLayout));
}

fn prepare(
    editor: Res<SceneEditorState>, session: Res<EditorAuthoringSession>, sidebar: Res<SceneEditorSidebarState>,
    mut asset: ParamSet<(TreeView, Option<ResMut<TreeState>>)>, candidates: Res<LayerCandidateState>, mut browser: ResMut<EditorGltfBrowserState>,
    asset_pick: Option<Res<AssetViewportTreeSelection>>, mut reveal: ResMut<TreeReveal>, mut seen: Local<(Option<u64>, Option<u64>)>,
) {
    let selection = candidates.viewport_tree_selection();
    let current = selection.map(|selection| selection.revision);
    let asset_revision = asset_pick.as_ref().map(|pick| pick.revision);
    if !editor.open || editor.scene_transition_in_progress || editor.close_requested || !sidebar.scene_tree_visible()
    {
        reveal.pending = None;
        *seen = (current, asset_revision);
        return;
    }
    let asset_scope = {
        let view = asset.p0();
        view.path().map(|path| {
            if sidebar.scene_tree_follow_selection && seen.1 != asset_revision
                && let Some(pick) = asset_pick.as_ref().filter(|pick| pick.path == path && pick.tree_revision == view.revision())
            {
                reveal.request(None, TreeTarget::Asset { path: pick.path.clone(), revision: pick.tree_revision, raw: pick.raw }, asset_revision);
            }
            let same_path = reveal.pending.as_ref().is_some_and(|request| matches!(&request.target,
                TreeTarget::Asset { path: wanted, .. } if wanted == path));
            (same_path, view.revision())
        })
    };
    seen.1 = asset_revision;
    if let Some((same_path, live_revision)) = asset_scope {
        seen.0 = current;
        let Some(request) = reveal.pending.as_mut() else { return; };
        let TreeTarget::Asset { revision, raw, .. } = &mut request.target else { reveal.pending = None; return; };
        if !same_path || *revision != live_revision || request.viewport_ticket.is_some() && !sidebar.scene_tree_follow_selection {
            reveal.pending = None; return;
        }
        if *raw == usize::MAX { request.inner = Some(0); }
        else if request.inner.is_none() && let Some(mut state) = asset.p1() {
            request.inner = state.reveal_raw(*revision, *raw, request.viewport_ticket.is_some());
            if request.inner.is_some() { *revision = revision.wrapping_add(1); }
            else { reveal.pending = None; }
        }
        return;
    }
    if editor.selected_scene_id.as_ref() != session.draft.as_ref().map(|draft| &draft.scene_id) {
        reveal.pending = None; seen.0 = current; return;
    }
    if reveal.pending.as_ref().and_then(|request| request.viewport_ticket).is_some_and(|ticket|
        !sidebar.scene_tree_follow_selection || Some(ticket) != current)
    {
        reveal.pending = None;
    }
    if sidebar.scene_tree_follow_selection && seen.0 != current {
        if let Some(selection) = selection.filter(|selection| Some(&selection.scene_id) == editor.selected_scene_id.as_ref()) {
            let target = match &selection.target {
                LayerTarget::Placement(id) => Some(TreeTarget::Placement { id: id.clone(),
                    mesh: browser.selection.as_ref().filter(|mesh| &mesh.placement_id == id && mesh.valid).cloned() }),
                _ => crate::ui::scene_layers::tree_key(selection).map(TreeTarget::Object),
            };
            if let Some(target) = target { reveal.request(Some(selection.scene_id.clone()), target, current); }
        }
    }
    seen.0 = current;

    let Some(request) = reveal.pending.as_mut() else { return; };
    let Some(scene) = request.scene.as_ref().filter(|scene| Some(*scene) == editor.selected_scene_id.as_ref())
        else { reveal.pending = None; return; };
    if browser.collapsed_main_glb.as_ref() == Some(scene) { browser.collapsed_main_glb = None; }
    if matches!(request.target, TreeTarget::Object(_)) { return; }
    if let TreeTarget::MainAnimation { id, index } = &request.target {
        request.inner = session.draft.as_ref().and_then(|draft| draft.motion.clip_at(*index))
            .filter(|(live, _)| *live == id).map(|_| *index);
        if request.inner.is_none() { reveal.pending = None; }
        return;
    }
    if !browser.document_selection_ready(scene) { return; }
    if open_ancestors(&mut browser, request) { request_visible_entries_rebuild(&mut browser); }
    if request.ancestors.is_some() { return; }
    if browser.entries_build.is_some() { return; }
    if request.projection != browser.published_entries_revision {
        request.projection = browser.published_entries_revision;
        request.cursor = 0;
        request.inner = None;
    }
    if request.inner.is_some() { return; }
    // 只在一次定位未完成时访问发布投影，远处目标沿用行树的操作预算，不依赖当前可见槽位。
    let end = (request.cursor + super::MAX_GLTF_ENTRY_OPERATIONS_PER_FRAME).min(browser.entries.len());
    for (offset, entry) in browser.entries[request.cursor..end].iter().enumerate() {
        let matched = match (&request.target, &entry.kind) {
            (TreeTarget::Folder(name), EditorGltfBrowserEntryKind::Group { name: actual, .. }) => name == actual,
            (TreeTarget::Placement { id, mesh: None }, EditorGltfBrowserEntryKind::Placement { placement_id, .. }) => id == placement_id,
            (TreeTarget::Placement { id, mesh: Some(mesh) }, EditorGltfBrowserEntryKind::Mesh) => entry.selection.as_ref()
                .is_some_and(|actual| &actual.placement_id == id && matches_mesh(Some(mesh), Some(actual))),
            _ => false,
        };
        if matched { request.inner = Some(request.cursor + offset); return; }
    }
    request.cursor = end;
    if end == browser.entries.len() {
        if let TreeTarget::Placement { id, mesh: mesh @ Some(_) } = &mut request.target {
            let loading = browser.placement_asset_paths.get(id).and_then(|path| browser.assets.get(path))
                .is_none_or(|asset| asset.phase == super::CachedGltfAssetPhase::Loading && !asset.active_ready);
            if loading && browser.expanded_placements.contains(id) { return; }
            // 资源已就绪但没有该网格行时，保留正式选中目标并滚到所属实例。
            *mesh = None;
            request.cursor = 0;
        } else { reveal.pending = None; }
    }
}

fn open_ancestors(browser: &mut EditorGltfBrowserState, request: &mut Pending) -> bool {
    let folders = browser.object_folders.upgrade();
    let mut changed = false;
    let next = match request.ancestors.take() {
        Some(Ancestor::Start) => match &request.target {
            TreeTarget::Placement { id, mesh } => {
                let Some(record) = browser.placement_record_indices.get(id).and_then(|index| browser.signature.get(*index)) else { return false; };
                let expand = mesh.is_some() && record.asset_target.is_scene0();
                let group = record.editor.group.clone();
                changed = expand && browser.set_placement_expanded(id, true);
                Some(group)
            }
            TreeTarget::Folder(name) => folders.as_deref().and_then(|folders| folders.parent(name)).map(str::to_owned),
            _ => None,
        },
        Some(Ancestor::Folder(name)) => Some(name),
        None => return false,
    };
    let mut folder = next.as_deref();
    for _ in 0..super::MAX_GLTF_ENTRY_ROWS_PER_FRAME {
        let Some(name) = folder.filter(|name| !name.is_empty()) else { return changed; };
        changed |= browser.expanded_groups.insert(name.to_owned());
        folder = folders.as_deref().and_then(|folders| folders.parent(name));
    }
    request.ancestors = folder.map(|name| Ancestor::Folder(name.to_owned()));
    changed
}

fn finish(
    mut reveal: ResMut<TreeReveal>,
    rows: Query<(Entity, Option<&SceneObjectRow>, Option<&Slot>, &Node, &ComputedNode, &UiGlobalTransform), Or<(With<SceneObjectRow>, With<Slot>)>>,
    parents: Query<&ChildOf>,
    mut scrolls: Query<(&ComputedNode, &UiGlobalTransform, &mut ScrollPosition), With<SceneEditorLeftPanelScroll>>,
    panel: Query<Entity, With<SceneTreePanel>>,
) {
    let Some(request) = reveal.pending.as_ref() else { return; };
    if !matches!(request.target, TreeTarget::Object(_)) && request.inner.is_none() { return; }
    let Ok(panel) = panel.single() else { return; };
    let Some((entity, _, _, _, row, transform)) = rows.iter().find(|(entity, row, slot, node, computed, _)|
        node.display != Display::None && computed.size().y > 0.0 && matches_binding(&request.target, request.scene.as_ref(), *row, *slot)
        && parents.iter_ancestors(*entity).any(|parent| parent == panel)) else { return; };
    if let Some(scroll) = parents.iter_ancestors(entity).find(|entity| scrolls.contains(*entity))
        && let Ok((viewport, viewport_transform, mut scroll)) = scrolls.get_mut(scroll)
    {
        if viewport.size().y <= 0.0 { return; }
        let viewport_rect = crate::ui::sidebars::physical_rect(viewport, viewport_transform);
        let delta = crate::ui::sidebars::visible_delta(viewport_rect, crate::ui::sidebars::physical_rect(row, transform));
        let max = (viewport.content_size().y - viewport.size().y).max(0.0) * viewport.inverse_scale_factor();
        scroll.y = (scroll.y + delta * viewport.inverse_scale_factor()).clamp(0.0, max);
    }
    let request = reveal.pending.take().expect("已核对当前定位");
    if request.viewport_ticket.is_none() { reveal.activation = Some((entity, request.scene, request.target)); }
}

fn activate_result(mut reveal: ResMut<TreeReveal>, editor: Res<SceneEditorState>, sidebar: Res<SceneEditorSidebarState>,
    asset: TreeView, mut rows: Query<(Option<&SceneObjectRow>, Option<&Slot>, &mut EditorButtonClick), Or<(With<SceneObjectRow>, With<Slot>)>>) {
    reveal.search_click = None;
    let Some((entity, scene, target)) = reveal.activation.take() else { return; };
    let current = if let TreeTarget::Asset { path, revision, .. } = &target {
        asset.path() == Some(path.as_str()) && asset.revision() == *revision
    } else { asset.path().is_none() && editor.selected_scene_id.as_ref() == scene.as_ref() };
    if current && sidebar.scene_tree_visible() && let Ok((row, slot, mut click)) = rows.get_mut(entity)
        && matches_binding(&target, scene.as_ref(), row, slot)
    {
        // 查找沿用正文选择入口。只标记本帧的目标行，当前修饰键属于其他输入手势。
        reveal.search_click = Some(entity);
        *click = EditorButtonClick::triggered();
    }
}

fn matches_binding(target: &TreeTarget, scene: Option<&SceneId>, row: Option<&SceneObjectRow>, slot: Option<&Slot>) -> bool {
    if let TreeTarget::Asset { revision, raw, .. } = target {
        return slot.and_then(|slot| slot.bound).is_some_and(|(live, index, ..)| live == *revision && index == *raw);
    }
    row.and_then(|row| row.0.as_ref()).is_some_and(|row| Some(&row.scene_id) == scene && target.matches_row(row))
}
