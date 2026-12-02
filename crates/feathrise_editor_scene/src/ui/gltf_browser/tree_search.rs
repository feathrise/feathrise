//! 场景和普通 GLB 共用查询、发布和定位，数据来源只提供稳定对象身份。

use super::{EditorGltfBrowserState, MAX_GLTF_ENTRY_ROWS_PER_FRAME, MAX_GLTF_ENTRY_STRING_BYTES_PER_FRAME,
    entries::{cached_mesh_row, EntryBuildFrameBudget, path_string_bytes},
    tree_reveal::{TreeReveal, TreeTarget}};
use crate::{SceneEditorSystemSet, authoring::{EditorAuthoringSession, EditorSceneDraft},
    game_authoring::scene_interaction::SceneInteractionState,
    resources::SceneEditorState, ui::{asset_preview::gltf_tree::TreeView, scene_context_menu::SceneObjectKey,
        scene_layers::{LayerCategoryVisibility, LayerInventory, LayerList, VegetationCatalogAssets, tree_object},
        sidebars::scene_tree_search::{SceneTreeSearchRow, SceneTreeSearchUi}}};
use bevy::prelude::*;
use feathrise_editor_ui::localization::EditorLocale;
use feathrise_scene_content::{SceneId, TerrainId};
use std::{collections::VecDeque, ops::Bound::{Excluded, Unbounded}, sync::Arc};

#[derive(PartialEq, Eq)]
enum Scope {
    Scene(SceneId, u64, u64, u64),
    Asset(String, u64),
}

#[derive(Default)]
enum Stage {
    #[default]
    Placements,
    Folders(Option<String>),
    Terrains,
    Subscenes,
    Layers(usize),
    Animations,
    Meshes(usize),
    AssetRows(usize),
    Done,
}

enum Step { Continue, NextFrame, Finish }

struct Search {
    revision: u64,
    scope: Scope,
    needle: String,
    index: usize,
    stage: Stage,
    rows: Arc<Vec<SceneTreeSearchRow>>,
    targets: Vec<TreeTarget>,
    published: bool,
}

impl Search {
    fn new(revision: u64, scope: Scope, needle: String) -> Self {
        Self { revision, scope, needle, index: 0, stage: Stage::default(),
            rows: Arc::new(Vec::new()), targets: Vec::new(), published: false }
    }

    fn matches(&self, value: &str) -> bool {
        value.contains(&self.needle) || value.to_lowercase().contains(&self.needle)
    }

    fn matches_extended_name(&mut self, lowercase: &str, remaining: &mut usize) -> Option<bool> {
        let Stage::AssetRows(start) = &mut self.stage else { return Some(false); };
        let end = lowercase.floor_char_boundary(start.saturating_add(*remaining).min(lowercase.len()));
        // 额外比较一个查询长度内的重叠区，避免漏掉横跨分帧边界的 UTF-8 名称片段。
        let scan_end = lowercase.ceil_char_boundary(end.saturating_add(self.needle.len().saturating_sub(1)).min(lowercase.len()));
        let matched = lowercase[*start..scan_end].contains(&self.needle);
        *remaining = remaining.saturating_sub(scan_end - *start);
        *start = end;
        (matched || end == lowercase.len()).then_some(matched)
    }

    fn add(&mut self, label: String, path: String, target: TreeTarget) {
        Arc::get_mut(&mut self.rows).expect("搜索草稿尚未发布").push(SceneTreeSearchRow { label, path });
        self.targets.push(target);
    }

    fn next_stage(&mut self, stage: Stage) {
        self.stage = stage;
        self.index = 0;
    }

    fn scene_step(&mut self, draft: &EditorSceneDraft, browser: &EditorGltfBrowserState, frame: &mut EntryBuildFrameBudget,
        layers: impl FnOnce(usize, usize) -> Option<(crate::ui::scene_context_menu::SceneObjectTarget, String)>) -> Step {
        match &mut self.stage {
            Stage::Placements => {
                let Some(record) = browser.signature.get(self.index) else { self.next_stage(Stage::Folders(None)); return Step::Continue; };
                let name = if record.editor.name.is_empty() { &record.placement_id } else { &record.editor.name };
                if [name, &record.asset_path, &record.placement_id].iter().any(|value| self.matches(value)) {
                    let path = if record.editor.group.is_empty() { record.asset_path.clone() }
                        else { format!("{} / {}", record.editor.group, record.asset_path) };
                    self.add(name.clone(), path, TreeTarget::Placement { id: record.placement_id.clone(), mesh: None });
                }
            }
            Stage::Folders(after) => {
                // 已发布索引同时保留旧场景的隐式组，和正式目录按名称合并，折叠且重名时也只给一个结果。
                let cursor = after.as_deref();
                let legacy = browser.placement_group_names.range::<str, _>((cursor.map_or(Unbounded, Excluded), Unbounded))
                    .next().map(String::as_str);
                let Some(name) = draft.object_folders.names_after(cursor).next().into_iter().chain(legacy).min() else {
                    self.next_stage(Stage::Terrains);
                    return Step::Continue;
                };
                *after = Some(name.to_owned());
                if self.matches(name) {
                    self.add(name.to_owned(), String::new(), TreeTarget::Folder(name.to_owned()));
                }
            }
            Stage::Terrains => {
                let entry = match &draft.manifest.terrains {
                    Some(objects) => objects.get(self.index).map(|object| (object.id.clone(), object.display_name.as_str())),
                    None if self.index == 0 => Some((TerrainId::legacy(), "高度地形")),
                    None => None,
                };
                let Some((id, name)) = entry else { self.next_stage(Stage::Subscenes); return Step::Continue; };
                if self.matches(name) || self.matches(id.as_str()) {
                    self.add(name.to_owned(), "地形".into(), TreeTarget::Object(SceneObjectKey::Terrain { index: self.index, id }));
                }
            }
            Stage::Subscenes => {
                let Some(object) = draft.manifest.subscenes.get(self.index) else { self.next_stage(Stage::Layers(0)); return Step::Continue; };
                if self.matches(&object.label) || self.matches(object.id.as_str()) || self.matches(object.source_scene_id.as_str()) {
                    let name = if object.label.is_empty() { object.source_scene_id.as_str() } else { &object.label };
                    self.add(name.into(), "子场景".into(),
                        TreeTarget::Object(SceneObjectKey::Subscene { index: self.index, id: object.id.clone() }));
                }
            }
            Stage::Layers(list) => {
                let Some((row, label)) = layers(*list, self.index) else {
                    let list = *list + 1;
                    self.next_stage(if list < 4 { Stage::Layers(list) } else { Stage::Animations });
                    return Step::Continue;
                };
                if self.matches(&row.name) || self.matches(&label) {
                    self.add(row.name, label, TreeTarget::Object(row.key));
                }
            }
            Stage::Animations => {
                let Some((id, name)) = draft.motion.clip_at(self.index).filter(|_| draft.placement_glb_hash.is_some()) else {
                    self.next_stage(Stage::Meshes(0));
                    return Step::Continue;
                };
                if self.matches(name) || self.matches(id) {
                    self.add(name.to_owned(), "主场景 / 场景动画".into(),
                        TreeTarget::MainAnimation { id: id.into(), index: self.index });
                }
            }
            Stage::Meshes(raw) => {
                let Some(record) = browser.signature.get(self.index) else { self.stage = Stage::Done; return Step::Finish; };
                let Some(mesh) = (record.asset_target.is_scene0() && !browser.duplicate_placement_ids.contains(&record.placement_id))
                    .then(|| cached_mesh_row(browser, &record.asset_path, *raw)).flatten() else {
                    // 查找只读取已经采用的源数据。关闭的冷 GLB 不为搜索另启 Scene0 加载。
                    *raw = 0;
                    self.index += 1;
                    return Step::Continue;
                };
                // 深节点路径乘以名称匹配及结果复制次数，沿用公共投影的路径和字符串额度。
                let bytes = path_string_bytes(mesh.node_path).saturating_mul(4)
                    .saturating_add(mesh.mesh_name.len().saturating_mul(3))
                    .saturating_add(record.placement_id.len()).saturating_add(record.asset_path.len());
                if !frame.try_charge(mesh.node_path.len().saturating_mul(3), bytes) { return Step::NextFrame; }
                *raw += 1;
                if (mesh.valid || mesh.is_source_folder())
                    && (self.matches(mesh.mesh_name) || mesh.node_path.iter().any(|name| self.matches(name)))
                {
                    let name = mesh.node_path.last().map_or(mesh.mesh_name, String::as_str);
                    let label = if mesh.is_source_folder() || name == mesh.mesh_name { name.to_owned() }
                        else { format!("{name} · {}", mesh.mesh_name) };
                    let path = std::iter::once(record.asset_path.as_str()).chain(mesh.node_path.iter().map(String::as_str))
                        .collect::<Vec<_>>().join(" / ");
                    let selection = mesh.selection(browser, &record.placement_id);
                    self.add(label, path, TreeTarget::Placement { id: record.placement_id.clone(), mesh: Some(selection) });
                }
                return Step::Continue;
            }
            Stage::AssetRows(_) | Stage::Done => return Step::Finish,
        }
        self.index += 1;
        Step::Continue
    }
}

pub(super) fn install(app: &mut App) {
    app.add_systems(Update, advance.in_set(SceneEditorSystemSet::Tasks).after(super::refresh_gltf_browser_cache));
}

fn advance(
    editor: Res<SceneEditorState>, session: Res<EditorAuthoringSession>, browser: Res<EditorGltfBrowserState>,
    view: TreeView, locale: Option<Res<EditorLocale>>, mut ui: ResMut<SceneTreeSearchUi>, mut reveal: ResMut<TreeReveal>,
    (inventory, domain, visibility, assets): (Res<LayerInventory>, Option<Res<SceneInteractionState>>,
        Res<LayerCategoryVisibility>, VegetationCatalogAssets),
    mut active: Local<Option<Search>>, mut retired: Local<VecDeque<Search>>,
) {
    // 连续输入时逐行释放过期结果，避免集中析构大场景的名称与路径。
    let mut budget = MAX_GLTF_ENTRY_ROWS_PER_FRAME;
    while budget > 0 && let Some(old) = retired.front_mut() {
        let Some(rows) = Arc::get_mut(&mut old.rows) else { break; };
        if rows.pop().is_none() { retired.pop_front(); continue; }
        old.targets.pop();
        budget -= 1;
    }
    let choice = ui.take_choice();
    if !ui.is_open() && choice.is_none() {
        if let Some(old) = active.take() { retired.push_back(old); }
        return;
    }
    let scope = view.path().map(|path| Scope::Asset(path.to_owned(), view.revision())).or_else(|| {
        let draft = session.draft.as_ref().filter(|draft| editor.selected_scene_id.as_ref() == Some(&draft.scene_id))?;
        Some(Scope::Scene(draft.scene_id.clone(), session.revision, browser.entries_revision, inventory.generation()))
    });
    if let Some((revision, index)) = choice
        && let Some(search) = active.as_ref().filter(|search| Some(&search.scope) == scope.as_ref() && search.revision == revision && search.published)
        && let Some(target) = search.targets.get(index)
    {
        let scene = match &search.scope { Scope::Scene(scene, ..) => Some(scene.clone()), Scope::Asset(..) => None };
        reveal.find(scene, target.clone());
    }
    if !ui.is_open() || ui.query.trim().is_empty() || scope.is_none() {
        if let Some(old) = active.take() { retired.push_back(old); }
        return;
    }
    let scope = scope.expect("搜索范围已核对");
    let revision = ui.revision;
    if active.as_ref().is_none_or(|search| search.scope != scope || search.revision != revision) {
        ui.present(revision, None);
        let search = Search::new(revision, scope, ui.query.trim().to_lowercase());
        if let Some(old) = active.replace(search) { retired.push_back(old); }
    }
    let search = active.as_mut().expect("已有搜索草稿");
    if search.published { return; }
    let done = match &search.scope {
        Scope::Asset(path, revision) => {
            let (path, revision) = (path.clone(), *revision);
            if !matches!(search.stage, Stage::AssetRows(_)) {
                search.next_stage(Stage::AssetRows(0));
                let name = std::path::Path::new(&path).file_name().and_then(|name| name.to_str()).unwrap_or(&path);
                if search.matches(name) || search.matches(&path) {
                    search.add(name.to_owned(), path.clone(), TreeTarget::Asset { path: path.clone(), revision, raw: usize::MAX });
                }
            }
            let Some(state) = view.state() else { return; };
            let Some(count) = state.search_len() else {
                // 文件根已经可定位；普通 GLB 的已加载节点在下一结构代次补齐。
                if state.search_failed() || !search.targets.is_empty() { publish(&mut ui, search); }
                return;
            };
            let locale = locale.as_deref().copied().unwrap_or_default();
            let end = (search.index + budget).min(count);
            let mut string_budget = MAX_GLTF_ENTRY_STRING_BYTES_PER_FRAME;
            for raw in search.index..end {
                let Some(name) = state.search_label(raw, locale) else { break; };
                let mut matched = search.matches(&name);
                if !matched && let Some(lowercase) = state.extended_search_name(raw) {
                    if string_budget < 4 { break; }
                    let Some(found) = search.matches_extended_name(lowercase, &mut string_budget) else { break; };
                    matched = found;
                }
                if matched {
                    let child_path = state.search_path(raw).unwrap_or_default();
                    let location = if child_path.is_empty() { path.clone() } else { format!("{path} / {child_path}") };
                    search.add(name, location, TreeTarget::Asset { path: path.clone(), revision, raw });
                }
                search.stage = Stage::AssetRows(0);
                search.index = raw + 1;
            }
            search.index == count
        }
        Scope::Scene(scene, ..) => {
            let Some(draft) = session.draft.as_ref().filter(|draft| &draft.scene_id == scene) else { return; };
            if !browser.document_selection_ready(scene) { return; }
            let lists = [LayerList::Water, LayerList::Vegetation, LayerList::DomainLayers, LayerList::DomainObjects];
            let mut frame = EntryBuildFrameBudget::default();
            let mut done = false;
            for _ in 0..budget {
                match search.scene_step(draft, &browser, &mut frame, |list, index| {
                    let list = lists[list];
                    if index >= list.count(draft, &inventory, domain.as_deref()) { return None; }
                    tree_object(&session, &inventory, Some(&assets), list, index, domain.as_deref(),
                        (&editor.vegetation_visibility, Some(&visibility)))
                }) {
                    Step::Continue => {}
                    Step::NextFrame => break,
                    Step::Finish => { done = true; break; }
                }
            }
            done
        }
    };
    if done { publish(&mut ui, search); }
}

fn publish(ui: &mut SceneTreeSearchUi, search: &mut Search) {
    search.published = true;
    ui.present(search.revision, Some(Arc::clone(&search.rows)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_indexes_legacy_and_explicit_folders_once() {
        let mut draft = crate::authoring::test_heightfield_draft(Arc::new(vec![0; 121]));
        Arc::make_mut(&mut draft.object_folders).insert("Group A".into());
        let browser = EditorGltfBrowserState {
            placement_group_names: ["Group A".into(), "Group B".into()].into(),
            ..default()
        };
        let mut search = Search::new(0, Scope::Scene(draft.scene_id.clone(), 0, 0, 0), "group".into());
        search.next_stage(Stage::Folders(None));
        let mut frame = EntryBuildFrameBudget::default();
        for _ in 0..3 { search.scene_step(&draft, &browser, &mut frame, |_, _| None); }
        let labels: Vec<_> = search.rows.iter().map(|row| row.label.as_str()).collect();
        assert_eq!(labels, ["Group A", "Group B"]);
        assert!(matches!(search.stage, Stage::Terrains));
    }

    #[test]
    fn long_asset_name_search_resumes_at_unicode_boundaries() {
        let mut search = Search::new(0, Scope::Asset("model.glb".into(), 0), "丁戊".into());
        search.next_stage(Stage::AssetRows(0));
        let name = "甲乙丙丁戊己";
        assert_eq!(search.matches_extended_name(name, &mut 7), None);
        assert_eq!(search.matches_extended_name(name, &mut 7), Some(true));
    }
}
