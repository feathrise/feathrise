//! 场景树借用正式作者层定义列出冷来源，不读取像素、密度和几何。

use crate::{authoring::EditorSceneDraft, ui::scene_context_menu::SceneObjectKey};
use bevy::{asset::{AssetPath, LoadState}, prelude::*, tasks::{AsyncComputeTaskPool, Task, futures::check_ready}};
use feathrise_scene_content::{
    SCENE_SCHEMA_VERSION, SCENE_SURFACE_SCHEMA_VERSION, SceneId, SceneSurfaceAsset,
    SceneTerrainObject, SceneVegetationAsset,
};

#[derive(bevy::ecs::system::SystemParam)]
pub(crate) struct VegetationCatalogAssets<'w> {
    pub(crate) server: Option<Res<'w, AssetServer>>,
    definitions: Option<Res<'w, Assets<SceneVegetationAsset>>>,
    surfaces: Option<Res<'w, Assets<SceneSurfaceAsset>>>,
}

impl VegetationCatalogAssets<'_> {
    pub(super) fn vegetation(&self) -> LayerCatalogAssets<'_, SceneVegetationAsset> {
        LayerCatalogAssets::new(self.server.as_deref(), self.definitions.as_ref())
    }

    pub(super) fn surface(&self) -> LayerCatalogAssets<'_, SceneSurfaceAsset> {
        LayerCatalogAssets::new(self.server.as_deref(), self.surfaces.as_ref())
    }

    pub(crate) fn row_definition<'a>(&'a self, draft: &'a EditorSceneDraft, key: &SceneObjectKey) -> Option<&'a SceneVegetationAsset> {
        let SceneObjectKey::Vegetation { terrain, cold, .. } = key else { return None; };
        let Some((index, asset)) = cold else { return super::inventory::vegetation_source(draft, terrain.as_ref()); };
        let owner = draft.manifest.terrains.as_ref()?.get(*index)
            .filter(|owner| terrain.as_ref() == Some(&owner.id))?;
        let catalog = self.vegetation().definition(draft, owner, *asset)??;
        Some(parked_vegetation(draft, owner).unwrap_or(catalog))
    }

    pub(crate) fn surface_row_definition<'a>(
        &'a self, draft: &'a EditorSceneDraft, key: &SceneObjectKey,
    ) -> Option<&'a SceneSurfaceAsset> {
        let SceneObjectKey::Surface { terrain, cold, .. } = key else { return None; };
        let Some((index, asset)) = cold else {
            return super::inventory::surface_source(draft, terrain.as_ref());
        };
        let owner = draft.manifest.terrains.as_ref()?.get(*index)
            .filter(|owner| terrain.as_ref() == Some(&owner.id))?;
        let catalog = self.surface().definition(draft, owner, *asset)?;
        super::inventory::resident_surface(draft, owner).unwrap_or(catalog)
    }
}

pub(super) trait LayerDefinition: Asset {
    fn path(source: &SceneTerrainObject) -> Option<&str>;
    fn belongs_to(&self, scene: &SceneId) -> bool;
}

impl LayerDefinition for SceneVegetationAsset {
    fn path(source: &SceneTerrainObject) -> Option<&str> { source.vegetation_path.as_deref() }
    fn belongs_to(&self, scene: &SceneId) -> bool {
        self.scene_id == *scene && self.schema_version == SCENE_SCHEMA_VERSION
    }
}

impl LayerDefinition for SceneSurfaceAsset {
    fn path(source: &SceneTerrainObject) -> Option<&str> { source.surface_path.as_deref() }
    fn belongs_to(&self, scene: &SceneId) -> bool {
        self.scene_id == *scene && self.schema_version == SCENE_SURFACE_SCHEMA_VERSION
    }
}

pub(super) struct LayerCatalogAssets<'a, A: LayerDefinition> {
    server: Option<&'a AssetServer>,
    definitions: Option<&'a Assets<A>>,
    changed: bool,
}

impl<'a, A: LayerDefinition> LayerCatalogAssets<'a, A> {
    fn new(server: Option<&'a AssetServer>, definitions: Option<&'a Res<Assets<A>>>) -> Self {
        Self {
            server,
            definitions: definitions.map(|definitions| &**definitions),
            changed: definitions.is_some_and(DetectChanges::is_changed),
        }
    }

    /// 外层校验句柄仍属于当前路径，内层资源可能尚未加载。已驻留的完整画布可提供自己的定义。
    fn definition(
        &self, draft: &EditorSceneDraft, source: &SceneTerrainObject, id: AssetId<A>,
    ) -> Option<Option<&'a A>> {
        let path = AssetPath::from_path(A::path(source)?.as_ref());
        let handle = self.server?.get_handle::<A>(path)?;
        if handle.id() != id { return None; }
        Some(self.definitions?.get(id).filter(|asset| asset.belongs_to(&draft.scene_id)))
    }
}

pub(super) fn parked_vegetation<'a>(draft: &'a EditorSceneDraft, terrain: &SceneTerrainObject) -> Option<&'a SceneVegetationAsset> {
    draft.terrain_documents.values.get(&terrain.id)
        .filter(|canvas| canvas.vegetation_only && canvas.identity.as_ref()
            .is_some_and(|identity| identity.definition.as_ref() == terrain))?.vegetation.as_ref()
}

pub(super) struct PrivateLayerCatalog<A: LayerDefinition> {
    handles: Vec<Option<Handle<A>>>,
    pending: Option<Handle<A>>,
    retiring: Option<Task<()>>,
    pub(super) revision: u64,
}

impl<A: LayerDefinition> Default for PrivateLayerCatalog<A> {
    fn default() -> Self {
        Self { handles: Vec::new(), pending: None, retiring: None, revision: 0 }
    }
}

impl<A: LayerDefinition> PrivateLayerCatalog<A> {
    pub(super) fn reset(&mut self) -> bool {
        if self.retiring.as_mut().and_then(check_ready).is_some() {
            self.retiring = None;
        }
        if self.retiring.is_some() { return false; }
        if !self.handles.is_empty() {
            let old = std::mem::take(&mut self.handles);
            self.retiring = Some(AsyncComputeTaskPool::get().spawn(async move { drop(old) }));
        }
        // 上一场景未完成的文件仍占用请求槽，直到资产系统报告真实完成。
        self.revision = self.revision.wrapping_add(1);
        true
    }

    pub(super) fn sync(
        &mut self, draft: &EditorSceneDraft, assets: LayerCatalogAssets<'_, A>,
    ) {
        let (Some(server), Some(definitions), Some(objects)) =
            (assets.server, assets.definitions, &draft.manifest.terrains) else { return; };
        if assets.changed { self.revision = self.revision.wrapping_add(1); }
        if let Some(handle) = self.pending.as_ref() {
            if !matches!(server.get_load_state(handle.id()), Some(LoadState::Loaded | LoadState::Failed(_))) {
                return;
            }
            self.pending = None;
        }
        let start = self.handles.len();
        // 正式地形已有的定义句柄直接共用。未请求的文件只保留一份在途加载。
        let end = (start + crate::ui::gltf_browser::MAX_GLTF_ASSET_DEMAND_PATHS_PER_FRAME).min(objects.len());
        for object in &objects[start..end] {
            let handle = A::path(object).map(|path| {
                let path = AssetPath::from_path(path.as_ref());
                server.get_handle(path.clone()).unwrap_or_else(|| server.load(path.into_owned()))
            });
            if let Some(handle) = &handle
                && definitions.get(handle).is_none()
                && !matches!(server.get_load_state(handle.id()), Some(LoadState::Failed(_)))
            {
                self.pending = Some(handle.clone());
            }
            self.handles.push(handle);
            if self.pending.is_some() { break; }
        }
        if start != self.handles.len() { self.revision = self.revision.wrapping_add(1); }
    }

    pub(super) fn get<'a>(
        &self, draft: &EditorSceneDraft, terrain: &SceneTerrainObject, index: usize, assets: LayerCatalogAssets<'a, A>,
    ) -> Option<(AssetId<A>, Option<&'a A>)> {
        let id = self.handles.get(index)?.as_ref()?.id();
        Some((id, assets.definition(draft, terrain, id)?))
    }
}
