//! 植被域浅快照的受检安装与跨网格历史；所有成员校验后才改变作者数据。
use super::{
    super::{EditorSceneDraft, terrain_documents::TerrainCanvas},
    types::*,
};
use feathrise_scene_content::TerrainId;
use std::sync::Arc;

pub(super) fn install_values(
    draft: &mut EditorSceneDraft,
    id: &feathrise_scene_content::TerrainId,
    values: &VegetationValues,
) {
    if draft
        .terrain_documents
        .active
        .as_ref()
        .is_some_and(|active| active.definition.id == *id)
    {
        let mut canvas = TerrainCanvas::default();
        draft.swap_terrain_canvas(&mut canvas);
        values.install(&mut canvas);
        draft.swap_terrain_canvas(&mut canvas);
    } else if let Some(canvas) = draft.terrain_documents.values.get_mut(id) {
        values.install(Arc::make_mut(canvas)); // 像素仍为Arc，主线程只复制小型描述与句柄。
        draft.terrain_documents.dirty_stored.insert(id.clone());
    }
    draft.terrain_documents.saved.remove(id); // 保存后继续画也必须重新承担脏责任。
}

pub(crate) fn apply_history(
    draft: &mut EditorSceneDraft,
    change: &VegetationPaintChange,
    undo: bool,
) -> Result<(), String> {
    let store = &draft.terrain_documents;
    let active = store.active.as_ref().map(|identity| &identity.definition.id);
    for terrain in change.canvases.keys() {
        let available = active == terrain.as_ref() || match terrain {
            Some(id) => store.values.contains_key(id),
            None => store.root_vegetation.is_some(),
        };
        if !available {
            let name = terrain.as_ref().map_or("场景根画布", TerrainId::as_str);
            return Err(format!("植被历史的作者画布{name}已失效"));
        }
    }
    // 只恢复植被；地形姿态由自己的历史控制，移动后撤销刷草不会把网格移回原处。
    for (terrain, (before, after)) in &change.canvases {
        let values = if undo { before } else { after };
        if let Some(id) = terrain {
            install_values(draft, id, values);
        } else if let Some(root) = &mut draft.terrain_documents.root_vegetation {
            values.install(Arc::make_mut(root));
        } else {
            let mut root = TerrainCanvas::default();
            draft.swap_terrain_canvas(&mut root);
            values.install(&mut root);
            draft.swap_terrain_canvas(&mut root);
            super::super::terrain_documents::root_vegetation::mark_registration(draft);
        }
    }
    let groups = if undo {
        &change.before_groups
    } else {
        &change.after_groups
    };
    if !Arc::ptr_eq(&draft.manifest.vegetation_paint_groups, groups) {
        draft.manifest.vegetation_paint_groups = groups.clone();
        draft.terrain_documents.paint_groups_dirty = true;
    }
    Ok(())
}
