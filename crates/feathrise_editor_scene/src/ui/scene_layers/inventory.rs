//! 场景树按场景根及地形清单顺序索引作者层定义，只缓存各来源的行数区间。

use super::{
    catalog::{PrivateLayerCatalog, VegetationCatalogAssets, parked_vegetation},
    types::AuthorLayerCategory,
};
use bevy::{asset::AssetId, prelude::Resource};
use crate::authoring::{EditorAuthoringSession, EditorSceneDraft, terrain_documents::{root_vegetation, root_water}};
use feathrise_scene_content::{SceneId, SceneSurfaceAsset, SceneTerrainObject, SceneVegetationAsset, TerrainId};
use std::collections::BTreeMap;

#[derive(Clone, Copy)]
struct SourceEnd {
    terrain_index: Option<usize>,
    end: usize,
}

#[derive(Default)]
struct Sources {
    water: Vec<SourceEnd>,
    vegetation: Vec<SourceEnd>,
    surface: Vec<SourceEnd>,
    terrain_indices: BTreeMap<TerrainId, usize>,
}

impl Sources {
    fn add(&mut self, draft: &EditorSceneDraft, terrain_index: Option<usize>,
        vegetation: Option<&SceneVegetationAsset>, surface: Option<&SceneSurfaceAsset>) {
        let terrain = terrain_index.map(|index| &draft.manifest.terrains.as_ref().unwrap()[index]);
        let id = terrain.map(|terrain| &terrain.id);
        if let Some((id, index)) = id.zip(terrain_index) { self.terrain_indices.insert(id.clone(), index); }
        let append = |ends: &mut Vec<SourceEnd>, count| {
            if count > 0 {
                let end = ends.last().map_or(0, |last| last.end) + count;
                ends.push(SourceEnd { terrain_index, end });
            }
        };
        if terrain.is_none_or(|terrain| complete_canvas(draft, terrain)) {
            append(&mut self.water, root_water::listed_source(draft, id).map_or(0, root_water::feature_count));
        }
        append(&mut self.vegetation, vegetation.map_or(0, |vegetation| {
            vegetation.authoring.as_ref().map_or(vegetation.layers.len(), |authoring| authoring.layers.len())
        }));
        append(&mut self.surface, surface.map_or(0, |surface| surface.layers.len()));
    }
}

fn complete_canvas(draft: &EditorSceneDraft, terrain: &SceneTerrainObject) -> bool {
    let store = &draft.terrain_documents;
    !store.detached && (store.active.as_ref().is_some_and(|active| active.definition.as_ref() == terrain)
        || store.values.get(&terrain.id).filter(|canvas| !canvas.vegetation_only)
            .and_then(|canvas| canvas.identity.as_ref()).is_some_and(|identity| identity.definition.as_ref() == terrain))
}

/// 根植被可能已停放，私有图层则由其稳定地形 ID 解引用。
pub(in crate::ui) fn vegetation_source<'a>(
    draft: &'a EditorSceneDraft, terrain: Option<&TerrainId>,
) -> Option<&'a SceneVegetationAsset> {
    let Some(id) = terrain else { return root_vegetation::source(draft)?.vegetation; };
    let store = &draft.terrain_documents;
    if store.detached { return None; }
    if store.active.as_ref().is_some_and(|active| &active.definition.id == id) {
        draft.vegetation.as_ref()
    } else {
        store.values.get(id).filter(|canvas| !canvas.vegetation_only)?.vegetation.as_ref()
    }
}

/// 地表属于各自的完整地形画布；只有旧清单的唯一画布属于场景根。
pub(in crate::ui) fn surface_source<'a>(
    draft: &'a EditorSceneDraft, terrain: Option<&TerrainId>,
) -> Option<&'a SceneSurfaceAsset> {
    let Some(id) = terrain else {
        return draft.surface.as_ref().filter(|_| draft.manifest.terrains.is_none() && !draft.terrain_documents.detached);
    };
    surface_canvas(draft, id)?.1
}

/// 同一地表来源可沿用作者层，即使所属网格刚改名或移动。外层存在表示完整画布，空定义仍覆盖磁盘。
pub(super) fn resident_surface<'a>(
    draft: &'a EditorSceneDraft, terrain: &SceneTerrainObject,
) -> Option<Option<&'a SceneSurfaceAsset>> {
    let (owner, surface) = surface_canvas(draft, &terrain.id)?;
    (owner.surface_path == terrain.surface_path).then_some(surface)
}

fn surface_canvas<'a>(draft: &'a EditorSceneDraft, id: &TerrainId)
    -> Option<(&'a SceneTerrainObject, Option<&'a SceneSurfaceAsset>)> {
    let store = &draft.terrain_documents;
    if store.detached { return None; }
    if let Some(active) = store.active.as_ref().filter(|active| &active.definition.id == id) {
        return Some((active.definition.as_ref(), draft.surface.as_ref()));
    }
    let parked = store.values.get(id).filter(|canvas| !canvas.vegetation_only)?;
    let owner = parked.identity.as_ref()?.definition.as_ref();
    (&owner.id == id).then_some((owner, parked.surface.as_ref()))
}

#[derive(PartialEq, Eq)]
struct Identity {
    manifest: Option<(usize, usize)>,
    revisions: (u64, u64, u64, u64),
    private_canvases: usize,
    catalog_revisions: (u64, u64),
    // 地表笔划只更新像素；计数索引仅在活动层数或来源身份变化时需要重建。
    active_surface_count: Option<usize>,
}

#[derive(Default)]
struct Build {
    sources: Sources,
    next: usize,
}

#[derive(Resource, Default)]
pub(in crate::ui) struct LayerInventory {
    scene: Option<SceneId>,
    identity: Option<Identity>,
    published: Sources,
    build: Option<Build>,
    vegetation_catalog: PrivateLayerCatalog<SceneVegetationAsset>,
    surface_catalog: PrivateLayerCatalog<SceneSurfaceAsset>,
    generation: u64,
}

impl LayerInventory {
    pub(in crate::ui) fn generation(&self) -> u64 { self.generation }

    /// 只按作者数据修订换代，逐帧处理来源元数据。换画布期间沿用上一完整区间，行身份按来源重新核对。
    pub(super) fn sync(&mut self, session: &EditorAuthoringSession, draft: &EditorSceneDraft,
        assets: Option<&VegetationCatalogAssets>) {
        let manifest = draft.manifest.terrains.as_ref().map(|objects| (objects.as_ptr() as usize, objects.len()));
        let scene_changed = self.scene.as_ref() != Some(&draft.scene_id);
        let scope_changed = scene_changed || self.identity.as_ref().is_none_or(|old| old.manifest != manifest);
        if scope_changed {
            self.published = Sources::default();
            self.published.add(draft, None, vegetation_source(draft, None), surface_source(draft, None));
            let vegetation_ready = self.vegetation_catalog.reset();
            let surface_ready = self.surface_catalog.reset();
            if !vegetation_ready || !surface_ready { return; }
        }
        if let Some(assets) = assets {
            self.vegetation_catalog.sync(draft, assets.vegetation());
            self.surface_catalog.sync(draft, assets.surface());
        }
        let identity = Identity {
            manifest,
            revisions: (session.terrain_revision, session.water_revision,
                session.vegetation_structure_revision, session.vegetation_compiled_structure_revision),
            private_canvases: draft.terrain_documents.values.len()
                + usize::from(draft.terrain_documents.active.is_some()),
            catalog_revisions: (self.vegetation_catalog.revision, self.surface_catalog.revision),
            active_surface_count: draft.surface.as_ref().map(|surface| surface.layers.len()),
        };
        if scene_changed || self.identity.as_ref() != Some(&identity) {
            if scene_changed { self.scene = Some(draft.scene_id.clone()); }
            self.identity = Some(identity);
            self.build = Some(Build::default());
        }
        let Some(build) = self.build.as_mut() else { return; };
        let source_count = 1 + draft.manifest.terrains.as_ref().map_or(0, |objects| objects.len());
        // 沿用场景树轻量行投影额度。每项只核对一个地形并读数组长度，像素及层级数据不进入缓存。
        let end = source_count.min(build.next + crate::ui::gltf_browser::MAX_GLTF_ENTRY_ROWS_PER_FRAME);
        for index in build.next..end {
            let source = index.checked_sub(1);
            let (vegetation, _) = vegetation_at(&self.vegetation_catalog, draft, source, assets);
            let (surface, _) = surface_at(&self.surface_catalog, draft, source, assets);
            build.sources.add(draft, source, vegetation, surface);
        }
        build.next = end;
        if end == source_count {
            self.published = self.build.take().unwrap().sources;
            self.generation = self.generation.wrapping_add(1);
        }
    }

    pub(super) fn vegetation_at<'a>(&self, draft: &'a EditorSceneDraft, source: Option<usize>,
        assets: Option<&'a VegetationCatalogAssets<'_>>)
        -> (Option<&'a SceneVegetationAsset>, Option<(usize, AssetId<SceneVegetationAsset>)>) {
        vegetation_at(&self.vegetation_catalog, draft, source, assets)
    }

    /// 定位沿用树的来源索引，等待冷资产就绪后才用当前定义解析作者层下标。
    pub(in crate::ui) fn vegetation_for_location<'a>(&self, draft: &'a EditorSceneDraft,
        terrain: Option<&TerrainId>, assets: &'a VegetationCatalogAssets<'_>)
        -> Result<Option<&'a SceneVegetationAsset>, &'static str> {
        let missing = "该植被画布已不可用";
        let Some(id) = terrain else { return vegetation_source(draft, None).map(Some).ok_or(missing); };
        if self.scene.as_ref() != Some(&draft.scene_id) || self.build.is_some() { return Ok(None); }
        let Some(index) = self.published.terrain_indices.get(id).copied() else { return Err(missing); };
        let Some(terrain) = draft.manifest.terrains.as_ref().and_then(|objects| objects.get(index))
            .filter(|terrain| &terrain.id == id) else { return Ok(None); };
        if let (Some(asset), _) = self.vegetation_at(draft, Some(index), Some(assets)) { return Ok(Some(asset)); }
        if complete_canvas(draft, terrain) { return Err(missing); }
        let Some(path) = terrain.vegetation_path.as_ref() else { return Err(missing); };
        if let Some(server) = assets.server.as_deref()
            && let Some(handle) = server.get_handle::<SceneVegetationAsset>(bevy::asset::AssetPath::from_path(path.as_ref()))
            && matches!(server.get_load_state(handle.id()), Some(bevy::asset::LoadState::Failed(_)))
        {
            return Err(missing);
        }
        Ok(None)
    }

    pub(super) fn surface_at<'a>(&self, draft: &'a EditorSceneDraft, source: Option<usize>,
        assets: Option<&'a VegetationCatalogAssets<'_>>)
        -> (Option<&'a SceneSurfaceAsset>, Option<(usize, AssetId<SceneSurfaceAsset>)>) {
        surface_at(&self.surface_catalog, draft, source, assets)
    }

    pub(super) fn count(&self, category: AuthorLayerCategory) -> usize {
        self.sources(category).last().map_or(0, |source| source.end)
    }

    pub(super) fn source(&self, category: AuthorLayerCategory, flat_index: usize) -> Option<(Option<usize>, usize)> {
        let sources = self.sources(category);
        let index = sources.partition_point(|source| source.end <= flat_index);
        Some((sources.get(index)?.terrain_index,
            flat_index - index.checked_sub(1).map_or(0, |prev| sources[prev].end)))
    }

    /// 用已发布的来源索引反查一行，定位时不扫描其他网格或作者层。
    pub(super) fn flat_index(&self, category: AuthorLayerCategory, terrain: Option<&TerrainId>, index: usize) -> Option<usize> {
        let terrain_index = match terrain {
            Some(id) => Some(*self.published.terrain_indices.get(id)?),
            None => None,
        };
        let sources = self.sources(category);
        let source = sources.binary_search_by_key(&terrain_index, |entry| entry.terrain_index).ok()?;
        let start = source.checked_sub(1).map_or(0, |previous| sources[previous].end);
        (index < sources[source].end - start).then_some(start + index)
    }

    fn sources(&self, category: AuthorLayerCategory) -> &[SourceEnd] {
        match category {
            AuthorLayerCategory::Water => &self.published.water,
            AuthorLayerCategory::Vegetation => &self.published.vegetation,
            AuthorLayerCategory::Surface => &self.published.surface,
            AuthorLayerCategory::Boundary => &[], // 空气墙直属场景，列表下标直接对应作者文档。
        }
    }
}

fn vegetation_at<'a>(
    catalog: &PrivateLayerCatalog<SceneVegetationAsset>, draft: &'a EditorSceneDraft, index: Option<usize>,
    assets: Option<&'a VegetationCatalogAssets<'_>>,
) -> (Option<&'a SceneVegetationAsset>, Option<(usize, AssetId<SceneVegetationAsset>)>) {
    let Some(index) = index else { return (vegetation_source(draft, None), None); };
    let Some(terrain) = draft.manifest.terrains.as_ref().and_then(|objects| objects.get(index))
        .filter(|_| !draft.terrain_documents.detached) else { return (None, None); };
    if complete_canvas(draft, terrain) {
        return (vegetation_source(draft, Some(&terrain.id)), None);
    }
    let Some((id, Some(definition))) = assets.and_then(|assets| catalog.get(draft, terrain, index, assets.vegetation()))
        else { return (None, None); };
    (Some(parked_vegetation(draft, terrain).unwrap_or(definition)), Some((index, id)))
}

fn surface_at<'a>(
    catalog: &PrivateLayerCatalog<SceneSurfaceAsset>, draft: &'a EditorSceneDraft, index: Option<usize>,
    assets: Option<&'a VegetationCatalogAssets<'_>>,
) -> (Option<&'a SceneSurfaceAsset>, Option<(usize, AssetId<SceneSurfaceAsset>)>) {
    let Some(index) = index else { return (surface_source(draft, None), None); };
    let Some(terrain) = draft.manifest.terrains.as_ref().and_then(|objects| objects.get(index))
        .filter(|_| !draft.terrain_documents.detached) else { return (None, None); };
    // 编辑中画布优先，网格定义变化时仍保留冷行身份，由原作者流程重新核对后再切换。
    let resident = resident_surface(draft, terrain);
    if complete_canvas(draft, terrain) {
        return (resident.flatten(), None);
    }
    let Some((id, definition)) = assets.and_then(|assets| catalog.get(draft, terrain, index, assets.surface()))
        else { return (None, None); };
    (resident.unwrap_or(definition), Some((index, id)))
}
