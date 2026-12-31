//! 场景树和文件窗口共用一次草稿确认。最后一份作者回执就绪后才让 Blender 接管文件。

use super::{model_drafts, scene_drafts, systems::{self, LaunchTarget, PreparedLaunch, SavedSource}};
use crate::{
    resources::{BlenderChoice, BlenderPrompt, SceneEditorState},
    ui::file_manager::{FileManagerState, reserve_blender, reserve_blender_for_handoff},
};
use bevy::prelude::*;
use std::{collections::VecDeque, path::Path, sync::Arc};

#[derive(Resource, Default)]
pub(super) struct Handoffs {
    requests: VecDeque<LaunchTarget>,
    active: Option<Pending>,
}

struct Pending {
    target: LaunchTarget,
    stage: Stage,
    lease: Option<Arc<()>>,
    // 模型已写盘而场景仍在回读时保留真实字节，重试不能跳过主场景的基线同步。
    model_receipt: Option<Arc<[u8]>>,
    cancelled: bool,
}

enum Stage {
    Start,
    Inspect(scene_drafts::Inspection, Option<BlenderChoice>),
    Choose(Drafts),
    Import { scene: scene_drafts::Inspection, opened: ImportedFile },
    Scene { task: scene_drafts::Pending, opened: Option<ImportedFile> },
    Model { save: model_drafts::Save, scene: scene_drafts::Inspection },
    Saved(scene_drafts::HistoryPreparation),
    Retry,
}

struct Drafts {
    scene: scene_drafts::Inspection,
    model: Option<model_drafts::Version>,
}

struct ImportedFile {
    launch: PreparedLaunch,
    lease: Arc<()>,
    model: Option<model_drafts::Version>,
}

impl ImportedFile {
    fn verify_model(&self, world: &World, path: &Path) -> Result<(), String> {
        match &self.model {
            Some(model) => model_drafts::recheck(world, path, model, Some(&self.lease)),
            None => verify_model(world, path, None),
        }
    }

    fn discard_model(&mut self, world: &mut World, path: &Path) -> Result<(), String> {
        if let Some(version) = self.model.take() {
            model_drafts::discard(world, path, &version, &self.lease)?;
        }
        Ok(())
    }
}

pub(super) fn request(world: &mut World, target: LaunchTarget) {
    if world.resource::<SceneEditorState>().blender_prompt.is_none() {
        world.resource_mut::<Handoffs>().requests.push_back(target);
    }
}

pub(super) fn has_work(state: Res<Handoffs>) -> bool {
    state.active.is_some() || !state.requests.is_empty()
}

fn notice(world: &mut World, message: String) {
    if let Some(mut manager) = world.get_resource_mut::<FileManagerState>() {
        manager.notice.clone_from(&message);
    }
    world.resource_mut::<SceneEditorState>().status = message;
}

fn prompt(world: &mut World, path: &Path, detail: &str) {
    let label = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned();
    world.resource_mut::<SceneEditorState>().blender_prompt = Some(BlenderPrompt {
        label, detail: detail.into(), waiting: false, choice: None,
    });
}

fn clear_prompt(world: &mut World) {
    if world.resource::<SceneEditorState>().blender_prompt.is_some() {
        world.resource_mut::<SceneEditorState>().blender_prompt = None;
    }
}

fn verify_model(world: &World, path: &Path, model: Option<&model_drafts::Version>) -> Result<(), String> {
    if model_drafts::inspect(world, path)?.as_ref() != model {
        return Err("模型草稿已变化，请重新确认要交接的版本".into());
    }
    Ok(())
}

impl Pending {
    fn path(&self) -> &Path {
        self.target.path()
    }

    fn inspect(&self, world: &World, retry: Option<BlenderChoice>) -> Result<Stage, String> {
        self.target.current(world)?;
        let mut scene = scene_drafts::inspect(world, self.target.root(), self.path())?;
        if scene.has_main_file() && self.lease.is_none() {
            scene.model_receipt = model_drafts::saved_bytes(world, self.path());
        }
        Ok(Stage::Inspect(scene, retry))
    }

    fn import(&mut self, world: &mut World, drafts: Drafts) -> Result<Stage, String> {
        let lease = match self.lease.take() {
            Some(lease) => lease,
            None => reserve_blender_for_handoff(world, self.path())?,
        };
        // 启动真实子进程只复制一次目标。导入回执到达前，Blender 和 Feathrise 都不能改写来源。
        let launch = systems::prepare_handoff(world, self.target.clone(), lease.clone())?;
        Ok(Stage::Import { scene: drafts.scene, opened: ImportedFile { launch, lease, model: drafts.model } })
    }

    fn sync_model_main(&mut self, world: &mut World, scene: scene_drafts::Inspection, bytes: Arc<[u8]>) -> Result<Stage, String> {
        self.model_receipt = Some(bytes.clone());
        self.lease = Some(reserve_blender_for_handoff(world, self.path())?);
        let task = scene_drafts::adopt_model_save(world, scene, bytes)?;
        Ok(Stage::Scene { task, opened: None })
    }

    fn choose(&mut self, world: &mut World, mut drafts: Drafts, choice: BlenderChoice) -> Result<Stage, String> {
        if let Err(error) = self.target.current(world).and_then(|()| drafts.scene.verify(world))
            .and_then(|()| verify_model(world, self.path(), drafts.model.as_ref())) {
            drafts.scene.retire(world);
            return Err(error);
        }
        if choice == BlenderChoice::Save && drafts.scene.has_drafts() && drafts.model.is_some() {
            prompt(world, self.path(), "两处草稿会写入同一个 GLB。请取消并选择要保留的版本，或放弃两份修改后打开。");
            return Ok(Stage::Choose(drafts));
        }
        if let Some(prompt) = &mut world.resource_mut::<SceneEditorState>().blender_prompt {
            prompt.waiting = true;
        }
        if choice == BlenderChoice::Discard { return self.import(world, drafts); }
        if drafts.scene.has_drafts() {
            self.lease = Some(reserve_blender_for_handoff(world, self.path())?);
            let task = scene_drafts::resolve(world, drafts.scene, true)?;
            Ok(Stage::Scene { task, opened: None })
        } else {
            let model = drafts.model.ok_or("模型草稿已变化，请重新确认要交接的版本")?;
            let save = model_drafts::save(world, self.path(), &model)?;
            Ok(Stage::Model { save, scene: drafts.scene })
        }
    }

    fn step(&mut self, world: &mut World, stage: Stage) -> Result<Option<Stage>, String> {
        let editor = world.resource::<SceneEditorState>();
        let choice = editor.blender_prompt.as_ref().and_then(|prompt| prompt.choice);
        if !editor.open || editor.close_requested || choice == Some(BlenderChoice::Cancel) {
            self.cancelled = true;
            clear_prompt(world);
        } else if choice.is_some() && let Some(prompt) = &mut world.resource_mut::<SceneEditorState>().blender_prompt {
            prompt.choice = None;
        }
        // 取消后只轮询已授权的作者事务。放弃前的启动门随句柄释放并中止实际子进程。
        if self.cancelled && !matches!(stage, Stage::Scene { .. } | Stage::Model { .. } | Stage::Saved(_)) {
            match stage {
                Stage::Inspect(scene, _) | Stage::Choose(Drafts { scene, .. }) | Stage::Import { scene, .. } => {
                    scene.retire(world); // 仅退役草稿快照，进程门仍在本帧关闭。
                }
                _ => {}
            }
            return Ok(None);
        }
        let next = match stage {
            Stage::Start => self.inspect(world, None)?,
            Stage::Inspect(mut scene, retry) => {
                let Some(result) = scene.poll(world) else { return Ok(Some(Stage::Inspect(scene, retry))); };
                if let Err(error) = result.and_then(|()| self.target.current(world)) {
                    scene.retire(world);
                    return Err(error);
                }
                if let Some(bytes) = self.model_receipt.clone() {
                    return self.sync_model_main(world, scene, bytes).map(Some);
                }
                let model = model_drafts::inspect(world, self.path())?;
                // 文件窗口的 Ctrl+S 也可能先于本次请求。主场景干净时采用这份同源回执。
                if !scene.has_drafts() && model.is_none() && let Some(bytes) = scene.model_receipt.take() {
                    return self.sync_model_main(world, scene, bytes).map(Some);
                }
                let detail = match (scene.has_drafts(), model.is_some()) {
                    (true, true) => Some("场景和模型标签各有这份 GLB 的草稿。请选好要保留的版本，或明确放弃两份草稿。"),
                    (true, false) => Some("保存或放弃的范围是这份 GLB 在场景中的修改。"),
                    (false, true) => Some("保存或放弃的范围是这份 GLB 的模型草稿。"),
                    (false, false) => None,
                };
                let drafts = Drafts { scene, model };
                if let Some(detail) = detail {
                    // 重新盘点若出现新草稿，原作者可能要重新保存，先归还上一笔场景保存的租约。
                    self.lease = None;
                    if let Some(choice) = retry {
                        self.choose(world, drafts, choice)?
                    } else {
                        prompt(world, self.path(), detail);
                        Stage::Choose(drafts)
                    }
                } else if world.resource::<SceneEditorState>().blender_prompt.is_some() {
                    self.import(world, drafts)?
                } else {
                    let lease = match self.lease.take() {
                        Some(lease) => lease,
                        None => reserve_blender(world, self.path())?,
                    };
                    systems::launch(world, self.target.clone(), lease)?;
                    return Ok(None);
                }
            }
            Stage::Choose(drafts) => match choice {
                Some(choice) => self.choose(world, drafts, choice)?,
                None => Stage::Choose(drafts),
            },
            Stage::Import { mut scene, mut opened } => {
                let Some(result) = opened.launch.poll() else { return Ok(Some(Stage::Import { scene, opened })); };
                if let Err(error) = result.and_then(|()| self.target.current(world)).and_then(|()| scene.verify(world))
                    .and_then(|()| opened.verify_model(world, self.path())) {
                    scene.retire(world);
                    return Err(error);
                }
                if scene.has_drafts() {
                    let task = scene_drafts::resolve(world, scene, false)?;
                    Stage::Scene { task, opened: Some(opened) }
                } else {
                    opened.discard_model(world, self.path())?;
                    opened.launch.accept();
                    return Ok(None);
                }
            }
            Stage::Scene { mut task, mut opened } => {
                if self.cancelled && task.cancel_discard(world) { return Ok(None); }
                let receipt = task.poll(world, |world| {
                    if let Some(opened) = &opened {
                        self.target.current(world)?;
                        opened.launch.poll().ok_or("Blender 工作副本尚未就绪")??;
                        opened.verify_model(world, self.path())?;
                    }
                    Ok(())
                }).transpose()?;
                // 两份草稿在同一采用帧处理，主场景随后还可能要等正式摆放和画面的最后回执。
                if (receipt.is_some() || task.adopted()) && let Some(opened) = &mut opened {
                    opened.discard_model(world, self.path())?;
                }
                let Some(receipt) = receipt else { return Ok(Some(Stage::Scene { task, opened })); };
                let from_model = self.model_receipt.take().is_some();
                if let Some(hash) = receipt.saved_sha256 {
                    if !from_model {
                        crate::ui::asset_preview::draft_projection::model_source_published(world, self.path());
                    }
                    self.target.after_save(world, SavedSource::Sha256(hash));
                    return Ok(Some(Stage::Saved(default())));
                }
                if self.cancelled { return Ok(None); }
                if let Some(opened) = opened {
                    opened.launch.poll().ok_or("Blender 工作副本尚未就绪")??;
                    opened.launch.accept();
                    return Ok(None);
                }
                self.inspect(world, None)?
            }
            Stage::Model { mut save, scene } => {
                if self.cancelled { save.cancel(); }
                match model_drafts::poll(world, &mut save)? {
                    model_drafts::SaveProgress::Waiting => Stage::Model { save, scene },
                    model_drafts::SaveProgress::Cancelled => return Ok(None),
                    // 即便随后取消打开，已经真正写回的主文件也要更新仍打开的场景作者基线。
                    model_drafts::SaveProgress::Saved(bytes) if scene.has_main_file() => {
                        self.target.after_save(world, SavedSource::Bytes(bytes.clone()));
                        self.sync_model_main(world, scene, bytes)?
                    }
                    model_drafts::SaveProgress::Saved(bytes) => {
                        self.target.after_save(world, SavedSource::Bytes(bytes));
                        self.lease = Some(reserve_blender_for_handoff(world, self.path())?);
                        Stage::Saved(default())
                    }
                }
            }
            Stage::Saved(mut history) => {
                // 写盘已生效。即使取消后续打开，其他标签也不能用重做复活旧来源。
                let result = scene_drafts::poll_external_history(world, self.target.root(), self.path(), &mut history);
                let Some(result) = result else { return Ok(Some(Stage::Saved(history))); };
                result?;
                if self.cancelled { return Ok(None); }
                self.inspect(world, None)?
            }
            Stage::Retry => match choice {
                Some(choice) => {
                    if let Some(prompt) = &mut world.resource_mut::<SceneEditorState>().blender_prompt {
                        prompt.waiting = true;
                    }
                    self.inspect(world, Some(choice))?
                }
                None => Stage::Retry,
            },
        };
        Ok(Some(next))
    }

}

/// 等待按钮的帧只读编辑器状态，避免把未发生变化的确认层和其他编辑器表现标脏。
pub(super) fn advance(world: &mut World) {
    let mut state = world.resource_mut::<Handoffs>();
    let Some(mut pending) = state.active.take().or_else(|| state.requests.pop_front().map(|target|
        Pending { target, stage: Stage::Start, lease: None, model_receipt: None, cancelled: false }
    )) else { return; };
    let stage = std::mem::replace(&mut pending.stage, Stage::Retry);
    match pending.step(world, stage) {
        Ok(Some(next)) => pending.stage = next,
        Ok(None) => { clear_prompt(world); return; }
        Err(error) => {
            notice(world, error.clone());
            if world.resource::<SceneEditorState>().blender_prompt.is_none() { return; }
            // 原目标保留在 pending，出错的启动和租约都已释放；下一次选择按当时的真实版本重试。
            pending.lease = None;
            prompt(world, pending.path(), &error);
        }
    }
    world.resource_mut::<Handoffs>().active = Some(pending);
}

#[cfg(test)]
mod tests;
