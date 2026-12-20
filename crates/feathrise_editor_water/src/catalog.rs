//! 水体预设目录格式和场景引用来源。作者锁、基线比较与原子发布共用资产库事务。

use std::{collections::BTreeSet, path::Path};
use feathrise_editor_assets::files::{
    read_scene_catalog, read_scene_manifest_for_reference_check, safe_asset_path,
    scene_terrain_document_paths,
};
use feathrise_editor_assets::preset_catalog::PresetCatalog;
use feathrise_scene_content::{
    SCENE_SCHEMA_VERSION, SCENE_WATER_FILE_NAME,
    SceneTerrainKind, SceneWaterAsset,
    ResolvedWaterPresetCatalog, WATER_PRESET_CATALOG_ASSET_PATH,
    WaterPresetCatalogAsset, WaterPresetDescriptor,
};

pub(super) const CATALOG: PresetCatalog<WaterPresetCatalogAsset, WaterPresetDescriptor> = PresetCatalog {
    kind: "水体预设",
    path: WATER_PRESET_CATALOG_ASSET_PATH,
    entries: |catalog| &mut catalog.presets,
    id: |preset| &preset.id,
    label: |preset| &preset.label,
    validate: |catalog| ResolvedWaterPresetCatalog::build(catalog).map(|_| ()),
    same: PartialEq::eq,
    validate_edit: None,
    references: scan_scene_references,
};

fn scan_scene_references(root: &Path, preset: &WaterPresetDescriptor) -> Result<Vec<String>, String> {
    let catalog = read_scene_catalog(root)?;
    let names = preset_reference_names(preset);
    let mut references = Vec::new();
    for entry in catalog.scenes {
        // 全部读取在现有 IoTaskPool 事务内执行；任何来源不明都不能作为“无引用”。
        let manifest = read_scene_manifest_for_reference_check(root, &entry)?;
        let optional_legacy = (entry.water_path.is_none()
            && matches!(manifest.terrain.kind, SceneTerrainKind::Empty | SceneTerrainKind::SparseClipmap))
            .then(|| format!("{}/{}", entry.folder.trim_end_matches('/'), SCENE_WATER_FILE_NAME));
        // 与正式后台装载相同：未登记根水只允许确切 NotFound，当坏文件存在时不能漏过引用。
        let required_paths = scene_terrain_document_paths(entry.water_path.as_deref(), &manifest,
            |object| object.water_path.as_deref());
        let paths = required_paths.iter().copied()
            .chain(optional_legacy.as_deref())
            .collect::<BTreeSet<_>>();
        let mut referenced = false;
        for relative in paths {
            let path = safe_asset_path(root, relative)?;
            let bytes = match std::fs::read(&path) {
                Ok(bytes) => bytes,
                Err(error) if optional_legacy.as_deref() == Some(relative)
                    && !required_paths.contains(relative)
                    && error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(format!("读取场景{}水域文件{relative}失败：{error}", entry.id)),
            };
            let water: SceneWaterAsset = serde_json::from_slice(&bytes)
                .map_err(|error| format!("解析场景{}水域文件{relative}失败：{error}", entry.id))?;
            if water.schema_version != SCENE_SCHEMA_VERSION || water.scene_id != entry.id {
                return Err(format!("场景{}水域版本或身份不一致，不能安全删除预设", entry.id));
            }
            referenced |= water.layers.iter().any(|layer| names.contains(layer.preset_id.as_str()));
        }
        if referenced {
            references.push(format!("{}({})", entry.display_name, entry.id));
        }
    }
    Ok(references)
}

fn preset_reference_names(preset: &WaterPresetDescriptor) -> BTreeSet<&str> {
    std::iter::once(preset.id.as_str())
        .chain(preset.aliases.iter().map(String::as_str))
        .collect()
}
