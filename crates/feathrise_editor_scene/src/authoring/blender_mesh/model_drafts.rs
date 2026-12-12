//! Blender 交接只处理目标 GLB 的作者草稿，保存沿用同一份模型历史和磁盘回执。

use crate::{
    authoring::AuthoringRetirement,
    ui::asset_preview::{AnimationEditorState, DocumentState, animation::project_close as animation, weights::project_close as weights},
};
use bevy::prelude::*;
use feathrise_editor_animation_model::{
    host::AnimationProjectIdentity,
    resources::{AnimationDocumentVersion, Edit, Session, StructureOrigin},
    types::PoseDraft,
};
use feathrise_editor_project_browser_model::file_operations::path_key;
use std::{path::{Path, PathBuf}, sync::Arc};

#[derive(Clone, PartialEq)]
pub(super) struct Version {
    project: AnimationProjectIdentity,
    key: PathBuf,
    model: Option<ModelDraft>,
    weights: Option<weights::BlenderDraft>,
}

#[derive(Clone, PartialEq)]
struct ModelDraft {
    source: PathBuf,
    history: AnimationDocumentVersion,
    pose: Option<PoseDraft>,
}

pub(super) struct Save {
    version: Version,
    phase: SavePhase,
    cancelled: bool,
}

impl Save {
    pub(super) fn cancel(&mut self) { self.cancelled = true; }
}

pub(super) enum SaveProgress {
    Waiting,
    Cancelled,
    Saved(Arc<[u8]>),
}

enum SavePhase {
    Start,
    Weights(AnimationDocumentVersion),
    Disk { source: PathBuf, request: u64 },
}

fn author_state(world: &World) -> Result<&AnimationEditorState, String> {
    world.get_resource::<AnimationEditorState>().ok_or_else(|| "GLB 作者文档未就绪".into())
}

/// 普通 Ctrl+S 和交接保存共用逐文件的回读凭据。只在本文件的会话中选择最近采用的版本。
pub(super) fn saved_bytes(world: &World, path: &Path) -> Option<Arc<[u8]>> {
    let state = world.get_resource::<AnimationEditorState>()?;
    let key = path_key(path);
    let mut latest = None;
    for (_, session) in state.sessions.source_sessions(path).filter(|(source, _)| path_key(source) == key) {
        if session.dirty() { return None; }
        if let Some((id, bytes)) = session.adopted_disk_save()
            && latest.is_none_or(|(previous, _)| id > previous) {
            latest = Some((id, bytes));
        }
    }
    latest.map(|(_, bytes)| bytes.clone())
}

pub(super) fn inspect(world: &World, path: &Path) -> Result<Option<Version>, String> {
    let key = path_key(path);
    let project = animation::project_identity(world);
    let model = if let Some(state) = world.get_resource::<AnimationEditorState>() {
        if state.has_source_work(|source| path_key(source) == key) {
            return Err("目标 GLB 正在读取、修改或保存，请等待该文件的操作完成".into());
        }
        let mut drafts = state.sessions.source_drafts(path)
            .filter(|(source, _)| path_key(source) == key);
        let model = drafts.next().map(|(path, session)| ModelDraft {
            source: path.to_owned(), history: AnimationDocumentVersion::capture(session), pose: session.pose.clone(),
        });
        if drafts.next().is_some() {
            return Err("同一 GLB 有多个路径别名的未保存草稿，请先处理这些标签中的草稿".into());
        }
        model
    } else { None };
    let weights = weights::blender_draft(world, path)?;
    if model.is_none() && weights.is_none() { return Ok(None); }
    let project = project.ok_or("目标 GLB 所在工程已关闭或更换")?;
    Ok(Some(Version { project, key, model, weights }))
}

pub(super) fn recheck(world: &World, path: &Path, version: &Version, lease: Option<&Arc<()>>) -> Result<(), String> {
    if inspect(world, path)?.as_ref() != Some(version) {
        return Err("目标 GLB 的作者文档或草稿已变化，请重新选择".into());
    }
    let docs = world.get_resource::<DocumentState>().ok_or("GLB 作者文档未就绪")?;
    if lease.map_or_else(|| docs.file_writes.blocks_write(path),
        |lease| !docs.file_writes.owned_by_blender(path, lease))
    {
        return Err("目标 GLB 已由其他文件事务占用，请等待后再试".into());
    }
    Ok(())
}

pub(super) fn save(world: &mut World, path: &Path, version: &Version) -> Result<Save, String> {
    recheck(world, path, version, None)?;
    if version.model.as_ref().is_some_and(|model| model.pose.is_some()) {
        return Err("目标 GLB 仍有未插键姿势，请先回到动画工具插入或重置姿势，然后再保存".into());
    }
    if version.model.as_ref().zip(version.weights.as_ref()).is_some_and(|(model, weights)| model.source != weights.source) {
        return Err("动画和权重草稿通过不同路径打开了同一 GLB，请先在原模型标签保存权重".into());
    }
    Ok(Save { version: version.clone(), phase: SavePhase::Start, cancelled: false })
}

fn start_disk_save(world: &mut World, source: PathBuf) -> Result<SavePhase, String> {
    animation::request(world, &source)?;
    let request = author_state(world)?.save_request_id;
    Ok(SavePhase::Disk { source, request })
}

fn contains_weight_commit(session: &Session, before: &AnimationDocumentVersion) -> bool {
    before.same_session(session) && before.cursor.checked_add(1) == Some(session.cursor)
        && session.pose.is_none()
        && matches!(session.history.get(before.cursor), Some(Edit::Structure { before: old, origin: StructureOrigin::Weights, .. })
            if std::ptr::eq(Arc::as_ptr(old), before.document.as_ptr()))
}

pub(super) fn poll(world: &mut World, save: &mut Save) -> Result<SaveProgress, String> {
    if save.cancelled && matches!(save.phase, SavePhase::Start) {
        return Ok(SaveProgress::Cancelled);
    }
    if animation::project_identity(world).as_ref() != Some(&save.version.project) {
        return Err("目标 GLB 所在工程已关闭或更换".into());
    }
    match &save.phase {
        SavePhase::Start => {
            let path = save.version.model.as_ref().map(|model| model.source.as_path())
                .or_else(|| save.version.weights.as_ref().map(|draft| draft.source.as_path()))
                .ok_or("目标 GLB 已没有可保存的草稿")?;
            recheck(world, path, &save.version, None)?;
            if author_state(world)?.busy() { return Ok(SaveProgress::Waiting); } // 其他 GLB 可先用完共有后台槽。
            save.phase = if let Some(draft) = &save.version.weights {
                SavePhase::Weights(weights::commit_for_blender(world, draft)?)
            } else {
                start_disk_save(world, path.to_owned())?
            };
        }
        SavePhase::Weights(before) => {
            let draft = save.version.weights.as_ref().ok_or("原权重草稿已变化")?;
            if !weights::poll_blender_commit(world, draft)? { return Ok(SaveProgress::Waiting); }
            let state = author_state(world)?;
            if !state.sessions.get(&draft.source).is_some_and(|session| contains_weight_commit(session, before)) {
                return Err("没有收到同一 GLB 的权重提交回执，原文件尚未交接".into());
            }
            if save.cancelled {
                // 已确认的权重仍留在模型历史，取消交接后不再发起磁盘保存。
                return Ok(SaveProgress::Cancelled);
            }
            if state.busy() { return Ok(SaveProgress::Waiting); }
            save.phase = start_disk_save(world, draft.source.clone())?;
        }
        SavePhase::Disk { source, request } => {
            let state = author_state(world)?;
            if let Some((_, bytes)) = state.sessions.get(source).and_then(Session::adopted_disk_save)
                .filter(|(id, _)| id == request) {
                // 保存回执先于旧文档的后台释放；只等待这份 GLB，其他文件能继续使用作者工作槽。
                if state.has_source_work(|path| path_key(path) == save.version.key) { return Ok(SaveProgress::Waiting); }
                // 已写盘的字节也要交给场景文档；协调器单独判断是否继续打开 Blender。
                return Ok(SaveProgress::Saved(bytes.clone()));
            }
            if state.save_request_id != *request {
                return Err("GLB 保存请求已更换，请重新确认草稿".into());
            }
            if let Some((_, result)) = state.project_save_receipt.as_ref().filter(|(path, _)| path == source) {
                result.as_ref().map_err(Clone::clone)?;
                return Err("已保存的 GLB 作者版本已经变化，请重新确认草稿".into());
            }
            if !state.work.as_ref().is_some_and(|work| work.saving && &work.path == source) {
                return Err("目标 GLB 缺少本次保存回执".into());
            }
        }
    }
    Ok(SaveProgress::Waiting)
}

pub(super) fn discard(world: &mut World, path: &Path, version: &Version, lease: &Arc<()>) -> Result<(), String> {
    recheck(world, path, version, Some(lease))?;
    weights::discard_for_blender(world, path);
    if let Some(model) = &version.model {
        let retired = {
            let mut state = world.resource_mut::<AnimationEditorState>();
            let old = state.sessions.remove(&model.source);
            // 仅撤掉该源的已发布作者状态；其他标签或动作源的草稿和任务继续保留。
            if state.source() == Some(model.source.as_path()) {
                if state.in_place_rig_preview() { state.stop_rig_preview(); }
                else { state.reset_rig_playback(); }
                state.return_to_animation_preview();
            }
            if state.failed.as_ref() == Some(&model.source) { state.failed = None; }
            state.changed();
            old
        };
        world.get_resource_or_init::<AuthoringRetirement>().push(retired);
    }
    Ok(())
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use feathrise_editor_animation_model::{data::AnimationDocument, types::PoseProperty};

    pub(in crate::authoring::blender_mesh) fn world_with_model_drafts(root: PathBuf) -> (World, PathBuf, PathBuf) {
        let target = root.join("Model.glb");
        let other = root.join("Other.glb");
        let mut documents = DocumentState::default();
        documents.set_asset_root_for_tests(root);
        let mut json = br#"{"asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],"nodes":[{"name":"Model"}]}"#.to_vec();
        json.resize(json.len().next_multiple_of(4), b' ');
        let mut glb = b"glTF".to_vec();
        for value in [2, 20 + json.len() as u32, json.len() as u32, 0x4E4F534A] {
            glb.extend(value.to_le_bytes());
        }
        glb.extend(json);
        let mut animation = AnimationEditorState::default();
        for path in [&target, &other] {
            let mut session = Session::new(AnimationDocument::from_glb_bytes(path, glb.clone()).unwrap());
            session.set_pose(0, Transform::from_xyz(1.0, 0.0, 0.0), PoseProperty::Translation);
            animation.sessions.insert(path.to_owned(), session);
        }
        let mut world = World::new();
        world.insert_resource(documents);
        world.insert_resource(animation);
        world.init_resource::<AuthoringRetirement>();
        (world, target, other)
    }

    #[test]
    fn discard_requires_own_lease_and_current_pose_version() {
        let (mut world, target, other) = world_with_model_drafts("assets".into());
        let before = inspect(&world, &target).unwrap().unwrap();
        assert!(save(&mut world, &target, &before).err().unwrap().contains("未插键姿势"));
        let lease = Arc::new(());
        world.resource_mut::<DocumentState>().file_writes.extend_blender(&target, &lease).unwrap();
        assert!(discard(&mut world, &target, &before, &Arc::new(())).is_err());
        world.resource_mut::<AnimationEditorState>().sessions.get_mut(&target).unwrap()
            .set_pose(0, Transform::from_xyz(2.0, 0.0, 0.0), PoseProperty::Translation);
        assert!(discard(&mut world, &target, &before, &lease).is_err());
        let latest = inspect(&world, &target).unwrap().unwrap();
        discard(&mut world, &target, &latest, &lease).unwrap();
        assert!(inspect(&world, &target).unwrap().is_none());
        assert!(inspect(&world, &other).unwrap().is_some());
    }

    #[test]
    fn cancelled_model_save_keeps_unstarted_draft() {
        let (mut world, target, other) = world_with_model_drafts("assets".into());
        {
            let mut animation = world.resource_mut::<AnimationEditorState>();
            let session = animation.sessions.get_mut(&target).unwrap();
            session.pose = None;
            session.saved_cursor = None; // 已有作者历史需要保存，本例必须在启动 I/O 前取消。
        }
        let version = inspect(&world, &target).unwrap().unwrap();
        let mut save = save(&mut world, &target, &version).unwrap();
        let mut animation = world.resource_mut::<AnimationEditorState>();
        animation.active = Some(other);
        animation.pending = Some(feathrise_editor_animation_model::resources::PendingAction::Undo);
        assert!(matches!(poll(&mut world, &mut save), Ok(SaveProgress::Waiting)));
        save.cancel();
        assert!(matches!(poll(&mut world, &mut save), Ok(SaveProgress::Cancelled)));
        assert!(world.resource::<AnimationEditorState>().work.is_none());
        assert!(inspect(&world, &target).unwrap().as_ref() == Some(&version));
        world.remove_resource::<DocumentState>();
        assert!(matches!(poll(&mut world, &mut save), Ok(SaveProgress::Cancelled)));
    }

    #[test]
    fn model_save_requires_current_adopted_disk_receipt() {
        use feathrise_editor_animation_model::resources::{TaskResult, Work};
        let (mut world, target, other) = world_with_model_drafts("assets".into());
        let version = inspect(&world, &target).unwrap().unwrap();
        let mut save = Save { version, phase: SavePhase::Disk { source: target.clone(), request: 7 }, cancelled: false };
        {
            let mut animation = world.resource_mut::<AnimationEditorState>();
            animation.save_request_id = 7;
            animation.project_save_receipt = Some((target.clone(), Ok(())));
            animation.sessions.get_mut(&target).unwrap().pose = None;
        }
        assert!(poll(&mut world, &mut save).is_err(), "路径相同的成功消息不能代替已采用版本");
        assert!(saved_bytes(&world, &target).is_none());
        let bytes = {
            let mut animation = world.resource_mut::<AnimationEditorState>();
            let session = animation.sessions.get_mut(&target).unwrap();
            let bytes = session.document.disk_bytes().clone();
            session.record_disk_save(7);
            bytes
        };
        assert!(Arc::ptr_eq(&saved_bytes(&world, &target).unwrap(), &bytes));
        let released = bevy::tasks::AsyncComputeTaskPool::get_or_init(Default::default).spawn(async { TaskResult::Released });
        world.resource_mut::<AnimationEditorState>().work = Some(Work {
            path: target.clone(), generation: None, saving: false, task: released,
        });
        assert!(matches!(poll(&mut world, &mut save), Ok(SaveProgress::Waiting)), "仍须等待活动文件的回收工作归还");
        let mut animation = world.resource_mut::<AnimationEditorState>();
        animation.work.as_mut().unwrap().path = other.clone();
        animation.save_request_id = 8;
        animation.project_save_receipt = Some((other, Ok(())));
        assert!(matches!(poll(&mut world, &mut save), Ok(SaveProgress::Saved(saved)) if Arc::ptr_eq(&saved, &bytes)));
        save.cancel();
        assert!(matches!(poll(&mut world, &mut save), Ok(SaveProgress::Saved(saved)) if Arc::ptr_eq(&saved, &bytes)));
        world.resource_mut::<AnimationEditorState>().sessions.get_mut(&target).unwrap().record_disk_save(9);
        assert!(poll(&mut world, &mut save).is_err(), "迟到的旧保存请求不得采用新回执");
    }

    #[cfg(windows)]
    #[test]
    fn windows_model_draft_lookup_uses_file_identity() {
        let (mut world, target, other) = world_with_model_drafts(PathBuf::from(r"\\?\C:\fixture\assets"));
        let alias = PathBuf::from(r"C:\FIXTURE\ASSETS\MODEL.GLB");
        let version = inspect(&world, &alias).unwrap().unwrap();
        assert_eq!(version.model.unwrap().source, target);
        world.resource_mut::<AnimationEditorState>().composition_output = Some(alias);
        assert!(inspect(&world, &target).is_err());
        assert!(inspect(&world, &other).unwrap().is_some());
    }
}
