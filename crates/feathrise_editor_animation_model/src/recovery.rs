//! 独立 GLB 复用正式编码和原文件会话。恢复只替换内存中的干净文档，不写回工程。

use crate::{
    data::AnimationDocument,
    host::AnimationHost,
    media::{AssetPreviewWorkspace, central_glb, is_glb},
    resources::{AnimationDocumentVersion, AnimationEditorState, Retired, Session},
};
use bevy::prelude::*;
use feathrise_editor_assets::files::safe_asset_path;
use feathrise_editor_core::recovery::{ApplyDraft, DraftAdapter, DraftCapture, DraftPayload, DraftProgress, DraftStep};
use std::path::PathBuf;

pub fn adapter() -> DraftAdapter {
    DraftAdapter { kind: "glb", collect, prepare, bind: |world, key| {
        let path = available_path(world, key)?;
        let version = AnimationDocumentVersion::capture(world.resource::<AnimationEditorState>().sessions.get(&path)?);
        Some(Box::new(move |world, key| {
            let path = opened_path(world, key)?;
            Some(version.matches(world.resource::<AnimationEditorState>().sessions.get(&path)?))
        }))
    } }
}

/// 短时占用只挡首次解码和实际采用；已解码的同一文档可等原占用解除，不按切签丢弃。
fn available_path(world: &World, key: &str) -> Option<PathBuf> {
    let path = opened_path(world, key)?;
    let host = world.resource::<AnimationHost>();
    let state = world.resource::<AnimationEditorState>();
    (!host.switching_scene && !host.reserves_file(&path) && !state.source_write_reserved(&path)).then_some(path)
}

/// 只在原媒体入口已打开对应文件后解码大模型。后台完成时重新核对，切签期间不抢占当前画布。
fn opened_path(world: &World, key: &str) -> Option<PathBuf> {
    let host = world.get_resource::<AnimationHost>()?;
    if !host.open || host.closing || host.asset_root() != host.project_identity.as_ref()?.asset_root
        || central_glb(world.get_resource::<AssetPreviewWorkspace>()?, host.tab) != Some(key)
    {
        return None;
    }
    let path = safe_asset_path(host.asset_root(), key).ok()?;
    let state = world.get_resource::<AnimationEditorState>()?;
    (state.active.as_ref() == Some(&path) && state.rig_preview.is_none()).then_some(path)
}

fn collect(world: &mut World, captures: &mut Vec<DraftCapture>) {
    world.try_resource_scope(|world, mut state: Mut<AnimationEditorState>| {
        let Some(host) = world.get_resource::<AnimationHost>() else { return; };
        let Some(project) = &host.project_identity else { return; };
        state.bypass_change_detection().collect_recovery(host, |path, session, revision| {
            let Some(origin) = project.origin(path) else { return; };
            if !is_glb(&origin.relative) { return; }
            let mut capture = DraftCapture { key: origin.relative, revision, encode: None };
            if let Some(session) = session {
                // 跨文件导入和资源清理另有发布许可，不能丢掉许可直接恢复为普通编辑。
                capture.encode = Some(if session.pose.is_some() {
                    Box::new(|| Err("GLB 含未插帧姿态，请插帧或重置姿态后再保存".into()))
                } else if session.cleanup_gate(path, None, None).is_some() {
                    Box::new(|| Err("GLB 含需复核场景引用的跨文件导入或资源清理，请手动保存".into()))
                } else {
                    let document = session.document.clone();
                    Box::new(move || Ok(DraftPayload {
                        sources: document.recovery_sources()?,
                        bytes: document.encode()?,
                    }))
                });
            }
            captures.push(capture);
        });
    });
}

fn prepare(key: &str, payload: DraftPayload) -> Result<ApplyDraft, String> {
    let (path, _) = payload.sources.first().ok_or("GLB 草稿缺少来源")?;
    if !is_glb(key) || !path.is_absolute() {
        return Err("GLB 草稿来源路径无效".into());
    }
    // 复用原加载器冻结外链。公共存储核对后到本次解码之间的替换也必须拒绝。
    let disk = AnimationDocument::load(path)?;
    if disk.recovery_sources()? != payload.sources {
        return Err("GLB 原件或外链已经变化".into());
    }
    let mut session = Session::new(disk.recovery_draft(payload.bytes)?);
    session.saved_cursor = None;
    let mut prepared = Some(session);
    let key = key.to_owned();
    Ok(Box::new(move |world, step| {
        let Some(path) = available_path(world, &key) else { return Ok(DraftProgress::Busy); };
        let mut state = world.resource_mut::<AnimationEditorState>();
        if state.busy() || state.has_source_work(|source| source == path) { return Ok(DraftProgress::Busy); }
        if let Some(reason) = state.cleanup_write_blocker(&path) { return Err(reason.into()); }
        let Some(current) = state.sessions.get(&path) else { return Ok(DraftProgress::Busy); };
        if current.dirty() || !current.history.is_empty() || current.mesh_visual_needs_proof() {
            return Err("已打开的 GLB 存在编辑或历史，不能覆盖".into());
        }
        if current.source_changed && !current.external_change_confirmed { return Ok(DraftProgress::Busy); }
        let candidate = prepared.as_ref().ok_or("GLB 草稿已经采用")?;
        if current.external_change_confirmed || !current.document.same_disk_version(&candidate.document) {
            return Err("已打开的 GLB 与草稿原件不符".into());
        }
        if step == DraftStep::Probe { return Ok(DraftProgress::Ready); }
        let mut session = prepared.take().expect("已核对恢复候选");
        session.timeline_open = current.timeline_open;
        // 原会话沿动画工作槽后台释放；新会话无历史，保存仍走原文档的磁盘版本检查。
        state.retired = state.sessions.insert(path.clone(), session).map(Retired::Session);
        state.playing = false;
        state.source_revision = state.source_revision.wrapping_add(1).max(1);
        state.changed();
        Ok(DraftProgress::Adopted(state.sessions.recovery_revision(&path)))
    }))
}

#[cfg(test)]
mod tests;
