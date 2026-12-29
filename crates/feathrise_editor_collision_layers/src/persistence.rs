//! 碰撞配置和场景保存使用同一作者锁；全工程读盘在 IO 线程，活动和停放草稿分帧检查。
use super::*;
use feathrise_editor_assets::{
    commit_owned_files,
    files::{read_scene_catalog, safe_asset_path},
};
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
    if &CollisionCatalog::read(root)? != baseline {
        return Err("碰撞配置已在其他窗口更改，请重新读取后重试".into());
    }
    updated.validate()?;
    let mut bytes = serde_json::to_vec_pretty(&updated).map_err(|e| e.to_string())?;
    bytes.push(b'\n');
    commit_owned_files(vec![(
        safe_asset_path(root, COLLISION_CATALOG_PATH)?,
        bytes,
    )])?;
    Ok(Outcome::Saved(updated, select))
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
