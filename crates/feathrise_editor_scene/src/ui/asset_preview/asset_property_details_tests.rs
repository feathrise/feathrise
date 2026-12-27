//! 属性单任务槽的实际派发、换代和恢复。只读仓内蒙皮夹具，大输入只写本轮独占的临时文件。

use super::*;
use bevy::tasks::TaskPool;
use std::time::{Duration, Instant};

fn fixture() -> FileKey {
    IoTaskPool::get_or_init(TaskPool::new);
    AsyncComputeTaskPool::get_or_init(TaskPool::new);
    FileKey {
        root: Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../feathrise_editor_animation/tests/fixtures/animation_preview"),
        path: "skinned_animated_rig.glb".into(),
        project: Some(7), refresh: (3, 3, 0), model: Some(4), source: None, cinematic: 0,
    }
}

fn settle(state: &mut State, key: &FileKey) {
    let start = Instant::now();
    while state.completed.is_none() {
        advance(state, Some(key.identity()), || None);
        assert!(start.elapsed() < Duration::from_secs(10), "属性任务未结束");
        std::thread::yield_now();
    }
    assert!(state.work.is_none());
}

fn model(state: &State) -> &data::ModelStatistics {
    let Some(Ok(Details { size, format: Ok(Some(FormatDetails::Model(result))) })) = &state.completed else {
        panic!("未收到真实模型摘要");
    };
    assert_eq!(*size, std::fs::metadata(fixture().root.join("skinned_animated_rig.glb")).unwrap().len());
    result
}

#[test]
fn statistics_real_glb_keeps_bilingual_rig_fields_and_does_not_rescan_unchanged_selection() {
    let key = fixture();
    let mut state = State { visible: true, ..default() };
    settle(&mut state, &key);
    let stats = model(&state);
    assert_eq!((stats.nodes, stats.joints, stats.definitions.vertices, stats.definitions.indices), (6,5,4,6));
    assert_eq!((stats.definitions.triangles, stats.instances.triangles), (2,2));
    assert!(model_report(stats, true).contains("网格 1\n蒙皮 1 · 动画 1"));
    assert!(model_report(stats, false).contains("Meshes 1\nSkins 1 · Animations 1"));
    let revision = state.revision;
    advance(&mut state, Some(key.identity()), || panic!("同一选择不应重新派发"));
    assert_eq!(state.revision, revision);
}

#[test]
fn statistics_update_reads_while_filtered_catalog_is_hidden_and_invalidates_on_both_revisions() {
    use crate::asset_catalog::{AssetTypeFilter, poll_asset_scan, start_asset_scan};
    use crate::ui::sidebars::EditorNavigatorTab;
    let key = fixture();
    let mut documents = DocumentState::default();
    documents.set_asset_root_for_tests(key.root.canonicalize().unwrap());
    let mut sidebar = SceneEditorSidebarState::default();
    sidebar.navigator = EditorNavigatorTab::SceneTree;
    sidebar.reveal_asset_properties();
    let mut catalog = EditorAssetCatalog::default();
    catalog.set_type_filter(AssetTypeFilter::Model);
    let mut app = App::new();
    app.add_plugins(bevy::app::TaskPoolPlugin::default())
        .insert_resource(feathrise_editor_project_browser::directory_operations())
        .insert_resource(SceneEditorState { open: true, selected_asset: Some(key.path.clone()), ..default() })
        .add_message::<AssetVisited>()
        .insert_resource(documents).insert_resource(sidebar).insert_resource(catalog)
        .insert_resource(EditorLocale::Chinese)
        .init_resource::<AssetPreviewState>().init_resource::<State>()
        .add_systems(Update, (start_asset_scan, poll_asset_scan, update, present).chain());
    let label = app.world_mut().spawn((DetailText, Text::default(), Node::default())).id();
    let wait = |app: &mut App, hidden: bool| {
        let start = Instant::now();
        loop {
            app.update();
            let state = app.world().resource::<State>();
            let catalog = app.world().resource::<EditorAssetCatalog>();
            if hidden { assert!(catalog.is_loading() && catalog.task.is_none()); }
            if catalog.is_loading() == hidden && state.completed.is_some() {
                let (requested, applied, _) = state.selected.as_ref().unwrap().refresh;
                assert_eq!((requested, applied), (catalog.requested_revision, catalog.applied_revision));
                assert_eq!(model(state).skins, 1);
                assert!(app.world().get::<Text>(label).unwrap().0.contains("网格 1\n蒙皮 1 · 动画 1"));
                return state.revision;
            }
            assert!(start.elapsed() < Duration::from_secs(10), "目录与文件属性不应相互等待");
            std::thread::yield_now();
        }
    };
    // 启动后隐藏的目录仍停在旧修订，右栏必须继续读取。再次筛选先丢弃旧文本。
    let first = wait(&mut app, true);
    app.world_mut().resource_mut::<EditorAssetCatalog>().set_filename_filter("skinned");
    app.update();
    assert!(app.world().resource::<State>().completed.is_none());
    assert!(!app.world().get::<Text>(label).unwrap().0.contains("磁盘版本"));
    let second = wait(&mut app, true);
    assert!(second > first);
    app.world_mut().write_message(AssetVisited { path: key.path, is_directory: false });
    app.update();
    assert!(app.world().resource::<State>().completed.is_none());
    let revisited = wait(&mut app, true);
    assert!(revisited > second);
    // 一条重选消息只让同一路径重读一次，目录仍未追平时也不应逐帧派发。
    app.update();
    let state = app.world().resource::<State>();
    assert_eq!(state.selected.as_ref().unwrap().refresh.2, 1);
    assert_eq!(state.revision, revisited);
    assert!(state.work.is_none() && state.completed.is_some());
    app.world_mut().resource_mut::<SceneEditorSidebarState>().navigator = EditorNavigatorTab::Assets;
    assert!(wait(&mut app, false) > revisited, "目录实际采用后需要重新核对文件");
    assert!(app.world().resource::<EditorAssetCatalog>().feedback.as_ref().unwrap().result.is_ok());
}

#[test]
fn statistics_equal_size_and_time_replacement_cannot_publish_an_old_result() {
    use std::{fs::File, io::Write};
    let key = FileKey {
        root: std::env::temp_dir(),
        path: format!("feathrise-replace-{}.gltf", bevy::asset::uuid::Uuid::new_v4()),
        ..fixture()
    };
    let path = key.root.join(&key.path);
    let cancel = AtomicBool::new(false);
    File::create_new(&path).unwrap().write_all(br#"{"nodes":[{}]}"#).unwrap();
    let (before, Ok(Header::Model(bytes))) = read_header(&key, &cancel).unwrap() else {
        panic!("未读取模型目录");
    };
    let result = parse_header(Header::Model(bytes.clone()), None, &cancel).unwrap();
    assert!(matches!(result, FormatDetails::Model(s) if s.nodes == 1));
    verify_model(&key, &before, &bytes, &cancel).unwrap();
    // 精确卡在计算后、采用前，保留修改时间和长度，确保仅元数据的检查无法识别。
    std::fs::write(&path, br#"{"nodes":[  ]}"#).unwrap();
    File::options().write(true).open(&path).unwrap().set_modified(before.modified().unwrap()).unwrap();
    check_version(&before, &std::fs::metadata(&path).unwrap()).unwrap();
    let error = verify_model(&key, &before, &bytes, &cancel).unwrap_err();
    std::fs::remove_file(&path).unwrap();
    assert!(error.contains("模型目录在统计期间发生变化"));
}

#[test]
fn statistics_large_gltf_can_be_superseded_and_selected_again() {
    use std::io::Write;
    let small = fixture();
    let large = FileKey {
        root: std::env::temp_dir(),
        path: format!("feathrise-statistics-{}.gltf", bevy::asset::uuid::Uuid::new_v4()),
        ..small.clone()
    };
    let path = large.root.join(&large.path);
    // 32,768 个节点共享一个网格和一条声明有 200 万组关键值的采样器。属性只解析目录。
    let channels: Vec<_> = (0..32_768).map(|node| serde_json::json!({
        "sampler":0, "target":{"node":node,"path":"translation"}
    })).collect();
    let mut bytes = serde_json::to_vec(&serde_json::json!({
        "asset":{"version":"2.0"}, "nodes":vec![serde_json::json!({"mesh":0}); 32_768],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],
        "animations":[{"channels":channels,"samplers":[{"input":1,"output":2}]}],
        "accessors":[{"count":3,"type":"VEC3","componentType":5126},
            {"count":2_000_000,"type":"SCALAR","componentType":5126},
            {"count":2_000_000,"type":"VEC3","componentType":5126}]
    })).unwrap();
    bytes.resize(16 * 1024 * 1024, b' ');
    std::fs::File::create_new(&path).unwrap().write_all(&bytes).unwrap();
    let mut state = State { visible: true, ..default() };
    advance(&mut state, Some(large.identity()), || None);
    let first = state.work.as_ref().unwrap().cancel.clone();
    assert!(state.completed.is_none());
    advance(&mut state, Some(small.identity()), || None);
    assert!(first.load(Ordering::Acquire));
    settle(&mut state, &small);
    assert_eq!(model(&state).mesh_nodes, 1);
    advance(&mut state, Some(large.identity()), || None);
    settle(&mut state, &large);
    std::fs::remove_file(&path).unwrap();
    let Some(Ok(Details { size, format: Ok(Some(FormatDetails::Model(stats))) })) = state.completed else {
        panic!("大文件恢复选择后没有完整统计");
    };
    assert_eq!(size, bytes.len() as u64);
    assert_eq!((stats.clips, stats.channels), (1, 32_768));
    assert_eq!((stats.mesh_nodes, stats.definitions.triangles, stats.instances.triangles), (32_768, 1, 32_768));
}

#[test]
fn statistics_obsolete_work_holds_the_only_slot_even_when_selection_returns() {
    let key = fixture();
    let mut state = State { selected: Some(key.clone()), visible: true, ..default() };
    let cancel = Arc::new(AtomicBool::new(false));
    let (release, gate) = std::sync::mpsc::channel();
    // 只在测试 IO worker 等待。模拟不可抢占的旧读取最终成功，结果故意没有模型，误收会被发现。
    let task = IoTaskPool::get().spawn(async move {
        gate.recv_timeout(Duration::from_secs(10)).unwrap();
        Ok(Details { size: 0, format: Ok(None) })
    });
    state.work = Some(Work { key: key.clone(), cancel: cancel.clone(), task });
    for other in [
        FileKey { refresh: (4, 3, 0), ..key.clone() },
        FileKey { refresh: (4, 4, 0), ..key.clone() },
        FileKey { project: Some(9), ..key.clone() },
        FileKey { model: Some(5), ..key.clone() },
        FileKey { path: "other.glb".into(), ..key.clone() },
        key.clone(),
    ] {
        advance(&mut state, Some(other.identity()), || panic!("旧任务仍占用唯一槽"));
        assert!(state.completed.is_none());
        assert!(Arc::ptr_eq(&state.work.as_ref().unwrap().cancel, &cancel));
        assert!(cancel.load(Ordering::Acquire));
    }
    release.send(()).unwrap();
    settle(&mut state, &key);
    assert_eq!(model(&state).mesh_nodes, 1);
}

#[test]
fn statistics_hidden_selection_cancels_and_failure_can_refresh_without_old_values() {
    let key = fixture();
    let mut state = State { visible: true, ..default() };
    advance(&mut state, Some(key.identity()), || None);
    let old = state.work.as_ref().unwrap().cancel.clone();
    state.visible = false;
    advance(&mut state, Some(key.identity()), || panic!("不可见时不应启动新任务"));
    assert!(old.load(Ordering::Acquire));
    assert!(state.completed.is_none());
    let missing = FileKey { path: "missing-statistics-file.glb".into(), ..key.clone() };
    state.visible = true;
    settle(&mut state, &missing);
    assert!(matches!(state.completed, Some(Err(_))));
    advance(&mut state, Some(key.identity()), || None);
    assert!(state.completed.is_none());
    settle(&mut state, &key);
    assert_eq!(model(&state).skins, 1);
    advance(&mut state, None, || panic!("关闭工程不应派发任务"));
    assert!(state.selected.is_none() && state.completed.is_none());
}
