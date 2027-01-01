//! 场景树根和独显只更改作者眼睛，按当前地图身份发布完整地形集合。

use crate::ui::scene_context_menu::SceneObjectAccess;
use bevy::{prelude::*, tasks::AsyncComputeTaskPool};
use feathrise_scene_content::{SceneWaterAsset, TerrainId};
use std::{collections::{BTreeMap, BTreeSet}, sync::Arc};

use super::{AuthorLayerCategory, LayerCategoryVisibility, catalog::VegetationCatalogAssets, inventory::LayerInventory};
use crate::{
    authoring::{EditorAuthoringSession, EditorSceneDraft, placement_deletion::PlacementDeletionIdentity,
        terrain_documents::root_water},
    resources::SceneEditorState,
    ui::{scene_context_menu::{SceneObjectKey, SceneObjectTarget}, terrain_objects::TerrainObjectsEditorState},
};

#[derive(Clone, Copy)]
pub(crate) enum SceneLayerEyeTarget {
    All(bool), // bool 为隐藏标志，与普通眼睛一致。
    Isolate,
    ShowMember, // 根隐藏后直接打开一只单项眼睛，只影响该作者分类。
}

#[derive(Resource, Default)]
pub(crate) struct SceneLayerEyesRequest(pub Option<(SceneObjectTarget, SceneLayerEyeTarget)>);

#[derive(Default)]
struct TerrainEyePlan {
    sets: [BTreeSet<TerrainId>; 2],
    next: usize,
}

#[derive(Default)]
struct LayerEyePlan {
    source: usize,
    index: usize,
    water: BTreeMap<Option<TerrainId>, BTreeSet<String>>,
    vegetation: BTreeMap<Option<TerrainId>, Arc<BTreeSet<String>>>,
}

pub(super) struct PendingEyes {
    target: SceneObjectTarget,
    command: SceneLayerEyeTarget,
    document: PlacementDeletionIdentity,
    terrain_revision: u64,
    layer_revisions: (u64, u64),
    terrains: TerrainEyePlan,
    items: LayerEyePlan,
}

enum LayerLeaf<'a> {
    Water(Option<&'a TerrainId>, &'a str),
    Vegetation(Option<&'a TerrainId>, &'a str),
}

impl LayerLeaf<'_> {
    fn from(key: &SceneObjectKey) -> Option<LayerLeaf<'_>> {
        match key {
            SceneObjectKey::Water { kind: crate::types::WaterAuthoringFeatureKind::StillWater, terrain, id, .. } =>
                Some(LayerLeaf::Water(terrain.as_ref(), id)),
            SceneObjectKey::Vegetation { output: false, terrain, id, .. } =>
                Some(LayerLeaf::Vegetation(terrain.as_ref(), id)),
            _ => None,
        }
    }
}

impl LayerEyePlan {
    fn advance(
        &mut self, leaf: LayerLeaf<'_>, draft: &EditorSceneDraft, inventory: &LayerInventory,
        assets: &VegetationCatalogAssets, water: Option<&Assets<SceneWaterAsset>>,
    ) -> bool {
        let terrains = draft.manifest.terrains.as_deref();
        // SDK 预览使用按真实来源登记的隐藏集。只在从整类恢复单项时按原轻量预算准备差额。
        for _ in 0..super::super::gltf_browser::MAX_GLTF_ENTRY_ROWS_PER_FRAME {
            let terrain_index = self.source.checked_sub(1);
            let owner = terrain_index.and_then(|index| terrains?.get(index));
            if terrain_index.is_some() && owner.is_none() { return true; }
            let terrain = owner.map(|owner| &owner.id);
            let id = match leaf {
                LayerLeaf::Water(..) => root_water::listed_source(draft, terrain).or_else(|| {
                    let path = owner?.water_path.as_ref()?;
                    let handle = assets.server.as_ref()?.get_handle::<SceneWaterAsset>(bevy::asset::AssetPath::from_path(path.as_ref()))?;
                    water?.get(&handle)
                }).and_then(|source| source.layers.get(self.index)).map(|item| item.id.as_str()),
                LayerLeaf::Vegetation(..) => inventory.vegetation_at(draft, terrain_index, Some(assets)).0
                    .and_then(|definition| definition.authoring.as_ref())
                    .and_then(|authoring| authoring.layers.get(self.index)).map(|item| item.id.as_str()),
            };
            let Some(id) = id else { self.source += 1; self.index = 0; continue; };
            match leaf {
                LayerLeaf::Water(owner, selected) if terrain != owner || id != selected => {
                    self.water.entry(terrain.cloned()).or_default().insert(id.to_owned());
                }
                LayerLeaf::Vegetation(owner, selected) if terrain != owner || id != selected => {
                    Arc::make_mut(self.vegetation.entry(terrain.cloned()).or_default()).insert(id.to_owned());
                }
                _ => {}
            }
            self.index += 1;
        }
        false
    }
}

pub(super) fn apply(
    mut incoming: ResMut<SceneLayerEyesRequest>,
    mut pending: Local<Option<PendingEyes>>,
    session: Res<EditorAuthoringSession>,
    mut editor: ResMut<SceneEditorState>,
    mut terrain: ResMut<TerrainObjectsEditorState>,
    mut categories: ResMut<LayerCategoryVisibility>,
    inventory: Res<LayerInventory>,
    assets: VegetationCatalogAssets,
    water: Option<Res<Assets<SceneWaterAsset>>>,
) {
    if let Some((target, command)) = incoming.0.take() {
        if let Some(old) = pending.take() {
            AsyncComputeTaskPool::get().spawn(async move { drop(old); }).detach();
        }
        *pending = Some(PendingEyes {
            target, command, document: session.placement_deletions.identity(),
            terrain_revision: session.terrain_revision,
            layer_revisions: (session.water_revision, session.vegetation_structure_revision),
            terrains: TerrainEyePlan::default(), items: LayerEyePlan::default(),
        });
    }
    let Some(mut work) = pending.take() else { return; };
    // 摆放和地形共享同一次界面手势；摆放眼睛提交会推进作者总修订，地形只冻结自己的结构。
    work.target.revision = session.revision;
    let live = work.document.matches(&session.placement_deletions)
        && work.terrain_revision == session.terrain_revision
        && work.layer_revisions == (session.water_revision, session.vegetation_structure_revision)
        && work.target.current(&editor, &session);
    let Some(draft) = session.draft.as_ref().filter(|draft| {
        if !live { return false; }
        // 冷来源可能在保持同一文件路径时热替换，必须复验真正被点中的作者层。
        if let SceneObjectKey::Vegetation { index, id, output: false, cold: Some(_), .. } = &work.target.key {
            return assets.row_definition(draft, &work.target.key)
                .and_then(|definition| definition.authoring.as_ref())
                .and_then(|authoring| authoring.layers.get(*index))
                .is_some_and(|layer| layer.id == *id);
        }
        true
    }) else {
        AsyncComputeTaskPool::get().spawn(async move { drop(work); }).detach();
        return;
    };
    if terrain.scene_id.as_ref() != Some(&draft.scene_id) {
        *pending = Some(work); // 原地形面板须先完成场景交接，否则会清除新眼睛集合。
        return;
    }
    let root_command = !matches!(work.command, SceneLayerEyeTarget::ShowMember);
    let except = match (&work.command, &work.target.key) {
        (SceneLayerEyeTarget::Isolate, SceneObjectKey::Terrain { id, .. }) => Some(id),
        _ => None,
    };
    if root_command && !matches!(work.command, SceneLayerEyeTarget::All(false)) {
        let count = draft.manifest.terrains.as_ref()
            .map_or_else(|| usize::from(!draft.manifest.terrain.is_empty()), |terrains| terrains.len());
        let end = (work.terrains.next + super::super::gltf_browser::MAX_GLTF_ENTRY_ROWS_PER_FRAME).min(count);
        let legacy = TerrainId::legacy();
        for index in work.terrains.next..end {
            let id = draft.manifest.terrains.as_ref().map_or(&legacy, |terrains| &terrains[index].id);
            if except != Some(id) {
                for set in &mut work.terrains.sets { set.insert(id.clone()); }
            }
        }
        work.terrains.next = end;
        if end < count {
            *pending = Some(work);
            return;
        }
    }
    let leaf = LayerLeaf::from(&work.target.key)
        .filter(|_| !matches!(work.command, SceneLayerEyeTarget::All(_)));
    let single_vegetation = matches!(leaf, Some(LayerLeaf::Vegetation(..)));
    let single_water = matches!(leaf, Some(LayerLeaf::Water(..)));
    if let Some(leaf) = leaf && !work.items.advance(leaf, draft, &inventory, &assets, water.as_deref()) {
        *pending = Some(work);
        return;
    }
    let scene = &draft.scene_id;
    let hidden = match work.command {
        SceneLayerEyeTarget::All(hidden) => [hidden; 2],
        SceneLayerEyeTarget::Isolate => match work.target.key {
            SceneObjectKey::AuthorCategory(AuthorLayerCategory::Water) | SceneObjectKey::Water { .. } => [false, true],
            SceneObjectKey::AuthorCategory(AuthorLayerCategory::Vegetation) | SceneObjectKey::Vegetation { .. } => [true, false],
            _ => [true; 2],
        },
        SceneLayerEyeTarget::ShowMember => [false; 2],
    };
    if root_command {
        categories.set_categories(scene, hidden);
        categories.set_subscenes_hidden(scene, !matches!(work.command, SceneLayerEyeTarget::All(false)));
    }
    else { categories.reveal_root_member(scene, single_vegetation); }
    let old_water = (root_command || single_water).then(|| {
        categories.set_still_only(scene, single_water);
        categories.replace_water_eyes(scene, Arc::new(work.items.water))
    }).flatten();
    let old_vegetation = (root_command || single_vegetation)
        .then(|| editor.vegetation_visibility.replace_scene(scene, work.items.vegetation)).flatten();
    let old_terrain = root_command.then(|| {
        let [next_ui, next_hidden] = work.terrains.sets;
        (
            std::mem::replace(&mut terrain.hidden, next_ui),
            std::mem::replace(&mut editor.terrain_hidden, Arc::new(next_hidden)),
        )
    });
    if old_terrain.as_ref().is_some_and(|(old, _)| !old.is_empty()) || old_water.is_some() || old_vegetation.is_some() {
        AsyncComputeTaskPool::get().spawn(async move { drop((old_terrain, old_water, old_vegetation)); }).detach();
    }
}
