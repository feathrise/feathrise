//! 碰撞配置和场景保存使用同一作者锁；全工程读盘在 IO 线程，活动和停放草稿分帧检查。
use super::*;
use crate::authoring::{EditorAuthoringSession, commit_owned_files, safe_asset_path};
use crate::ui::scene_documents::SceneDocuments;
use feathrise_editor_assets::files::read_scene_catalog;
use feathrise_scene_content::{
    COLLISION_CATALOG_PATH, ContentAuthorLock, SCENE_SCHEMA_VERSION, SceneId, ScenePlacementRecord,
    read_scene_placements,
};
use std::{
    collections::BTreeSet,
    fs,
    ops::Bound::{Excluded, Unbounded},
    path::Path,
};

fn reference(record: &ScenePlacementRecord, id: CollisionLayerId) -> bool {
    record.collision_layer == id
        && (!id.is_world()
            || crate::authoring::mesh_collision_enabled(&record.asset_target) == Some(true)
            || record.terrain_patch.is_some()
            || record.building_preset_id.is_some())
}

fn row(scene: &str, record: &ScenePlacementRecord, source: &str) -> String {
    let object = record.editor.name.trim();
    format!(
        "{scene} / {} [{}] · {source}",
        if object.is_empty() {
            &record.id
        } else {
            object
        },
        record.id
    )
}

pub(super) struct Scan {
    pub id: CollisionLayerId,
    pub delete: bool,
    revision: u64,
    active_scene: Option<SceneId>,
    parked: Option<SceneId>,
    index: usize,
    snapshot: usize,
    pub rows: BTreeSet<String>,
}

impl Scan {
    pub fn new(id: CollisionLayerId, delete: bool, session: &EditorAuthoringSession) -> Self {
        Self {
            id,
            delete,
            revision: session.revision,
            active_scene: session.draft.as_ref().map(|draft| draft.scene_id.clone()),
            parked: None,
            index: 0,
            snapshot: 0,
            rows: Default::default(),
        }
    }

    pub fn advance(
        &mut self,
        active: &EditorAuthoringSession,
        docs: &SceneDocuments,
    ) -> Result<bool, String> {
        if self.revision != active.revision
            || self.active_scene.as_ref() != active.draft.as_ref().map(|draft| &draft.scene_id)
            || docs.pending_history.is_some()
            || docs.history_task.is_some()
            || docs.preparing_target.is_some()
            || docs.closing.is_some()
        {
            return Err("场景草稿已变化，请重新检查引用".into());
        }
        for _ in 0..crate::ui::preset_reference_check::CHECKS_PER_FRAME {
            let session = match &self.parked {
                None => active,
                Some(id) => {
                    &docs
                        .parked
                        .get(id)
                        .ok_or("场景标签已变化，请重新检查引用")?
                        .session
                }
            };
            if let Some(draft) = &session.draft {
                let records = &draft.placements.placements;
                if let Some(record) = records.get(self.index) {
                    if reference(record, self.id) {
                        self.rows
                            .insert(row(&draft.manifest.display_name, record, "打开的草稿"));
                    }
                    self.index += 1;
                    continue;
                }
                // 保留可撤销的改层和删除，防止删层后撤销复活悬空引用。
                let index = self.index - records.len();
                let command = if index < session.undo.len() {
                    session.undo.get(index)
                } else {
                    session.redo.get(index - session.undo.len())
                };
                if let Some(command) = command {
                    if !self.id.is_world()
                        && let Some(record) = command.placement_snapshot(self.snapshot)
                    {
                        if reference(record, self.id) {
                            self.rows
                                .insert(row(&draft.manifest.display_name, record, "撤销历史"));
                        }
                        self.snapshot += 1;
                        continue;
                    }
                    self.snapshot = 0;
                    self.index += 1;
                    continue;
                }
            }
            let start = self.parked.as_ref().map_or(Unbounded, Excluded);
            self.parked = docs
                .parked
                .range((start, Unbounded))
                .next()
                .map(|(id, _)| id.clone());
            if self.parked.is_none() {
                return Ok(true);
            }
            self.index = 0;
        }
        Ok(false)
    }
}

pub(super) enum Outcome {
    Saved(CollisionCatalog, CollisionLayerId),
    References(Vec<String>),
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

pub(super) fn scan_disk(
    root: &Path,
    baseline: CollisionCatalog,
    mut scan: Scan,
) -> Result<Outcome, String> {
    let _lock = ContentAuthorLock::acquire(root)?;
    if let Some(source) = baseline.layer(scan.id).and_then(|l| l.source.as_ref()) {
        scan.rows.insert(format!("工程 / {source}"));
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
                            || crate::authoring::mesh_collision_enabled(&member.asset_target)
                                == Some(true))
                    {
                        scan.rows
                            .insert(format!("院落预设 / {} / {}", preset.label, member.id));
                    }
                }
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
        Err(e) => return Err(format!("无法读取院落预设引用：{e}")),
    }
    for entry in read_scene_catalog(root)?.scenes {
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
    Ok(Outcome::References(scan.rows.into_iter().collect()))
}
