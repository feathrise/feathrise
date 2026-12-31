//! 非活动动画源也由原GLB保存事务收口，未插键姿态必须回到原编辑器显式处理。

use super::AnimationEditorState;
use feathrise_editor_animation_model::{assembly::AnimationOperations, resources::{AnimationDraftRevision, DocumentSaveWait}};
use feathrise_editor_animation_model::host::AnimationProjectIdentity;
use feathrise_editor_core::save_report::SaveFile;
use crate::standalone::project_close::types::{AnimationCloseDrafts, ProjectCloseSnapshot};
use bevy::prelude::*;
use std::{path::{Path, PathBuf}, sync::Arc};

#[derive(Resource, Default)]
pub(crate) struct AnimationCloseInventory {
    revision: Option<AnimationDraftRevision>,
    after: Option<PathBuf>,
    gathering: AnimationCloseDrafts,
    ready: Option<Arc<AnimationCloseDrafts>>,
}

pub(crate) fn latest_files(world: &World) -> Option<&Arc<[SaveFile]>> {
    world.get_resource::<AnimationEditorState>()?.save_files.as_ref()
}

/// 单项只查命中的源文件。全工程沿用下面的分帧盘点，不在清单打开时遍历所有动画。
pub(crate) fn planned_files(world: &World, path: Option<&Path>) -> Vec<SaveFile> {
    let Some(path) = path else { return Vec::new(); };
    world.get_resource::<AnimationEditorState>().and_then(|state| state.sessions.get(path))
        .filter(|session| session.dirty()).map(|session| session.planned_save(path)).into_iter().collect()
}

pub(crate) fn gather_inventory(
    animation: Option<Res<AnimationEditorState>>,
    mut capture: ResMut<AnimationCloseInventory>,
) {
    let Some(animation) = animation else { return; };
    let revision = animation.sessions.draft_revision();
    if capture.revision.as_ref() != Some(&revision) {
        *capture = AnimationCloseInventory { revision: Some(revision), ..default() };
    }
    if capture.ready.is_some() { return; }
    for _ in 0..16 {
        let Some((path, pose)) = animation.sessions.next_draft(capture.after.as_deref()) else {
            capture.ready = Some(Arc::new(std::mem::take(&mut capture.gathering)));
            return;
        };
        let label = format!("动画：{}", path.display());
        capture.after = Some(path.to_owned());
        if pose && capture.gathering.blocked.is_none() {
            capture.gathering.blocked = Some(format!("动画{}仍有未插键姿态，请先插入姿态或重置姿态", path.display()));
        }
        if !capture.gathering.outline.is_empty() { capture.gathering.outline.push('\n'); }
        capture.gathering.outline.push_str("• ");
        capture.gathering.outline.push_str(&label);
        capture.gathering.files.push(animation.sessions[path].planned_save(path));
        capture.gathering.entries.push((path.to_owned(), label));
    }
}

pub(crate) fn collect(
    world: &World,
    snapshot: &mut ProjectCloseSnapshot,
) {
    let Some(state) = world.get_resource::<AnimationEditorState>() else {
        return;
    };
    if state.busy() {
        snapshot.pending("动画读取、编辑或GLB保存尚未完成");
    }
    if state.drag.is_some() || state.timeline_held || state.pose_mouse_owned {
        snapshot.blocked("请先结束动画时间轴或骨骼拖动");
    }
    let count = state.sessions.draft_count();
    if count == 0 { return; }
    let revision = state.sessions.draft_revision();
    let ready = world.get_resource::<AnimationCloseInventory>()
        .filter(|capture| capture.revision.as_ref() == Some(&revision))
        .and_then(|capture| capture.ready.as_ref());
    if let Some(inventory) = ready {
        if let Some(reason) = inventory.blocked.as_ref() { snapshot.blocked(reason.clone()); }
    } else {
        snapshot.animation_inventory_pending = true;
    }
    snapshot.unsaved.include_animation(count, ready.cloned());
}

pub(crate) fn project_identity(world: &World) -> Option<AnimationProjectIdentity> {
    let root = world.get_resource::<super::DocumentState>()?.asset_root();
    let context = super::project_context(root, world.get_resource::<crate::workbench::WorkbenchModel>())?;
    Some(AnimationProjectIdentity { asset_root: root.to_owned(), context })
}

/// 工程队列单飞。保留派发时的原件票和弱会话身份，手动重存同一路径不能替它确认退出。
#[derive(Resource)]
struct ProjectAnimationSave(DocumentSaveWait);

pub(crate) fn request(world: &mut World, path: &Path) -> Result<(), String> {
    let save = world.get_resource::<AnimationOperations>().ok_or("动画保存操作尚未初始化")?.save;
    let documents = world.get_resource::<super::DocumentState>().ok_or("工程资产目录尚未初始化")?;
    let project = project_identity(world);
    // 正式场景宿主通过保存门禁分帧核对活动和停放文档。只有未安装场景检查的独立宿主
    // 才在这里沿用原请求复核，避免正式全部保存先同步遍历、再重复分帧遍历。
    if !world.contains_resource::<feathrise_editor_animation_model::resources::CleanupReferences>()
        && let Some(session) = world.get_resource::<AnimationEditorState>().and_then(|state| state.sessions.get(path))
            .filter(|session| session.transfer_dirty())
    {
        let origin = project.as_ref().and_then(|project| project.origin(path))
            .ok_or("GLB 保存目标不属于当前工程资产目录")?;
        let active = world.get_resource::<crate::authoring::EditorAuthoringSession>();
        let parked = world.get_resource::<crate::ui::scene_documents::SceneDocuments>()
            .into_iter().flat_map(|docs| docs.parked.values().map(|doc| &doc.session));
        super::super::structure_edits::check_glb_write(path, &origin.relative, Some(session.document.source_path()),
            active.into_iter().chain(parked), documents)?;
    } else if documents.file_writes.blocks_blender(path) {
        return Err("该 GLB 正在 Blender 中编辑".into());
    } else if documents.file_writes.blocks_write(path) {
        return Err("动画源文件仍由文件整理事务占用，请等待采用真实回执".into());
    }
    let mut state = world
        .get_resource_mut::<AnimationEditorState>()
        .ok_or("动画会话尚未初始化")?;
    save(&mut state, path, project.as_ref())?;
    let mut wait = None;
    if state.saving_source() != Some(path) || !state.track_document_save(&mut wait, path) {
        return Err("动画保存请求与当前会话不符".into());
    }
    world.insert_resource(ProjectAnimationSave(wait.ok_or("动画保存缺少请求票据")?));
    Ok(())
}

pub(crate) fn poll(world: &World, path: &Path) -> Result<bool, String> {
    let state = world
        .get_resource::<AnimationEditorState>()
        .ok_or("动画会话已变化")?;
    if let Some((_, result)) = state
        .project_save_receipt
        .as_ref()
        .filter(|(source, _)| source == path)
    {
        result.as_ref().map_err(Clone::clone)?;
    } else if !state.busy() {
        return Err(format!("动画{}缺少原保存成功回执", path.display()));
    }
    if state.busy() {
        return Ok(false);
    }
    let session = state
        .sessions
        .get(path)
        .ok_or("动画源会话已变化，已停止工程关闭")?;
    if session.dirty() {
        return Err(format!(
            "动画{}仍有未保存修改：{}",
            path.display(),
            state.status
        ));
    }
    if !world.get_resource::<ProjectAnimationSave>().is_some_and(|save| save.0.adopted(state)) {
        return Err("动画保存请求或会话已变化，请核对后重新保存".into());
    }
    Ok(true)
}
