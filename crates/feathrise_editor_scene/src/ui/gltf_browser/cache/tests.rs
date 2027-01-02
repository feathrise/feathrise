//! 通过正式文件目录和完成票验证热更、失败回退与关闭时的选择生命周期。
use crate::ui::gltf_browser::mounted::MountedRow;
use std::collections::BTreeSet;
use bevy::world_serialization::WorldAsset;
use super::*;

fn cached_asset(handle: Handle<WorldAsset>, revision: u64) -> CachedGltfAsset {
    let mut asset = CachedGltfAsset::test_file("gltf/river.glb", serde_json::json!({
        "scenes":[{"nodes":[0]}], "nodes":[{"name":"旧节点"},{"name":"未挂接"}]
    }));
    asset.handle = Some(handle);
    asset.phase = CachedGltfAssetPhase::Loading;
    asset.content_revision = revision;
    asset
}

#[test]
fn standalone_tree_reuses_the_first_loaded_catalog_without_racing_the_scene_request() {
    use feathrise_editor_animation_model::media::{AssetPreviewCatalogPhase, AssetPreviewModelSession, AssetPreviewState};
    let path = "gltf/river.glb";
    let mut state = EditorGltfBrowserState::default();
    let mut preview = AssetPreviewState { selected_path: Some(path.into()),
        model: Some(AssetPreviewModelSession::new(1, Handle::default())), ..default() };
    state.request_standalone_file(Some(path), &preview);
    assert!(state.asset_demand_changes.is_empty(), "根目录尚未就绪，不能另发 Scene0 加载");
    preview.model.as_mut().unwrap().catalog.phase = AssetPreviewCatalogPhase::Collecting;
    state.request_standalone_file(Some(path), &preview);
    assert_eq!(state.asset_demand_changes.pop_first().as_deref(), Some(path));
    preview.model.as_mut().unwrap().catalog.phase = AssetPreviewCatalogPhase::Loading;
    state.request_standalone_file(Some(path), &preview);
    assert!(state.asset_demand_changes.is_empty(), "重载期间保留原订阅");
    let model = preview.model.as_mut().unwrap();
    model.generation += 1;
    model.catalog.phase = AssetPreviewCatalogPhase::Ready;
    state.request_standalone_file(Some(path), &preview);
    assert_eq!(state.pending_asset_invalidations.pop_first().as_deref(), Some(path), "资源库由根热更触发换代");
    preview.model.as_mut().unwrap().catalog.scene_count = 1;
    state.request_standalone_file(Some(path), &preview);
    assert!(state.standalone_resource_generation.is_none());
    assert_eq!(state.asset_demand_changes.pop_first().as_deref(), Some(path), "同路径新增场景要重新订阅");
    state.request_standalone_file(Some("gltf/other.glb"), &preview);
    assert_eq!(state.asset_demand_changes, BTreeSet::from([path.to_owned()]));
    assert!(state.standalone_path.is_none());
}

#[test]
fn standalone_tree_uses_only_scene_labels_present_in_the_loaded_gltf() {
    use bevy::gltf::Gltf;
    use feathrise_editor_animation_model::{data::tests::TemporaryDirectory,
        media::{AssetPreviewCatalogPhase, AssetPreviewModelSession, AssetPreviewState}};
    use feathrise_editor_mesh_projection::test_glb;
    let temp = TemporaryDirectory::new();
    std::fs::write(temp.0.join("tiles.glb"), test_glb::glb(serde_json::json!({
        "asset":{"version":"2.0"}, "materials":[{"name":"青瓦"}]
    }))).unwrap();
    std::fs::write(temp.0.join("inn.glb"), test_glb::glb(serde_json::json!({
        "asset":{"version":"2.0"}, "scenes":[{"nodes":[0]}], "nodes":[{"name":"客栈"}]
    }))).unwrap();
    let (mut app, _asset, _mesh) = test_glb::loaded_at(Some(&temp.0));
    app.add_systems(Update, feathrise_editor_asset_preview::testing::advance_model_catalog);
    let server = app.world().resource::<AssetServer>().clone();
    let mut state = EditorGltfBrowserState::default();
    for (path, has_scene) in [("tiles.glb", false), ("inn.glb", true)] {
        let root: Handle<Gltf> = server.load(path);
        app.insert_resource(AssetPreviewState { selected_path: Some(path.into()),
            model: Some(AssetPreviewModelSession::new(1, root.clone())), ..default() });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            app.update();
            let preview = app.world().resource::<AssetPreviewState>();
            state.request_standalone_file(Some(path), preview);
            let catalog = &preview.model.as_ref().unwrap().catalog;
            if catalog.phase == AssetPreviewCatalogPhase::Ready { break; }
            assert!(catalog.phase != AssetPreviewCatalogPhase::Failed && std::time::Instant::now() < deadline,
                "{path} 预览根未就绪：{}", catalog.status);
            std::thread::yield_now();
        }
        let scene = app.world().resource::<Assets<Gltf>>().get(&root).unwrap().scenes.first().cloned();
        assert_eq!(scene.is_some(), has_scene);
        assert!(process_asset_demand_budget(&mut state, &server));
        let label = GltfAssetLabel::Scene(0).from_asset(path.to_owned());
        assert_eq!(server.get_handle::<WorldAsset>(label), scene);
        assert_eq!(state.assets[path].handle, scene);
        finish_loading(&mut state, path, &temp.0);
        if let Some(scene) = scene {
            assert_eq!(state.asset_paths_by_id.get(&scene.id()).map(String::as_str), Some(path));
            assert_eq!(state.ready_source_revision(path), Some((scene.id(), 1)));
            state.pending_asset_invalidations.insert(path.to_owned());
            assert!(state.ready_source_revision(path).is_none(), "不能以新场景身份采用待失效的旧文件");
        } else {
            assert!(state.asset_paths_by_id.is_empty() && state.ready_source_revision(path).is_none());
            let index = state.ready_index(path, None).unwrap();
            assert!((0..index.len()).any(|i| index.get(i).is_some_and(|row|
                row.kind == super::super::content::Kind::Material && row.name == "青瓦")));
            // 在需求队列释放旧库前切回同一路径。新代未就绪时禁止交互，旧目录不能沿用。
            let mut preview = app.world_mut().resource_mut::<AssetPreviewState>();
            preview.model.as_mut().unwrap().catalog.phase = AssetPreviewCatalogPhase::Loading;
            assert!(!state.request_standalone_file(Some(path), &preview));
            state.request_standalone_file(None, &preview);
            std::fs::write(temp.0.join(path), test_glb::glb(serde_json::json!({
                "asset":{"version":"2.0"}, "materials":[{"name":"改版青瓦"}]
            }))).unwrap();
            let model = preview.model.as_mut().unwrap();
            model.generation += 1;
            model.catalog.phase = AssetPreviewCatalogPhase::Ready;
            assert!(state.request_standalone_file(Some(path), &preview));
            assert!(state.ready_index(path, None).is_none());
            assert!(invalidate_cached_paths(&mut state, BTreeSet::new()));
            process_loading_budget(&mut state, None, &temp.0);
            assert!(state.file_job.is_some());
            let old_revision = state.assets[path].content_revision;
            assert!(invalidate_cached_paths(&mut state, BTreeSet::from([path.into()])));
            assert!(!file::adopt(&mut state, path, None, old_revision, Err("旧任务".into())));
            finish_loading(&mut state, path, &temp.0);
            let index = state.ready_index(path, None).unwrap();
            assert!((0..index.len()).any(|i| index.get(i).is_some_and(|row| row.name == "改版青瓦")));
            state.request_standalone_file(None, &preview);
            preview.model.as_mut().unwrap().catalog.scene_count = 1;
            state.request_standalone_file(Some(path), &preview);
            assert!(state.ready_index(path, None).is_none(), "新场景不能沿用离签前的纯材质目录");
        }
    }
}

#[test]
fn stale_or_failed_file_results_preserve_the_previous_complete_index() {
    let path = "gltf/river.glb".to_owned();
    let handle = Handle::<WorldAsset>::default();
    let mut state = EditorGltfBrowserState::default();
    state.assets.insert(path.clone(), cached_asset(handle.clone(), 2));
    state.loading_asset_count = 1;
    let original = state.assets[&path].file.clone().unwrap();
    state.placement_asset_paths.insert("角色".into(), path.clone());
    let row = |index| super::super::mounted::FileRow::at(&original, Some("角色".into()), original.index.node_row(index).unwrap(), &state);
    let selected = row(0);
    let loose = row(1);
    let replacement = CachedGltfAsset::test_file(&path, serde_json::json!({})).file.unwrap();
    assert!(!file::adopt(&mut state, &path, Some(handle.id()), 1, Ok(replacement.clone())));
    assert!(std::sync::Arc::ptr_eq(state.assets[&path].file.as_ref().unwrap(), &original));
    assert!(file::adopt(&mut state, &path, Some(handle.id()), 2, Err("坏文件".into())));
    assert_eq!(state.assets[&path].phase, CachedGltfAssetPhase::Failed);
    assert!(std::sync::Arc::ptr_eq(state.assets[&path].file.as_ref().unwrap(), &original));
    assert!(selected.current(&state), "失败时仍可从上一份完整目录检查所选行");
    state.compact_tree = true;
    assert!(!loose.current(&state));
    state.compact_tree = false;
    assert!(loose.current(&state), "显示独立节点时仍使用上次完整目录");
    state.picked_file = Some(loose);
    state.compact_tree = true;
    session::reload_file_selection(&mut state, false);
    assert!(state.picked_file.is_none(), "关闭分支后不能保留隐藏的选中行");
    invalidate_cached_paths(&mut state, BTreeSet::from([path.clone()]));
    assert!(file::adopt(&mut state, &path, Some(handle.id()), 3, Ok(replacement.clone())));
    assert!(std::sync::Arc::ptr_eq(state.assets[&path].file.as_ref().unwrap(), &replacement));
    assert!(!selected.current(&state), "成功换代后旧行号必须失效");
    release_browser_session(&mut state);
    assert!(state.assets.is_empty() && state.loading_queue.is_empty());
    assert!(!file::adopt(&mut state, &path, Some(handle.id()), 3, Ok(original)));
}

#[test]
fn scene_mesh_binding_rejects_independent_drafts_and_pending_disk_reloads() {
    use crate::authoring::source_glbs::SourceGlbEdits;
    let path = "gltf/shared.glb";
    let mut browser = EditorGltfBrowserState::default();
    let mut cached = CachedGltfAsset::test_file(path, serde_json::json!({
        "scenes":[{"nodes":[0]}], "nodes":[{"name":"树冠","mesh":1}],
        "meshes":[{"name":"其他","primitives":[{}]}, {"name":"叶片","primitives":[{}]}]
    }));
    let independent = std::sync::Arc::new(feathrise_editor_animation_model::data::tests::test_document());
    cached.draft = Some(std::sync::Arc::downgrade(&independent));
    browser.assets.insert(path.into(), cached);
    let read = |browser: &EditorGltfBrowserState|
        browser.mounted_mesh_index(&SourceGlbEdits::default(), path, 0, &["树冠".into()], "叶片");
    assert!(browser.ready_index(path, Some(&independent)).is_some());
    assert_eq!(read(&browser), None);
    browser.assets.get_mut(path).unwrap().draft = None;
    assert_eq!(read(&browser), Some(1));
    browser.pending_asset_invalidations.insert(path.into());
    assert_eq!(read(&browser), None);
}

#[test]
fn animated_unnamed_node_outline_is_bound_to_the_instance_and_live_document_only() {
    use feathrise_editor_animation_model::{
        data::tests::test_document, media::SceneAnimationTarget, resources::{AnimationEditorState, Session},
    };
    let path = "model.glb";
    let mut cached = CachedGltfAsset::test_file("assets/model.glb", serde_json::json!({
        "scenes":[{"nodes":[0]}], "nodes":[{"name":"FixtureSurface","mesh":0}],
        "meshes":[{"primitives":[{},{}]}]
    }));
    let mut session = Session::new(test_document());
    session.timeline_open = true;
    session.selected_node = Some(0);
    cached.draft = Some(std::sync::Arc::downgrade(&session.document));
    let file = cached.file.clone().unwrap();
    let mut animation = AnimationEditorState::default();
    animation.active = Some(file.path.clone());
    animation.sessions.insert(file.path.clone(), session);
    let mut browser = EditorGltfBrowserState::default();
    browser.assets.insert(path.into(), cached);
    browser.placement_asset_paths.insert("A".into(), path.into());
    let row = super::super::mounted::FileRow::at(&file, Some("A".into()), file.index.node_row(0).unwrap(), &browser);
    browser.select_file_row(&row, row.mesh_selection(false));
    let mut target = SceneAnimationTarget {
        id: 1, path: path.into(), scene: feathrise_scene_content::SceneId::parse("TEST").unwrap(),
        instance: "A".into(), asset_root: "assets".into(), root: Entity::PLACEHOLDER,
        index: 0, world: Mat4::IDENTITY, layer: 0, model_tool: false,
    };
    assert_eq!(browser.animated_node_outline(&target, &animation), Some((0, 2)));
    assert!(browser.unnamed_mesh(browser.selection.as_ref().unwrap()).is_none(), "显示不能授予编辑权");
    target.instance = "B".into();
    assert!(browser.animated_node_outline(&target, &animation).is_none());
    target.instance = "A".into();
    browser.pending_asset_invalidations.insert(path.into());
    assert!(browser.animated_node_outline(&target, &animation).is_none());
    browser.pending_asset_invalidations.clear();
    let other = std::sync::Arc::new(test_document());
    browser.assets.get_mut(path).unwrap().draft = Some(std::sync::Arc::downgrade(&other));
    assert!(browser.animated_node_outline(&target, &animation).is_none(), "同路径的另一份草稿不能接管高亮");
}

#[test]
fn mounted_source_rename_undo_keeps_its_node_but_a_disk_replacement_cannot_claim_the_old_selection() {
    let path = "gltf/river.glb";
    let file = |name, x| CachedGltfAsset::test_file(path, serde_json::json!({
        "scenes":[{"nodes":[0]}], "nodes":[{"name":name,"mesh":0,"translation":[x,0,0]}],
        "meshes":[{"name":"水面","primitives":[{}]}]
    }));
    let renamed = file("草稿节点", 2).file.unwrap();
    let mut state = EditorGltfBrowserState::default();
    state.placement_asset_paths.insert("实例一".into(), path.into());
    state.assets.insert(path.into(), file("磁盘节点", 1));
    let row = super::super::mounted::FileRow::at(&renamed, Some("实例一".into()), renamed.index.node_row(0).unwrap(), &state);
    assert!(row.reloaded(&state, false).is_none());
    let undo = row.reloaded(&state, true).unwrap();
    assert_eq!(undo.instance, row.instance);
    assert_eq!(undo.file.index.properties(undo.raw).unwrap().name, "磁盘节点");
    assert_eq!(undo.mesh_selection(false).unwrap().node_path, ["磁盘节点"]);
    state.assets.insert(path.into(), file("磁盘节点", 3));
    let updated = undo.reloaded(&state, false).unwrap();
    assert!(matches!(updated.file.index.properties(updated.raw).unwrap().local,
        Some(feathrise_editor_animation_model::request::GlbNodeTransform::Trs(pose)) if pose.translation.x == 3.0));
}

#[test]
fn selected_clip_follows_the_validated_draft_row_but_not_a_replacement() {
    use super::super::{content::decode_with_draft, mounted::{FileRow, MountedFile}};
    use crate::ui::scene_context_menu::{SceneObjectKey, SceneObjectTarget};
    use feathrise_editor_animation_model::{data::tests::test_document, request::SourceAnimationClip};
    let mut state = EditorGltfBrowserState::default();
    let path = "gltf/actor.glb";
    let id = "角色 A";
    let mut draft = test_document();
    let name = draft.clips[0].name.clone();
    let disk = CachedGltfAsset::test_file(path, serde_json::json!({"animations":[{"name":name}]}));
    let row = FileRow::at(disk.file.as_ref().unwrap(), Some(id.into()), 0, &state);
    state.select_file_row(&row, None);
    state.placement_asset_paths.insert(id.into(), path.into());
    state.clip_target = Some(SceneObjectTarget {
        scene_id: feathrise_scene_content::SceneId::parse("M1-SAMPLE").unwrap(), revision: 17,
        key: SceneObjectKey::SourceGlbAnimation { index: 0, id: id.into(), clip: SourceAnimationClip::Disk(0) },
        name, hidden: false, locked: false, copyable: false,
    });
    state.assets.insert(path.into(), disk);
    for same in [true, false] {
        if !same { draft.clips[0].name.push_str("副本"); }
        let index = decode_with_draft(b"{}", Some(&draft), &std::sync::atomic::AtomicBool::new(false)).unwrap();
        state.assets.get_mut(path).unwrap().file = Some(MountedFile::new(path.into(), index.into()));
        assert!(session::reload_file_selection(&mut state, false));
        if same {
            let target = state.selected_tree_clip().unwrap();
            assert_eq!(target.revision, 17);
            assert!(matches!(target.key, SceneObjectKey::SourceGlbAnimation { clip: SourceAnimationClip::Draft(0), .. }));
        } else {
            assert!(state.picked_file.is_none() && state.clip_target.is_none());
        }
    }
}

#[test]
fn losing_a_file_row_revokes_transforms_and_selection() {
    use super::super::{PlacementSignature, content::Kind, mounted::FileRow};
    let path = "gltf/river.glb";
    let id = "外部实例";
    let old = CachedGltfAsset::test_file(path, serde_json::json!({
        "scenes":[{"nodes":[0]}], "nodes":[{"name":"河道","mesh":0}], "meshes":[{"name":"水面","primitives":[{}]}]
    })).file.unwrap();
    let mut state = EditorGltfBrowserState::default();
    let raw = (0..old.index.len()).find(|&raw| matches!(old.index.get(raw).unwrap().kind, Kind::Mesh(_))).unwrap();
    let old_row = FileRow::at(&old, Some(id.into()), raw, &state);
    state.select_file_row(&old_row, old_row.mesh_selection(false));
    assert!(state.selection.is_some());
    state.placement_asset_paths.insert(id.into(), path.into());
    state.placement_record_indices.insert(id.into(), 0);
    state.signature.push(PlacementSignature { placement_id: id.into(), asset_path: path.into(), editor: Default::default(),
        asset_target: Default::default() });
    state.assets.insert(path.into(), CachedGltfAsset::test_file(path, serde_json::json!({})));
    assert!(session::reload_file_selection(&mut state, false));
    assert!(state.picked_file.is_none() && state.selected_placement_id.is_none() && state.selection.is_none());
    assert!(state.transform_placement_id().is_none() && state.transform_source_node().is_none());
}

#[test]
fn scene_index_reuses_latest_main_directory_after_inflight_replacement() {
    bevy::tasks::AsyncComputeTaskPool::get_or_init(Default::default);
    let root = std::path::Path::new("assets");
    let path = "maps/test/scene.glb";
    let source = CachedGltfAsset::test_file(root.join(path).to_str().unwrap(), serde_json::json!({
        "nodes":[{"name":"角色","mesh":0}], "meshes":[{"name":"身体","primitives":[{}]}],
        "scenes":[{"nodes":[0]}]
    })).file.unwrap();
    let file = super::super::mounted::MountedFile::scene(source.path.clone(), source.index.clone());
    let mut state = EditorGltfBrowserState::default();
    state.main_glb_path = Some(path.into());
    state.main_file = Some(super::super::main_file::MainFile::new(file.clone(), &Default::default()));
    let mut cached = cached_asset(Handle::default(), 1);
    cached.file = None;
    state.assets.insert(path.into(), cached);
    state.loading_asset_count = 1;
    enqueue_loading_path(&mut state, path);
    assert!(!process_loading_budget(&mut state, None, root));
    assert!(state.file_job.is_some()); // 不在交互帧为外部实例同步构建逐网格绑定。
    let replacement = CachedGltfAsset::test_file(root.join(path).to_str().unwrap(), serde_json::json!({
        "nodes":[{"name":"新角色","mesh":0}], "meshes":[{"name":"身体","primitives":[{}]}],
        "scenes":[{"nodes":[0]}]
    })).file.unwrap();
    let replacement = super::super::mounted::MountedFile::scene(replacement.path.clone(), replacement.index.clone());
    state.main_file = Some(super::super::main_file::MainFile::new(replacement.clone(), &Default::default()));
    finish_loading(&mut state, path, root);
    assert!(std::sync::Arc::ptr_eq(&replacement.index, state.file_index(path).unwrap().unwrap()));
    assert!(state.file_job.is_none());
    let adopted = state.assets[path].file.as_ref().unwrap();
    assert!(adopted.find_mesh(&["新角色".into()], "身体").is_some());
    assert!(adopted.find_mesh(&["角色".into()], "身体").is_none());
}

fn finish_loading(state: &mut EditorGltfBrowserState, path: &str, root: &std::path::Path) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while state.assets[path].phase == CachedGltfAssetPhase::Loading {
        assert!(std::time::Instant::now() < deadline, "后台目录构建超时");
        process_loading_budget(state, None, root);
        std::thread::yield_now();
    }
    assert_eq!(state.assets[path].phase, CachedGltfAssetPhase::Ready, "{:?}", state.assets[path].error);
}

#[test]
fn scene_index_external_reference_loads_scene_zero_when_main_default_scene_is_different() {
    bevy::tasks::AsyncComputeTaskPool::get_or_init(Default::default);
    bevy::tasks::IoTaskPool::get_or_init(Default::default);
    let root = std::env::temp_dir().join(format!("feathrise-scene-index-{}-{}", std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    std::fs::create_dir(&root).unwrap();
    let path = "scene.glb";
    let mut json = serde_json::to_vec(&serde_json::json!({
        "asset":{"version":"2.0"}, "scene":1, "scenes":[{"nodes":[0]},{"nodes":[1]}],
        "nodes":[{"name":"外部节点","mesh":0},{"name":"主场景节点","mesh":1}],
        "meshes":[{"name":"外部网格","primitives":[{}]},{"name":"主网格","primitives":[{}]}]
    })).unwrap();
    json.resize(json.len().next_multiple_of(4), b' ');
    let mut bytes = b"glTF".to_vec();
    bytes.extend_from_slice(&2_u32.to_le_bytes());
    bytes.extend_from_slice(&(20_u32 + json.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&(json.len() as u32).to_le_bytes());
    bytes.extend_from_slice(b"JSON");
    bytes.extend_from_slice(&json);
    std::fs::write(root.join(path), &bytes).unwrap();
    let main = super::super::mounted::MountedFile::from_scene_bytes(&root.join(path), &bytes).unwrap();
    let mut state = EditorGltfBrowserState::default();
    state.main_glb_path = Some(path.into());
    state.main_file = Some(super::super::main_file::MainFile::new(main.clone(), &Default::default()));
    let mut cached = cached_asset(Handle::default(), 1);
    cached.file = None;
    state.assets.insert(path.into(), cached);
    state.loading_asset_count = 1;
    enqueue_loading_path(&mut state, path);
    assert!(!process_loading_budget(&mut state, None, &root));
    finish_loading(&mut state, path, &root);
    let file = state.assets[path].file.as_ref().unwrap();
    assert!(!std::sync::Arc::ptr_eq(&main.index, &file.index));
    assert!(file.find_mesh(&["外部节点".into()], "外部网格").is_some());
    assert!(file.find_mesh(&["主场景节点".into()], "主网格").is_none());
    std::fs::remove_file(root.join(path)).unwrap();
    std::fs::remove_dir(root).unwrap();
}

#[test]
fn repeated_hot_reload_coalesces_to_one_physical_loading_ticket() {
    let path = "gltf/river.glb".to_owned();
    let handle = Handle::<WorldAsset>::default();
    let mut state = EditorGltfBrowserState::default();
    state.assets.insert(path.clone(), cached_asset(handle, 1));
    state.loading_asset_count = 1;

    for _ in 0..128 {
        assert!(invalidate_cached_paths(
            &mut state,
            BTreeSet::from([path.clone()]),
        )); // 模拟同一个仍在Loading的GLB连续收到内容热更。
    }

    assert_eq!(state.loading_queue.len(), 1); // 队列物理长度不随热更次数增长。
    assert_eq!(state.queued_revision_by_path[&path], 129); // 唯一票的目标修订被原地合并到最新值。
    assert_eq!(state.assets[&path].content_revision, 129);
}
