//! Shift 连选走已发布的树顺序，经过原有摆放选集发布共享的世界锚点。

use super::{EditorGltfBrowserEntryKind, EditorGltfBrowserState, MAX_GLTF_ENTRY_ROWS_PER_FRAME};
use crate::{SceneEditorSystemSet, authoring::EditorAuthoringSession, resources::SceneEditorState,
    ui::sidebars::SceneEditorSidebarState, viewport::{LayerCandidateState, SelectedPlacementViewportState,
        multi_select::{MAX_SELECTED, PlacementSelectionSet, SelectedMember, publish_primary}}};
use bevy::prelude::*;
use feathrise_scene_content::SceneId;

#[derive(Clone, Copy, Default)]
pub(crate) struct TreeModifiers {
    pub(crate) toggle: bool,
    pub(crate) range: bool,
}

impl TreeModifiers {
    pub(super) fn read(keys: Option<&ButtonInput<KeyCode>>) -> Self {
        let Some(keys) = keys else { return Self::default(); };
        let range = keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]);
        // 两种树来源统一以 Shift 连选为先。起点不可用时本次点击成为新的单选起点。
        Self { toggle: !range && keys.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]), range }
    }
}

struct Anchor {
    scene: SceneId,
    id: String,
    entry: usize,
    projection: u64,
}

struct Pending {
    revision: u64,
    selection_revision: u64,
    projection: u64,
    endpoint: usize,
    anchor_row: Option<usize>,
    cursor: usize,
    end: Option<usize>,
    members: Vec<SelectedMember>,
}

#[derive(Resource, Default)]
pub(crate) struct TreeRange {
    anchor: Option<Anchor>,
    pending: Option<Pending>,
}

impl TreeRange {
    pub(super) fn cancel(&mut self) { self.pending = None; }

    pub(super) fn anchor(&mut self, scene: &SceneId, id: &str, entry: usize, projection: u64) {
        self.anchor = Some(Anchor { scene: scene.clone(), id: id.to_owned(), entry, projection });
    }

    pub(super) fn request(&mut self, projection: u64, endpoint: usize,
        selection: &PlacementSelectionSet, session: &EditorAuthoringSession) -> bool {
        let Some(draft) = session.draft.as_ref() else { return false; };
        let Some(anchor) = self.anchor.as_ref().filter(|anchor| anchor.scene == draft.scene_id) else { return false; };
        let known = (anchor.projection == projection).then_some(anchor.entry);
        self.pending = Some(Pending { revision: session.revision, selection_revision: selection.revision, projection,
            endpoint, anchor_row: known, cursor: known.map_or(0, |index| index.min(endpoint)),
            end: known.map(|index| index.max(endpoint) + 1), members: Vec::new() });
        true
    }
}

pub(super) fn install(app: &mut App) {
    app.init_resource::<TreeRange>().add_systems(Update,
        advance.in_set(SceneEditorSystemSet::Tasks).after(super::refresh_gltf_browser_cache)
            .after(crate::viewport::multi_select::advance_multi_selection));
}

#[cfg(test)]
#[test]
fn ctrl_and_shift_prefer_range_selection() {
    let mut keys = ButtonInput::default();
    keys.press(KeyCode::ControlRight);
    assert!(TreeModifiers::read(Some(&keys)).toggle);
    keys.press(KeyCode::ShiftLeft);
    let modifiers = TreeModifiers::read(Some(&keys));
    assert!(modifiers.range);
    assert!(!modifiers.toggle);
}

fn advance(editor: Res<SceneEditorState>, session: Res<EditorAuthoringSession>, sidebar: Res<SceneEditorSidebarState>,
    asset: crate::ui::asset_preview::gltf_tree::TreeView, mut browser: ResMut<EditorGltfBrowserState>,
    mut selection: ResMut<PlacementSelectionSet>, mut selected: ResMut<SelectedPlacementViewportState>,
    mut candidates: ResMut<LayerCandidateState>, mut range: ResMut<TreeRange>,
    objects: Option<Res<crate::ui::scene_objects::SceneObjectState>>) {
    let TreeRange { anchor: Some(anchor), pending: Some(work) } = &mut *range else { return; };
    let Some(draft) = session.draft.as_ref().filter(|draft|
        editor.open && !editor.close_requested && !editor.scene_transition_in_progress && editor.pending_scene_transition.is_none()
            && sidebar.scene_tree_visible() && asset.path().is_none() && editor.selected_scene_id.as_ref() == Some(&draft.scene_id)
            && draft.scene_id == anchor.scene && work.revision == session.revision
            && work.selection_revision == selection.revision && work.projection == browser.published_entries_revision)
    else { range.pending = None; return; };
    if browser.signature_build.is_some() || browser.entries_build.is_some() { range.pending = None; return; }

    let until = work.end.unwrap_or(browser.entries.len()).min(work.cursor + MAX_GLTF_ENTRY_ROWS_PER_FRAME);
    while work.cursor < until {
        let index = work.cursor;
        work.cursor += 1;
        let entry = &browser.entries[index];
        let root = match &entry.kind {
            EditorGltfBrowserEntryKind::Placement { placement_id, .. } => Some(placement_id),
            _ => None,
        };
        if work.end.is_none() {
            if root.or_else(|| entry.selection.as_ref().map(|mesh| &mesh.placement_id)) == Some(&anchor.id) {
                // 展开修订换代后重新发现同一个锚点，不能用旧行槽或附加组名猜测。
                work.anchor_row = Some(index);
                work.cursor = index.min(work.endpoint);
                work.end = Some(index.max(work.endpoint) + 1);
                return;
            }
            continue;
        }
        let endpoint_mesh = entry.selection.as_ref().filter(|_| {
            work.anchor_row == Some(index) || index == work.endpoint
        });
        let Some(id) = root.or_else(|| endpoint_mesh.map(|mesh| &mesh.placement_id)) else { continue; };
        let Some(record_index) = browser.placement_record_index(id, session.placement_structure_revision) else { continue; };
        let Some(record) = draft.placements.placements.get(record_index).filter(|record| &record.id == id
            && record.building_preset_id.is_none()
            && !crate::authoring::placement_pose::is_automatic_volume(record))
        else { continue; };
        if work.members.last().is_some_and(|member| &member.id == id) { continue; }
        if work.members.len() == MAX_SELECTED {
            browser.status = format!("多选最多{MAX_SELECTED}个普通资产，请缩小选择范围");
            range.pending = None;
            return;
        }
        let Ok(position) = crate::authoring::placement_pose::placement_record_world_position(draft, record) else { continue; };
        work.members.push(SelectedMember { id: id.clone(), index: record_index, position });
    }
    if work.end == Some(work.cursor) {
        selection.publish_from_tree(std::mem::take(&mut work.members), &session, objects.as_deref());
        candidates.clear_for_scene_tree();
        publish_primary(&selection, &mut browser, &mut candidates);
        selected.clear_click_sequence();
        browser.status = format!("已选择{}个场景对象", selection.members.len());
        range.pending = None;
    } else if work.end.is_none() && work.cursor == browser.entries.len() {
        browser.status = "起始对象已折叠，请重新指定连选起点".into();
        range.pending = None;
    }
}
