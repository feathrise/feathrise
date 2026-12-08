//! 关闭文件监听，用真实 AssetServer 检查保存通知对共享句柄的刷新和工程隔离。

use super::*;
use bevy::asset::{AssetApp, AssetLoader, AssetPlugin, LoadContext, io::Reader};
use feathrise_editor_animation_model::{
    data::{AnimationDocument, tests::{TemporaryDirectory, write_directory_clip_fixture}},
    host::GlbSaveOrigin,
    resources::GlbPublication,
};
use std::{sync::{Arc, atomic::{AtomicUsize, Ordering}}, time::{Duration, Instant}};

#[derive(Asset, TypePath)]
struct FileBytes(Vec<u8>);

#[derive(TypePath)]
struct FileBytesLoader(Arc<AtomicUsize>);

impl AssetLoader for FileBytesLoader {
    type Asset = FileBytes;
    type Settings = ();
    type Error = std::io::Error;

    async fn load(&self, reader: &mut dyn Reader, _: &(), _: &mut LoadContext<'_>) -> Result<FileBytes, Self::Error> {
        self.0.fetch_add(1, Ordering::SeqCst);
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;
        Ok(FileBytes(bytes))
    }

    fn extensions(&self) -> &[&str] { &["glb"] }
}

fn wait_for_bytes(app: &mut App, handle: &Handle<FileBytes>, expected: &[u8]) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        app.update();
        if app.world().resource::<Assets<FileBytes>>().get(handle).is_some_and(|asset| asset.0 == expected) { return; }
        assert!(Instant::now() < deadline, "共享资产未重新读取实际磁盘版本");
        std::thread::yield_now();
    }
}

#[test]
fn consecutive_publications_reload_shared_assets_once_and_reject_stale_projects() {
    let folder = TemporaryDirectory::new();
    let root = folder.0.clone();
    let path = root.join("model#1.glb");
    write_directory_clip_fixture(&path, "原动作");
    let project = AnimationProjectIdentity { asset_root: root.clone(), context: Some(1) };
    let mut document = AnimationDocument::load(&path).unwrap();
    let mut documents = DocumentState::default();
    documents.set_asset_root_for_tests(root.clone());
    let loads = Arc::new(AtomicUsize::new(0));
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin {
        file_path: root.to_str().unwrap().into(), watch_for_changes_override: Some(false), ..default()
    }))
        .init_asset::<FileBytes>()
        .register_asset_loader(FileBytesLoader(loads.clone()))
        .insert_resource(documents)
        .insert_resource(crate::workbench::WorkbenchModel { asset_root: Some(root.clone()), context: 1, ..default() })
        .init_resource::<AnimationEditorState>()
        .add_systems(Update, reload_published_glb);
    let handle: Handle<FileBytes> = app.world().resource::<AssetServer>().load(std::path::PathBuf::from("model#1.glb"));
    let another_instance = handle.clone();
    wait_for_bytes(&mut app, &handle, &std::fs::read(&path).unwrap());

    for (sequence, name) in [(1, "第一次"), (2, "第二次")] {
        document.clips[0].name = name.into();
        let (saved, published) = document.save_rebased_with_publication(&path);
        assert!(published);
        document = saved.unwrap();
        let expected = std::fs::read(&path).unwrap();
        app.world_mut().resource_mut::<AnimationEditorState>().glb_publication = Some(GlbPublication {
            sequence, origin: project.origin(&path).unwrap(),
        });
        wait_for_bytes(&mut app, &handle, &expected);
        assert_eq!(app.world().resource::<Assets<FileBytes>>().get(&another_instance).unwrap().0, expected);
        assert!(app.world().resource::<AnimationEditorState>().glb_publication.is_none());
        for _ in 0..4 { app.update(); }
        assert_eq!(loads.load(Ordering::SeqCst), sequence as usize + 1, "同一发布不能重复刷新");
    }

    // 相同路径重新打开的工程也不接收旧回执；非法相对路径同样不能发起重载。
    app.world_mut().resource_mut::<crate::workbench::WorkbenchModel>().context = 2;
    std::fs::write(&path, b"new external version").unwrap();
    for origin in [project.origin(&path).unwrap(), GlbSaveOrigin {
        project: AnimationProjectIdentity { asset_root: root, context: Some(2) },
        relative: "../model.glb".into(),
    }] {
        app.world_mut().resource_mut::<AnimationEditorState>().glb_publication = Some(GlbPublication { sequence: 3, origin });
        app.update();
        assert!(app.world().resource::<AnimationEditorState>().glb_publication.is_none());
    }
    let deadline = Instant::now() + Duration::from_millis(100);
    while Instant::now() < deadline { app.update(); std::thread::yield_now(); }
    assert_eq!(loads.load(Ordering::SeqCst), 3);
}
