//! 水体预设目录格式和场景引用来源。作者锁、基线比较与原子发布共用资产库事务。

use std::{collections::BTreeSet, path::Path};
use feathrise_editor_assets::files::{
    read_scene_catalog, read_scene_manifest_for_reference_check, safe_asset_path,
    scene_terrain_document_paths,
};
use feathrise_editor_assets::preset_catalog::PresetCatalog;
use feathrise_scene_content::{
    SCENE_SCHEMA_VERSION, SCENE_WATER_FILE_NAME, authoring_io::parse_json_reader,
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
    references: |root, preset| scan_scene_references(root, &preset_reference_names(preset)),
};

fn scan_scene_references(root: &Path, names: &BTreeSet<&str>) -> Result<Vec<String>, String> {
    let catalog = read_scene_catalog(root)?;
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
            let file = match std::fs::File::open(&path) {
                Ok(file) => file,
                Err(error) if optional_legacy.as_deref() == Some(relative)
                    && !required_paths.contains(relative)
                    && error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(format!("读取场景{}水域文件{relative}失败：{error}", entry.id)),
            };
            let water: SceneWaterAsset = parse_json_reader(std::io::BufReader::new(file))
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

#[cfg(test)]
#[test]
fn water_reference_scan_accepts_bom_and_rejects_ambiguous_preset_id() {
    use feathrise_scene_content::{SCENE_CATALOG_ASSET_PATH, SCENE_MANIFEST_FILE_NAME};
    use serde_json::json;
    use std::fs;
    let root = std::env::temp_dir().join(format!("feathrise-water-refs-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let folder = "scenes/湖区.版本#1";
    fs::create_dir_all(root.join(folder)).unwrap();
    let id = "SCENE-lake";
    let relative = format!("{folder}/{SCENE_WATER_FILE_NAME}");
    let catalog = json!({"schema_version":SCENE_SCHEMA_VERSION, "scenes":[{
        "id":id, "display_name":"湖区", "folder":folder, "water_path":relative
    }]});
    let manifest = json!({"schema_version":SCENE_SCHEMA_VERSION, "id":id, "display_name":"湖区",
        "runtime_scene":"data_driven","world_min":[0,0],"world_max":[10,10],"terrains":[]});
    fs::write(root.join(SCENE_CATALOG_ASSET_PATH), catalog.to_string()).unwrap();
    fs::write(root.join(folder).join(SCENE_MANIFEST_FILE_NAME), manifest.to_string()).unwrap();
    let water = json!({"schema_version":SCENE_SCHEMA_VERSION, "scene_id":id, "layers":[{
        "id":"a","label":"湖面","mask_source_path":"lake.png","mask_texture_path":"lake.ktx2",
        "resolution":[8,8],"water_level":0.0,"preset_id":"lake"
    }]});
    let data = format!("\u{feff}{water}");
    let path = root.join(relative);
    fs::write(&path, &data).unwrap();
    let keys = BTreeSet::from(["lake"]);
    assert_eq!(scan_scene_references(&root, &keys).unwrap(), ["湖区(SCENE-lake)"]);
    let bad = data.replace("\"preset_id\":", r#""preset_id":"other","preset_id":"#);
    fs::write(&path, &bad).unwrap();
    assert!(scan_scene_references(&root, &keys).unwrap_err().contains("preset_id"));
    assert_eq!(fs::read_to_string(path).unwrap(), bad);
    fs::remove_dir_all(root).unwrap();
}
