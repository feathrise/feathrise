//! 视口的稳定作者身份映射到场景树行，水域、植被和地表共用场景树的来源区间。

use super::{inventory::LayerInventory, types::{AuthorLayerCategory, LayerList}};
use crate::{
    authoring::EditorSceneDraft,
    game_authoring::scene_interaction::DomainItemKind,
    types::WaterAuthoringFeatureKind,
    ui::scene_context_menu::SceneObjectKey,
    viewport::{LayerTarget, ViewportTreeSelection},
};
use feathrise_scene_content::{SceneInstanceId, TerrainId};

pub(crate) fn tree_key(selection: &ViewportTreeSelection) -> Option<SceneObjectKey> {
    let index = selection.author_index?;
    Some(match &selection.target {
        LayerTarget::TerrainObject(id) => SceneObjectKey::Terrain { index, id: TerrainId::parse(id).ok()? },
        LayerTarget::Subscene(id) => SceneObjectKey::Subscene { index, id: SceneInstanceId::parse(id).ok()? },
        LayerTarget::Water(kind, id) => SceneObjectKey::Water {
            index, kind: *kind, id: id.clone(), terrain: selection.terrain.clone(),
        },
        LayerTarget::Vegetation(id) => SceneObjectKey::Vegetation {
            index, id: id.clone(), terrain: selection.terrain.clone(), output: false, cold: None,
        },
        LayerTarget::Surface(id) => SceneObjectKey::Surface {
            index, id: id.clone(), terrain: selection.terrain.clone(), cold: None,
        },
        LayerTarget::Boundary(id) => SceneObjectKey::Boundary { index, id: id.clone() },
        LayerTarget::Domain(id) => SceneObjectKey::Domain {
            // 导航仅核对角色层身份，不携带菜单执行动作的授权。
            kind: DomainItemKind::Layer, index, id: id.clone(), document_domain: "", generation: 0,
            hash: String::new(), actions: 0, copy_locked: false,
        },
        _ => return None, // 玩法属性页独有的对象没有可定位的树行。
    })
}

pub(super) fn layer_row(
    key: &SceneObjectKey, draft: &EditorSceneDraft, inventory: &LayerInventory,
) -> Option<(LayerList, usize)> {
    match key {
        SceneObjectKey::Water { kind, index, terrain, .. } => {
            let water = crate::authoring::terrain_documents::root_water::listed_source(draft, terrain.as_ref())?;
            let before = match kind {
                WaterAuthoringFeatureKind::StillWater => 0,
                WaterAuthoringFeatureKind::River => water.layers.len(),
                WaterAuthoringFeatureKind::Waterfall => water.layers.len() + water.rivers.len(),
            };
            inventory.flat_index(AuthorLayerCategory::Water, terrain.as_ref(), before + *index).map(|row| (LayerList::Water, row))
        }
        SceneObjectKey::Vegetation { index, terrain, .. } => {
            inventory.flat_index(AuthorLayerCategory::Vegetation, terrain.as_ref(), *index).map(|row| (LayerList::Vegetation, row))
        }
        SceneObjectKey::Surface { index, terrain, .. } => {
            inventory.flat_index(AuthorLayerCategory::Surface, terrain.as_ref(), *index).map(|row| (LayerList::Surface, row))
        }
        SceneObjectKey::Boundary { index, .. } => Some((LayerList::Boundary, *index)),
        SceneObjectKey::Domain { kind, index, .. } => Some((match kind {
            DomainItemKind::Layer => LayerList::DomainLayers,
            DomainItemKind::Object => LayerList::DomainObjects,
        }, *index)),
        _ => None,
    }
}
