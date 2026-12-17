//! 场景和普通 GLB 共用查询、发布和定位，数据来源只提供稳定对象身份。

use super::{EditorGltfBrowserState, MAX_GLTF_ENTRY_ROWS_PER_FRAME, MAX_GLTF_ENTRY_STRING_BYTES_PER_FRAME,
    content::{Index, Kind}, mounted::FileRow,
    tree_reveal::{TreeReveal, TreeTarget, main_clip}};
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
    Scene(SceneId, u64, u64, u64, bool),
    Asset(String, u64, bool),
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
    Files(Option<usize>),
    AssetRows,
    Done,
}

enum Step { Continue, NextFrame, Finish }

struct Search {
    revision: u64,
    scope: Scope,
    needle: String,
    index: usize,
    name_row: Option<usize>,
    name_offset: usize,
    stage: Stage,
    rows: Arc<Vec<SceneTreeSearchRow>>,
    targets: Vec<TreeTarget>,
    published: bool,
}

impl Search {
    fn new(revision: u64, scope: Scope, needle: String) -> Self {
        Self { revision, scope, needle, index: 0, name_row: None, name_offset: 0, stage: Stage::default(),
            rows: Arc::new(Vec::new()), targets: Vec::new(), published: false }
    }

    fn matches(&self, value: &str) -> bool {
        value.contains(&self.needle) || value.to_lowercase().contains(&self.needle)
    }

    fn matches_extended_name(&mut self, lowercase: &str, remaining: &mut usize) -> Option<bool> {
        let start = &mut self.name_offset;
        let end = lowercase.floor_char_boundary(start.saturating_add(*remaining).min(lowercase.len()));
        // 额外比较一个查询长度内的重叠区，避免漏掉横跨分帧边界的 UTF-8 名称片段。
        let scan_end = lowercase.ceil_char_boundary(end.saturating_add(self.needle.len().saturating_sub(1)).min(lowercase.len()));
        let matched = lowercase[*start..scan_end].contains(&self.needle);
        *remaining = remaining.saturating_sub(scan_end - *start);
        *start = end;
        (matched || end == lowercase.len()).then_some(matched)
    }

    fn file_root(&mut self, path: &str, target: impl FnOnce() -> TreeTarget) {
        let name = std::path::Path::new(path).file_name().and_then(|name| name.to_str()).unwrap_or(path);
        if self.matches(path) { self.add(name.to_owned(), path.to_owned(), target()); }
    }

    /// 目录行的标题、原名、所挂网格和父路径共用一个游标。精简显示隐藏网格行时仍能定位所属对象。
    fn file_step(&mut self, index: &Index, path: &str, frame: &mut SearchFrame, target: impl FnOnce(usize) -> TreeTarget) -> Step {
        let raw = self.index;
        let label = index.search_label(raw, frame.locale).expect("调用方已确认目录行可见");
        let mut matched = self.matches(&label);
        let mut cursor = self.name_row.or(Some(raw));
        while !matched && let Some(i) = cursor {
            self.name_row = Some(i);
            if frame.path_segments == 0 || frame.string_bytes < 4 { return Step::NextFrame; }
            frame.path_segments -= 1;
            matched = if let Some(name) = index.extended_search_name(i) {
                let Some(hit) = self.matches_extended_name(name, &mut frame.string_bytes) else { return Step::NextFrame; };
                hit
            } else {
                i != raw && index.full_name(i).is_some_and(|name| self.matches(name))
            };
            self.name_offset = 0;
            cursor = index.next_search_alias(raw, i);
        }
        self.name_row = None;
        if matched { self.add(label, file_location(path, index, raw), target(raw)); }
        self.index += 1;
        Step::Continue
    }

    fn add(&mut self, label: String, path: String, target: TreeTarget) {
        Arc::get_mut(&mut self.rows).expect("搜索草稿尚未发布").push(SceneTreeSearchRow { label, path });
        self.targets.push(target);
    }

    fn next_stage(&mut self, stage: Stage) {
        self.stage = stage;
        self.index = 0;
        self.name_row = None;
        self.name_offset = 0;
    }

    fn scene_step(&mut self, draft: &EditorSceneDraft, browser: &EditorGltfBrowserState, frame: &mut SearchFrame,
        layers: impl FnOnce(usize, usize) -> Option<(crate::ui::scene_context_menu::SceneObjectTarget, String)>) -> Step {
        match &mut self.stage {
            Stage::Placements => {
                let Some(record) = browser.signature.get(self.index) else { self.next_stage(Stage::Folders(None)); return Step::Continue; };
                let name = if record.editor.name.is_empty() { &record.placement_id } else { &record.editor.name };
                if !browser.placement_hidden_in_tree(&record.placement_id)
                    && [name, &record.asset_path, &record.placement_id].iter().any(|value| self.matches(value)) {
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
                    self.next_stage(if list < LayerList::ALL.len() { Stage::Layers(list) } else { Stage::Animations });
                    return Step::Continue;
                };
                if self.matches(&row.name) || self.matches(&label) {
                    self.add(row.name, label, TreeTarget::Object(row.key));
                }
            }
            Stage::Animations => {
                let Some(clip) = draft.motion.tree_clip_at(self.index).filter(|_| draft.placement_glb_hash.is_some()) else {
                    self.next_stage(Stage::Files(None));
                    if draft.placement_glb_hash.is_some() && let Some(path) = browser.main_glb_path.as_deref() {
                        self.file_root(path, || TreeTarget::Object(SceneObjectKey::MainSceneGlb));
                    }
                    return Step::Continue;
                };
                let (key, name) = main_clip(clip);
                if self.matches(name) || matches!(&key, SceneObjectKey::MainSceneAnimation(id) if self.matches(id)) {
                    self.add(name.to_owned(), "主场景 / 场景动画".into(),
                        TreeTarget::MainAnimation { key, index: self.index });
                }
            }
            Stage::Files(slot) => {
                let slot = *slot;
                let (file, instance, path) = if let Some(i) = slot {
                    let Some(record) = browser.signature.get(i) else { self.stage = Stage::Done; return Step::Finish; };
                    // 仅查询已采用的文件。查找不加载关闭的冷引用，同一文件的不同摆放仍各自定位。
                    let file = (record.asset_target.is_scene0() && !record.is_embedded_in(browser.main_glb_path.as_deref())
                        && !browser.placement_hidden_in_tree(&record.placement_id)
                        && !browser.duplicate_placement_ids.contains(&record.placement_id))
                        .then(|| browser.mounted_file(&record.asset_path)).flatten();
                    (file, Some(&record.placement_id), record.asset_path.as_str())
                } else {
                    (browser.main_file.as_ref().map(|main| &main.file), None, browser.main_glb_path.as_deref().unwrap_or_default())
                };
                let raw = self.index;
                let Some((file, row)) = file.and_then(|file| Some((file, file.index.get(raw)?))) else {
                    self.next_stage(Stage::Files(Some(slot.map_or(0, |i| i + 1))));
                    return Step::Continue;
                };
                if let Err(next) = file.index.scene_row(raw, browser.compact_tree) {
                    self.index = next;
                    return Step::Continue;
                }
                if instance.is_none() && row.kind == Kind::Animation {
                    // 主文件片段使用实际叠加了作者草稿的可见顺序。
                    self.index += 1;
                    return Step::Continue;
                }
                if instance.is_none() && let Some(id) = browser.main_file.as_ref().and_then(|main| main.placement_at(raw)) {
                    let record = browser.placement_record_indices.get(id).and_then(|i| browser.signature.get(*i));
                    // 外部摆放在主文件中的占位节点不会呈现，内部结果从该摆放实际引用的那份 GLB 取得。
                    if record.is_none_or(|record| !record.is_embedded_in(browser.main_glb_path.as_deref())) {
                        self.index = file.index.subtree_end(raw).unwrap_or(raw + 1);
                        return Step::Continue;
                    }
                    if self.matches(&row.name) && record.is_some_and(|record| row.name == record.editor.name || row.name == record.placement_id) {
                        self.index += 1; // 相同的摆放名称已由场景索引列出，子资源仍逐项查找。
                        return Step::Continue;
                    }
                }
                return self.file_step(&file.index, path, frame, |raw|
                    TreeTarget::Mounted(FileRow::at(file, instance.cloned(), raw, browser)));
            }
            Stage::AssetRows | Stage::Done => return Step::Finish,
        }
        self.index += 1;
        Step::Continue
    }
}

struct SearchFrame {
    locale: EditorLocale,
    string_bytes: usize,
    path_segments: usize,
}

impl SearchFrame {
    fn new(locale: EditorLocale) -> Self {
        Self { locale, string_bytes: MAX_GLTF_ENTRY_STRING_BYTES_PER_FRAME, path_segments: super::MAX_GLTF_ENTRY_PATH_SEGMENTS_PER_FRAME }
    }
}

fn file_location(path: &str, file: &Index, raw: usize) -> String {
    let child = file.search_path(raw).unwrap_or_default();
    if child.is_empty() { path.to_owned() } else { format!("{path} / {child}") }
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
    // 查询使用本帧的显示设置，旧结果在虚拟树采用新行序前就失效。
    let scope = view.path().map(|path| Scope::Asset(path.to_owned(), view.revision(), view.compact())).or_else(|| {
        let draft = session.draft.as_ref().filter(|draft| editor.selected_scene_id.as_ref() == Some(&draft.scene_id))?;
        Some(Scope::Scene(draft.scene_id.clone(), session.revision, browser.entries_revision, inventory.generation(),
            browser.compact_tree))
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
    let mut frame = SearchFrame::new(locale.as_deref().copied().unwrap_or_default());
    let done = match &search.scope {
        Scope::Asset(path, revision, compact) => {
            let (path, revision, compact) = (path.clone(), *revision, *compact);
            if !matches!(search.stage, Stage::AssetRows) {
                search.next_stage(Stage::AssetRows);
                search.file_root(&path, || TreeTarget::Asset { path: path.clone(), revision, raw: usize::MAX });
            }
            let Some(state) = view.state() else { return; };
            let Some(index) = state.search_index() else {
                // 文件根已经可定位；普通 GLB 的已加载节点在下一结构代次补齐。
                if state.search_failed() || !search.targets.is_empty() { publish(&mut ui, search); }
                return;
            };
            let count = index.len();
            for _ in 0..budget {
                let raw = search.index;
                if raw >= count { break; }
                if index.view_depth(raw, compact).is_none() {
                    search.index = index.view_next(raw, compact);
                    continue;
                }
                if matches!(search.file_step(index, &path, &mut frame, |raw|
                    TreeTarget::Asset { path: path.clone(), revision, raw }), Step::NextFrame) { break; }
            }
            search.index == count
        }
        Scope::Scene(scene, ..) => {
            let Some(draft) = session.draft.as_ref().filter(|draft| &draft.scene_id == scene) else { return; };
            if !browser.document_selection_ready(scene) { return; }
            let mut done = false;
            for _ in 0..budget {
                match search.scene_step(draft, &browser, &mut frame, |list, index| {
                    let list = LayerList::ALL[list];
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
    fn compact_scene_search_skips_the_entire_loose_branch() {
        use crate::ui::gltf_browser::{CachedGltfAsset, main_file::MainFile};
        let draft = crate::authoring::test_heightfield_draft(Arc::new(vec![0; 121]));
        let file = CachedGltfAsset::test_file("scene.glb", serde_json::json!({
            "scenes":[{"nodes":[0]}], "nodes":[{"name":"保留甲"}, {"children":[2]}, {"name":"保留乙"}]
        })).file.unwrap();
        let mut browser = EditorGltfBrowserState { main_file: Some(MainFile::new(file, &Default::default())), ..default() };
        for compact in [true, false] {
            browser.compact_tree = compact;
            let mut search = Search::new(0, Scope::Scene(draft.scene_id.clone(), 0, 0, 0, compact), "保留".into());
            search.next_stage(Stage::Files(None));
            let mut frame = SearchFrame::new(Default::default());
            while matches!(search.scene_step(&draft, &browser, &mut frame, |_, _| None), Step::Continue) {}
            let labels: Vec<_> = search.rows.iter().map(|row| row.label.as_str()).collect();
            assert_eq!(labels, &["保留甲", "保留乙"][..if compact { 1 } else { 2 }]);
        }
    }

    #[test]
    fn search_indexes_legacy_and_explicit_folders_once() {
        let mut draft = crate::authoring::test_heightfield_draft(Arc::new(vec![0; 121]));
        Arc::make_mut(&mut draft.object_folders).insert("Group A".into());
        let browser = EditorGltfBrowserState {
            placement_group_names: ["Group A".into(), "Group B".into()].into(),
            ..default()
        };
        let mut search = Search::new(0, Scope::Scene(draft.scene_id.clone(), 0, 0, 0, false), "group".into());
        search.next_stage(Stage::Folders(None));
        let mut frame = SearchFrame::new(Default::default());
        for _ in 0..3 { search.scene_step(&draft, &browser, &mut frame, |_, _| None); }
        let labels: Vec<_> = search.rows.iter().map(|row| row.label.as_str()).collect();
        assert_eq!(labels, ["Group A", "Group B"]);
        assert!(matches!(search.stage, Stage::Terrains));
    }

    #[test]
    fn compact_file_search_finds_mesh_and_parent_aliases_across_frames_in_both_trees() {
        use crate::ui::gltf_browser::{CachedGltfAsset, main_file::MainFile};
        let draft = crate::authoring::test_heightfield_draft(Arc::new(vec![0; 121]));
        let file = CachedGltfAsset::test_file("scene.glb", serde_json::json!({
            "scenes":[{"nodes":[0]}], "nodes":[{"name":"衣架","children":[1]}, {"name":"上衣","mesh":0}],
            "meshes":[{"name":format!("{}领口", "甲".repeat(210)), "primitives":[{}]}]
        })).file.unwrap();
        let owner = file.index.node_row(1).unwrap();
        let browser = EditorGltfBrowserState { compact_tree: true, main_file: Some(MainFile::new(file.clone(), &Default::default())), ..default() };
        for needle in ["领口", "衣架"] {
            let mut scene = Search::new(0, Scope::Scene(draft.scene_id.clone(), 0, 0, 0, true), needle.into());
            scene.next_stage(Stage::Files(None));
            let mut asset = Search::new(0, Scope::Asset("scene.glb".into(), 1, true), needle.into());
            asset.index = owner;
            scene.index = owner;
            for _ in 0..32 {
                let frame = || SearchFrame { locale: default(), path_segments: 1, string_bytes: 39 };
                if scene.index == owner { scene.scene_step(&draft, &browser, &mut frame(), |_, _| None); }
                if asset.index == owner { asset.file_step(&file.index, "scene.glb", &mut frame(), |raw|
                    TreeTarget::Asset { path: "scene.glb".into(), revision: 1, raw }); }
            }
            assert!(matches!(&scene.targets[..], [TreeTarget::Mounted(row)] if row.raw == owner));
            assert!(matches!(&asset.targets[..], [TreeTarget::Asset { raw, .. }] if *raw == owner));
            assert_eq!(scene.rows[0].label, asset.rows[0].label);
        }
    }

    #[test]
    fn long_asset_name_search_resumes_at_unicode_boundaries() {
        let mut search = Search::new(0, Scope::Asset("model.glb".into(), 0, false), "丁戊".into());
        search.next_stage(Stage::AssetRows);
        let name = "甲乙丙丁戊己";
        assert_eq!(search.matches_extended_name(name, &mut 7), None);
        assert_eq!(search.matches_extended_name(name, &mut 7), Some(true));
    }
}
