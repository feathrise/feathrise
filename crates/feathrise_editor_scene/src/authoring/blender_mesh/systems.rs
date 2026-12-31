//! 同一套进程轮询和写入租约覆盖场景树与文件窗口。最后出件采用前，编辑器仍只能读取。

mod adoption;
mod targets;

pub(super) use targets::{LaunchTarget, SavedSource, collect_file_requests, collect_scene_requests};
pub(super) use super::files::PreparedLaunch;
use super::files::{BlenderIo, BlenderProcess, DirectPoll, Export, Finished, Launch, LaunchGate, LaunchSource, MainSceneProcess, PublishedMesh};
use adoption::{Author, Reload, adopt_direct, adopt_mesh};
use crate::{
    authoring::{EditorSceneDraft, blender_mesh::scene_drafts::{self, HistoryPreparation}, load::MainSceneGlb},
    resources::SceneEditorState,
    ui::file_manager::{FileManagerState, extend_blender},
    workbench::WorkbenchModel,
};
use bevy::{
    ecs::system::SystemState, gltf::GltfAssetLabel, prelude::*,
    tasks::{IoTaskPool, Task, futures::check_ready}, world_serialization::WorldAsset,
};
use feathrise_editor_core::EditorSettings;
use feathrise_editor_scene_model::io::SceneIo;
use feathrise_editor_thumbnails_model::ThumbnailSourceChanged;
use feathrise_scene_content::{SceneId, ScenePlacementRecord};
use std::{path::Path, sync::Arc, time::{Duration, Instant}};
use targets::{PlacementState, TargetKind};

#[derive(Clone, Message)]
pub(crate) struct BlenderMeshAction {
    pub scene_id: SceneId,
    pub placement_id: String,
}

#[derive(Clone, Message)]
pub(crate) struct BlenderMainSceneAction {
    pub scene_id: SceneId,
}

pub(crate) fn supports(draft: &EditorSceneDraft, record: &ScenePlacementRecord) -> bool {
    if record.terrain_patch.is_some() || record.building_preset_id.is_some() {
        return false;
    }
    // 内嵌网格随主 GLB 整体交接。单件入口只接受真实的外链模型。
    record.asset_target.is_scene0()
        && Path::new(&record.asset_path).extension().is_some_and(|extension| extension.eq_ignore_ascii_case("glb"))
        && !scene_drafts::matches_path(&record.asset_path, &draft.placements_path())
}

#[derive(Default, Resource)]
pub(crate) struct BlenderMeshSession {
    jobs: Vec<Job>,
    next_check: u64,
    close: CloseCheck,
}

impl BlenderMeshSession {
    pub(crate) fn prepare_close(&mut self) {
        self.next_check = self.next_check.wrapping_add(1);
        self.close = if self.jobs.is_empty() { CloseCheck::Ready } else { CloseCheck::Waiting(self.next_check) };
        for job in &mut self.jobs { job.next_poll = Instant::now(); }
    }

    pub(crate) fn cancel_close(&mut self) { self.close = CloseCheck::Idle; }

    pub(crate) fn close_pending(&self) -> bool { self.close.ticket().is_some() }

    pub(crate) fn close_failure(&self) -> Option<&str> {
        match &self.close {
            CloseCheck::Failed(error) => Some(error),
            _ => None,
        }
    }

    pub(crate) fn has_open_session(&self) -> bool { !self.jobs.is_empty() }

    fn finish_check(&mut self, ticket: Option<u64>) {
        // 再次确认只接受它发出后的全部探测回执。
        if ticket.is_some() && self.close.ticket() == ticket
            && self.jobs.iter().all(|job| job.close_probe == ticket)
        {
            self.close = CloseCheck::Ready;
        }
    }
}

pub(super) fn has_open_session(state: Res<BlenderMeshSession>) -> bool { state.has_open_session() }

#[derive(Default)]
enum CloseCheck {
    #[default]
    Idle,
    Waiting(u64),
    Ready,
    Failed(String),
}

impl CloseCheck {
    fn ticket(&self) -> Option<u64> {
        match self { Self::Waiting(ticket) => Some(*ticket), _ => None }
    }
}

struct Job {
    target: LaunchTarget,
    // 进程启动、输出文件发布、Bevy 加载及回填共用同一许可。即使导出失败也继续跟踪存活进程。
    lease: Arc<()>,
    phase: Option<Phase>,
    next_poll: Instant,
    close_probe: Option<u64>,
    preserve_files: bool,
}

enum Phase {
    Working(Task<Finished>),
    ReadMain(Task<(MainSceneProcess, Result<MainSceneGlb, String>)>),
    Placement(BlenderProcess),
    Direct(MainSceneProcess),
    RetireExternal(MainSceneProcess, String, HistoryPreparation),
    LoadMesh(BlenderProcess, bool, PublishedMesh, Handle<WorldAsset>),
    AdoptMain(MainSceneProcess, Option<MainSceneGlb>, HistoryPreparation),
    Reload(MainSceneProcess, Reload),
}

pub(super) fn prepare_handoff(world: &mut World, target: LaunchTarget, lease: Arc<()>) -> Result<PreparedLaunch, String> {
    let (launch, gate) = PreparedLaunch::new();
    start_job(world, target, lease, Some(gate))?;
    Ok(launch)
}

pub(super) fn launch(world: &mut World, target: LaunchTarget, lease: Arc<()>) -> Result<(), String> {
    start_job(world, target, lease, None)
}

fn start_job(world: &mut World, mut target: LaunchTarget, lease: Arc<()>, handoff: Option<Arc<LaunchGate>>) -> Result<(), String> {
    target.current(world)?;
    let state = world.resource::<BlenderMeshSession>();
    if !matches!(state.close, CloseCheck::Idle) {
        return Err("工程关闭正在处理，无法开始新的 Blender 编辑".into());
    }
    if let TargetKind::Placement(placement) = &target.kind
        && state.jobs.iter().any(|job| job.target.project == target.project
            && matches!(&job.target.kind, TargetKind::Placement(other)
                if other.scene.id == placement.scene.id && other.action.placement_id == placement.action.placement_id))
    {
        return Err("该场景对象已在 Blender 编辑".into());
    }
    let source = match &target.kind {
        TargetKind::Placement(placement) => LaunchSource::Placement {
            root: target.root.clone(), folder: placement.scene.folder.clone(), record: placement.basis.clone(),
        },
        TargetKind::Main => {
            let main = target.main.as_ref().ok_or("主场景来源无效")?;
            LaunchSource::Scene { root: target.root.clone(), id: main.scene.id.as_str().to_owned(), relative: main.relative.clone() }
        }
        TargetKind::File => LaunchSource::File(target.path.clone()),
    };
    // 保存回执可能持有整份 GLB。启动任务消费它，保留在场景内的会话只持有来源与许可。
    let phase = Phase::Working((world.resource::<BlenderIo>().0)(Launch {
        source, version: std::mem::take(&mut target.version),
        executable: world.resource::<EditorSettings>().blender_executable.clone(),
        handoff, lease: lease.clone(),
    }));
    report(world, &target, "正在打开 Blender".into());
    world.resource_mut::<BlenderMeshSession>().jobs.push(Job {
        target, lease, phase: Some(phase), next_poll: Instant::now(), close_probe: None, preserve_files: false,
    });
    Ok(())
}

pub(super) fn update(world: &mut World, author: &mut SystemState<Author<'static, 'static>>) {
    world.resource_scope(|world, mut state: Mut<BlenderMeshSession>| {
        let state = state.as_mut();
        let ticket = state.close.ticket();
        state.jobs.retain_mut(|job| job.advance(world, author, &mut state.close));
        state.finish_check(ticket);
    });
}

impl Job {
    fn advance(&mut self, world: &mut World, author: &mut SystemState<Author<'static, 'static>>, close: &mut CloseCheck) -> bool {
        let phase = self.phase.take().expect("Blender 工作必须拥有进程或后台任务");
        self.phase = match phase {
            Phase::Working(mut task) => match check_ready(&mut task) {
                Some(done) => self.adopt_reply(world, close, done),
                None => Some(Phase::Working(task)),
            },
            Phase::RetireExternal(process, digest, mut history) => {
                // 保留同一文件写入权，等所有打开的场景清理基于上版源文件的历史，再允许重载和后续编辑。
                let result = match self.target.check_project(world) {
                    Ok(()) => scene_drafts::poll_external_history(world, self.target.root(), self.target.path(), &mut history),
                    Err(error) => Some(Err(error)),
                };
                match result {
                    None => Some(Phase::RetireExternal(process, digest, history)),
                    Some(Ok(())) => self.refresh_direct(world, close, process, digest),
                    Some(Err(error)) => {
                        if let Some(mut retire) = world.get_resource_mut::<crate::authoring::AuthoringRetirement>() { retire.push(history); }
                        self.fail(world, close, process.directory(), error);
                        None
                    }
                }
            }
            Phase::ReadMain(mut task) => match check_ready(&mut task) {
                None => Some(Phase::ReadMain(task)),
                Some((process, Ok(file))) => Some(Phase::AdoptMain(process, Some(file), HistoryPreparation::default())),
                Some((process, Err(error))) => {
                    self.fail(world, close, process.directory(), error);
                    None
                }
            },
            Phase::Placement(process) if Instant::now() >= self.next_poll => {
                self.next_poll = Instant::now() + Duration::from_millis(180);
                Some(Phase::Working(process.probe(close.ticket())))
            }
            Phase::Direct(process) if Instant::now() >= self.next_poll => {
                self.next_poll = Instant::now() + Duration::from_millis(500);
                Some(Phase::Working(process.probe(close.ticket())))
            }
            Phase::LoadMesh(mut process, ended, output, handle) => {
                let result = adoption::mesh_loaded(world, &handle).and_then(|loaded| {
                    if !loaded { return Ok(false); }
                    match self.target.placement_state(world)? {
                        PlacementState::Active => adopt_mesh(world, author, &mut self.target, &output.relative, close.ticket().is_some()),
                        PlacementState::Switching => Ok(false),
                        PlacementState::Parked => {
                            // 仍打开的原标签可以领取出件。关闭层允许取消并切回，保留模型和原租约。
                            if close.ticket().is_some() {
                                report_failure(world, &self.target, close, "请取消工程关闭并切回原场景，完成 Blender 模型回填".into());
                            }
                            Ok(false)
                        }
                    }
                });
                match result {
                    Ok(false) => Some(Phase::LoadMesh(process, ended, output, handle)),
                    Ok(true) => {
                        self.preserve_files = false;
                        process.adopted(output);
                        self.mesh_ready(process, ended)
                    }
                    Err(error) => {
                        self.fail(world, close, process.directory(), error);
                        self.mesh_ready(process, ended)
                    }
                }
            }
            Phase::AdoptMain(process, mut file, mut history) => match adopt_direct(world, &self.target, &mut file, &mut history) {
                None => Some(Phase::AdoptMain(process, file, history)),
                Some(Ok(Some(reload))) => Some(Phase::Reload(process, reload)),
                Some(Ok(None)) => Some(self.direct_ready(world, process)),
                Some(Err(error)) => {
                    if let Some(mut retire) = world.get_resource_mut::<crate::authoring::AuthoringRetirement>() {
                        retire.push((file, history));
                    }
                    self.fail(world, close, process.directory(), error);
                    None
                }
            },
            Phase::Reload(process, mut reload) => match reload.poll(world) {
                Ok(false) => Some(Phase::Reload(process, reload)),
                Ok(true) => Some(self.direct_ready(world, process)),
                Err(error) => {
                    self.fail(world, close, process.directory(), error);
                    None
                }
            },
            phase => Some(phase),
        };
        self.phase.is_some()
    }

    fn adopt_reply(&mut self, world: &mut World, close: &mut CloseCheck, reply: Finished) -> Option<Phase> {
        match reply {
            Finished::Placement(process) => {
                report(world, &self.target, "Blender 启动后，保存即可更新模型".into());
                Some(Phase::Placement(process))
            }
            Finished::Direct(process) => {
                let status = if matches!(self.target.kind, TargetKind::Main) {
                    "已启动 Blender。保存主场景并退出 Blender 后，编辑器读取最终版本".into()
                } else {
                    format!("已启动 Blender 导入 {}；保存 Blend 时自动导出同名 GLB", self.target.path().display())
                };
                report(world, &self.target, status);
                Some(Phase::Direct(process))
            }
            Finished::Failed(error) => {
                report_failure(world, &self.target, close, format!("用 Blender 打开失败：{error}"));
                None
            }
            Finished::MeshPolled(process, ended, result, ticket) => match result {
                Ok(Export::Ready(result)) => {
                    self.close_probe = None;
                    let output = self.target.root().join(&result.relative);
                    let valid = self.target.placement_state(world).and_then(|_| extend_blender(world, &output, &self.lease));
                    if let Err(error) = valid {
                        self.fail(world, close, process.directory(), error);
                        return self.mesh_ready(process, ended);
                    }
                    Some(Phase::Working(process.publish(result, ended)))
                }
                Ok(Export::Idle) => {
                    self.close_probe = ticket;
                    self.mesh_ready(process, ended)
                }
                Ok(Export::Writing) => {
                    self.close_probe = None;
                    Some(Phase::Placement(process))
                }
                Err(error) => {
                    self.fail(world, close, process.directory(), error);
                    self.mesh_ready(process, ended)
                }
            },
            Finished::MeshPublished(process, ended, result) => match result {
                Ok(output) => {
                    world.trigger(ThumbnailSourceChanged(output.relative.clone()));
                    let handle = world.resource::<AssetServer>().load(GltfAssetLabel::Scene(0).from_asset(output.relative.clone()));
                    Some(Phase::LoadMesh(process, ended, output, handle))
                }
                Err(error) => {
                    self.fail(world, close, process.directory(), error);
                    self.mesh_ready(process, ended)
                }
            },
            Finished::DirectPolled(process, result, ticket) => match result {
                Ok(DirectPoll::Idle) => {
                    self.close_probe = ticket;
                    Some(Phase::Direct(process))
                }
                Ok(DirectPoll::Pending) => {
                    self.close_probe = None;
                    Some(Phase::Direct(process))
                }
                Ok(DirectPoll::Exited(Ok(None))) => {
                    report(world, &self.target, "Blender 已退出，无新出件".into());
                    Some(Phase::Working(process.cleanup()))
                }
                Ok(DirectPoll::Exited(Ok(Some(digest)))) => {
                    if let Some(path) = crate::ui::file_manager::receipt_relative_path(self.target.root(), self.target.path()) {
                        world.trigger(ThumbnailSourceChanged(path));
                    }
                    crate::ui::asset_preview::draft_projection::model_source_published(world, self.target.path());
                    self.close_probe = None;
                    Some(Phase::RetireExternal(process, digest, HistoryPreparation::default()))
                }
                Ok(DirectPoll::Exited(Err(error))) => {
                    self.fail(world, close, process.directory(), error);
                    None
                }
                Err(error) => {
                    self.fail(world, close, process.directory(), error);
                    Some(Phase::Direct(process))
                }
            },
            Finished::Cleaned => None,
        }
    }

    fn refresh_direct(&mut self, world: &mut World, close: &mut CloseCheck, process: MainSceneProcess, digest: String) -> Option<Phase> {
        if let Some(main) = &self.target.main {
            let source = self.target.root().join(&main.relative);
            let relative = main.relative.clone();
            let read_main_scene_glb = world.resource::<SceneIo>().read_main_scene_glb;
            return Some(Phase::ReadMain(IoTaskPool::get().spawn(async move {
                let result = async {
                    let mut file = read_main_scene_glb(source, relative).await?;
                    if file.digest != digest { return Err("读取主场景时 GLB 已换代".into()); }
                    file.prepare_adoption().await;
                    Ok(file)
                }.await;
                (process, result)
            })));
        }
        match Reload::start(world, &self.target) {
            Ok(Some(reload)) => Some(Phase::Reload(process, reload)),
            Ok(None) => Some(self.direct_ready(world, process)),
            Err(error) => {
                self.fail(world, close, process.directory(), error);
                None
            }
        }
    }

    fn mesh_ready(&self, process: BlenderProcess, ended: bool) -> Option<Phase> {
        if !ended { return Some(Phase::Placement(process)); }
        (!self.preserve_files).then(|| Phase::Working(process.cleanup()))
    }

    fn direct_ready(&self, world: &mut World, process: MainSceneProcess) -> Phase {
        report(world, &self.target, "已读取 Blender 保存的 GLB".into());
        Phase::Working(process.cleanup())
    }

    fn fail(&mut self, world: &mut World, close: &mut CloseCheck, directory: &Path, error: String) {
        self.close_probe = None;
        self.preserve_files = true;
        report_failure(world, &self.target, close, format!("Blender 模型更新失败：{error}。工作文件位于 {}", directory.display()));
    }
}

fn report(world: &mut World, target: &LaunchTarget, message: String) {
    // 上一工程留下的 Blender 仍由后台收口，它的状态不能覆盖新工程的正常提示。
    if !target.owns(world.get_resource::<WorkbenchModel>()) {
        bevy::log::warn!("{message}");
        return;
    }
    if matches!(target.kind, TargetKind::File) && let Some(mut files) = world.get_resource_mut::<FileManagerState>() {
        files.notice.clone_from(&message);
    }
    if let Some(mut editor) = world.get_resource_mut::<SceneEditorState>() { editor.status = message; }
}

fn report_failure(world: &mut World, target: &LaunchTarget, close: &mut CloseCheck, message: String) {
    if close.ticket().is_some() && target.owns(world.get_resource::<WorkbenchModel>()) {
        *close = CloseCheck::Failed(message.clone());
    }
    report(world, target, message);
}

#[cfg(feature = "validation")]
pub(crate) fn stop_validation_file(world: &mut World, directory: &Path) -> Option<Task<Result<u32, String>>> {
    let mut state = world.get_resource_mut::<BlenderMeshSession>()?;
    // 等待后台轮询归还同一独占目录的真实 Child。验收期间继续持有原写入权，直到 Child 已回收。
    let index = state.jobs.iter().position(|job| matches!(&job.phase, Some(Phase::Direct(process))
        if matches!(job.target.kind, TargetKind::File) && process.directory() == directory))?;
    let job = state.jobs.swap_remove(index);
    let Some(Phase::Direct(process)) = job.phase else { unreachable!() };
    Some(IoTaskPool::get().spawn(async move {
        let _permit = job.lease;
        process.stop_validation_file()
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::standalone::{cancel_project_close_exports, prepare_project_close_exports, project_close_snapshot};
    use super::super::files::SourceVersion;

    #[test]
    fn blender_close_probe_requires_the_current_receipt_after_reconfirmation() {
        let mut world = World::new();
        IoTaskPool::get_or_init(bevy::tasks::TaskPool::new);
        world.insert_resource(BlenderMeshSession {
            jobs: vec![Job {
                target: LaunchTarget { project: None, root: "fixture".into(), path: "fixture/model.glb".into(),
                    version: SourceVersion::Current, kind: TargetKind::File, main: None },
                lease: Arc::new(()), phase: Some(Phase::Working(IoTaskPool::get().spawn(async { Finished::Cleaned }))), next_poll: Instant::now(),
                close_probe: None, preserve_files: false,
            }],
            ..default()
        });
        prepare_project_close_exports(&mut world);
        let first = world.resource::<BlenderMeshSession>().close.ticket();
        assert!(first.is_some());
        assert!(project_close_snapshot(&world).pending.is_some());

        cancel_project_close_exports(&mut world);
        assert!(project_close_snapshot(&world).pending.is_none());
        prepare_project_close_exports(&mut world);
        let mut state = world.resource_mut::<BlenderMeshSession>();
        let current = state.close.ticket();
        assert_ne!(current, first);
        state.jobs[0].close_probe = first;
        state.finish_check(None);
        state.finish_check(first);
        state.finish_check(current);
        assert!(project_close_snapshot(&world).pending.is_some());

        let mut state = world.resource_mut::<BlenderMeshSession>();
        state.jobs[0].close_probe = current;
        state.finish_check(current);
        assert!(project_close_snapshot(&world).pending.is_none());
    }
}
