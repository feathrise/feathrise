//! 普通点击只发布当前帧的稳定对象身份，由菜单共用的唯一选择出口收口。

use bevy::prelude::*;
use feathrise_scene_content::{SceneId, TerrainId};
use std::{collections::{BTreeMap, BTreeSet, HashMap}, sync::Arc};

#[derive(Resource, Default)]
pub(crate) struct SceneLayerSelection(pub Option<crate::ui::scene_context_menu::SceneObjectTarget>);

/// 成员眼睛仅影响编辑器会话，按场景内的来源和稳定层 ID 隔离。
pub(crate) type LayerEyes = Arc<BTreeMap<Option<TerrainId>, BTreeSet<String>>>;

#[derive(Default)]
struct LayerEyesByScene {
    scenes: HashMap<SceneId, LayerEyes>,
    revision: u64,
}

impl LayerEyesByScene {
    fn hidden(&self, scene: &SceneId, terrain: Option<&TerrainId>, id: &str) -> bool {
        self.scenes.get(scene).and_then(|sources| sources.get(&terrain.cloned())).is_some_and(|ids| ids.contains(id))
    }

    fn set_hidden(&mut self, scene: &SceneId, terrain: Option<&TerrainId>, id: &str, hidden: bool) {
        if self.hidden(scene, terrain, id) == hidden { return; }
        let sources = Arc::make_mut(self.scenes.entry(scene.clone()).or_default());
        let terrain = terrain.cloned();
        if hidden {
            sources.entry(terrain).or_default().insert(id.to_owned());
        } else if let Some(ids) = sources.get_mut(&terrain) {
            ids.remove(id);
            if ids.is_empty() { sources.remove(&terrain); }
        }
        if sources.is_empty() { self.scenes.remove(scene); }
        self.revision = self.revision.wrapping_add(1);
    }
}

#[derive(Resource, Default)]
pub(crate) struct LayerCategoryVisibility {
    categories: HashMap<SceneId, [bool; 2]>,
    from_root: HashMap<SceneId, [bool; 2]>,
    still_only: BTreeSet<SceneId>,
    hidden_subscenes: BTreeSet<SceneId>,
    water: LayerEyesByScene,
    surface: LayerEyesByScene,
}

impl LayerCategoryVisibility {
    pub(crate) fn hidden(&self, scene: &SceneId, vegetation: bool) -> bool {
        self.categories.get(scene).is_some_and(|flags| flags[usize::from(vegetation)])
    }

    pub(super) fn toggle(&mut self, scene: &SceneId, vegetation: bool) {
        let flags = self.categories.entry(scene.clone()).or_default();
        flags[usize::from(vegetation)] ^= true;
        if *flags == [false; 2] { self.categories.remove(scene); }
        self.clear_root_flag(scene, vegetation);
    }

    pub(super) fn set_categories(&mut self, scene: &SceneId, hidden: [bool; 2]) {
        if hidden == [false; 2] {
            self.categories.remove(scene);
            self.from_root.remove(scene);
        } else {
            self.categories.insert(scene.clone(), hidden);
            self.from_root.insert(scene.clone(), hidden);
        }
    }

    pub(crate) fn root_hides(&self, scene: &SceneId, vegetation: bool) -> bool {
        self.from_root.get(scene).is_some_and(|flags| flags[usize::from(vegetation)])
    }

    fn clear_root_flag(&mut self, scene: &SceneId, vegetation: bool) {
        if let Some(flags) = self.from_root.get_mut(scene) {
            flags[usize::from(vegetation)] = false;
            if *flags == [false; 2] { self.from_root.remove(scene); }
        }
    }

    pub(super) fn reveal_root_member(&mut self, scene: &SceneId, vegetation: bool) {
        if self.root_hides(scene, vegetation) { self.toggle(scene, vegetation); }
    }

    pub(super) fn set_still_only(&mut self, scene: &SceneId, only: bool) {
        let changed = if only { self.still_only.insert(scene.clone()) } else { self.still_only.remove(scene) };
        if changed { self.water.revision = self.water.revision.wrapping_add(1); }
    }

    pub(crate) fn still_only(&self, scene: &SceneId) -> bool { self.still_only.contains(scene) }

    pub(super) fn set_subscenes_hidden(&mut self, scene: &SceneId, hidden: bool) {
        if hidden { self.hidden_subscenes.insert(scene.clone()); }
        else { self.hidden_subscenes.remove(scene); }
    }

    pub(crate) fn subscenes_hidden(&self, scene: &SceneId) -> bool { self.hidden_subscenes.contains(scene) }

    pub(super) fn replace_water_eyes(&mut self, scene: &SceneId, eyes: LayerEyes) -> Option<LayerEyes> {
        if eyes.is_empty() && !self.water.scenes.contains_key(scene) { return None; }
        self.water.revision = self.water.revision.wrapping_add(1);
        if eyes.is_empty() { self.water.scenes.remove(scene) }
        else { self.water.scenes.insert(scene.clone(), eyes) }
    }

    pub(crate) fn water_hidden(&self, scene: &SceneId, terrain: Option<&TerrainId>, id: &str) -> bool {
        self.water.hidden(scene, terrain, id)
    }

    pub(crate) fn water_eyes(&self, scene: &SceneId) -> Option<&LayerEyes> { self.water.scenes.get(scene) }
    pub(crate) fn water_revision(&self) -> u64 { self.water.revision }

    /// 图层眼睛按完整来源绑定，删除后释放 ID 对应的本地眼睛状态。
    pub(crate) fn set_water_hidden(&mut self, scene: &SceneId, terrain: Option<&TerrainId>, id: &str, hidden: bool) {
        self.water.set_hidden(scene, terrain, id, hidden);
    }

    pub(crate) fn surface_hidden(&self, scene: &SceneId, terrain: Option<&TerrainId>, id: &str) -> bool {
        self.surface.hidden(scene, crate::authoring::layer_categories::surface_layer_owner(terrain), id)
    }

    pub(crate) fn surface_eyes(&self, scene: &SceneId) -> Option<&LayerEyes> { self.surface.scenes.get(scene) }
    pub(crate) fn surface_revision(&self) -> u64 { self.surface.revision }

    pub(crate) fn set_surface_hidden(&mut self, scene: &SceneId, terrain: Option<&TerrainId>, id: &str, hidden: bool) {
        self.surface.set_hidden(scene, crate::authoring::layer_categories::surface_layer_owner(terrain), id, hidden);
    }
}

/// 分类折叠属于场景树界面会话，画布和作者修订换代不会重置。
#[derive(Resource, Default)]
pub(in crate::ui) struct LayerTreeFolds {
    scene: Option<feathrise_scene_content::SceneId>,
    closed: [bool; super::types::LayerList::ALL.len()],
}

impl LayerTreeFolds {
    pub(in crate::ui) fn set_all(&mut self, scene: &feathrise_scene_content::SceneId, collapsed: bool) {
        self.scene = Some(scene.clone());
        self.closed.fill(collapsed);
    }

    pub fn collapsed(&self, scene: &feathrise_scene_content::SceneId, list: super::types::LayerList) -> bool {
        self.scene.as_ref() == Some(scene) && self.closed[list as usize]
    }

    pub fn toggle(&mut self, scene: &feathrise_scene_content::SceneId, list: super::types::LayerList) {
        if self.scene.as_ref() != Some(scene) {
            self.scene = Some(scene.clone());
            self.closed = Default::default();
        }
        self.closed[list as usize] ^= true;
    }
}

#[derive(Resource, Default)]
pub(super) struct LayerFocusState {
    pub pending: Option<super::types::PendingFocus>,
    pub desired: Option<crate::ui::scene_context_menu::SceneObjectTarget>,
}
