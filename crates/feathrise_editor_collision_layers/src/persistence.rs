//! 碰撞配置和场景保存使用同一作者锁；全工程读盘在 IO 线程，活动和停放草稿分帧检查。
use super::*;
use feathrise_editor_assets::files::{publish_json_edit, read_json_for_edit, read_scene_catalog, safe_asset_path};
use feathrise_editor_preset_workspace::collision::{ReferenceRow, Snapshot, reference, row};
use feathrise_editor_scene_model::collision::mesh_collision_enabled;
use feathrise_scene_content::{COLLISION_CATALOG_PATH, ContentAuthorLock, SCENE_SCHEMA_VERSION};
use feathrise_scene_glb::read_scene_placements;
use std::{fs, path::Path};

pub enum Outcome {
    Saved(CollisionCatalog, CollisionLayerId),
    References(ReferenceResults),
}

pub struct ReferenceResults {
    pub source: Snapshot,
    pub rows: Vec<ReferenceRow>,
}

pub(super) fn transact(
    root: &Path,
    baseline: &CollisionCatalog,
    updated: CollisionCatalog,
    select: CollisionLayerId,
) -> Result<Outcome, String> {
    let _lock = ContentAuthorLock::acquire(root)?;
    save(root, baseline, updated, select)
}

fn save(
    root: &Path,
    baseline: &CollisionCatalog,
    updated: CollisionCatalog,
    select: CollisionLayerId,
) -> Result<Outcome, String> {
    // 与 CollisionCatalog::read 沿用同一工程根校验，不能经目录链接覆盖工程外文件。
    let path = feathrise_scene_content::authoring_io::safe_content_path(root, COLLISION_CATALOG_PATH)?;
    let (current, original) = read_json_for_edit::<CollisionCatalog>(&path, "碰撞配置")?.unzip();
    let current = current.unwrap_or_default();
    current.validate()?;
    if &current != baseline {
        return Err("碰撞配置已在其他窗口更改，请重新读取后重试".into());
    }
    updated.validate()?;
    publish_json_edit(&path, original.as_deref(), &updated)?;
    Ok(Outcome::Saved(updated, select))
}

#[cfg(test)]
#[test]
fn collision_catalog_preserves_extensions_by_layer_id_and_rejects_duplicate_keys() {
    let root = std::env::temp_dir().join(format!("feathrise-layer-edit-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let path = root.join(COLLISION_CATALOG_PATH);
    let mut old = CollisionCatalog::default();
    let first = old.add("临时层").unwrap();
    let keep = old.add("保留层").unwrap();
    transact(&root, &CollisionCatalog::default(), old.clone(), keep).unwrap();
    let mut raw = serde_json::to_value(&old).unwrap();
    raw["layers"][2]["vendor"] = serde_json::json!({"id": "precise"});
    let data = format!("\u{feff}{}", raw.to_string().replace("\"precise\"", "18446744073709551615999"));
    fs::write(&path, data).unwrap();
    let mut next = old.clone();
    next.remove(first).unwrap();
    next.rename(keep, "改名层").unwrap();
    transact(&root, &old, next.clone(), keep).unwrap();
    assert_eq!(CollisionCatalog::read(&root).unwrap(), next);
    let saved = fs::read_to_string(&path).unwrap();
    assert!(saved.starts_with('\u{feff}') && saved.contains("18446744073709551615999"));
    let doc: serde_json::Value = feathrise_scene_content::authoring_io::parse_json_bytes(saved.as_bytes()).unwrap();
    assert!(doc["layers"][1].get("vendor").is_some());
    let duplicate = saved.replacen('{', r#"{"extra":1,"\u0065xtra":2,"#, 1);
    fs::write(&path, &duplicate).unwrap();
    assert!(transact(&root, &next, old, keep).is_err());
    assert_eq!(fs::read_to_string(path).unwrap(), duplicate);
    fs::remove_dir_all(root).unwrap();
}

pub fn scan_disk(
    root: &Path,
    baseline: CollisionCatalog,
    mut scan: Scan,
) -> Result<Outcome, String> {
    // 浏览读取各文件的已发布版本。删除必须锁住工程，从全量重查到提交配置均在同一事务内。
    let _lock = scan
        .delete
        .then(|| ContentAuthorLock::acquire(root))
        .transpose()?;
    if scan.scope == ReferenceScope::All {
        scan_project_sources(root, &baseline, &mut scan)?;
    }
    for entry in read_scene_catalog(root)?
        .scenes
        .into_iter()
        .filter(|entry| {
            scan.scope == ReferenceScope::All
                || scan.source.active_scene.as_ref() == Some(&entry.id)
        })
    {
        let relative = entry.placements_path();
        let bytes = fs::read(safe_asset_path(root, &relative)?)
            .map_err(|e| format!("读取 {} 失败：{e}", entry.display_name))?;
        let objects = read_scene_placements(&bytes, &relative)?;
        if objects.scene_id != entry.id || objects.schema_version != SCENE_SCHEMA_VERSION {
            return Err(format!("{} 的摆放文件身份或版本无效", entry.display_name));
        }
        for p in &objects.placements {
            if reference(p, scan.id) {
                scan.rows.insert(row(&entry.display_name, p, "已保存"));
            }
        }
    }
    if scan.delete && scan.rows.is_empty() {
        let mut updated = baseline.clone();
        updated.remove(scan.id)?;
        return save(root, &baseline, updated, CollisionLayerId::WORLD);
    }
    Ok(Outcome::References(ReferenceResults {
        source: scan.source,
        rows: scan.rows.into_iter().collect(),
    }))
}

fn scan_project_sources(
    root: &Path,
    baseline: &CollisionCatalog,
    scan: &mut Scan,
) -> Result<(), String> {
    if let Some(source) = baseline.layer(scan.id).and_then(|l| l.source.as_ref()) {
        scan.rows.insert(ReferenceRow {
            scene: "工程".into(),
            object: source.clone(),
            object_id: None,
            source: "工程代码",
        });
    }
    let presets = safe_asset_path(
        root,
        feathrise_scene_content::COURTYARD_PRESET_CATALOG_ASSET_PATH,
    )?;
    match fs::read(&presets) {
        Ok(bytes) => {
            let library: feathrise_scene_content::CourtyardPresetCatalogAsset =
                feathrise_scene_content::authoring_io::parse_json_bytes(&bytes)
                    .map_err(|e| format!("无法读取院落预设引用：{e}"))?;
            library.validate()?;
            for preset in library.presets {
                for member in preset.members {
                    if member.collision_layer == scan.id
                        && (!scan.id.is_world()
                            || member.building_preset_id.is_some()
                            || mesh_collision_enabled(&member.asset_target) == Some(true))
                    {
                        scan.rows.insert(ReferenceRow {
                            scene: preset.label.clone(),
                            object: String::new(),
                            object_id: Some(member.id),
                            source: "院落预设",
                        });
                    }
                }
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
        Err(e) => return Err(format!("无法读取院落预设引用：{e}")),
    }
    Ok(())
}
