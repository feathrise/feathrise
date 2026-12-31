//! 从已采用的场景命令读名称与联动范围。整组仅访问首项和数量，不展开大数组或网格。

use super::{EditorLocale, label};
use crate::authoring::{BuildingPlacementChange, EditorCommand, environment_library::EnvironmentLibraryChange};
use feathrise_editor_scene_model::history::PortalChange;
use feathrise_scene_content::ScenePlacementRecord;

fn name(record: &ScenePlacementRecord) -> &str {
    if record.editor.name.is_empty() { &record.id } else { &record.editor.name }
}

fn placement_action(before: &ScenePlacementRecord, after: &ScenePlacementRecord, locale: EditorLocale) -> &'static str {
    let tr = |zh, en| label(locale, zh, en);
    if before.mesh_lod != after.mesh_lod {
        let old = before.mesh_lod.unwrap_or_default();
        let new = after.mesh_lod.unwrap_or_default();
        return match (old.display != new.display, old.collision != new.collision) {
            (true, false) => tr("修改显示 LOD", "Change display LOD"),
            (false, true) => tr("修改碰撞 LOD", "Change collision LOD"),
            _ => tr("修改 LOD", "Change LOD"),
        };
    }
    if before.asset_path != after.asset_path { return tr("更换模型来源", "Replace model source"); }
    if before.translation != after.translation { return tr("移动", "Move"); }
    if before.yaw_degrees != after.yaw_degrees || before.editor.rotation_offset != after.editor.rotation_offset {
        return tr("旋转", "Rotate");
    }
    if before.scale != after.scale { return tr("缩放", "Scale"); }
    tr("修改摆放", "Edit placement")
}

fn building(change: &BuildingPlacementChange, leveled: bool, locale: EditorLocale) -> String {
    let (action, record) = match change {
        BuildingPlacementChange::Added { record, .. } =>
            (label(locale, "新增建筑", "Add building"), record),
        BuildingPlacementChange::Changed { before, after, .. } =>
            (placement_action(before, after, locale), after),
    };
    // 选择了整平但没有实际高度差分时，撤销也只恢复摆放。
    let scope = if leveled { label(locale, " + 整平地基", " + level foundation") } else { "" };
    format!("{action} · {}{scope}", name(record))
}

pub(super) fn describe(command: &EditorCommand, locale: EditorLocale) -> String {
    use EditorCommand::*;
    let tr = |zh, en| label(locale, zh, en);
    let item = |zh, en, object: &str| format!("{} · {object}", tr(zh, en));
    match command {
        TerrainCanvas { id, command } => format!("{} · {}", describe(command, locale), id.as_str()),
        RootWater(command) => format!("{} · {}", describe(command, locale), tr("场景根", "Scene root")),
        BuildingTerrainChanged(change) => building(&change.placement, !change.heights.is_empty(), locale),
        BuildingSparseTerrainChanged(change) => building(&change.placement, !change.heights.is_empty(), locale),
        PlacementAdded(record) => item("新增摆放", "Add placement", name(record)),
        PlacementRemoved { record, .. } => item("移除摆放", "Remove placement", name(record)),
        PlacementChanged { before, after, .. } =>
            format!("{} · {}", placement_action(before, after, locale), name(after)),
        CourtyardBatch(batch) => {
            if let Some(deletion) = &batch.glb_delete {
                return item("移除摆放并登记删除源文件", "Remove placement and mark source for deletion", deletion.relative());
            }
            let count = batch.added.len() + batch.changed.len() + batch.removed.len();
            let (action, record) = if let Some(record) = batch.added.first() {
                (tr("新增摆放", "Add placements"), record)
            } else if let Some((_, record)) = batch.removed.first() {
                (tr("移除摆放", "Remove placements"), record)
            } else if let Some((_, before, after)) = batch.changed.first() {
                (placement_action(before, after, locale), after)
            } else {
                return tr("修改摆放", "Edit placements").into();
            };
            format!("{action} × {count} · {}", name(record))
        }
        SceneObjectsChanged(batch) => {
            if let Some(folder) = &batch.folder {
                return format!("{} · {} → {}", tr("重命名文件夹", "Rename folder"), folder.before, folder.after);
            }
            let action = tr("修改对象属性", "Edit object properties");
            let Some(first) = batch.changes.first() else { return action.into(); };
            let object = if first.after.name.is_empty() { &first.id } else { &first.after.name };
            format!("{action} × {} · {object}", batch.changes.len())
        }
        PlacementFolderAdded(name) => item("新建文件夹", "Create folder", name),
        PlacementFolderRemoved(change) => item("删除文件夹", "Delete folder", change.name()),
        PlacementFolderMoved(change) => item("移动文件夹", "Move folder", change.name()),
        SourceGlbsChanged { sources, .. } => {
            let action = tr("编辑源 GLB", "Edit source GLB");
            match sources.as_ref() {
                [] => action.into(),
                [one] => format!("{action} · {one}"),
                [one, two] => format!("{action} · {one} + {two}"),
                [first, ..] => format!("{action} × {} · {first}", sources.len()),
            }
        }
        SceneMotionChanged { clip_id, .. } => item("编辑场景动画", "Edit scene animation", clip_id),
        SceneMotionTimingChanged { clip_id, .. } => item("修改动画时间", "Change clip timing", clip_id),
        SceneMotionNameChanged { before, after, .. } =>
            format!("{} · {before} → {after}", tr("重命名动画", "Rename clip")),
        SceneMotionClipChanged(change) => item("修改场景片段", "Edit scene clip", change.id()),
        SceneMotionRegionChanged { clip_id, .. } => item("修改触发区域", "Edit trigger region", clip_id),
        Portal(change) => match change {
            PortalChange::Added(record) => item("新增传送点", "Add portal", &record.id),
            PortalChange::Removed { record, .. } => item("移除传送点", "Remove portal", &record.id),
            PortalChange::LabelChanged { portal_id, .. } => item("重命名传送点", "Rename portal", portal_id),
        },
        BoundaryPathChanged { before, after, .. } => item("编辑空气墙", "Edit boundary",
            after.as_ref().or(before.as_ref()).map_or("", |path| &path.id)),
        SubscenesChanged { .. } => tr("编辑子场景引用", "Edit subscene references").into(),
        DomainChanged { domain, .. } => item("编辑扩展数据", "Edit extension data", domain),
        ClipmapStitchesChanged { .. } => tr("编辑地形拼接", "Edit terrain seams").into(),
        TerrainObjectsChanged { .. } => tr("编辑地形对象", "Edit terrain objects").into(),
        TerrainChanged(_) | SparseTerrainChanged(_) => tr("修改地形高度", "Edit terrain heights").into(),
        VolumeSculptChanged(change) => item("雕刻体素地形", "Sculpt volume", name(&change.after.record)),
        PuddlesChanged { .. } => tr("绘制积水", "Paint puddles").into(),
        SurfaceChanged { .. } => tr("绘制地表", "Paint surface").into(),
        SurfaceLayerAdded { layer, .. } => item("新增地表层", "Add surface layer", &layer.id),
        SurfaceAuthoringChanged(change) => item("删除地表层", "Delete surface layer",
            change.reference_layers(false).get(change.removed_index).map_or("", |layer| &layer.id)),
        SurfaceLayerStateChanged { layer_id, .. } => item("修改地表层", "Edit surface layer", layer_id),
        VegetationChanged { layer_id, .. } => item("绘制植被", "Paint vegetation", layer_id),
        VegetationPaintChanged(_) => tr("编辑植被绘制组", "Edit vegetation paint group").into(),
        VegetationAuthoringChanged(_) => tr("编辑植被图层", "Edit vegetation layers").into(),
        WaterStroke { layer_id, height_changes, .. } => water(layer_id, !height_changes.is_empty(), locale),
        WaterStrokeSnapshot(change) => water(&change.layer_id, change.terrain.is_some(), locale),
        WaterLevelChanged { layer_id, .. } => item("调整水位", "Change water level", layer_id),
        WaterLayersChanged(_) => tr("编辑水体图层", "Edit water layers").into(),
        WaterDefinitionsChanged { .. } => tr("编辑水系", "Edit waterways").into(),
        StillWaterLayerChanged { layer_id, .. } => item("编辑静水体", "Edit still water", layer_id),
        LayerCategoryChanged { vegetation: true, .. } => tr("修改植被分类", "Edit vegetation category").into(),
        LayerCategoryChanged { vegetation: false, .. } => tr("修改水域分类", "Edit water category").into(),
        EnvironmentChanged { .. } => tr("编辑场景环境", "Edit scene environment").into(),
        GlobalCelestialLightingChanged { .. } => tr("编辑全局日月光照", "Edit global sun and moon lighting").into(),
        GlobalEnvironmentLibraryChanged { change, .. } => match change.as_ref() {
            EnvironmentLibraryChange::Profile { id, .. } => item("编辑全局环境方案", "Edit global environment", id),
            EnvironmentLibraryChange::Default { after, .. } => item("更换全局默认环境", "Change global default environment", after),
        },
    }
}

fn water(layer: &str, terrain: bool, locale: EditorLocale) -> String {
    let action = if terrain { label(locale, "绘制水体 + 修改河床", "Paint water + edit riverbed") }
        else { label(locale, "绘制水体", "Paint water") };
    format!("{action} · {layer}")
}
