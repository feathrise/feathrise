//! 删除保护与使用位置共用的植被引用读取，按场景和画布合并未保存的作者定义。

use std::{collections::{BTreeMap, BTreeSet}, ops::Bound::{Excluded, Unbounded}, path::Path, sync::Arc};

use feathrise_editor_assets::files::{read_scene_catalog, read_scene_manifest_for_reference_check};
use feathrise_scene_content::{
    SCENE_SCHEMA_VERSION, SceneId, SceneVegetationAsset, SceneVegetationLayer, SceneVegetationPaintGroup, TerrainId,
    VegetationPresetDescriptor, authoring_io::read_json_file,
};

use crate::{
    authoring::{EditorAuthoringSession, safe_asset_path, terrain_documents::root_vegetation},
    ui::scene_documents::SceneDocuments,
};

pub(super) fn preset_reference_names(preset: &VegetationPresetDescriptor) -> BTreeSet<String> {
    std::iter::once(preset.id.clone()).chain(preset.aliases.iter().cloned()).collect()
}

pub(super) fn references_preset(layer: &SceneVegetationLayer, names: &BTreeSet<String>) -> bool {
    layer.runtime_profile.as_deref().is_some_and(|profile| names.contains(profile))
}

#[derive(Clone)]
pub(super) struct Usage {
    pub scene: SceneId,
    pub terrain: Option<TerrainId>,
    pub id: String,
    pub index: usize,
    pub legacy_output: bool,
    pub editable: bool,
    pub label: String,
    pub location: String,
}

struct Layer {
    id: String,
    index: usize,
    legacy_output: bool,
    locked: bool,
    label: String,
}

#[derive(Default)]
struct CanvasScan {
    output: usize,
    author: usize,
    matching_outputs: BTreeSet<String>,
    layers: Vec<Layer>,
}

impl CanvasScan {
    /// 一个正式输出可以接收多张作者图。先索引命中输出，再逐一核对作者层的输出引用。
    fn advance(&mut self, asset: &SceneVegetationAsset, names: &BTreeSet<String>, budget: &mut usize) -> bool {
        while let Some(output) = asset.layers.get(self.output) {
            if *budget == 0 { return false; }
            *budget -= 1;
            if references_preset(output, names) {
                if asset.authoring.is_some() {
                    self.matching_outputs.insert(output.id.clone());
                } else {
                    self.layers.push(Layer { id: output.id.clone(), index: self.output,
                        legacy_output: true, locked: false, label: output.label.clone() });
                }
            }
            self.output += 1;
        }
        if let Some(authoring) = &asset.authoring {
            while let Some(layer) = authoring.layers.get(self.author) {
                if *budget == 0 { return false; }
                *budget -= 1;
                if self.matching_outputs.contains(&layer.output_layer_id) {
                    self.layers.push(Layer { id: layer.id.clone(), index: self.author,
                        legacy_output: false, locked: layer.locked, label: layer.label.clone() });
                }
                self.author += 1;
            }
        }
        true
    }
}

enum CanvasSource {
    Disk(String),
    Live(CanvasScan), // 空结果仍为权威：可覆盖删除图层或更换预设前的磁盘结果。
}

struct Canvas {
    terrain: Option<TerrainId>,
    name: String,
    source: CanvasSource,
}

struct SceneSources {
    name: String,
    canvases: Vec<Canvas>,
    groups: Arc<[SceneVegetationPaintGroup]>,
}

type Drafts = BTreeMap<SceneId, SceneSources>;

#[derive(Default)]
pub(super) struct DraftCapture {
    drafts: Drafts,
    active_complete: bool,
    parked: Option<SceneId>,
    canvas: usize,
    scan: CanvasScan,
}

impl DraftCapture {
    /// 分帧借用实际画布，快照中没有 R8、模型表面或完整场景。调用者冻结作者修订。
    pub(super) fn advance(&mut self, session: &EditorAuthoringSession, documents: Option<&SceneDocuments>,
        names: &BTreeSet<String>, mut budget: usize) -> bool {
        while budget > 0 {
            budget -= 1; // 空画布及空文档也占一份预算。
            let current = if self.active_complete {
                let Some(id) = self.parked.as_ref() else { return true; };
                documents.and_then(|docs| docs.parked.get(id)).map(|doc| &doc.session)
            } else { Some(session) };
            if let Some(draft) = current.and_then(|session| session.draft.as_ref())
                .filter(|draft| !draft.terrain_documents.detached)
            {
                let sources = self.drafts.entry(draft.scene_id.clone()).or_insert_with(|| SceneSources {
                    name: draft.manifest.display_name.clone(), canvases: Vec::new(),
                    groups: draft.manifest.vegetation_paint_groups.clone(),
                });
                let store = &draft.terrain_documents;
                if self.canvas == 0 {
                    if let Some(root) = root_vegetation::source(draft) {
                        if root.vegetation.is_some_and(|asset| !self.scan.advance(asset, names, &mut budget)) { return false; }
                        sources.canvases.push(Canvas { terrain: None, name: "场景根画布".into(),
                            source: CanvasSource::Live(std::mem::take(&mut self.scan)) });
                    }
                    self.canvas += 1;
                    continue;
                }
                if let Some(terrain) = draft.manifest.terrains.as_ref().and_then(|terrains| terrains.get(self.canvas - 1)) {
                    let resident = if store.active.as_ref().is_some_and(|active|
                        active.definition.id == terrain.id && active.definition.vegetation_path == terrain.vegetation_path)
                    {
                        Some(draft.vegetation.as_ref())
                    } else {
                        store.values.get(&terrain.id).filter(|canvas| canvas.identity.as_ref().is_some_and(|identity|
                            identity.definition.vegetation_path == terrain.vegetation_path)).map(|canvas| canvas.vegetation.as_ref())
                    };
                    let source = if let Some(vegetation) = resident {
                        if vegetation.is_some_and(|asset| !self.scan.advance(asset, names, &mut budget)) { return false; }
                        Some(CanvasSource::Live(std::mem::take(&mut self.scan)))
                    } else { terrain.vegetation_path.clone().map(CanvasSource::Disk) };
                    if let Some(source) = source {
                        sources.canvases.push(Canvas { terrain: Some(terrain.id.clone()), name: terrain.display_name.clone(), source });
                    }
                    self.canvas += 1;
                    continue;
                }
            }
            self.canvas = 0;
            self.parked = documents.and_then(|docs| {
                if let Some(id) = &self.parked { docs.parked.range((Excluded(id), Unbounded)).next() }
                else { docs.parked.first_key_value() }
            }).map(|(id, _)| id.clone());
            self.active_complete = true;
        }
        false
    }
}

#[derive(Default)]
pub(super) struct References {
    pub scenes: Vec<String>,
    pub usages: Vec<Usage>,
}

/// 保存事务只需知道场景是否持有引用。查询同时关联各画布的作者层，绝不读取像素。
pub(super) fn scan_scene_references(root: &Path, names: &BTreeSet<String>,
    capture: Option<DraftCapture>) -> Result<References, String> {
    let mut drafts = capture.map(|capture| capture.drafts);
    let mut references = References::default();
    for entry in read_scene_catalog(root)?.scenes {
        let (sources, mut referenced) = if let Some(mut draft) = drafts.as_mut().and_then(|drafts| drafts.remove(&entry.id)) {
            if draft.canvases.first().is_none_or(|canvas| canvas.terrain.is_some()) && let Some(path) = &entry.vegetation_path {
                draft.canvases.insert(0, Canvas { terrain: None, name: "场景根画布".into(), source: CanvasSource::Disk(path.clone()) });
            }
            (draft, false)
        } else {
            let manifest = read_scene_manifest_for_reference_check(root, &entry)?;
            // 首次落笔时使用冻结模板生成正式输出，删除检查必须覆盖尚无成员的绘制组。
            let referenced = drafts.is_none()
                && manifest.vegetation_paint_groups.iter().any(|group| references_preset(&group.template, names));
            let canvas = |terrain, name, path: String| Canvas { terrain, name, source: CanvasSource::Disk(path) };
            let canvases = entry.vegetation_path.iter().map(|path| canvas(None, "场景根画布".into(), path.clone()))
                .chain(manifest.terrains.iter().flat_map(|terrains| terrains.iter()).filter_map(|object| {
                    Some(canvas(Some(object.id.clone()), object.display_name.clone(), object.vegetation_path.clone()?))
                })).collect();
            (SceneSources { name: entry.display_name, canvases, groups: manifest.vegetation_paint_groups.clone() }, referenced)
        };
        // 固定预设成员在使用列表仍可定位。后台一次索引，虚拟行回显无需在帧内扫分组。
        let frozen_members: BTreeSet<_> = sources.groups.iter()
            .flat_map(|group| group.members.iter().map(|(terrain, id)| (terrain, id.as_str())))
            .collect();
        let mut checked = BTreeSet::new();
        for canvas in sources.canvases {
            let layers = match canvas.source {
                CanvasSource::Disk(relative) => {
                    if drafts.is_none() && !checked.insert(relative.clone()) { continue; }
                    let path = safe_asset_path(root, &relative)?;
                    let vegetation: SceneVegetationAsset = read_json_file(&path)
                        .map_err(|error| format!("场景{}植被文件不可用：{error}", entry.id))?;
                    if vegetation.schema_version != SCENE_SCHEMA_VERSION || vegetation.scene_id != entry.id {
                        return Err(format!("场景{}植被文件版本或场景身份不一致，无法核对引用", entry.id));
                    }
                    if drafts.is_none() {
                        referenced |= vegetation.layers.iter().any(|layer| references_preset(layer, names));
                        continue; // 有作者结构的正式孤立输出也阻止删除。
                    }
                    let mut scan = CanvasScan::default();
                    let mut budget = usize::MAX;
                    scan.advance(&vegetation, names, &mut budget);
                    scan.layers
                }
                CanvasSource::Live(scan) => scan.layers,
            };
            for layer in layers {
                let editable = !layer.legacy_output && !layer.locked && canvas.terrain.as_ref()
                    .is_none_or(|terrain| !frozen_members.contains(&(terrain, layer.id.as_str())));
                references.usages.push(Usage { scene: entry.id.clone(), terrain: canvas.terrain.clone(),
                    id: layer.id, index: layer.index, legacy_output: layer.legacy_output, editable, label: layer.label,
                    location: format!("{} / {}", canvas.name, sources.name) });
            }
        }
        if referenced { references.scenes.push(format!("{}({})", sources.name, entry.id)); }
    }
    Ok(references)
}
