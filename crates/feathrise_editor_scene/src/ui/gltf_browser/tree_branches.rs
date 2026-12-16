//! 公共树右键沿用箭头的展开状态；各数据源分别核对文档及已呈现的树行身份。

use super::{EditorGltfBrowserEntryKind, EditorGltfBrowserState, MainSceneGlbRow,
    MAX_GLTF_SIGNATURE_PLACEMENTS_PER_FRAME, SceneEditorGltfBrowserRow, content::{BranchEdit, BranchOperation, FoldBaseline},
    entries::request_visible_entries_rebuild};
use crate::{SceneEditorSystemSet, authoring::{EditorAuthoringSession, placement_folders::PlacementFolders},
    resources::SceneEditorState, ui::{asset_preview::gltf_tree::TreeInput,
        scene_context_menu::{SceneObjectKey, SceneObjectTarget}, scene_layers::LayerTreeFolds,
        vegetation_preset_editor::{PresetWorkspaceTab, VegetationPresetEditorState}}};
use bevy::prelude::*;
use std::{collections::BTreeSet, ops::Bound::{Excluded, Unbounded}};

pub(crate) enum BranchSubject {
    Author(SceneObjectTarget),
    Asset((u64, usize)),
}

#[derive(Message)]
pub(crate) struct BranchCommand {
    pub(crate) subject: BranchSubject,
    pub(crate) operation: BranchOperation,
}

impl EditorGltfBrowserState {
    pub(crate) fn can_branch_menu(&self, row: &SceneEditorGltfBrowserRow, session: &EditorAuthoringSession) -> bool {
        if row.main_glb == Some(MainSceneGlbRow::File) { return true; }
        if !self.placement_index_ready(session.placement_structure_revision) || self.entries_build.is_some()
            || row.entries_revision != self.published_entries_revision
        { return false; }
        match row.entry_index.and_then(|index| self.entries.get(index)).map(|entry| &entry.kind) {
            Some(EditorGltfBrowserEntryKind::FileContent(file)) => file.collapsed.is_some()
                && file.file.index.get(file.raw).is_some_and(|row| row.kind.is_material()) && file.current(self),
            Some(EditorGltfBrowserEntryKind::Group { expandable, .. }) => *expandable,
            Some(EditorGltfBrowserEntryKind::Placement { placement_id, expandable, .. }) =>
                *expandable && self.placement_asset_paths.contains_key(placement_id),
            _ => false,
        }
    }
}

enum Scope { Root, File(BranchEdit), Folder(String), Placement { id: String, parent: String } }

enum Phase { Folders(Option<String>), SetPlacements(usize), CollapseOtherPlacements(Option<String>), Done }

struct AuthorEdit {
    target: SceneObjectTarget,
    operation: BranchOperation,
    scope: Scope,
    phase: Phase,
    changed: bool,
}

impl AuthorEdit {
    fn new(target: SceneObjectTarget, operation: BranchOperation, session: &EditorAuthoringSession) -> Option<Self> {
        let scope = match &target.key {
            SceneObjectKey::GlbMaterials { file, .. } => {
                Scope::File(file.file.index.branch_edit(file.raw, false, operation)?)
            }
            SceneObjectKey::MainSceneGlb if operation != BranchOperation::CollapseOthers => Scope::Root,
            SceneObjectKey::PlacementFolder { .. } | SceneObjectKey::Group { .. } => Scope::Folder(target.name.clone()),
            SceneObjectKey::Placement { index, id, mesh: None } => {
                let record = session.draft.as_ref()?.placements.placements.get(*index)?;
                Scope::Placement { id: id.clone(), parent: record.editor.group.clone() }
            }
            _ => return None,
        };
        Some(Self { target, operation, scope, phase: Phase::Folders(None), changed: false })
    }

    fn advance(&mut self, browser: &mut EditorGltfBrowserState, folders: &PlacementFolders) -> bool {
        if let Scope::File(edit) = &mut self.scope {
            let SceneObjectKey::GlbMaterials { file, .. } = &self.target.key else { return true; };
            if !file.current(browser) || browser.compact_tree { return true; }
            let (done, changed) = edit.advance_with(&file.file.index, browser.compact_tree, browser,
                |_, mut range| range.next(), |browser, raw, collapsed| browser.set_file_branch(file, raw, collapsed));
            self.changed |= changed;
            return done;
        }
        let expand = self.operation == BranchOperation::ExpandAll;
        let collapse = self.operation == BranchOperation::CollapseAll;
        let baseline = if expand { FoldBaseline::Expanded } else { FoldBaseline::Collapsed };
        if (expand || collapse) && let Scope::Placement { id, .. } = &self.scope {
            self.changed |= browser.set_placement_expanded(id, expand);
            self.changed |= browser.set_file_baseline(Some(id.clone()), baseline);
            return true;
        }
        // 沿用场景树现有记录预算与 Scene0 需求；文件夹合拢时只遍历打开的分支。
        for _ in 0..MAX_GLTF_SIGNATURE_PLACEMENTS_PER_FRAME {
            match &mut self.phase {
                Phase::Folders(cursor) => {
                    if expand {
                        if cursor.is_none() && let Scope::Folder(anchor) = &self.scope {
                            self.changed |= browser.expanded_groups.insert(anchor.clone());
                        }
                        if let Some(name) = folders.names_after(cursor.as_deref()).next() {
                            *cursor = Some(name.to_owned());
                            if matches!(self.scope, Scope::Root)
                                || matches!(&self.scope, Scope::Folder(anchor) if folders.contains_member(anchor, name))
                            {
                                self.changed |= browser.expanded_groups.insert(name.to_owned());
                            }
                            continue;
                        }
                        self.phase = Phase::SetPlacements(0);
                    } else if let Some(name) = next_name(&browser.expanded_groups, cursor.as_deref()) {
                        let keep = match &self.scope {
                            Scope::Root | Scope::File(_) => !collapse,
                            Scope::Folder(anchor) if collapse => name == *anchor || !folders.contains_member(anchor, &name),
                            Scope::Folder(anchor) => folders.contains_member(anchor, &name) || folders.contains_member(&name, anchor),
                            Scope::Placement { parent, .. } => folders.contains_member(&name, parent),
                        };
                        if !keep { self.changed |= browser.expanded_groups.remove(&name); }
                        *cursor = Some(name);
                    } else {
                        self.phase = if collapse { Phase::SetPlacements(0) } else { Phase::CollapseOtherPlacements(None) };
                    }
                }
                Phase::SetPlacements(cursor) => {
                    let Some(record) = browser.signature.get(*cursor) else { self.phase = Phase::Done; continue; };
                    *cursor += 1;
                    if !matches_scope(&self.scope, &record.editor.group, &record.placement_id, folders)
                        || browser.placement_hidden_in_tree(&record.placement_id) { continue; }
                    if expand && matches!(self.scope, Scope::Root) && !record.editor.group.is_empty() && !browser.expanded_groups.contains(&record.editor.group) {
                        self.changed |= browser.expanded_groups.insert(record.editor.group.clone());
                    }
                    if record.asset_target.is_scene0() {
                        let id = record.placement_id.clone();
                        self.changed |= browser.set_placement_expanded(&id, expand);
                        self.changed |= browser.set_file_baseline(Some(id), baseline);
                    } else if crate::authoring::is_builtin_mesh(&record.asset_target)
                        && browser.builtin_placement(&record.placement_id).is_some() {
                        let id = record.placement_id.clone();
                        self.changed |= browser.set_builtin_expanded(&id, expand);
                    }
                }
                Phase::CollapseOtherPlacements(cursor) => {
                    let Some(id) = next_name(&browser.expanded_placements, cursor.as_deref()) else { self.phase = Phase::Done; continue; };
                    let keep = browser.placement_record_indices.get(&id).and_then(|index| browser.signature.get(*index))
                        .is_some_and(|record| matches_scope(&self.scope, &record.editor.group, &record.placement_id, folders));
                    if !keep { self.changed |= browser.set_placement_expanded(&id, false); }
                    *cursor = Some(id);
                }
                Phase::Done => return true,
            }
        }
        false
    }

    fn finish(mut self, browser: &mut EditorGltfBrowserState, layers: Option<&mut LayerTreeFolds>, completed: bool) {
        if completed {
            let collapse = self.operation == BranchOperation::CollapseAll;
            match &self.scope {
                Scope::Root => {
                    // 主根最后改变。重新打开主根时，分类和对象的各自展开偏好已经全部写入。
                    browser.collapsed_main_glb = collapse.then(|| self.target.scene_id.clone());
                    self.changed |= browser.set_file_baseline(None, if collapse { FoldBaseline::Collapsed } else { FoldBaseline::Expanded });
                    if let Some(layers) = layers { layers.set_all(&self.target.scene_id, collapse); }
                }
                Scope::Folder(name) if collapse => self.changed |= browser.expanded_groups.remove(name),
                _ => {}
            }
        }
        if self.changed { request_visible_entries_rebuild(browser); }
    }
}

fn next_name(names: &BTreeSet<String>, cursor: Option<&str>) -> Option<String> {
    names.range::<str, _>((cursor.map_or(Unbounded, Excluded), Unbounded)).next().cloned()
}

fn matches_scope(scope: &Scope, group: &str, placement: &str, folders: &PlacementFolders) -> bool {
    match scope {
        Scope::Root => true,
        Scope::File(_) => false,
        Scope::Folder(anchor) => folders.contains_member(anchor, group),
        Scope::Placement { id, .. } => placement == id,
    }
}

pub(super) fn install(app: &mut App) {
    app.add_systems(Update, advance.in_set(SceneEditorSystemSet::Tasks).before(super::refresh_gltf_browser_cache));
}

fn advance(
    editor: Res<SceneEditorState>, session: Res<EditorAuthoringSession>, mut browser: ResMut<EditorGltfBrowserState>,
    workspace: Option<Res<VegetationPresetEditorState>>, mut asset: TreeInput,
    mut layers: Option<ResMut<LayerTreeFolds>>,
    mut requests: MessageReader<BranchCommand>, mut pending: Local<Option<AuthorEdit>>,
) {
    let author_tab = workspace.as_ref().is_none_or(|workspace| workspace.active_tab == PresetWorkspaceTab::Scene);
    if let Some(request) = requests.read().last() {
        match &request.subject {
            BranchSubject::Asset(binding) => asset.queue_branch_edit(*binding, request.operation),
            BranchSubject::Author(object) if author_tab && object.current(&editor, &session) => {
                if let Some(old) = pending.take() { old.finish(&mut browser, None, false); }
                *pending = AuthorEdit::new(object.clone(), request.operation, &session);
            }
            _ => {}
        }
    }
    asset.advance_branch_edit();
    let Some(mut edit) = pending.take() else { return; };
    if !edit.target.current(&editor, &session) {
        edit.finish(&mut browser, None, false);
        return;
    }
    if !author_tab || !browser.placement_index_ready(session.placement_structure_revision) {
        *pending = Some(edit);
        return;
    }
    let Some(draft) = session.draft.as_ref() else { return; };
    if edit.advance(&mut browser, &draft.object_folders) { edit.finish(&mut browser, layers.as_deref_mut(), true); }
    else { *pending = Some(edit); }
}
