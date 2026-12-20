//! 独立作者实例的资产源：项目内容只读本工程，作者资源只提供编辑器图标，默认字体由 SDK 内嵌提供。

use bevy::{
    asset::{
        AssetApp, AssetMode, AssetPlugin, AssetServer,
        io::{
            AssetReader, AssetReaderError, AssetSourceBuilder, AssetSourceEvent, AssetSourceId,
            AssetWatcher, PathStream, Reader,
            file::FileAssetReader,
        },
    },
    prelude::App,
    tasks::IoTaskPool,
};
use std::{
    fs,
    path::{Component, Path, PathBuf},
    sync::{Arc, OnceLock},
};

type WatchEvents = Arc<OnceLock<async_channel::Receiver<AssetSourceEvent>>>;

/// AssetPlugin 创建原通道后才能取得接收端。这里只在装配时按源关联一次，不保留 AssetServer。
#[derive(Default)]
pub(crate) struct ProjectWatchers(Vec<(AssetSourceId<'static>, WatchEvents)>);

impl ProjectWatchers {
    fn register(&mut self, app: &mut App, id: AssetSourceId<'static>, mut source: AssetSourceBuilder) {
        if let Some(mut create) = source.watcher.take() {
            let events = WatchEvents::default();
            self.0.push((id.clone(), events.clone()));
            source.watcher = Some(Box::new(move |sender| {
                Some(Box::new(ProjectWatcher {
                    watcher: Some(create(sender)?),
                    events: events.clone(),
                }))
            }));
        }
        app.register_asset_source(id, source);
    }

    pub(crate) fn bind(self, server: &AssetServer) -> Result<(), String> {
        for (id, events) in self.0 {
            let source = server.get_source(id).map_err(|error| error.to_string())?;
            if let Some(receiver) = source.event_receiver() {
                events.set(receiver.clone()).map_err(|_| "工程资产监听重复绑定")?;
            }
        }
        Ok(())
    }
}

struct ProjectWatcher {
    watcher: Option<Box<dyn AssetWatcher>>,
    events: WatchEvents,
}

impl AssetWatcher for ProjectWatcher {}

impl Drop for ProjectWatcher {
    fn drop(&mut self) {
        // Bevy 0.20.1 的去抖器析构只发停止信号，已开始的一批仍会向原通道发送。
        // 跟随最后一个资产源所有者退出，平时不读事件，也不让尚在载入的旧工程提前失去热重载。
        drop(self.watcher.take());
        let Some(events) = self.events.get().filter(|events| !events.is_closed()).cloned() else {
            return;
        };
        // 只持有接收端，最后一个发送端释放即结束。退出路径无需等去抖周期或轮询线程状态。
        IoTaskPool::get().spawn(async move {
            while events.recv().await.is_ok() {}
        }).detach();
    }
}

/// 主工作台沿用 Bevy 平台默认读写和监听开关，仅共用退出时的通道保护。
pub(crate) fn workspace_assets(app: &mut App, root: &Path) -> (AssetPlugin, ProjectWatchers) {
    let plugin = AssetPlugin { file_path: root.to_string_lossy().into_owned(), ..Default::default() };
    let source = AssetSourceBuilder::platform_default(&plugin.file_path, None);
    let mut watchers = ProjectWatchers::default();
    watchers.register(app, AssetSourceId::Default, source);
    (plugin, watchers)
}

/// 按原工程登记顺序安装来源；监听仍复用Bevy原文件监听器，源身份在进程生命周期内不变。
pub(super) fn install(app: &mut App, roots: &[PathBuf]) -> Result<(AssetPlugin, ProjectWatchers), String> {
    let first = roots.first().ok_or("工程未登记默认资产根")?;
    let mut watchers = ProjectWatchers::default();
    let editor = feathrise_editor_core::editor_asset_root()
        .canonicalize()
        .map_err(|error| format!("编辑器图标资产不可访问：{error}"))?;
    for (index, root) in roots.iter().enumerate() {
        let root = root
            .canonicalize()
            .map_err(|error| format!("工程资产根不可访问：{}：{error}", root.display()))?;
        if !root.is_dir() {
            return Err(format!("工程资产根必须是目录：{}", root.display()));
        }
        let source = AssetSourceBuilder::platform_default(&root.to_string_lossy(), None);
        let root_for_reader = root;
        let editor_for_reader = (index == 0).then(|| editor.clone());
        let mut source = source.with_reader(move || {
            Box::new(ProjectReader::new(
                root_for_reader.clone(),
                editor_for_reader.clone(),
            ))
        });
        // 作者保存继续经唯一受检事务；AssetServer只提供读取和当前工程目录监听。
        source.writer = None;
        let id = if index == 0 {
            AssetSourceId::Default
        } else {
            AssetSourceId::from(format!("root{index}"))
        };
        watchers.register(app, id, source);
    }
    Ok((AssetPlugin {
        file_path: first.to_string_lossy().into_owned(),
        mode: AssetMode::Unprocessed,
        watch_for_changes_override: Some(true),
        ..Default::default()
    }, watchers))
}

struct ProjectReader {
    root: PathBuf,
    project: FileAssetReader,
    editor: Option<(PathBuf, FileAssetReader)>,
}

impl ProjectReader {
    fn new(root: PathBuf, editor: Option<PathBuf>) -> Self {
        let project = FileAssetReader::new(&root);
        let editor = editor.map(|path| {
            let reader = FileAssetReader::new(&path);
            (path, reader)
        });
        Self { root, project, editor }
    }

    fn source<'a>(&'a self, path: &Path) -> (&'a Path, &'a FileAssetReader) {
        // 只借用工具图标；字体不从磁盘借用，工程其他素材始终由当前工程提供。
        if is_editor_ui(path) {
            if let Some((root, reader)) = &self.editor {
                return (root, reader);
            }
        }
        (&self.root, &self.project)
    }

    async fn check(&self, path: &Path) -> Result<(), AssetReaderError> {
        let root = self.source(path).0.to_owned();
        let relative = path.to_owned();
        // 真实路径与junction检查属于IO准备，不能把文件系统访问移入作者帧关键路径。
        IoTaskPool::get()
            .spawn(async move { checked_location(&root, &relative) })
            .await
    }
}

fn is_editor_ui(path: &Path) -> bool {
    path.starts_with("icons/editor")
        || path.starts_with("icons/cursors")
}

fn checked_location(root: &Path, relative: &Path) -> Result<(), AssetReaderError> {
    let denied = || {
        AssetReaderError::from(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "资产路径不得离开当前工程登记根或编辑器图标命名空间",
        ))
    };
    if relative
        .components()
        .any(|part| !matches!(part, Component::Normal(_)))
    {
        return Err(denied());
    }
    let full = root.join(relative);
    let canonical = match full.canonicalize() {
        Ok(path) => path,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(AssetReaderError::NotFound(full));
        }
        Err(error) => return Err(error.into()),
    };
    if !canonical.starts_with(root) {
        return Err(denied());
    }
    // 每一层拒绝链接和junction；打开后新增的目录跳转也不能串到另一工程。
    let mut current = root.to_owned();
    for part in relative.components() {
        current.push(part);
        let metadata = fs::symlink_metadata(&current)?;
        #[cfg(windows)]
        let reparse = {
            use std::os::windows::fs::MetadataExt;
            metadata.file_attributes() & 0x400 != 0
        };
        #[cfg(not(windows))]
        let reparse = false;
        if metadata.file_type().is_symlink() || reparse {
            return Err(denied());
        }
    }
    Ok(())
}

impl AssetReader for ProjectReader {
    async fn read<'a>(&'a self, path: &'a Path) -> Result<impl Reader + 'a, AssetReaderError> {
        self.check(path).await?;
        self.source(path).1.read(path).await
    }

    async fn read_meta<'a>(&'a self, path: &'a Path) -> Result<impl Reader + 'a, AssetReaderError> {
        let mut meta = path.as_os_str().to_owned();
        meta.push(".meta");
        self.check(Path::new(&meta)).await?;
        self.source(path).1.read_meta(path).await
    }

    async fn read_directory<'a>(
        &'a self,
        path: &'a Path,
    ) -> Result<Box<PathStream>, AssetReaderError> {
        self.check(path).await?;
        self.source(path).1.read_directory(path).await
    }

    async fn is_directory<'a>(&'a self, path: &'a Path) -> Result<bool, AssetReaderError> {
        self.check(path).await?;
        self.source(path).1.is_directory(path).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::prelude::MinimalPlugins;
    use std::time::{Duration, Instant};

    fn temporary_root() -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "native-editor-assets-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        root.canonicalize().unwrap()
    }

    fn wait_for(description: &str, mut ready: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !ready() {
            assert!(Instant::now() < deadline, "{description}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn watcher_keeps_original_channel_alive_for_a_batch_after_the_last_asset_server_drops() {
        // 把已经开始的回调明确扣到原 watcher 和 AssetSource 都析构后再执行，不依赖去抖时机。
        type Sender = async_channel::Sender<AssetSourceEvent>;
        struct InFlight(Sender, std::sync::mpsc::Sender<Sender>);
        impl AssetWatcher for InFlight {}
        impl Drop for InFlight {
            fn drop(&mut self) {
                self.1.send(self.0.clone()).unwrap();
            }
        }

        let (release, stopped) = std::sync::mpsc::channel();
        let source = AssetSourceBuilder::platform_default("assets", None).with_watcher(move |sender| {
            Some(Box::new(InFlight(sender, release.clone())))
        });
        let mut watchers = ProjectWatchers::default();
        let mut app = App::new();
        watchers.register(&mut app, AssetSourceId::Default, source);
        app.add_plugins((MinimalPlugins, AssetPlugin {
            watch_for_changes_override: Some(true), ..Default::default()
        }));
        let server = app.world().resource::<AssetServer>().clone();
        watchers.bind(&server).unwrap();
        drop(app);
        assert!(stopped.try_recv().is_err(), "后台载入仍持有资产源");
        drop(server);
        let late = stopped.try_recv().unwrap();
        assert_eq!(late.receiver_count(), 1, "退出接收端是此时唯一的接收者");
        for path in ["surface.json", "mask.png"] {
            late.send_blocking(AssetSourceEvent::ModifiedAsset(path.into())).unwrap();
        }
        wait_for("退出时最后一批事件未排空", || late.is_empty());
    }

    #[test]
    fn project_watchers_deliver_native_changes_per_root_and_release_all_receivers_on_exit() {
        let root = temporary_root();
        let roots = [root.join("first"), root.join("second"), root.join("workspace")];
        for (index, directory) in roots.iter().enumerate() {
            fs::create_dir(directory).unwrap();
            fs::write(directory.join(format!("{index}.json")), b"{}").unwrap();
        }
        let mut app = App::new();
        let (plugin, watchers) = install(&mut app, &roots[..2]).unwrap();
        app.add_plugins((MinimalPlugins, plugin));
        let server = app.world().resource::<AssetServer>();
        watchers.bind(server).unwrap();
        let mut workspace = App::new();
        let (plugin, watchers) = workspace_assets(&mut workspace, &roots[2]);
        workspace.add_plugins((MinimalPlugins, plugin));
        let host = workspace.world().resource::<AssetServer>();
        watchers.bind(host).unwrap();
        let receivers = [
            (server, AssetSourceId::Default),
            (server, AssetSourceId::from("root1")),
            (host, AssetSourceId::Default),
        ].map(|(server, id)| server.get_source(id).unwrap().event_receiver().unwrap().clone());
        for (index, directory) in roots.iter().enumerate() {
            fs::write(directory.join(format!("{index}.json")), b"changed").unwrap();
        }
        // 不推进 App，不让 Bevy 提前读走事件。宿主在作者运行期间也不能消费任一份事件。
        for (index, receiver) in receivers.iter().enumerate() {
            let expected = PathBuf::from(format!("{index}.json"));
            wait_for("工程资产变更没有进入对应原生监听通道", || {
                matches!(receiver.try_recv(), Ok(AssetSourceEvent::ModifiedAsset(path)) if path == expected)
            });
        }
        drop(app);
        assert!(!receivers[2].is_closed(), "关闭工程不能结束常驻主工作台监听");
        drop(workspace);
        for (index, receiver) in receivers.iter().enumerate() {
            wait_for("最后回调退出后仍有收尾任务持有通道", || {
                receiver.is_closed() && receiver.receiver_count() == 1
            });
            fs::remove_file(roots[index].join(format!("{index}.json"))).unwrap();
            fs::remove_dir(&roots[index]).unwrap();
        }
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn only_ui_namespaces_use_editor_and_author_paths_cannot_escape() {
        assert!(!is_editor_ui(Path::new(feathrise_editor_core::FONT_PATH)));
        assert!(is_editor_ui(Path::new("icons/editor/tree_folder.png")));
        assert!(is_editor_ui(Path::new("icons/cursors/a.png")));
        for path in [
            "scenes/a.glb",
            "textures/icons.png",
            "icons-scene.glb",
            "skills/a.json",
            "icons/skills/custom.png",
            "icons/items/custom.png",
            "fonts/custom.otf",
        ] {
            assert!(!is_editor_ui(Path::new(path)), "{path}");
        }
        let root = temporary_root();
        fs::write(root.join("model.glb"), b"current project").unwrap();
        assert!(checked_location(&root, Path::new("model.glb")).is_ok());
        assert!(checked_location(&root, Path::new("../model.glb")).is_err());
        assert!(checked_location(&root, &root.join("model.glb")).is_err());
        assert!(matches!(
            checked_location(&root, Path::new("sdk-model.glb")),
            Err(AssetReaderError::NotFound(_))
        ));
        fs::remove_file(root.join("model.glb")).unwrap();
        fs::remove_dir(root).unwrap();
    }
}
