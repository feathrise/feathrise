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

/// 同一对象可在已保存、草稿和历史中分别出现，来源参与排序及去重。
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct ReferenceRow {
    pub scene: String,
    /// 未命名摆放和院落成员直接以稳定 ID 作为显示名称。
    pub object: String,
    pub object_id: Option<String>,
    pub source: &'static str,
}

fn row(scene: &str, record: &ScenePlacementRecord, source: &'static str) -> ReferenceRow {
    ReferenceRow {
        scene: scene.into(),
        object: record.editor.name.trim().into(),
        object_id: Some(record.id.clone()),
        source,
    }
}

pub(super) struct Scan {
    id: CollisionLayerId,
    delete: bool,
    scope: ReferenceScope,
    revision: u64,
    active_scene: Option<SceneId>,
    parked: Option<SceneId>,
    index: usize,
    snapshot: usize,
    rows: BTreeSet<ReferenceRow>,
}

impl Scan {
    pub fn new(
        id: CollisionLayerId,
        scope: ReferenceScope,
        delete: bool,
        session: &EditorAuthoringSession,
    ) -> Self {
        Self {
            id,
            delete,
            // 删除验证不受查看范围影响，必须继续覆盖整个工程。
            scope: if delete { ReferenceScope::All } else { scope },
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
            if self.scope == ReferenceScope::Current {
                return Ok(true);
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
    References(ReferenceResults),
}

pub(super) struct ReferenceResults {
    pub active_scene: Option<SceneId>,
    pub revision: u64,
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

pub(super) fn scan_disk(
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
            scan.scope == ReferenceScope::All || scan.active_scene.as_ref() == Some(&entry.id)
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
        active_scene: scan.active_scene,
        revision: scan.revision,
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
                            || crate::authoring::mesh_collision_enabled(&member.asset_target)
                                == Some(true))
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

#[cfg(test)]
mod tests {
    use super::*;
    use feathrise_scene_content::{SCENE_CATALOG_ASSET_PATH, SceneCatalogAsset, SceneCatalogEntry};
    use serde_json::json;
    use std::sync::Arc;

    #[test]
    fn collision_reference_scope_limits_reads_but_deletion_checks_every_scene() {
        let root =
            std::env::temp_dir().join(format!("feathrise-collision-scope-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let mut catalog = CollisionCatalog::default();
        let layer = catalog.add("验收层").unwrap();
        let mut draft = crate::authoring::test_heightfield_draft(Arc::new(vec![0; 121]));
        let placement: ScenePlacementRecord = serde_json::from_value(json!({
            "id": "active-draft", "collision_layer": layer, "translation": [0., 0., 0.],
            "yaw_degrees": 0., "scale": [1., 1., 1.]
        }))
        .unwrap();
        let mut session = EditorAuthoringSession::default();
        let mut scenes = SceneCatalogAsset::default();
        let specs = [
            (draft.scene_id.clone(), "当前地图", "active-disk"),
            (
                SceneId::parse("MAP-collision-other").unwrap(),
                "其他地图",
                "other-disk",
            ),
        ];
        for (id, label, object) in specs {
            let entry: SceneCatalogEntry = serde_json::from_value(json!({
                "id": id, "display_name": label, "folder": format!("scenes/{id}")
            }))
            .unwrap();
            fs::create_dir_all(root.join(&entry.folder)).unwrap();
            let mut record = placement.clone();
            record.id = object.into();
            let asset = json!({"schema_version": SCENE_SCHEMA_VERSION, "scene_id": id, "placements": [record]});
            fs::write(root.join(entry.placements_path()), asset.to_string()).unwrap();
            scenes.scenes.push(entry);
        }
        fs::write(
            root.join(SCENE_CATALOG_ASSET_PATH),
            serde_json::to_vec(&scenes).unwrap(),
        )
        .unwrap();
        draft.placements.placements.push(placement);
        session.draft = Some(draft);
        let docs = SceneDocuments::default();
        let read = |scope, delete| {
            let mut scan = Scan::new(layer, scope, delete, &session);
            assert!(scan.advance(&session, &docs).unwrap());
            scan_disk(&root, catalog.clone(), scan)
        };

        let expect_rows = |result| match result {
            Ok(Outcome::References(refs)) => refs.rows,
            _ => panic!("应返回完整引用列表"),
        };
        let held = ContentAuthorLock::acquire(&root).unwrap();
        let current = expect_rows(read(ReferenceScope::Current, false));
        let all = expect_rows(read(ReferenceScope::All, false));
        assert!(read(ReferenceScope::Current, true).is_err());
        drop(held);
        let deletion = expect_rows(read(ReferenceScope::Current, true));
        assert_eq!(current.len(), 2);
        assert!(current.iter().any(|row| {
            row.object_id.as_deref() == Some("active-draft") && row.source == "打开的草稿"
        }));
        assert!(current.iter().any(|row| {
            row.object_id.as_deref() == Some("active-disk")
                && row.source == "已保存"
                && row.scene == "当前地图"
        }));
        assert_eq!(all.len(), 3);
        assert!(all.iter().any(|row| {
            row.object_id.as_deref() == Some("other-disk") && row.scene == "其他地图"
        }));
        assert_eq!(deletion, all);

        // 只回收本测试创建的已知文件与空目录，绝不递归清理外部路径。
        for entry in &scenes.scenes {
            fs::remove_file(root.join(entry.placements_path())).unwrap();
            fs::remove_dir(root.join(&entry.folder)).unwrap();
        }
        fs::remove_file(root.join(SCENE_CATALOG_ASSET_PATH)).unwrap();
        fs::remove_dir(root.join("scenes")).unwrap();
        fs::remove_file(
            feathrise_scene_content::authoring_io::content_author_lock_path(&root).unwrap(),
        )
        .unwrap();
        fs::remove_dir(root).unwrap();
    }
}
