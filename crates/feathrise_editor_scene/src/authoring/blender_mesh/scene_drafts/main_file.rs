//! 以目标文件为边界发布场景 GLB 保存、放弃和 Blender 导出的权威版本。

use std::{path::PathBuf, sync::Arc};

use bevy::prelude::*;
use feathrise_editor_scene_files::{check_scene_file, verify_placement_glb_hash};
use feathrise_editor_scene_model::io::main_glb::ReadMainSceneGlb;
use feathrise_scene_content::{
    ActiveDynamicScene, ContentAuthorLock, SceneAuthorPreview, SceneContentRegistry, SceneId, SceneManifestAsset,
    ScenePlacementsAsset, authoring_io::file_hash,
};
use feathrise_scene_save::authoring_transaction::{PreparedWrite, commit_prepared_writes_checked};

use crate::{
    authoring::{
        EditorAuthoringSession,
        load::MainSceneGlb,
        placement_deletion::{self, PreparedPlacementDeletions},
        placement_folders::PlacementFolders,
        resources::PlacementPreviewHandoffSnapshot,
        save::batch::{MainGlbDraft, prepare_main_glb_write, validate_placements_by_source},
        scene_motion::SceneMotionDocument,
        source_glbs::{SourceGlbEdits, SourceGlbSave},
        water_handoff::{WaterFileHandoff, schedule_placement_preview_cleanup},
    },
    resources::SceneEditorState,
    ui::{scene_documents::SceneDocuments, scene_source_glb::source_ownership},
};

use super::{CheckedMain, Slot, history::PreparedHistory, retire};

pub(super) struct SaveMain {
    pub(super) main: CheckedMain,
    pub(super) folders: Arc<PlacementFolders>,
    pub(super) edits: SourceGlbEdits,
    pub(super) motion: SceneMotionDocument,
    pub(super) manifest: SceneManifestAsset,
}

impl SaveMain {
    pub(super) async fn save(
        self, root: PathBuf, read_main_scene_glb: ReadMainSceneGlb, deleted: &std::collections::HashSet<String>,
    ) -> Result<MainSceneGlb, String> {
        let CheckedMain { owner, relative, basis, desired, .. } = self.main;
        let path = root.join(&relative);
        let expected = &basis.digest;
        let saved_digest = {
            let _lock = ContentAuthorLock::acquire(&root)?;
            self.edits.verify_scene(&relative, Some(expected))?;
            verify_placement_glb_hash(expected, &file_hash(&path)?)?;
            let bounds = self.manifest.world_bounds().ok_or("主场景的摆放范围无效")?;
            validate_placements_by_source(&desired, &owner.scene, bounds, self.manifest.terrains.as_deref())?;
            if desired.placements.iter().any(|placement| !placement.collision_layer.is_world()) {
                let catalog = feathrise_scene_content::CollisionCatalog::read(&root)?;
                for placement in &desired.placements {
                    if catalog.layer(placement.collision_layer).is_none() {
                        return Err(format!("对象 {} 的碰撞层已删除，请重新选择", placement.id));
                    }
                }
            }
            let staged = self.edits.only_path(&relative);
            let frozen = staged.as_ref().map(|edits| SourceGlbSave::prepare(&root, edits)).transpose()?;
            let (_, digest, _, _, bytes) = prepare_main_glb_write(&path, &basis.bytes, MainGlbDraft {
                display_name: &self.manifest.display_name, relative: &relative, expected, placements: &desired, folders: &self.folders,
                motion: &self.motion, edits: &self.edits, deleted,
            }).map_err(|error| error.to_string())?;
            if let Some(bytes) = bytes {
                commit_prepared_writes_checked(vec![PreparedWrite::new(path.clone(), bytes)], |_, path| {
                    if let Some(frozen) = &frozen { frozen.check_source(path)?; }
                    check_scene_file(&self.edits, &relative, path, expected)
                }).map_err(|error| error.message().to_owned())?;
            }
            digest.unwrap_or_else(|| expected.clone())
        }; // 所有写前校验和正式替换共享作者锁，回读等待不占用该锁。
        let mut saved = read_main_scene_glb(path, relative).await?;
        if saved.digest != saved_digest || saved.placements.scene_id != owner.scene {
            return Err("主场景已在保存回读期间变化，无法取得 Blender 启动凭据".into());
        }
        saved.prepare_adoption().await;
        Ok(saved)
    }
}

/// Blender 导出、保存或放弃都使用同一份已核验的场景和历史候选。
pub(super) fn adopt_main(
    world: &mut World, slot: &Slot, path: &str, file: MainSceneGlb, history: PreparedHistory,
    deletions: Option<PreparedPlacementDeletions>,
    previews: Vec<PlacementPreviewHandoffSnapshot>, already_published: bool,
) -> Result<(), String> {
    let scene = &slot.scene;
    let checked = (|| {
        if file.placements.scene_id != *scene {
            return Err("Blender 写回的 GLB 缺少原场景身份".into());
        }
        if !already_published && file.publish_placements.is_none() {
            return Err("主场景 GLB 尚未准备正式摆放快照".into());
        }
        let session = slot.session(world).ok_or("原主场景文档已关闭或更换")?;
        if deletions.as_ref().is_some_and(|prepared| !prepared.matches(&session.placement_deletions)) {
            return Err("摆放删除意图在等待期间已变化，请重新打开".into());
        }
        verify_preview_source(world, slot, path)?;
        prepare_preview_cleanup(world, slot, previews, already_published)?;
        clear_preview_source(world, slot, path)
    })();
    if let Err(error) = checked {
        retire(world, (file, history, deletions));
        return Err(error);
    }
    let MainSceneGlb { placements, digest, motion, folders, bytes, publish_placements, .. } = file;
    let mut old_main = None;
    update_slot(world, slot, history, |session| {
        let draft = session.draft.as_mut().expect("已核对原场景文档");
        draft.placement_glb_hash = Some(digest);
        old_main = Some((
            std::mem::replace(&mut draft.placements, placements),
            std::mem::replace(&mut draft.object_folders, folders),
            std::mem::replace(&mut draft.motion, motion),
        ));
        session.placement_structure_revision = session.placement_structure_revision.wrapping_add(1);
        session.placement_derived_pose_revision = session.placement_derived_pose_revision.wrapping_add(1);
        session.scene_objects_revision = session.scene_objects_revision.wrapping_add(1);
    });
    if let Some(prepared) = deletions {
        if slot.parked {
            world.resource_scope(|world, mut docs: Mut<SceneDocuments>| {
                let session = &mut docs.parked.get_mut(scene).unwrap().session;
                placement_deletion::apply_prepared(&mut world.commands(), session, scene, prepared);
            });
        } else {
            world.resource_scope(|world, mut session: Mut<EditorAuthoringSession>| {
                placement_deletion::apply_prepared(&mut world.commands(), &mut session, scene, prepared);
            });
        }
    }
    retire(world, (old_main, bytes));
    if let Some(placements) = publish_placements {
        let previous = publish_placements_asset(world, slot, path, placements);
        retire(world, previous);
    }
    Ok(())
}

pub(super) fn retire_source_draft(world: &mut World, slot: &Slot, path: &str, history: PreparedHistory) -> Result<(), String> {
    if let Err(error) = clear_preview_source(world, slot, path) {
        retire(world, history);
        return Err(error);
    }
    update_slot(world, slot, history, |_| {});
    Ok(())
}

fn clear_preview_source(world: &mut World, slot: &Slot, path: &str) -> Result<(), String> {
    let identity = world.get_resource::<SceneDocuments>()
        .and_then(|documents| documents.sessions.identity(&slot.scene)).cloned();
    source_ownership::clear_path(world, &slot.scene, identity.as_ref(), path)
}

pub(super) fn verify_preview_source(world: &World, slot: &Slot, path: &str) -> Result<(), String> {
    let session = world.get_resource::<SceneDocuments>().and_then(|documents| documents.sessions.identity(&slot.scene));
    source_ownership::verify_path(world, &slot.scene, session, path).map(|_| ())
}

fn begin_active_preview(
    world: &mut World, slot: &Slot, previews: &mut Vec<PlacementPreviewHandoffSnapshot>,
) -> Result<Option<(u64, u64)>, String> {
    let active = world.get_resource::<ActiveDynamicScene>().is_some_and(|active| active.scene_id.as_ref() == Some(&slot.scene));
    let revision = world.get_resource::<feathrise_scene::ScenePlacementRuntimeStatus>()
        .map(|status| (status.revision, status.attempt_revision, status.progress_revision));
    let now = world.get_resource::<Time<Real>>().map(|time| time.elapsed()).unwrap_or_default();
    if active {
        let (current, attempt, progress) = revision.ok_or("正式摆放运行时尚未就绪")?;
        let mut handoff = world.get_resource_mut::<WaterFileHandoff>().ok_or("场景预览交接尚未初始化")?;
        handoff.begin_placement(slot.scene.clone(), current, attempt, progress, previews, &mut Vec::new(), now)?;
        return Ok(Some((current, attempt)));
    }
    Ok(None)
}

fn prepare_preview_cleanup(
    world: &mut World, slot: &Slot, mut previews: Vec<PlacementPreviewHandoffSnapshot>, already_published: bool,
) -> Result<(), String> {
    if previews.is_empty() || !already_published && begin_active_preview(world, slot, &mut previews)?.is_some() { return Ok(()); }
    let mut handoff = world.get_resource_mut::<WaterFileHandoff>().ok_or("场景预览交接尚未初始化")?;
    schedule_placement_preview_cleanup(&mut handoff, &slot.scene, previews).map_err(|_| "上一批场景预览仍在回收".into())
}

// 放弃前先让正式候选经过原运行时交接，原作者数据和待回收预览留到 Ready 后一起采用。
pub(super) struct DiscardPreview {
    pub(super) scene: SceneId,
    document: Option<Arc<()>>,
    baseline: (u64, u64),
    previous: Option<(Handle<ScenePlacementsAsset>, ScenePlacementsAsset)>,
}

impl DiscardPreview {
    pub(super) fn start(world: &mut World, slot: &Slot, path: &str, file: &mut MainSceneGlb) -> Result<Option<Self>, String> {
        if file.publish_placements.is_none() { return Err("主场景 GLB 尚未准备正式摆放快照".into()); }
        let Some(baseline) = begin_active_preview(world, slot, &mut Vec::new())? else { return Ok(None); };
        let previous = publish_placements_asset(world, slot, path, file.publish_placements.take().unwrap());
        let document = world.get_resource::<SceneDocuments>().and_then(|docs| docs.sessions.identity(&slot.scene)).cloned();
        Ok(Some(Self { scene: slot.scene.clone(), document, baseline, previous }))
    }

    pub(super) fn restore(self, world: &mut World) {
        let current = world.get_resource::<SceneDocuments>().and_then(|docs| docs.sessions.identity(&self.scene));
        if !super::same_identity(self.document.as_ref(), current) {
            retire(world, self.previous);
            return; // 新打开的同名场景可能复用了文件句柄，不能把旧预览还给它。
        }
        if let Some(mut handoff) = world.get_resource_mut::<WaterFileHandoff>() {
            handoff.cancel_placement_probe(&self.scene, self.baseline);
        }
        if let Some((handle, previous)) = self.previous {
            let candidate = world.get_resource_mut::<Assets<ScenePlacementsAsset>>()
                .and_then(|mut assets| assets.get_mut(&handle).map(|mut value| std::mem::replace(&mut *value, previous)));
            retire(world, candidate);
        }
        world.write_message(feathrise_scene::ScenePlacementRebuildRequest { scene_id: self.scene });
    }
}

fn publish_placements_asset(world: &mut World, slot: &Slot, path: &str, placements: ScenePlacementsAsset) -> Option<(Handle<ScenePlacementsAsset>, ScenePlacementsAsset)> {
    let handle = world.get_resource::<SceneAuthorPreview>().and_then(|preview| preview.for_scene(&slot.scene))
        .map(|preview| preview.placements.clone()).or_else(|| world.get_resource::<SceneDocuments>().and_then(|documents| {
        documents.parked_preview_storage.get(&slot.scene).or(documents.preview_storage.as_ref())
            .filter(|preview| preview.scene_id == slot.scene).map(|preview| preview.placements.clone())
    })).or_else(|| world.get_resource::<SceneContentRegistry>().and_then(|registry|
        registry.handles(&slot.scene)).map(|handles| handles.placements.clone()));
    let previous = handle.and_then(|handle| {
        let mut assets = world.get_resource_mut::<Assets<ScenePlacementsAsset>>()?;
        let mut saved = assets.get_mut(&handle)?;
        Some((handle, std::mem::replace(&mut *saved, placements)))
    });
    if let Some(server) = world.get_resource::<AssetServer>() { server.reload(PathBuf::from(path)); }
    world.write_message(feathrise_scene::ScenePlacementRebuildRequest { scene_id: slot.scene.clone() });
    previous
}

fn update_slot(
    world: &mut World, slot: &Slot, mut history: PreparedHistory,
    change: impl FnOnce(&mut EditorAuthoringSession),
) {
    let order = history.order.take();
    // 外部源在 Blender 原地换代时，若只有重做记录失效，当前场景并未修改，保留各自脏状态。
    let history_only = slot.session(world).and_then(|session| session.draft.as_ref())
        .is_some_and(|draft| draft.source_glb_edits.same_working_copy(&history.edits));
    let update = |session: &mut EditorAuthoringSession| {
        let draft = session.draft.as_mut().expect("已核对文档");
        let previous = std::mem::replace(&mut draft.source_glb_edits, history.edits);
        let undo = std::mem::replace(&mut session.undo, history.undo);
        let redo = std::mem::replace(&mut session.redo, history.redo);
        draft.terrain_documents.scoped_through -= history.undo_removed.partition_point(|&i| i < draft.terrain_documents.scoped_through);
        let migration = session.loaded_migration_revision == Some(session.revision);
        change(session);
        session.revision = session.revision.wrapping_add(1);
        session.loaded_migration_revision = migration.then_some(session.revision);
        let draft = session.draft.as_ref().unwrap();
        let dirty = session.has_scene_data_changes() || !draft.source_glb_edits.is_empty()
            || !draft.glb_deletions.is_empty() || history.local_edits;
        (dirty, (previous, undo, redo, history.undo_removed))
    };
    let retired = if slot.parked {
        let (name, dirty, retired) = {
            let mut documents = world.resource_mut::<SceneDocuments>();
            let snapshot = documents.parked.get_mut(&slot.scene).expect("已核对停放文档");
            let (dirty, retired) = update(&mut snapshot.session);
            let dirty = if history_only { snapshot.dirty } else { dirty };
            snapshot.dirty = dirty;
            let order = std::mem::replace(&mut snapshot.history_order, order.expect("已冻结停放标签的历史顺序"));
            (snapshot.session.draft.as_ref().unwrap().manifest.display_name.clone(), dirty, (retired, Some(order)))
        };
        world.resource_mut::<SceneDocuments>().upsert(slot.scene.clone(), name, dirty);
        retired
    } else {
        let (dirty, retired) = update(&mut world.resource_mut::<EditorAuthoringSession>());
        let global = world.get_resource::<crate::authoring::GlobalEnvironmentAuthoringState>()
            .is_some_and(|state| state.dirty);
        if !history_only && let Some(mut editor) = world.get_resource_mut::<SceneEditorState>() { editor.dirty = dirty || global; }
        (retired, None)
    };
    retire(world, retired);
}

/// 单文件保存、放弃及 Blender 写回都不能拆开一次跨文件的撤销/重做。
pub(super) fn verify_history(session: &EditorAuthoringSession, path: &str, main: bool) -> Result<(), String> {
    if session.undo.couples_glb(path, main) || session.redo.couples_glb(path, main) {
        return Err(format!("「{path}」的撤销或重做包含跨文件联合编辑。请先保存完整场景，再打开 Blender。"));
    }
    Ok(())
}
