//! 工程的视口、构建、导出、场景树和输入设置读写同一个 .feathrise/launch.json。
//! 最多一个后台写入和一份最新选择；只有成功回执才能更新磁盘身份，失败保留最后有效文件。

use super::{ViewportMode, ViewportModeState};
use crate::user_preferences::{publish_checked, read_optional};
use crate::{native_play::{ProjectBuildBackend, ProjectBuildFeatures}, project::{Project, ProjectContext}};
use crate::project_export::types::ExportOptions;
use feathrise_editor_core::{ProjectBuildProfile, ProjectInputSettings, ProjectLaunchSettings, sanitize_wheel_scroll_multiplier};
use feathrise_editor_scene::{SceneEditorSidebarState, SceneTreeSettings};
use async_channel::{Receiver, TryRecvError};
use bevy::{prelude::*, tasks::IoTaskPool};
use serde::{Deserialize, Serialize};
use std::{cell::RefCell, path::{Path, PathBuf}, rc::Rc};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Stored {
    format: u32,
    #[serde(default)]
    mode: ViewportMode,
    #[serde(default)]
    profile: ProjectBuildProfile,
    #[serde(default)]
    backend: ProjectBuildBackend,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    features: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    default_features: Option<bool>,
    #[serde(default)]
    export: ExportOptions,
    #[serde(default, skip_serializing_if = "scene_tree_default")]
    scene_tree: SceneTreeSettings,
    // 缺少输入设置的旧工程使用默认点击方式和 100% 滚轮步幅。
    #[serde(default)]
    input: ProjectInputSettings,
}

fn scene_tree_default(value: &SceneTreeSettings) -> bool { *value == SceneTreeSettings::default() }

fn normalized_input(mut input: ProjectInputSettings) -> ProjectInputSettings {
    input.wheel_scroll_multiplier = sanitize_wheel_scroll_multiplier(input.wheel_scroll_multiplier);
    input
}

#[derive(Clone, Default, PartialEq)]
struct Selection {
    mode: ViewportMode,
    profile: ProjectBuildProfile,
    backend: ProjectBuildBackend,
    features: ProjectBuildFeatures,
    export: ExportOptions,
    scene_tree: SceneTreeSettings,
    input: ProjectInputSettings,
}

struct Store {
    path: PathBuf,
    original: Option<Vec<u8>>,
    selection: Selection,
    context: ProjectContext,
}

impl Store {
    fn read_selection(path: &Path) -> Result<Option<(Selection, Vec<u8>)>, String> {
        let Some(bytes) = read_optional(path)? else {
            return Ok(None);
        };
        let stored: Stored = serde_json::from_slice(&bytes)
            .map_err(|error| format!("视口偏好损坏，原文保留：{error}"))?;
        if stored.format != 1 {
            return Err(format!("不支持视口偏好版本{}，原文保留", stored.format));
        }
        let selection = Selection {
            mode: stored.mode,
            profile: stored.profile,
            backend: stored.backend,
            features: ProjectBuildFeatures::new(stored.default_features.unwrap_or(true), stored.features),
            export: stored.export,
            scene_tree: stored.scene_tree,
            input: normalized_input(stored.input),
        };
        Ok(Some((selection, bytes)))
    }

    fn for_project(project: &Project) -> Result<Self, String> {
        let context = &project.context;
        let mut store = Self {
            path: context.checked_launch_settings_file()?,
            original: None,
            selection: Selection::default(),
            context: context.clone(),
        };
        if let Some((selection, original)) = Self::read_selection(&store.path)? {
            store.selection = selection;
            store.original = Some(original);
            return Ok(store);
        }
        Ok(store)
    }

    fn save(&mut self) -> Result<(), String> {
        // 每次后台写入重新核对工程边界，防止打开后替换目录将配置写到其它工程。
        if self.context.ensure_launch_settings_file()? != self.path {
            return Err("工程启动配置路径已变化，原文保留".into());
        }
        let selection = &self.selection;
        let mut bytes = serde_json::to_vec_pretty(&Stored {
            format: 1,
            mode: selection.mode,
            profile: selection.profile,
            backend: selection.backend,
            features: selection.features.names().to_vec(),
            default_features: (!selection.features.default_enabled()).then_some(false),
            export: selection.export.clone(),
            scene_tree: selection.scene_tree,
            input: selection.input,
        })
        .map_err(|error| error.to_string())?;
        bytes.push(b'\n');
        publish_checked(&self.path, &self.original, &bytes)?;
        self.original = Some(bytes);
        Ok(())
    }
}

struct Written {
    store: Store,
    revision: u64,
    result: Result<(), String>,
}

struct State {
    store: Option<Store>,
    current: Selection,
    committed: Selection,
    revision: u64,
    job: Option<Receiver<Written>>,
    failure: Option<(u64, String)>,
}

impl State {
    fn capture(&mut self, mut selection: Selection) {
        // 比较规范化后的步幅，异常浮点值不会被误判为每帧都产生变化。
        selection.input = normalized_input(selection.input);
        if self.current != selection {
            self.current = selection;
            self.revision = self.revision.wrapping_add(1).max(1);
            self.failure = None;
        }
    }

    fn dirty(&self) -> bool {
        self.current != self.committed
    }

    fn error(&self) -> Option<&str> {
        self.failure
            .as_ref()
            .filter(|(revision, _)| *revision == self.revision)
            .map(|(_, error)| error.as_str())
    }

    fn adopt(&mut self, written: Written) {
        match written.result {
            Ok(()) => {
                self.committed = written.store.selection.clone();
                self.failure = None;
            }
            Err(error) => {
                self.failure = Some((written.revision, error));
            }
        }
        self.store = Some(written.store);
        self.job = None;
    }

    fn advance(&mut self) {
        match self.job.as_ref().map(|job| job.try_recv()) {
            Some(Ok(written)) => self.adopt(written),
            Some(Err(TryRecvError::Closed)) => {
                self.job = None;
                self.failure = Some((self.revision, "视口偏好写入任务异常结束，原文保留".into()));
            }
            Some(Err(TryRecvError::Empty)) | None => (),
        }
        if self.job.is_some() || !self.dirty() || self.error().is_some() {
            return;
        }
        let Some(mut store) = self.store.take() else {
            self.failure = Some((
                self.revision,
                "视口偏好写入槽未归还原文身份，请重新打开编辑器".into(),
            ));
            return;
        };
        store.selection = self.current.clone();
        let revision = self.revision;
        let (sender, receiver) = async_channel::bounded(1);
        self.job = Some(receiver);
        IoTaskPool::get()
            .spawn(async move {
                let result = store.save();
                let _ = sender.try_send(Written {
                    store,
                    revision,
                    result,
                });
            })
            .detach();
    }
}

struct Runtime(Rc<RefCell<State>>);

pub(crate) struct Completion(Rc<RefCell<State>>);

pub(super) fn install(app: &mut App, project: &Project) -> Completion {
    let (store, error) = match Store::for_project(project) {
        Ok(store) => (store, None),
        Err(error) => (
            Store {
                path: project.root.join(crate::project::DEFAULT_EDITOR_DATA).join("launch.json"),
                original: None,
                selection: Selection::default(),
                context: project.context.clone(),
            },
            Some(error),
        ),
    };
    let selection = store.selection.clone();
    let state = Rc::new(RefCell::new(State {
        store: Some(store),
        current: selection.clone(),
        committed: selection.clone(),
        revision: 1,
        job: None,
        failure: None,
    }));
    app.insert_resource(ViewportModeState {
        selected: selection.mode,
        revision: 1,
        status: error.unwrap_or_default(),
    })
    .insert_resource(selection.backend)
    .insert_resource(selection.features)
    .insert_resource(selection.export.clone())
    .insert_resource(selection.input)
    .init_resource::<ProjectLaunchSettings>()
    .init_resource::<SceneEditorSidebarState>()
    .insert_non_send(Runtime(Rc::clone(&state)))
    .add_systems(Last, capture_and_poll);
    // 先于代码监听和首次工程预览恢复，让第一次构建直接采用工程保存的配置。
    app.world_mut().resource_mut::<ProjectLaunchSettings>().profile = selection.profile;
    app.world_mut().resource_mut::<SceneEditorSidebarState>().scene_tree = selection.scene_tree;
    if !selection.export.destination.is_empty()
        && let Some(mut export) = app.world_mut().get_resource_mut::<crate::project_export::resources::ExportState>() {
        export.destination = selection.export.destination;
    }
    Completion(state)
}

fn capture_and_poll(mut mode: ResMut<ViewportModeState>, launch: Res<ProjectLaunchSettings>,
    backend: Res<ProjectBuildBackend>, features: Res<ProjectBuildFeatures>, runtime: NonSend<Runtime>,
    mut export: ResMut<ExportOptions>, export_state: Option<Res<crate::project_export::resources::ExportState>>,
    sidebar: Res<SceneEditorSidebarState>, input: Res<ProjectInputSettings>) {
    if let Some(export_state) = export_state { export.destination.clone_from(&export_state.destination); }
    let mut state = runtime.0.borrow_mut();
    state.capture(Selection { mode: mode.selected, profile: launch.profile, backend: *backend, features: features.clone(),
        export: export.clone(), scene_tree: sidebar.scene_tree, input: *input });
    state.advance();
    if let Some(error) = state.error() {
        let message = format!("工程配置尚未保存：{error}");
        if mode.status != message {
            mode.status = message;
        }
    }
}

/// 作者退出已经获准后再排空；帧中只检查真实回执，不等待线程或磁盘。
pub(crate) fn ready_to_exit(world: &mut World, retry: bool) -> Result<bool, String> {
    let Some(runtime) = world.get_non_send::<Runtime>() else {
        return Ok(true);
    };
    let mut state = runtime.0.borrow_mut();
    state.capture(Selection {
        mode: world.resource::<ViewportModeState>().selected,
        profile: world.resource::<ProjectLaunchSettings>().profile,
        backend: *world.resource::<ProjectBuildBackend>(),
        features: ProjectBuildFeatures::selected(world),
        scene_tree: world.resource::<SceneEditorSidebarState>().scene_tree,
        input: *world.resource::<ProjectInputSettings>(),
        export: world.get_resource::<ExportOptions>().cloned().map(|mut options| {
            if let Some(export) = world.get_resource::<crate::project_export::resources::ExportState>() {
                options.destination.clone_from(&export.destination);
            }
            options
        }).unwrap_or_default(),
    });
    if retry {
        state.failure = None;
    }
    state.advance();
    if state.dirty()
        && let Some(error) = state.error()
    {
        return Err(format!("工程配置未保存：{error}"));
    }
    Ok(!state.dirty() && state.job.is_none())
}

/// 导出与预览共用原子保存队列，但导出配置不参与预览的构建身份。
pub(crate) fn export_save_status(world: &World) -> String {
    let Some(runtime) = world.get_non_send::<Runtime>() else { return String::new(); };
    let state = runtime.0.borrow();
    if let Some(error) = state.error() { format!("配置尚未保存：{error}") }
    else if state.dirty() || state.job.is_some() { "正在保存到工程配置…".into() }
    else { "已自动保存到当前工程".into() }
}

impl Completion {
    /// 仅 App::run 返回后调用；候选作者被退役时也保留最后用户选择，正常关闭应已异步排空。
    pub(crate) fn finish(self) -> Result<(), String> {
        let mut state = self.0.borrow_mut();
        if let Some(job) = state.job.take() {
            let written = job
                .recv_blocking()
                .map_err(|_| "视口偏好后台任务没有返回结果".to_owned())?;
            state.adopt(written);
        }
        if !state.dirty() {
            return Ok(());
        }
        if let Some(error) = state.error() {
            return Err(error.to_owned());
        }
        let selection = state.current.clone();
        let store = state.store.as_mut().ok_or("视口偏好写入槽未归还")?;
        store.selection = selection.clone();
        store.save()?;
        state.committed = selection;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn missing_selection_keeps_original_mode_and_choice_survives_reopen() {
        let fixture = ProjectFixture::new();
        let load = || Store::for_project(&fixture.project).unwrap();
        let mut store = load();
        assert_eq!(store.selection.mode, ViewportMode::SavedWorld);
        assert!(!store.path.exists());
        store.selection.mode = ViewportMode::EmbeddedWorld;
        store.save().unwrap();
        assert_eq!(load().selection.mode, ViewportMode::EmbeddedWorld);
        store.selection.mode = ViewportMode::SavedWorld;
        store.save().unwrap();
        assert_eq!(load().selection.mode, ViewportMode::SavedWorld);
    }

    #[test]
    fn project_features_reopen_disabled_defaults_and_migrate_legacy_choices() {
        let fixture = ProjectFixture::new();
        let path = fixture.project.context.ensure_launch_settings_file().unwrap();
        let load = || Store::for_project(&fixture.project).unwrap();
        fs::write(&path, r#"{"format":1,"profile":"debug","backend":"cargo"}"#).unwrap();
        let selection = load().selection;
        assert!(selection.features.names().is_empty());
        assert!(selection.features.default_enabled());

        fs::write(&path, r#"{"format":1,"profile":"debug","backend":"cargo","features":["beta","default","alpha","beta"]}"#).unwrap();
        let mut store = load();
        assert!(store.selection.features.default_enabled());
        assert_eq!(store.selection.features.names(), ["alpha", "beta"]);

        store.selection.features = ProjectBuildFeatures::new(false, store.selection.features.names().to_vec());
        store.save().unwrap();
        let reopened = load().selection;
        assert!(!reopened.features.default_enabled());
        assert_eq!(reopened.features.names(), ["alpha", "beta"]);
        assert_eq!(reopened.backend, ProjectBuildBackend::Native);
    }

    #[test]
    fn export_options_reopen_per_project_without_changing_preview_choices() {
        use crate::project_export::types::AssetMode;
        let first = ProjectFixture::new();
        let other = ProjectFixture::new();
        let mut store = Store::for_project(&first.project).unwrap();
        let preview = store.selection.features.clone();
        store.selection.export = ExportOptions { destination: "D:/导出目录/发布 包".into(), assets: AssetMode::Pak,
            profile: ProjectBuildProfile::Debug, backend: ProjectBuildBackend::Dx,
            default_features: false, features: vec!["alpha".into(), "beta".into()] };
        store.save().unwrap();
        let reopened = Store::for_project(&first.project).unwrap();
        assert_eq!(reopened.selection.export, store.selection.export);
        assert_eq!(reopened.selection.features, preview);
        assert_eq!(reopened.selection.profile, ProjectBuildProfile::Debug);
        assert_eq!(reopened.selection.backend, ProjectBuildBackend::Native);
        assert_eq!(Store::for_project(&other.project).unwrap().selection.export, ExportOptions::default());
        assert!(!other.project.root.join(".feathrise/launch.json").exists());
    }

    #[test]
    fn project_input_autosaves_and_restores_per_project() {
        let first = ProjectFixture::new();
        let other = ProjectFixture::new();
        let path = first.project.context.ensure_launch_settings_file().unwrap();
        fs::write(&path, br#"{"format":1,"profile":"release"}"#).unwrap();

        let mut app = App::new();
        app.add_plugins(TaskPoolPlugin::default());
        let completion = install(&mut app, &first.project);
        assert_eq!(*app.world().resource::<ProjectInputSettings>(), ProjectInputSettings::default());

        // 仅改变滚轮步幅也应启动正常的后台保存。
        let mut expected = ProjectInputSettings { wheel_scroll_multiplier: 2.0, ..default() };
        app.insert_resource(expected);
        app.update();
        assert!(completion.0.borrow().job.is_some());
        completion.finish().unwrap();

        let mut reopened = App::new();
        let completion = install(&mut reopened, &first.project);
        assert_eq!(*reopened.world().resource::<ProjectInputSettings>(), expected);
        assert_eq!(reopened.world().resource::<ProjectLaunchSettings>().profile, ProjectBuildProfile::Release);

        // 最后一帧前的点击方式变更由关工程时的原异步收口捕获。
        expected.file_activation.single_click_directories = true;
        reopened.insert_resource(expected);
        assert!(!ready_to_exit(reopened.world_mut(), false).unwrap());
        completion.finish().unwrap();
        assert!(ready_to_exit(reopened.world_mut(), false).unwrap());
        assert_eq!(Store::for_project(&first.project).unwrap().selection.input, expected);

        let mut other_app = App::new();
        let completion = install(&mut other_app, &other.project);
        assert_eq!(*other_app.world().resource::<ProjectInputSettings>(), ProjectInputSettings::default());
        completion.finish().unwrap();
        assert!(!other.project.root.join(".feathrise/launch.json").exists());
    }

    #[test]
    fn corrupt_and_external_preferences_are_not_overwritten() {
        let fixture = ProjectFixture::new();
        let path = fixture.project.context.ensure_launch_settings_file().unwrap();
        let load = || Store::for_project(&fixture.project);
        let mut store = load().unwrap();
        fs::write(&path, b"broken").unwrap();
        assert!(load().is_err());
        assert!(store.save().is_err());
        assert_eq!(fs::read(&path).unwrap(), b"broken");
        fs::remove_file(&path).unwrap();
        store.save().unwrap();
        let mut stale = load().unwrap();
        store.selection.mode = ViewportMode::EmbeddedWorld;
        store.save().unwrap();
        assert!(stale.save().is_err());
        assert_eq!(load().unwrap().selection.mode, ViewportMode::EmbeddedWorld);
    }

    struct ProjectFixture {
        root: PathBuf,
        project: Project,
    }

    impl ProjectFixture {
        fn new() -> Self {
            Self::with_data("author-state")
        }

        fn with_data(data: &str) -> Self {
            let root = std::env::temp_dir().join(format!(
                "feathrise-viewport-preferences-{}",
                bevy::asset::uuid::Uuid::new_v4()
            ));
            fs::create_dir(&root).unwrap();
            fs::create_dir(root.join("assets")).unwrap();
            fs::write(root.join("Cargo.toml"), "[package]\nname='launch_fixture'\nversion='0.1.0'\n").unwrap();
            let descriptor = serde_json::json!({
                "format": 2,
                "id": "8f6700ee-7cd3-45d0-b89b-e95ed950b806",
                "name": "launch fixture",
                "cargo_manifest": "Cargo.toml",
                "package": "launch_fixture",
                "asset_roots": ["assets"],
                "editor_data": data
            });
            fs::write(root.join(crate::project::TOML_DESCRIPTOR), feathrise_project::serialize_descriptor(&descriptor).unwrap()).unwrap();
            let project = crate::project::open(&root).unwrap();
            Self { root, project }
        }
    }

    impl Drop for ProjectFixture {
        fn drop(&mut self) {
            // 只清理本测试独占创建、位于系统临时根且不含Cargo缓存的夹具目录。
            let temporary = std::env::temp_dir().canonicalize().unwrap();
            if self.root.canonicalize().ok().is_some_and(|root| root.parent() == Some(temporary.as_path()))
                && self.root.file_name().is_some_and(|name| name.to_string_lossy().starts_with("feathrise-viewport-preferences-")) {
                let _ = fs::remove_dir_all(&self.root);
            }
        }
    }

    #[test]
    fn project_choices_survive_reopen_and_remain_separate_from_other_projects() {
        let first = ProjectFixture::new();
        let second = ProjectFixture::new();
        let descriptor = fs::read(first.root.join(crate::project::TOML_DESCRIPTOR)).unwrap();
        let mut store = Store::for_project(&first.project).unwrap();
        assert_eq!(store.selection.mode, ViewportMode::SavedWorld);
        assert_eq!(store.selection.profile, ProjectBuildProfile::Debug);
        assert_eq!(store.selection.backend, ProjectBuildBackend::Native);
        assert!(!store.path.exists());
        store.selection.mode = ViewportMode::EmbeddedWorld;
        store.selection.backend = ProjectBuildBackend::Dx;
        store.selection.profile = ProjectBuildProfile::Release;
        store.save().unwrap();
        assert_eq!(store.path, first.project.root.join(".feathrise/launch.json"));
        let reopened = Store::for_project(&first.project).unwrap().selection;
        assert_eq!(reopened.mode, ViewportMode::EmbeddedWorld);
        assert_eq!(reopened.backend, ProjectBuildBackend::Dx);
        assert_eq!(reopened.profile, ProjectBuildProfile::Release);

        let other = Store::for_project(&second.project).unwrap();
        assert_eq!(other.selection.mode, ViewportMode::SavedWorld);
        assert_eq!(other.selection.backend, ProjectBuildBackend::Native);
        assert_eq!(other.selection.profile, ProjectBuildProfile::Debug);
        assert!(!other.path.exists());
        assert_eq!(fs::read(first.root.join(crate::project::TOML_DESCRIPTOR)).unwrap(), descriptor);
        let stored: serde_json::Value = serde_json::from_slice(&fs::read(store.path).unwrap()).unwrap();
        assert_eq!(stored["backend"], "dx");
        assert_eq!(stored["profile"], "release");
    }

    #[test]
    fn only_project_launch_file_is_read_and_written() {
        let fixture = ProjectFixture::with_data(".feathrise");
        let launch = fixture.project.root.join(".feathrise/launch.json");
        let personal = fixture.project.root.join(".feathrise/.local/launch.json");
        fs::create_dir(launch.parent().unwrap()).unwrap();
        fs::create_dir(personal.parent().unwrap()).unwrap();
        let ignored = br#"{"format":1,"mode":"embedded_world","profile":"release","backend":"dx"}"#;
        fs::write(&personal, ignored).unwrap();
        let legacy = fixture.project.root.join(".feathrise").join(&fixture.project.id).join("launch.json");
        fs::create_dir(legacy.parent().unwrap()).unwrap();
        fs::write(&legacy, ignored).unwrap();
        let load = || Store::for_project(&fixture.project).unwrap();
        let mut settings = load();
        assert_eq!(settings.path, launch);
        assert_eq!(settings.selection.mode, ViewportMode::SavedWorld);
        assert_eq!(settings.selection.profile, ProjectBuildProfile::Debug);
        assert_eq!(settings.selection.backend, ProjectBuildBackend::Native);
        settings.selection.mode = ViewportMode::EmbeddedWorld;
        settings.selection.profile = ProjectBuildProfile::Release;
        settings.selection.backend = ProjectBuildBackend::Dx;
        settings.save().unwrap();
        let reopened = load().selection;
        assert_eq!(reopened.mode, ViewportMode::EmbeddedWorld);
        assert_eq!(reopened.profile, ProjectBuildProfile::Release);
        assert_eq!(reopened.backend, ProjectBuildBackend::Dx);
        assert_eq!(fs::read(personal).unwrap(), ignored);
        assert_eq!(fs::read(legacy).unwrap(), ignored);
    }

    #[test]
    fn last_frame_autosaves_latest_choices_and_restores_before_next_build_setup() {
        let fixture = ProjectFixture::new();
        let mut app = App::new();
        app.add_plugins(TaskPoolPlugin::default());
        let completion = install(&mut app, &fixture.project);
        app.insert_resource(ProjectBuildBackend::Dx);
        app.world_mut().resource_mut::<ExportOptions>().assets = crate::project_export::types::AssetMode::Pak;
        app.update();
        // 在第一份写入尚可能在途时再变配置，收口必须落盘末次完整选择。
        app.world_mut().resource_mut::<ProjectLaunchSettings>().profile = ProjectBuildProfile::Release;
        app.world_mut().resource_mut::<ViewportModeState>().selected = ViewportMode::EmbeddedWorld;
        let final_export = ExportOptions { destination: "D:/末次目录/发布".into(),
            assets: crate::project_export::types::AssetMode::Embedded, profile: ProjectBuildProfile::Debug,
            backend: ProjectBuildBackend::Dx, default_features: false, features: vec!["raytracing".into()] };
        app.insert_resource(final_export.clone());
        app.update();
        completion.finish().unwrap();
        let mut reopened = App::new();
        let completion = install(&mut reopened, &fixture.project);
        assert_eq!(ProjectBuildBackend::selected(reopened.world()), ProjectBuildBackend::Dx);
        assert_eq!(reopened.world().resource::<ProjectLaunchSettings>().profile, ProjectBuildProfile::Release);
        assert_eq!(reopened.world().resource::<ViewportModeState>().selected, ViewportMode::EmbeddedWorld);
        assert_eq!(*reopened.world().resource::<ExportOptions>(), final_export);
        completion.finish().unwrap();
    }
}
