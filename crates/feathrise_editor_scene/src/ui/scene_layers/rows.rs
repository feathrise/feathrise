//! 可见行直接按数组下标或已有角色归属索引取一项；旧图正式植被输出保留只读入口。

use super::{catalog::VegetationCatalogAssets, inventory::LayerInventory, resources::LayerCategoryVisibility, types::{AuthorLayerCategory, LayerList}};
use crate::{
    authoring::EditorAuthoringSession,
    resources::VegetationEditorVisibility,
    ui::scene_context_menu::{SceneObjectKey, SceneObjectTarget},
};
use crate::game_authoring::scene_interaction::{SceneInteractionState, DomainItemKind};

pub(in crate::ui) fn object(
    session: &EditorAuthoringSession,
    inventory: &LayerInventory,
    assets: Option<&VegetationCatalogAssets<'_>>,
    list: LayerList,
    index: usize,
    domain: Option<&SceneInteractionState>,
    visibility: (&VegetationEditorVisibility, Option<&LayerCategoryVisibility>),
    locale: feathrise_editor_ui::localization::EditorLocale,
) -> Option<(SceneObjectTarget, String)> {
    let draft = session.draft.as_ref()?;
    if list == LayerList::Boundary {
        let path = draft.boundaries.as_ref()?.paths.get(index)?;
        return Some(boundary(&draft.scene_id, session.revision, index, path, false));
    }
    let source = |category| {
        let (terrain_index, index) = inventory.source(category, index)?;
        let terrain = match terrain_index {
            Some(index) => Some(draft.manifest.terrains.as_ref()?.get(index)?),
            None => None,
        };
        Some((terrain_index, terrain, index))
    };
    let (key, name, label, hidden, locked) = match list {
        LayerList::Water => {
            use crate::types::WaterAuthoringFeatureKind::*;
            let (_, terrain, ordinal) = source(AuthorLayerCategory::Water)?;
            let terrain_id = terrain.map(|object| &object.id);
            let water = crate::authoring::terrain_documents::root_water::listed_source(draft, terrain_id)?;
            let (kind, index, id) = crate::ui::water_feature_list::water_feature_at(water, ordinal)?;
            let (name, kind_label) = match kind {
                StillWater => (&water.layers[index].label, "静水"),
                River => (&water.rivers[index].label, "河流"),
                Waterfall => (&water.waterfalls[index].label, "瀑布"),
            };
            let (category_enabled, category_locked) = crate::authoring::layer_categories::category_state(draft, false);
            let (enabled, locked) = if kind == StillWater {
                crate::authoring::layer_categories::water_layer_state(draft, terrain_id, id)
            } else { (true, false) };
            let hidden = !category_enabled || !enabled || visibility.1.is_some_and(|visibility|
                visibility.hidden(&draft.scene_id, false) || if kind == StillWater {
                    visibility.water_hidden(&draft.scene_id, terrain_id, id)
                } else {
                    visibility.still_only(&draft.scene_id)
                });
            (
                SceneObjectKey::Water {
                    kind,
                    index,
                    id: id.to_owned(),
                    terrain: terrain.map(|object| object.id.clone()),
                },
                name.clone(),
                // 英文窄栏优先露出类型和序号；水体名和地形名即便与词条同名也保留原文。
                locale.format("scene.layers.water_row", &[
                    ("owner", terrain.map_or_else(|| locale.text("label.scene").into(), |object| object.display_name.clone())),
                    ("kind", locale.editor_label(kind_label).into()), ("index", (index + 1).to_string()),
                    ("name", name.clone()),
                ]),
                hidden,
                category_locked || locked,
            )
        }
        LayerList::Vegetation => {
            let (terrain_index, terrain, index) = source(AuthorLayerCategory::Vegetation)?;
            let terrain_id = terrain.map(|object| &object.id);
            let (vegetation, cold) = inventory.vegetation_at(draft, terrain_index, assets);
            let vegetation = vegetation?;
            let label = |name: &str| match terrain {
                Some(object) => format!("{name} · {}", object.display_name),
                None => format!("{name} · {}", locale.text("label.scene")),
            };
            if let Some(authoring) = &vegetation.authoring {
                let item = authoring.layers.get(index)?;
                (
                    SceneObjectKey::Vegetation {
                        index,
                        id: item.id.clone(),
                        output: false,
                        terrain: terrain_id.cloned(),
                        cold,
                    },
                    item.label.clone(),
                    label(&item.label),
                    // 根眼全隐后，单项「显示」菜单与眼睛都走同一条恢复入口。
                    visibility.1.is_some_and(|eyes| eyes.root_hides(&draft.scene_id, true))
                        || visibility.0.hidden_in(&draft.scene_id, terrain_id)
                        .is_some_and(|hidden| hidden.contains(&item.id)),
                    item.locked,
                )
            } else {
                let item = vegetation.layers.get(index)?;
                (
                    SceneObjectKey::Vegetation {
                        index,
                        id: item.id.clone(),
                        output: true,
                        terrain: terrain_id.cloned(),
                        cold,
                    },
                    item.label.clone(),
                    format!("{} · 正式输出", label(&item.label)),
                    false,
                    false,
                )
            }
        }
        LayerList::Surface => {
            let (terrain_index, terrain, index) = source(AuthorLayerCategory::Surface)?;
            let (surface, cold) = inventory.surface_at(draft, terrain_index, assets);
            let layer = surface?.layers.get(index)?;
            let owner = terrain.map_or("主网格", |object| object.display_name.as_str());
            (
                SceneObjectKey::Surface {
                    index,
                    id: layer.id.clone(),
                    terrain: terrain.map(|object| object.id.clone()),
                    cold,
                },
                layer.label.clone(),
                format!("{} · {owner}", layer.label),
                false,
                false,
            )
        }
        LayerList::Boundary => unreachable!(), // 独立墙对象共用正式及待放置行绑定。
        LayerList::DomainLayers | LayerList::DomainObjects => {
            let domain = domain?;
            let snapshot = domain.snapshot_for(draft)?;
            let kind = if list == LayerList::DomainLayers { DomainItemKind::Layer } else { DomainItemKind::Object };
            let row = (snapshot.row)(kind, index)?;
            (SceneObjectKey::Domain { kind, index, id: row.id, document_domain: snapshot.document_domain,
                generation: domain.observed_generation, hash: snapshot.hash.clone(), actions: row.actions, copy_locked: row.copy_locked },
                row.name, row.label, row.hidden, row.locked)
        }
    };
    let suffix = match (hidden, locked) {
        (true, true) => " · 隐藏 · 锁定",
        (true, false) => " · 隐藏",
        (false, true) => " · 锁定",
        _ => "",
    };
    Some((
        SceneObjectTarget {
            scene_id: draft.scene_id.clone(),
            revision: session.revision,
            key,
            name,
            hidden,
            locked,
            copyable: list != LayerList::Surface,
        },
        format!("{label}{suffix}"),
    ))
}

pub(super) fn boundary(
    scene: &feathrise_scene_content::SceneId,
    revision: u64,
    index: usize,
    path: &feathrise_scene_content::SceneBoundaryPath,
    pending: bool,
) -> (SceneObjectTarget, String) {
    let suffix = if pending { "（待放置）" } else if !path.visible { " · 隐藏" } else { "" };
    (SceneObjectTarget {
        scene_id: scene.clone(),
        revision,
        key: SceneObjectKey::Boundary { index, id: path.id.clone() },
        name: path.label.clone(),
        hidden: !path.visible,
        locked: false,
        copyable: false,
    }, format!("{}{suffix}", path.label))
}
