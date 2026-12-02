//! 通过正式文件目录和完成票验证热更、失败回退与关闭时的选择生命周期。
use std::collections::BTreeSet;
use bevy::world_serialization::WorldAsset;
use super::*;

fn cached_asset(handle: Handle<WorldAsset>, revision: u64) -> CachedGltfAsset {
    let mut asset = CachedGltfAsset::test_file("gltf/river.glb", serde_json::json!({"nodes":[{"name":"旧节点"}]}));
    asset.handle = handle;
    asset.phase = CachedGltfAssetPhase::Loading;
    asset.content_revision = revision;
    asset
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
    let selected = super::super::mounted::FileRow::at(&original, Some("角色".into()), 0, &state);
    let replacement = CachedGltfAsset::test_file(&path, serde_json::json!({})).file.unwrap();
    assert!(!file::adopt(&mut state, &path, handle.id(), 1, Ok(replacement.clone())));
    assert!(std::sync::Arc::ptr_eq(state.assets[&path].file.as_ref().unwrap(), &original));
    assert!(file::adopt(&mut state, &path, handle.id(), 2, Err("坏文件".into())));
    assert_eq!(state.assets[&path].phase, CachedGltfAssetPhase::Failed);
    assert!(std::sync::Arc::ptr_eq(state.assets[&path].file.as_ref().unwrap(), &original));
    assert!(selected.current(&state), "失败时仍可从上一份完整目录检查所选行");
    invalidate_cached_paths(&mut state, BTreeSet::from([path.clone()]));
    assert!(file::adopt(&mut state, &path, handle.id(), 3, Ok(replacement.clone())));
    assert!(std::sync::Arc::ptr_eq(state.assets[&path].file.as_ref().unwrap(), &replacement));
    assert!(!selected.current(&state), "成功换代后旧行号必须失效");
    release_browser_session(&mut state);
    assert!(state.assets.is_empty() && state.loading_queue.is_empty());
    assert!(!file::adopt(&mut state, &path, handle.id(), 3, Ok(original)));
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
fn losing_a_file_row_revokes_transforms_and_keeps_only_existing_water_bindings() {
    use super::super::{PlacementSignature, PlacementWaterBindingSignature, content::Kind, mounted::FileRow};
    let path = "gltf/river.glb";
    let id = "外部实例";
    let old = CachedGltfAsset::test_file(path, serde_json::json!({
        "scenes":[{"nodes":[0]}], "nodes":[{"name":"河道","mesh":0}], "meshes":[{"name":"水面","primitives":[{}]}]
    })).file.unwrap();
    for water in [false, true] {
        let mut state = EditorGltfBrowserState::default();
        let raw = (0..old.index.len()).find(|&raw| matches!(old.index.get(raw).unwrap().kind, Kind::Mesh(_))).unwrap();
        let old_row = FileRow::at(&old, Some(id.into()), raw, &state);
        state.select_file_row(&old_row, old_row.mesh_selection(false));
        let mesh = state.selection.as_ref().unwrap();
        let binding = PlacementWaterBindingSignature { node_path: mesh.node_path.clone(), mesh_name: mesh.mesh_name.clone(),
            mesh_index: mesh.mesh_index.unwrap(), kind: feathrise_scene_content::ScenePlacementWaterKind::Sloped };
        state.placement_asset_paths.insert(id.into(), path.into());
        state.placement_record_indices.insert(id.into(), 0);
        state.signature.push(PlacementSignature { placement_id: id.into(), asset_path: path.into(), editor: Default::default(),
            asset_target: Default::default(), water_bindings: if water { vec![binding] } else { Vec::new() } });
        state.assets.insert(path.into(), CachedGltfAsset::test_file(path, serde_json::json!({})));
        assert!(session::reload_file_selection(&mut state, false));
        assert!(state.picked_file.is_none() && state.selected_placement_id.is_none());
        assert_eq!(state.selection.as_ref().map(|mesh| mesh.orphaned_water_binding), water.then_some(true));
        assert!(state.transform_placement_id().is_none() && state.transform_source_node().is_none());
    }
}

#[test]
fn opening_the_current_main_glb_reuses_its_loaded_directory() {
    let root = std::path::Path::new("assets");
    let path = "maps/test/scene.glb";
    let file = CachedGltfAsset::test_file(root.join(path).to_str().unwrap(),
        serde_json::json!({"nodes":[{"name":"角色"}],"scenes":[{"nodes":[0]}]})).file.unwrap();
    let mut state = EditorGltfBrowserState::default();
    state.main_glb_path = Some(path.into());
    state.main_file = Some(super::super::main_file::MainFile::new(file.clone(), 0, &Default::default()));
    let mut cached = cached_asset(Handle::default(), 1);
    cached.file = None;
    state.assets.insert(path.into(), cached);
    state.loading_asset_count = 1;
    enqueue_loading_path(&mut state, path);
    assert!(process_loading_budget(&mut state, None, root));
    assert!(std::sync::Arc::ptr_eq(&file.index, state.file_index(path).unwrap().unwrap()));
    assert!(state.file_job.is_none());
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
