//! 两个固定后台线程的所有权与原子代次门；UI 不获取后台互斥锁，也不等待进程或文件扫描。

use super::types::{BuildFeatureUpdate, BuildIdentity, BuildRequest, Event, WatchStart};
use crate::native_play::{ProjectBuildBackend, ProjectBuildFeatures};
use crate::{build_process::BuildControl, project::Project, project_log::ProjectLogChannel};
use crate::code_iteration::hotpatch::{PatchContext, PatchTarget};
use feathrise_editor_core::ProjectBuildProfile;
use std::{
    path::PathBuf,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
};

pub(super) struct Shared {
    pub control: BuildControl,
    pub generation: AtomicU64,
    pub profile: AtomicU8,
    /// 低位是 DX/Cargo，其余位记录构建工具和特性的切换历史。配置变化不额外排源码构建。
    pub build_backend: AtomicU64,
    pub stopped: AtomicBool,
    /// 只有较新源码代次可以自动构建；关闭时用最大值拒绝排队，源码代次本身继续推进。
    pub auto_build_after: AtomicU64,
    /// 只有监听与构建线程访问此一槽；运行中的构建占另一个固定槽，不因过期而提前归还。
    pub latest: Mutex<Option<BuildRequest>>,
    pub wake: Condvar,
    pub output_scope: Arc<super::output_scope::OutputScope>,
}

impl Shared {
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }
    pub fn can_schedule_auto_build(&self, generation: u64) -> bool {
        generation > self.auto_build_after.load(Ordering::Acquire)
    }
    pub fn profile(&self) -> ProjectBuildProfile {
        decode_profile(self.profile.load(Ordering::Acquire))
    }
    pub fn build_selection(&self) -> (crate::native_play::ProjectBuildBackend, u64) {
        let revision = self.build_backend.load(Ordering::Acquire);
        (if revision & 1 == 1 { crate::native_play::ProjectBuildBackend::Native }
        else { crate::native_play::ProjectBuildBackend::Dx }, revision)
    }
    pub fn current_build(&self, generation: u64, profile: ProjectBuildProfile, backend: crate::native_play::ProjectBuildBackend, revision: u64) -> bool {
        self.current(generation, profile) && self.build_selection() == (backend, revision) && self.generation() == generation
    }
    pub fn stopped(&self) -> bool {
        self.stopped.load(Ordering::Acquire) || self.control.is_cancelled()
    }
    pub fn advance(&self) -> u64 {
        match self.generation.try_update(Ordering::AcqRel, Ordering::Acquire, |generation| generation.checked_add(1)) {
            Ok(previous) => previous + 1,
            Err(generation) => {
                // 不能回绕复活旧按钮或旧产物；极端代次耗尽同样撤销所有采用权限。
                self.stopped.store(true, Ordering::Release);
                self.control.cancel();
                self.wake.notify_all();
                generation
            }
        }
    }
    pub fn current(&self, generation: u64, profile: ProjectBuildProfile) -> bool {
        !self.stopped()
            && self.generation() == generation
            && self.profile() == profile
            && self.generation() == generation
    }
}

pub(crate) struct Backend {
    project_id: String,
    root: PathBuf,
    shared: Arc<Shared>,
    receiver: mpsc::Receiver<Event>,
    patch_sender: mpsc::SyncSender<Option<PatchContext>>,
    feature_updates: async_channel::Sender<BuildFeatureUpdate>,
    features: ProjectBuildFeatures,
    /// 仅记录已经成功投递的目标；满槽时不能提前记成已清除，否则None永远无法撤销旧上下文。
    last_patch_target: Option<PatchTarget>,
    source_thread: Option<JoinHandle<()>>,
    build_thread: Option<JoinHandle<()>>,
}

impl Backend {
    /// 生命周期回归使用真实线程句柄和同一Shared；两个独立门不代表任何编译或运行成功。
    #[cfg(test)]
    pub(crate) fn controlled_for_test(
        project: &Project,
        profile: ProjectBuildProfile,
        control: BuildControl,
        source_release: mpsc::Receiver<()>,
        build_release: mpsc::Receiver<()>,
    ) -> (Self, mpsc::Receiver<()>, mpsc::Receiver<()>) {
        let shared = Arc::new(Shared { control, generation: AtomicU64::new(1),
            profile: AtomicU8::new(encode_profile(profile)), build_backend: AtomicU64::new(0), stopped: AtomicBool::new(false),
            auto_build_after: AtomicU64::new(0),
            latest: Mutex::new(None), wake: Condvar::new(), output_scope: Arc::default() });
        let (_events, receiver) = mpsc::sync_channel(16);
        let (patch_sender, _patch_context) = mpsc::sync_channel(1);
        let (source_ended, source_end) = mpsc::sync_channel(1);
        let (build_ended, build_end) = mpsc::sync_channel(1);
        let source_thread = thread::spawn(move || {
            let _ = source_release.recv_timeout(std::time::Duration::from_secs(5));
            let _ = source_ended.try_send(());
        });
        let build_thread = thread::spawn(move || {
            let _ = build_release.recv_timeout(std::time::Duration::from_secs(5));
            let _ = build_ended.try_send(());
        });
        (Self { project_id: project.id.clone(), root: project.root.clone(), shared, receiver,
            patch_sender, last_patch_target: None, feature_updates: async_channel::bounded(1).0, features: Default::default(),
            source_thread: Some(source_thread), build_thread: Some(build_thread) }, source_end, build_end)
    }

    pub(crate) fn spawn(
        project: Project,
        target: PathBuf,
        profile: ProjectBuildProfile,
        logs: Option<ProjectLogChannel>,
        build_backend: ProjectBuildBackend,
        features: ProjectBuildFeatures,
        auto_compile: bool,
    ) -> Self {
        Self::spawn_started(project, target, profile, logs, WatchStart::BaselineOnly { generation: 1 }, build_backend, features, auto_compile)
    }

    /// 调用方必须先确认旧实例 is_finished 并成功 finish；传入其停止后的最终代次。
    pub(crate) fn spawn_resumed(
        project: Project,
        target: PathBuf,
        profile: ProjectBuildProfile,
        logs: Option<ProjectLogChannel>,
        previous_generation: u64,
        build_backend: ProjectBuildBackend,
        features: ProjectBuildFeatures,
        auto_compile: bool,
    ) -> Result<Self, String> {
        let start = resumed_start(previous_generation)?;
        Ok(Self::spawn_started(project, target, profile, logs, start, build_backend, features, auto_compile))
    }

    fn spawn_started(
        project: Project, target: PathBuf, profile: ProjectBuildProfile, logs: Option<ProjectLogChannel>,
        start: WatchStart, build_backend: ProjectBuildBackend, features: ProjectBuildFeatures, auto_compile: bool,
    ) -> Self {
        let control = logs
            .map(|logs| {
                BuildControl::with_log(logs.begin_task(crate::project_log::LogTaskKind::CodeBuild))
            })
            .unwrap_or_default();
        let revision = u64::from(build_backend == ProjectBuildBackend::Native);
        let (feature_updates, feature_receiver) = async_channel::bounded(1);
        feature_updates.try_send((revision, features.clone())).expect("初始构建选择槽为空");
        let shared = Arc::new(Shared {
            control,
            generation: AtomicU64::new(start.generation()),
            profile: AtomicU8::new(encode_profile(profile)),
            build_backend: AtomicU64::new(revision),
            stopped: AtomicBool::new(false),
            auto_build_after: AtomicU64::new(if auto_compile { 0 } else { u64::MAX }),
            latest: Mutex::new(None),
            wake: Condvar::new(),
            output_scope: Arc::default(),
        });
        let (events, receiver) = mpsc::sync_channel(16);
        let (patch_sender, patch_context) = mpsc::sync_channel(1);
        let source_shared = shared.clone();
        let source_events = events.clone();
        let source_project = project.clone();
        let source_target = target.clone();
        let source_thread = thread::spawn(move || {
            super::worker::watch(source_project, source_target, source_shared, source_events, start)
        });
        let build_shared = shared.clone();
        let build_project = project.clone();
        let build_thread = thread::spawn(move || {
            super::worker::build(build_project, target, build_shared, events, patch_context, feature_receiver)
        });
        Self {
            project_id: project.id,
            root: project.root,
            shared,
            receiver,
            patch_sender,
            feature_updates,
            features,
            last_patch_target: None,
            source_thread: Some(source_thread),
            build_thread: Some(build_thread),
        }
    }

    pub(crate) fn set_profile(&self, profile: ProjectBuildProfile) {
        if self
            .shared
            .profile
            .swap(encode_profile(profile), Ordering::AcqRel)
            != encode_profile(profile)
        {
            self.shared.advance();
            self.shared.wake.notify_all();
        }
    }

    /// 作者帧只投递一个浅共享上下文；不持后台锁。调用方每帧重试，后台换代最终仍由真实回执门核对。
    pub(crate) fn set_patch_context(&mut self, context: Option<PatchContext>) {
        let target = context.as_ref().map(|context| context.target.clone());
        if target == self.last_patch_target { return; }
        if self.patch_sender.try_send(context).is_ok() {
            self.last_patch_target = target;
            self.shared.wake.notify_one();
        }
    }

    /// 仅撤销旧候选。特性快照先进入单槽邮箱，再公开其修订，作者帧不等待后台。
    pub(crate) fn set_build_selection(&mut self, backend: ProjectBuildBackend, features: &ProjectBuildFeatures) -> bool {
        let encoded = u64::from(backend == ProjectBuildBackend::Native);
        let previous = self.shared.build_backend.load(Ordering::Acquire);
        let same_backend = previous & 1 == encoded;
        if same_backend && &self.features == features { return false; }
        if let Some(next) = previous.checked_add(if same_backend { 2 } else { 1 }) {
            // 只保留最新值。若后台已退出，原完成邮箱会报告退出，仍要撤销旧产物。
            let _ = self.feature_updates.force_send((next, features.clone()));
            self.features = features.clone();
            self.shared.build_backend.store(next, Ordering::Release);
        } else {
            self.cancel(); // 不能回绕复活旧候选。
        }
        true
    }

    pub(crate) fn current_generation(&self) -> u64 {
        self.shared.generation()
    }
    pub(crate) fn set_auto_compile(&self, enabled: bool) {
        let was_enabled = self.shared.auto_build_after.load(Ordering::Acquire) != u64::MAX;
        if enabled == was_enabled { return; }
        // 重新开启等待新的变更。旧等待请求也必须越过这条门，不能因快速关开而复活。
        let after = if enabled { self.current_generation() } else { u64::MAX };
        self.shared.auto_build_after.store(after, Ordering::Release);
    }
    pub(in crate::code_iteration) fn can_schedule_auto_build(&self, generation: u64) -> bool {
        self.shared.can_schedule_auto_build(generation)
    }
    pub(crate) fn backend_revision(&self) -> u64 { self.shared.build_selection().1 }
    pub(crate) fn generation_is_current(&self, generation: u64, profile: ProjectBuildProfile) -> bool {
        self.shared.current(generation, profile)
    }
    /// 导出复用现有监听代次；即使源码改后还原，也永久撤销这一次导出的发布权。
    pub(crate) fn export_input_guard(&self) -> crate::build_process::InputGuard {
        let shared = self.shared.clone();
        let generation = shared.generation();
        crate::build_process::InputGuard(Arc::new(move || !shared.stopped() && shared.generation() == generation))
    }
    pub(crate) fn export_output_registrar(&self) -> crate::build_process::OutputRegistrar {
        let shared = self.shared.clone();
        let project_id = self.project_id.clone();
        crate::build_process::OutputRegistrar(Arc::new(move |parent, create_parent| {
            if shared.stopped() { return Err("代码监听已停止，不能登记导出目标".into()); }
            let invalidated = shared.clone();
            shared.output_scope.prepare(parent, create_parent, &project_id, move || {
                invalidated.advance();
                invalidated.wake.notify_all();
            })
        }))
    }
    pub(crate) fn cleanup_failed(&self) -> bool { self.shared.control.cleanup_failed() }
    pub(crate) fn is_current(&self, identity: &BuildIdentity) -> bool {
        self.project_id == identity.project_id
            && self.root == identity.root
            && self.shared.current_build(identity.generation, identity.profile, identity.build_backend, identity.backend_revision)
    }
    pub(crate) fn try_recv(&self) -> Result<Event, mpsc::TryRecvError> {
        self.receiver.try_recv()
    }
    pub(crate) fn cancel(&self) {
        self.shared.stopped.store(true, Ordering::Release);
        self.shared.control.cancel();
        self.shared.wake.notify_all();
    }
    pub(crate) fn is_finished(&self) -> bool {
        self.source_thread
            .as_ref()
            .is_none_or(JoinHandle::is_finished)
            && self
                .build_thread
                .as_ref()
                .is_none_or(JoinHandle::is_finished)
    }
    pub(crate) fn finish(mut self) -> Result<(), String> {
        if !self.is_finished() {
            return Err("代码迭代后台尚未收口，不能等待或丢弃作者关闭事务".into());
        }
        let source_ok = self
            .source_thread
            .take()
            .is_none_or(|thread| thread.join().is_ok());
        let build_ok = self
            .build_thread
            .take()
            .is_none_or(|thread| thread.join().is_ok());
        if !source_ok || !build_ok {
            return Err("代码迭代后台线程异常退出".into());
        }
        if self.shared.control.cleanup_failed() {
            return Err("代码迭代构建进程树未确认收口，作者现场保留".into());
        }
        Ok(())
    }

    /// 只供生命周期回归持有真实收尾线程；不创建监听、Cargo或伪造构建完成值。
    #[cfg(test)]
    pub(crate) fn held_for_test(
        project: &Project,
        profile: ProjectBuildProfile,
        generation: u64,
        cleanup_failed: bool,
    ) -> (Self, mpsc::SyncSender<()>) {
        let control = BuildControl::default();
        if cleanup_failed { control.mark_cleanup_failed(); }
        let shared = Arc::new(Shared {
            control, generation: AtomicU64::new(generation),
            profile: AtomicU8::new(encode_profile(profile)), build_backend: AtomicU64::new(0), stopped: AtomicBool::new(false),
            auto_build_after: AtomicU64::new(0),
            latest: Mutex::new(None), wake: Condvar::new(),
            output_scope: Arc::default(),
        });
        let (events, receiver) = mpsc::sync_channel(16);
        let (patch_sender, _patch_context) = mpsc::sync_channel(1);
        let (release, waiting) = mpsc::sync_channel(1);
        let source_thread = thread::spawn(move || {
            let _ = waiting.recv();
            drop(events); // 持有期间完成邮箱仍然连接，取消只撤销身份，不冒称线程已退役。
        });
        (Self {
            project_id: project.id.clone(), root: project.root.clone(), shared, receiver,
            patch_sender, last_patch_target: None, feature_updates: async_channel::bounded(1).0, features: Default::default(),
            source_thread: Some(source_thread), build_thread: None,
        }, release)
    }
}

fn resumed_start(previous_generation: u64) -> Result<WatchStart, String> {
    let generation = previous_generation.checked_add(1)
        .ok_or("源码代次已耗尽，不能恢复自动编译；请重新打开工程")?;
    Ok(WatchStart::RebuildCurrentSource { generation })
}

impl Drop for Backend {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        self.control.cancel();
    }
}

fn encode_profile(profile: ProjectBuildProfile) -> u8 {
    match profile {
        ProjectBuildProfile::Debug => 0,
        ProjectBuildProfile::Release => 1,
    }
}
fn decode_profile(profile: u8) -> ProjectBuildProfile {
    if profile == 1 {
        ProjectBuildProfile::Release
    } else {
        ProjectBuildProfile::Debug
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_generation_rejects_aba_profile_and_cancelled_versions() {
        let shared = Shared {
            control: BuildControl::default(),
            generation: AtomicU64::new(5),
            profile: AtomicU8::new(0),
            build_backend: AtomicU64::new(0),
            stopped: AtomicBool::new(false),
            auto_build_after: AtomicU64::new(0),
            latest: Mutex::new(None),
            wake: Condvar::new(),
            output_scope: Arc::default(),
        };
        assert!(shared.current(5, ProjectBuildProfile::Debug));
        shared.advance();
        shared.advance(); // 字节可回到原值，事件身份仍然前进两代。
        assert!(!shared.current(5, ProjectBuildProfile::Debug));
        assert!(shared.current(7, ProjectBuildProfile::Debug));
        shared.profile.store(1, Ordering::Release);
        assert!(!shared.current(7, ProjectBuildProfile::Debug));
        shared.control.cancel();
        assert!(!shared.current(7, ProjectBuildProfile::Release));
    }

    #[test]
    fn resumed_start_advances_the_final_generation_and_never_reuses_a_baseline() {
        let start = resumed_start(73).unwrap();
        assert_eq!(start.generation(), 74);
        assert!(start.rebuild_current_source());
        assert!(!WatchStart::BaselineOnly { generation: 74 }.rebuild_current_source());
        assert!(resumed_start(u64::MAX).is_err(), "耗尽时不能回绕为首次打开的代次1");
    }

    #[test]
    fn resumed_backend_rejects_the_old_identity_even_with_equal_source_and_profile() {
        let start = resumed_start(73).unwrap();
        let root = PathBuf::from("C:/owned-resumed-code-fixture");
        let shared = Arc::new(Shared {
            control: BuildControl::default(), generation: AtomicU64::new(start.generation()),
            profile: AtomicU8::new(0), build_backend: AtomicU64::new(0), stopped: AtomicBool::new(false),
            auto_build_after: AtomicU64::new(0),
            latest: Mutex::new(None), wake: Condvar::new(),
            output_scope: Arc::default(),
        });
        let (_events, receiver) = mpsc::sync_channel(16);
        let (patch_sender, _patch_context) = mpsc::sync_channel(1);
        let (feature_updates, feature_receiver) = async_channel::bounded(1);
        let mut backend = Backend {
            project_id: "owned-resumed-code".into(), root: root.clone(), shared, receiver,
            patch_sender, last_patch_target: None, feature_updates, features: Default::default(),
            source_thread: None, build_thread: None,
        };
        let mut identity = BuildIdentity {
            project_id: "owned-resumed-code".into(), root, profile: ProjectBuildProfile::Debug, build_backend: ProjectBuildBackend::Dx, backend_revision: 0,
            generation: 73, source_sha256: "same-source".into(), context_sha256: "same-context".into(),
        };
        assert!(!backend.is_current(&identity));
        identity.generation = 74;
        assert!(backend.is_current(&identity));
        assert!(backend.generation_is_current(74, ProjectBuildProfile::Debug));
        identity.profile = ProjectBuildProfile::Release;
        assert!(!backend.is_current(&identity));
        identity.profile = ProjectBuildProfile::Debug;
        assert!(backend.set_build_selection(ProjectBuildBackend::Native, &ProjectBuildFeatures::default()));
        assert!(!backend.is_current(&identity), "更换工具须拒绝旧DX产物");
        assert_eq!(backend.current_generation(), 74, "工具切换由工程3D重建，不能冒充源码保存再编译一次");
        identity.generation = backend.current_generation();
        assert!(!backend.is_current(&identity), "代次相同也不能混用另一种构建产物");
        identity.build_backend = crate::native_play::ProjectBuildBackend::Native;
        identity.backend_revision = 1;
        assert!(backend.is_current(&identity));
        assert!(!backend.set_build_selection(ProjectBuildBackend::Native, &ProjectBuildFeatures::default()));
        assert!(backend.is_current(&identity), "重复选择不额外换代");
        assert!(backend.set_build_selection(ProjectBuildBackend::Dx, &ProjectBuildFeatures::default()));
        assert!(!backend.is_current(&identity), "切回DX不能复活原生候选");
        identity.build_backend = crate::native_play::ProjectBuildBackend::Dx;
        identity.backend_revision = 0;
        assert!(!backend.is_current(&identity), "切回同一个DX也不能复活首次候选");
        identity.backend_revision = 2;
        assert!(backend.is_current(&identity));
        assert!(backend.set_build_selection(ProjectBuildBackend::Dx, &ProjectBuildFeatures::new(false, vec!["custom".into()])));
        assert!(backend.set_build_selection(ProjectBuildBackend::Dx, &ProjectBuildFeatures::default()));
        assert!(!backend.is_current(&identity), "特性改回原值后旧候选仍然过期");
        let (revision, features) = feature_receiver.try_recv().unwrap();
        assert_eq!(revision, 6);
        assert_eq!(features, ProjectBuildFeatures::default(), "单槽只保留最新完整选择");
        identity.backend_revision = revision;
        assert!(backend.is_current(&identity));
        identity.project_id = "another-project".into();
        assert!(!backend.is_current(&identity));
        backend.cancel();
        identity.project_id = "owned-resumed-code".into();
        assert!(!backend.is_current(&identity));
        assert!(!backend.generation_is_current(74, ProjectBuildProfile::Debug), "停止状态同样撤销发送补丁前的原子代次门");
        backend.finish().unwrap();
    }

    #[test]
    fn generation_exhaustion_cancels_instead_of_reviving_old_tokens() {
        let shared = Shared {
            control: BuildControl::default(), generation: AtomicU64::new(u64::MAX),
            profile: AtomicU8::new(0), build_backend: AtomicU64::new(0), stopped: AtomicBool::new(false),
            auto_build_after: AtomicU64::new(0),
            latest: Mutex::new(None), wake: Condvar::new(),
            output_scope: Arc::default(),
        };
        assert_eq!(shared.advance(), u64::MAX);
        assert!(shared.stopped());
        assert!(shared.control.is_cancelled());
        assert!(!shared.current(u64::MAX, ProjectBuildProfile::Debug));
        assert!(!shared.current(1, ProjectBuildProfile::Debug));
    }

    #[test]
    fn auto_compile_toggle_rejects_old_requests_without_invalidating_export() {
        let project = crate::code_iteration::tests::project();
        let (backend, release) = Backend::held_for_test(&project, ProjectBuildProfile::Debug, 5, false);
        let export_guard = backend.export_input_guard();
        assert!(backend.can_schedule_auto_build(5));

        backend.set_auto_compile(false);
        assert!(!backend.can_schedule_auto_build(5));
        assert!((export_guard.0)(), "切换个人偏好不改变导出的源码租约");

        let paused = backend.shared.advance();
        assert!(!backend.can_schedule_auto_build(paused));
        assert!(!(export_guard.0)(), "暂停期间源码代次变化仍使导出租约过期");
        backend.set_auto_compile(true);
        assert!(!backend.can_schedule_auto_build(paused), "恢复不补编译暂停期间的保存");
        let next = backend.shared.advance();
        backend.set_auto_compile(true); // 同一偏好每帧同步，不能把门推过刚收到的源码事件。
        assert!(backend.can_schedule_auto_build(next));
        drop(release);
    }

    #[test]
    fn full_patch_mailbox_retries_none_invalidation_instead_of_marking_it_delivered() {
        let shared = Arc::new(Shared {
            control: BuildControl::default(), generation: AtomicU64::new(1),
            profile: AtomicU8::new(0), build_backend: AtomicU64::new(0), stopped: AtomicBool::new(false),
            auto_build_after: AtomicU64::new(0),
            latest: Mutex::new(None), wake: Condvar::new(),
            output_scope: Arc::default(),
        });
        let (_events, receiver) = mpsc::sync_channel(16);
        let (patch_sender, patches) = mpsc::sync_channel(1);
        let previous = PatchTarget { project_id: "owned-patch-mailbox".into(), session: 7, pid: 9,
            world_id: 11, aslr_reference: 13, base_build: "fat-base".into() };
        patch_sender.try_send(None).unwrap(); // 故意占满唯一槽，模拟后台尚在真正构建。
        let mut backend = Backend {
            project_id: previous.project_id.clone(), root: PathBuf::from("C:/owned-patch-mailbox"),
            shared, receiver, patch_sender, last_patch_target: Some(previous.clone()),
            feature_updates: async_channel::bounded(1).0, features: Default::default(),
            source_thread: None, build_thread: None,
        };
        backend.set_patch_context(None);
        assert_eq!(backend.last_patch_target, Some(previous));
        assert!(patches.try_recv().unwrap().is_none());
        backend.set_patch_context(None);
        assert!(backend.last_patch_target.is_none());
        assert!(patches.try_recv().unwrap().is_none());
        backend.set_patch_context(None);
        assert!(matches!(patches.try_recv(), Err(mpsc::TryRecvError::Empty)));
    }
}
