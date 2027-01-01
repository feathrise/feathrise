//! 在后台把草稿和相同原件作差。只有对应场景正常打开且仍未被作者编辑，才整份交换。

use super::{Sources, active_ready};
use crate::{
    authoring::{AuthoringRetirement, EditorAuthoringSession, courtyards::{CourtyardAuthoringState, PendingVisualSync},
        files::{safe_asset_path, workspace_asset_root}, placement_deletion::{self, PlacementDeletionIntents},
        placement_folders::{self, PlacementFolders}, save::batch::validate_placements_by_source},
    resources::SceneEditorState,
};
use bevy::prelude::*;
use feathrise_editor_core::recovery::{ApplyDraft, DraftPayload, DraftProgress, DraftStep};
use feathrise_scene_content::{
    SCENE_MANIFEST_FILE_NAME, SCENE_PLACEMENTS_FILE_NAME, SCENE_PLACEMENTS_GLB_FILE_NAME,
    SceneEnvironmentDescriptor, SceneManifestAsset, ScenePlacementsAsset,
    authoring_io::{bytes_hash, compare_content_hash, parse_json_bytes},
};
use std::{collections::BTreeMap, io::Read, path::{Path, PathBuf}, sync::Arc};

#[cfg(test)]
#[path = "tests.rs"]
mod tests;

struct Prepared {
    sources: Sources,
    placements: ScenePlacementsAsset,
    folders: Arc<PlacementFolders>,
    environment: Option<SceneEnvironmentDescriptor>,
    deletions: PlacementDeletionIntents,
    visuals: PendingVisualSync,
}

/// 路径按工程资产根重建，禁止恢复文件把任意外部路径交给读取器。
fn read_source(root: &Path, relative: &str, sources: &[(PathBuf, Option<String>)]) -> Result<(Vec<u8>, String), String> {
    let path = safe_asset_path(root, relative)?;
    let (_, Some(expected)) = sources.iter().find(|(file, _)| *file == path).ok_or("场景恢复来源不一致")?
        else { return Err("场景恢复缺少来源摘要".into()); };
    let mut bytes = Vec::new();
    feathrise_editor_scene_files::content::open_asset(root, relative)?
        .read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    compare_content_hash(expected, &bytes_hash(&bytes))?;
    Ok((bytes, expected.clone()))
}

pub(super) fn prepare(key: &str, payload: DraftPayload) -> Result<ApplyDraft, String> {
    let json: serde_json::Value = serde_json::from_slice(&payload.bytes).map_err(|e| e.to_string())?;
    let root = workspace_asset_root();
    let path = json["path"].as_str().ok_or("场景摆放文件路径无效")?;
    let (folder, name) = path.rsplit_once('/').ok_or("场景摆放目录无效")?;
    if !matches!(name, SCENE_PLACEMENTS_GLB_FILE_NAME | SCENE_PLACEMENTS_FILE_NAME) || payload.sources.len() != 2 {
        return Err("场景草稿来源清单无效".into());
    }
    let manifest_path = format!("{folder}/{SCENE_MANIFEST_FILE_NAME}");
    let (bytes, manifest_hash) = read_source(&root, &manifest_path, &payload.sources)?;
    let manifest: SceneManifestAsset = parse_json_bytes(&bytes).map_err(|e| e.to_string())?;
    let (bytes, hash) = read_source(&root, path, &payload.sources)?;
    let original = feathrise_scene_glb::read_scene_placements(&bytes, path)?;
    let sources = Sources {
        root, path: path.to_owned(), placements: Some(hash), manifest: Some(manifest_hash),
    };
    Ok(apply_document(decode(key, json, sources, manifest, original)?))
}

fn apply_document(document: Prepared) -> ApplyDraft {
    let mut pending = Some(document);
    Box::new(move |world, step| {
        let Some(next) = pending.as_ref() else { return Err("这份场景草稿已处理".into()); };
        match next.ready(world) {
            Ok(false) => Ok(DraftProgress::Busy),
            Err(error) => {
                world.get_resource_or_init::<AuthoringRetirement>().push(pending.take());
                Err(error)
            }
            Ok(true) => {
                if step == DraftStep::Probe { return Ok(DraftProgress::Ready); }
                pending.take().unwrap().adopt(world);
                Ok(DraftProgress::Adopted(super::capture::adopted(world)))
            }
        }
    })
}

fn decode(key: &str, mut json: serde_json::Value, sources: Sources, manifest: SceneManifestAsset,
    original: ScenePlacementsAsset) -> Result<Prepared, String> {
    if manifest.id.as_str() != key || original.scene_id != manifest.id {
        return Err("草稿和正式文件所属的场景不一致".into());
    }
    let folders = Arc::new(placement_folders::read_fields(&json)?);
    let environment = if let Some(value) = json.get_mut("environment") {
        let environment: SceneEnvironmentDescriptor = serde_json::from_value(value.take()).map_err(|e| e.to_string())?;
        environment.validate()?;
        Some(environment)
    } else { None };
    let placements: ScenePlacementsAsset = serde_json::from_value(json).map_err(|e| e.to_string())?;
    validate_placements_by_source(&placements, &manifest.id, manifest.world_bounds().ok_or("场景清单范围无效")?,
        manifest.terrains.as_deref())?;

    // 已保存的未修改成员继续用正式实例。新增、变化和删除进入与多选 LOD 相同的分帧队列。
    let mut previous = BTreeMap::new();
    for (index, record) in original.placements.into_iter().enumerate() {
        if previous.insert(record.id.clone(), (index, record)).is_some() {
            return Err("原场景包含重复摆放 ID，无法确定恢复对象".into());
        }
    }
    let mut updates = Vec::new();
    for (index, record) in placements.placements.iter().enumerate() {
        if previous.remove(&record.id).is_none_or(|(_, old)| old != *record) {
            updates.push((index, record.clone(), true));
        }
    }
    let deletions = PlacementDeletionIntents::recovered(previous.keys().map(String::as_str));
    let removed = previous.into_values().map(|(index, record)| (index, record, false));
    // 后台不知道主世界最终的结构代次。队列遇到不同代次时沿用稳定 ID 索引重新定位。
    let visuals = PendingVisualSync::prepare(manifest.id, 0, updates.into_iter().chain(removed));
    Ok(Prepared { sources, placements, folders, environment, deletions, visuals })
}

impl Prepared {
    fn ready(&self, world: &mut World) -> Result<bool, String> {
        let Some(session) = world.get_resource::<EditorAuthoringSession>() else { return Ok(false); };
        let Some(draft) = session.draft.as_ref().filter(|d| d.scene_id == self.placements.scene_id)
            else { return Ok(false); };
        if Sources::current(draft) != self.sources {
            return Err("打开的场景来源已变化，保留正式文件和恢复副本".into());
        }
        let Some(editor) = world.get_resource::<SceneEditorState>() else { return Ok(false); };
        if !editor.open || editor.selected_scene_id.as_ref() != Some(&draft.scene_id) { return Ok(false); }
        if !session.undo.is_empty() || !session.redo.is_empty() || !session.placement_deletions.is_empty()
            || !draft.source_glb_edits.is_empty() || !draft.glb_deletions.is_empty()
            || (editor.dirty || session.has_scene_data_changes()) && !session.current_draft_is_unedited_load_migration()
        {
            return Err("当前场景已有编辑，保留现有草稿和恢复副本".into());
        }
        if world.get_resource::<CourtyardAuthoringState>().is_none_or(|s| s.save_pending() || s.visual_sync_pending()) {
            return Ok(false);
        }
        Ok(active_ready(world))
    }

    fn adopt(self, world: &mut World) {
        let Self { placements, folders, environment, deletions, visuals, .. } = self;
        world.resource_scope(|world, mut session: Mut<EditorAuthoringSession>| {
            let draft = session.draft.as_mut().unwrap();
            let id = draft.scene_id.clone();
            let old = (std::mem::replace(&mut draft.placements, placements),
                std::mem::replace(&mut draft.object_folders, folders));
            draft.recovered_placements = true;
            world.get_resource_or_init::<AuthoringRetirement>().push(old);
            if !deletions.is_empty() {
                placement_deletion::withdraw_document(&mut world.commands(), &id, &session.placement_deletions);
                session.placement_deletions = deletions;
                placement_deletion::register_document(&mut world.commands(), &id, &session.placement_deletions);
            }
            session.loaded_migration_revision = None;
            session.forget_history_start_for(&id);
            session.scene_objects_revision = session.scene_objects_revision.wrapping_add(1);
            let mut editor = world.resource_mut::<SceneEditorState>();
            session.mark_placement_structure_changed(&mut editor);
            if let Some(environment) = environment {
                session.draft.as_mut().unwrap().manifest.environment = environment;
                session.mark_environment_changed(&mut editor);
            }
        });
        world.resource_mut::<CourtyardAuthoringState>().adopt_visuals(visuals);
    }
}
