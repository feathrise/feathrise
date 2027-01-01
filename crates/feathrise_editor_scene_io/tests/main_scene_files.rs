//! 普通打开与外部编辑重载必须从同一版主 GLB 取得摆放、动画和外链。旧工程仍按目录读取 JSON。

use bevy::{
    prelude::{Quat, Vec3},
    tasks::block_on,
};
use feathrise_editor_assets::files::{read_scene_catalog, read_scene_manifest_for_reference_check};
use feathrise_editor_glb_edit::data::{AnimationDocument, GlbExternalSnapshot};
use feathrise_editor_glb_edit::data::tests::{TemporaryDirectory, write_directory_clip_fixture};
use feathrise_editor_scene_files::check_scene_external;
use feathrise_editor_scene_io::SCENE_IO;
use feathrise_editor_scene_glb::{motion::SceneMotionGlb, placement_folders};
use feathrise_editor_scene_model::{
    io::{
        NewSceneTerrainMode,
        creation_input::validated_creation_request,
        encode_density_png,
        load::{LoadedScene, SceneLoadRequest},
        save::{DraftSaveError, SaveBatch},
    },
    motion::{SceneMotionKey, SceneMotionPlayback, SceneMotionTrack},
};
use feathrise_scene_content::{
    SCENE_CATALOG_ASSET_PATH, SCENE_SCHEMA_VERSION, SceneCatalogEntry, ScenePlacementRecord,
    authoring_io::{bytes_hash, file_hash},
    authoring_transaction::PreparedWrite,
};
use feathrise_scene_glb::write_scene_placements_glb;
use serde_json::json;
use std::{
    fs,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

fn project() -> TemporaryDirectory {
    let dir = TemporaryDirectory::new();
    fs::create_dir_all(dir.0.join("scenes/旧院")).unwrap();
    // 旧目录没有 placements_glb 字段，由正式目录解码决定文件名。
    let catalog = json!({
        "schema_version": SCENE_SCHEMA_VERSION,
        "scenes": [{"id":"SCENE-old","display_name":"旧院","folder":"scenes/旧院","published":true}]
    });
    fs::write(dir.0.join(SCENE_CATALOG_ASSET_PATH), catalog.to_string()).unwrap();
    dir
}

fn entry(root: &Path, name: &str) -> SceneCatalogEntry {
    read_scene_catalog(root).unwrap().scenes.into_iter().find(|scene| scene.display_name == name).unwrap()
}

fn load(root: &Path, scene: &SceneCatalogEntry) -> Result<LoadedScene, String> {
    let manifest = read_scene_manifest_for_reference_check(root, scene)?;
    block_on((SCENE_IO.load)(SceneLoadRequest {
        root,
        folder: &scene.folder,
        manifest: &manifest,
        placement_path: scene.placements_path(),
        placement_glb: scene.placements_glb,
        boundaries: None,
        water_path: scene.water_path.as_deref(),
        surface: None,
    }))
}

fn gate(scene: &SceneCatalogEntry) -> ScenePlacementRecord {
    serde_json::from_value(json!({
        "id":"gate", "asset_path":format!("{}/gate.glb", scene.folder), "editor":{"group":"门楼"},
        "translation":[2.0, 3.0, -1.0], "yaw_degrees":30.0, "scale":[1.0, 2.0, 0.5]
    }))
    .unwrap()
}

#[test]
fn legacy_json_reloads_from_disk_without_claiming_a_main_glb() {
    let dir = project();
    let root = &dir.0;
    let scene = entry(root, "旧院");
    assert!(!scene.placements_glb);
    let manifest = json!({
        "schema_version":SCENE_SCHEMA_VERSION, "id":scene.id, "display_name":scene.display_name,
        "runtime_scene":"data_driven", "world_min":[-4.0,-4.0], "world_max":[4.0,4.0],
        "default_spawn":[0.0,0.0,0.0], "terrains":[], "asset_roots":[scene.folder]
    });
    fs::write(root.join(scene.manifest_path()), manifest.to_string()).unwrap();
    let empty = load(root, &scene).unwrap();
    assert!(empty.placements.is_none());
    assert_eq!(empty.placement_json_hash.as_deref(), Some("missing"));
    let path = root.join(scene.placements_path());
    let mut data = json!({
        "schema_version":SCENE_SCHEMA_VERSION, "scene_id":scene.id, "placements":[gate(&scene)],
        "feathrise_object_folders":["院落","门楼"], "feathrise_object_folder_parents":{"门楼":"院落"}
    });
    // 旧工程的目录与摆放来自同一份 JSON，两者都接受 UTF-8 字节序标记。
    for prefix in ["", "\u{feff}"] {
        fs::write(&path, format!("{prefix}{data}")).unwrap();
        let opened = load(root, &scene).unwrap();
        assert_eq!(opened.placements.unwrap().placements, [gate(&scene)]);
        assert_eq!(opened.folders.parent("门楼"), Some("院落"));
        assert!(!opened.motion.available());
        assert!(opened.placement_glb_hash.is_none());
        assert!(opened.source_glb_edits.placement_basis(&scene.placements_path()).is_none());
    }

    data["scene_id"] = json!("SCENE-new");
    fs::write(&path, data.to_string()).unwrap();
    assert!(load(root, &scene).err().unwrap().contains("另一场景"));
}

fn commit(
    root: &Path,
    scene: &SceneCatalogEntry,
    base: &LoadedScene,
    bytes: &[u8],
) -> Result<(), DraftSaveError> {
    let relative = scene.placements_path();
    (SCENE_IO.commit)(SaveBatch {
        root,
        writes: vec![PreparedWrite::borrowed(root.join(&relative), bytes)],
        deletions: &[],
        access: None,
        check_source: &|path| {
            feathrise_editor_scene_files::check_scene_file(
                &base.source_glb_edits, &relative, path, base.placement_glb_hash.as_deref().unwrap(),
            )
        },
    })
}

fn read_model(path: &Path) -> AnimationDocument {
    AnimationDocument::from_glb_bytes(path, fs::read(path).unwrap()).unwrap()
}

#[test]
fn standard_scene_name_loads_external_change_without_writing_indices() {
    let dir = project();
    let root = &dir.0;
    let request = validated_creation_request("新院", "", "", "", NewSceneTerrainMode::Empty).unwrap();
    (SCENE_IO.create)(root, request).unwrap();
    let scene = entry(root, "新院");
    let path = root.join(scene.placements_path());
    let original = fs::read(&path).unwrap();
    let manifest = fs::read(root.join(scene.manifest_path())).unwrap();
    let catalog = fs::read(root.join(SCENE_CATALOG_ASSET_PATH)).unwrap();
    assert_eq!(load(root, &scene).unwrap().standard_scene_name.as_deref(), Some("新院"));
    let external = feathrise_scene_glb::sync_scene_glb_names(&original, scene.id.as_str(), "外部改名")
        .unwrap().unwrap();
    fs::write(&path, &external).unwrap();
    let opened = load(root, &scene).unwrap();
    assert_eq!(opened.standard_scene_name.as_deref(), Some("外部改名"));
    assert_eq!(opened.placement_glb_hash, Some(bytes_hash(&external)));
    assert_eq!(fs::read(&path).unwrap(), external);
    assert_eq!(fs::read(root.join(scene.manifest_path())).unwrap(), manifest);
    assert_eq!(fs::read(root.join(SCENE_CATALOG_ASSET_PATH)).unwrap(), catalog);
}

/// 用正式创建和保存入口生成带真实动画二进制、私有摆放和外链图片的主文件。
fn saved_scene(root: &Path) -> SceneCatalogEntry {
    let request = validated_creation_request("新院", "", "", "", NewSceneTerrainMode::Empty).unwrap();
    let created = (SCENE_IO.create)(root, request).unwrap();
    let scene = entry(root, "新院");
    assert_eq!(created.scene_id, scene.id);
    assert!(scene.placements_glb);
    let relative = scene.placements_path();
    let path = root.join(&relative);
    let mut opened = load(root, &scene).unwrap();
    let mut object = gate(&scene);
    object.set_rotation(orientation()).unwrap();
    let model = root.join(&object.asset_path);
    write_directory_clip_fixture(&model, "门扇");
    // 目录夹具只含动作。为默认 Scene0 引用补入场景根，只留门扇的平移片段。
    let bytes = read_model(&model)
        .encode_scene_clips([], |json, _, _| {
            json["scene"] = json!(0);
            json["scenes"] = json!([{"nodes":[0]}]);
            json["animations"].as_array_mut().unwrap().remove(0);
            Ok(())
        })
        .unwrap();
    fs::write(model, bytes).unwrap();
    let placements = opened.placements.as_mut().unwrap();
    placements.placements.push(object);
    Arc::make_mut(&mut opened.folders).insert("门楼".into());
    let bytes = write_scene_placements_glb(placements, &relative, Some(&fs::read(&path).unwrap())).unwrap();
    let bytes = placement_folders::write_glb(&bytes, &opened.folders).unwrap();

    let motion = &mut opened.motion;
    motion.create("升门").unwrap();
    let clip = motion.active_clip_id().unwrap().to_owned();
    let (_, before) = motion.track_snapshot().unwrap();
    let tracks = Arc::new(vec![Arc::new(SceneMotionTrack {
        placement_id: "gate".into(),
        duration_seconds: 2.,
        playback: SceneMotionPlayback::Once,
        position: vec![
            SceneMotionKey { time: 0., value: [2., 3., -1.] },
            SceneMotionKey { time: 1., value: [2., 5., -1.] },
        ],
        rotation: vec![],
        scale: vec![],
        curves: Default::default(),
        material: Default::default(),
        supports_material: false,
        collider: None,
    })]);
    motion.replace_tracks(&clip, &before, &tracks, None).unwrap();
    let (bytes, _) = motion.encode_glb(&path, bytes, placements, true).unwrap();
    // 摆放引用由工程根解析，图片 URI 由主 GLB 所在目录解析。两种相对路径不可混用。
    fs::write(path.with_file_name("tile.png"), encode_density_png(&[64], [1, 1]).unwrap()).unwrap();
    let disk = block_on((SCENE_IO.read_main_scene_glb)(path, relative)).unwrap();
    let bytes = disk
        .external
        .open_document(bytes)
        .unwrap()
        .encode_scene_clips([], |json, _, _| {
            json["images"] = json!([{"uri":"tile.png"}]);
            Ok(())
        })
        .unwrap();
    commit(root, &scene, &opened, &bytes).unwrap();
    scene
}

fn orientation() -> Quat {
    Quat::from_rotation_y(0.6) * Quat::from_rotation_x(-0.3) * Quat::from_rotation_z(0.2)
}

#[test]
fn captured_scene_uses_original_motion_even_when_a_draft_shares_its_disk_bytes() {
    use feathrise_editor_scene_model::motion::SceneMotionDocument;

    let dir = project();
    let scene = saved_scene(&dir.0);
    let path = dir.0.join(scene.placements_path());
    // 默认场景不在首位，避免把外部模型的 Scene0 目录误当成主场景。
    let bytes = read_model(&path).encode_scene_clips([], |json, _, _| {
        let extra = json["nodes"].as_array().unwrap().len();
        json["nodes"].as_array_mut().unwrap().push(json!({"name":"仅首个场景"}));
        json["scenes"].as_array_mut().unwrap().insert(0, json!({"nodes":[extra]}));
        json["scene"] = json!(1);
        Ok(())
    }).unwrap();
    fs::write(&path, &bytes).unwrap();
    let opened = load(&dir.0, &scene).unwrap();
    assert!(opened.folders.contains("门楼"));
    assert_eq!(*opened.folders, placement_folders::read_glb(&bytes).unwrap());
    let placements = opened.placements.unwrap();
    let (external, motion) = block_on(GlbExternalSnapshot::capture_with_document(&path, Arc::new(bytes), move |source| {
        // 曲线草稿和原件可以共享磁盘字节，只有捕获时的只读原件可用作打开基线。
        let mut draft = source.document().clone();
        draft.clips.clear();
        assert!(Arc::ptr_eq(draft.disk_bytes(), source.document().disk_bytes()));
        SceneMotionDocument::from_captured_glb(source, &placements)
    })).unwrap();
    let file = motion.main_file().unwrap();
    assert_eq!(file.path(), path.as_path());
    assert_eq!(file.scene_node("gate").unwrap().scene, 1);
    assert!(file.file.index.disk_summary.is_some());
    assert_eq!(motion.clip_name(), Some("升门"));
    assert_eq!(motion.get("gate").unwrap().position[1].value, [2., 5., -1.]);
    assert_eq!(motion.get("gate"), opened.motion.get("gate"));
    fs::remove_file(path.with_file_name("tile.png")).unwrap();
    assert!(external.check_disk().is_err());
}

#[test]
fn malformed_folder_extras_block_both_main_scene_readers() {
    let dir = project();
    let scene = saved_scene(&dir.0);
    let path = dir.0.join(scene.placements_path());
    let bytes = read_model(&path).encode_scene_clips([], |json, _, _| {
        json["extras"]["feathrise_object_folders"] = json!([1]);
        Ok(())
    }).unwrap();
    let error = placement_folders::read_glb(&bytes).unwrap_err();
    assert_eq!(error, "场景文件夹名称无效");
    fs::write(&path, bytes).unwrap();
    assert_eq!(load(&dir.0, &scene).err().as_deref(), Some(error.as_str()));
    let direct = block_on((SCENE_IO.read_main_scene_glb)(path, scene.placements_path()));
    assert_eq!(direct.err(), Some(error));
}

#[test]
fn normal_open_and_targeted_reload_share_the_main_file_and_external_revision() {
    let dir = project();
    let root = &dir.0;
    let scene = saved_scene(root);
    let relative = scene.placements_path();
    let path = root.join(&relative);
    let opened = load(root, &scene).unwrap();
    let mut direct = block_on((SCENE_IO.read_main_scene_glb)(path.clone(), relative.clone())).unwrap();
    assert!(direct.publish_placements.is_none());
    block_on(direct.prepare_adoption());
    let records = &opened.placements.as_ref().unwrap().placements;
    assert_eq!(&direct.publish_placements.unwrap().placements, records);
    assert_eq!(&direct.placements.placements, records);
    assert_eq!(opened.folders, direct.folders);
    assert!(direct.motion.has_transform_track("gate"));
    assert_eq!(opened.motion.get("gate"), direct.motion.get("gate"));
    assert_eq!(direct.digest, bytes_hash(&fs::read(&path).unwrap()));
    assert_eq!(opened.placement_glb_hash.as_ref(), Some(&direct.digest));
    let edits = &opened.source_glb_edits;
    assert!(edits.placement_basis(&relative).unwrap().matches(&direct.placement_basis));
    assert!(edits.verify_scene("scenes/旧院/scene.glb", Some(&direct.digest)).is_err());
    assert!(!direct.external.is_empty());

    // 主文件逐字节不变，只有外链换代。此前两个入口的快照都要拒绝旧草稿发布。
    let tile = path.with_file_name("tile.png");
    let original_tile = fs::read(&tile).unwrap();
    fs::write(&tile, encode_density_png(&[128], [1, 1]).unwrap()).unwrap();
    assert!(direct.external.check_disk().is_err());
    assert!(check_scene_external(edits, &relative).is_err());
    let mut changed = opened.folders.as_ref().clone();
    changed.insert("新建".into());
    let candidate = placement_folders::write_glb(&direct.bytes, &changed).unwrap();
    let failure = commit(root, &scene, &opened, &candidate).unwrap_err();
    assert!(failure.to_string().contains("外部资源"));
    assert!(failure.rollback_complete());
    assert!(failure.reload_asset_paths().is_empty());
    assert_eq!(fs::read(&path).unwrap().as_slice(), direct.bytes.as_slice());
    // 同时有两种冲突时先查外链。恢复外链后仍要在替换前拦住等长改写的正文。
    let mut modified = direct.bytes.as_ref().clone();
    *modified.last_mut().unwrap() ^= 1;
    fs::write(&path, &modified).unwrap();
    let conflict = commit(root, &scene, &opened, &candidate).unwrap_err().to_string();
    assert!(conflict.find("外部资源").unwrap() < conflict.find("外部程序修改").unwrap());
    fs::write(&tile, original_tile).unwrap();
    let failure = commit(root, &scene, &opened, &candidate).unwrap_err();
    assert!(failure.rollback_complete() && failure.to_string().contains("GLB"));
    assert_eq!(fs::read(&path).unwrap(), modified);
    fs::write(&path, &*direct.bytes).unwrap();
    fs::write(&tile, encode_density_png(&[128], [1, 1]).unwrap()).unwrap();
    let fresh = load(root, &scene).unwrap();
    assert_eq!(fresh.placement_glb_hash, opened.placement_glb_hash);
    assert!(!fresh.folders.contains("新建"));
    assert_ne!(fresh.source_glb_edits.scene_content_hash(&relative), edits.scene_content_hash(&relative));
    commit(root, &scene, &fresh, &candidate).unwrap();
    assert!(load(root, &scene).unwrap().folders.contains("新建"));
    fs::remove_file(tile).unwrap();
    assert!(load(root, &scene).is_err());
    assert!(block_on((SCENE_IO.read_main_scene_glb)(path.clone(), relative.clone())).is_err());

    // 格式正确的另一张图也不能替本图建立编辑基线。
    let mut foreign = direct.placements;
    foreign.scene_id = entry(root, "旧院").id;
    fs::write(&path, write_scene_placements_glb(&foreign, &relative, None).unwrap()).unwrap();
    assert!(load(root, &scene).err().unwrap().contains("另一场景"));
}

#[test]
fn cancelled_publication_can_retry_and_reopen_without_the_source_directory() {
    use feathrise_editor_assets::glb_metadata::{split_json, write_json_prefix_bytes};
    let dir = project();
    let root = &dir.0;
    let source = saved_scene(root);
    let source_path = root.join(source.placements_path());
    let stored = fs::read(&source_path).unwrap();
    let (json, tail) = split_json(&stored).unwrap();
    // 扩展字段含超出 u64 的字面整数，改名、改归属和引用时都不能经由浮点数重编码。
    let mut doc: serde_json::Value = feathrise_scene_content::authoring_io::parse_json_bytes(json).unwrap();
    doc["asset"]["extras"]["vendor"] = json!({"number":"precise"});
    let json = doc.to_string().replace("\"precise\"", "18446744073709551615999");
    let mut original_glb = Vec::new();
    write_json_prefix_bytes(&mut original_glb, json.as_bytes(), tail.len() as u64).unwrap();
    original_glb.extend_from_slice(tail);
    fs::write(&source_path, &original_glb).unwrap();
    let catalog = root.join(SCENE_CATALOG_ASSET_PATH);
    let original = fs::read(&catalog).unwrap();
    let cancel = AtomicBool::new(false);
    let result = (SCENE_IO.copy)(root, &source.id, "副院", &cancel, &mut |phase| {
        if phase == "正在登记场景副本…" {
            cancel.store(true, Ordering::Release);
        }
    });
    assert!(result.unwrap_err().contains("取消"));
    assert_eq!(fs::read(&catalog).unwrap(), original);
    assert_eq!(fs::read(root.join(source.placements_path())).unwrap(), original_glb);
    assert!(!root.join("scenes/副院").exists());
    cancel.store(false, Ordering::Release);
    let copy = (SCENE_IO.copy)(root, &source.id, "副院", &cancel, &mut |_| {}).unwrap();
    let target = entry(root, "副院");
    assert_eq!(target.id, copy.scene_id);
    assert_ne!(target.id, source.id);
    let copied = fs::read(root.join(target.placements_path())).unwrap();
    let (json, copied_tail) = split_json(&copied).unwrap();
    assert!(std::str::from_utf8(json).unwrap().contains("18446744073709551615999"));
    assert_eq!(copied_tail, tail);
    // 读副本前移开原目录。旧 ID、旧私有路径或旧图像快照均不能帮助副本通过。
    fs::rename(root.join(source.folder), root.join("移开的来源")).unwrap();
    let reopened = load(root, &target).unwrap();
    assert_eq!(
        reopened.placement_glb_hash.unwrap(),
        file_hash(&root.join(target.placements_path())).unwrap()
    );
    let data = reopened.placements.unwrap();
    assert_eq!(data.scene_id, target.id);
    let [record] = data.placements.as_slice() else { panic!("副本必须保留唯一摆放") };
    let expected = gate(&target);
    assert_eq!(record.id, expected.id);
    assert_eq!(record.asset_path, expected.asset_path);
    let model = read_model(&root.join(&record.asset_path));
    assert_eq!(model.source_structure().json()["scenes"][0]["nodes"], json!([0]));
    assert_eq!(model.clips[0].name, "门扇");
    assert_eq!(record.translation, expected.translation);
    assert!(Vec3::from_array(record.scale).abs_diff_eq(Vec3::from_array(expected.scale), 1e-5));
    assert!(record.rotation().dot(orientation()).abs() > 1. - 1e-5);
    assert!(reopened.folders.contains(&record.editor.group));
    assert_eq!(reopened.motion.clip_name(), Some("升门"));
    assert_eq!(reopened.motion.get(&record.id).unwrap().position[1].value, [2., 5., -1.]);
}

#[test]
fn standalone_save_rechecks_manifest_ownership_at_the_actual_replace() {
    use bevy::prelude::Mat4;
    use feathrise_editor_scene_files::SourceGlbSave;
    use feathrise_editor_scene_model::{
        source_glbs::{CheckedSourceFile, SourceGlbTarget},
        tree::mounted::MountedFile,
    };
    use feathrise_editor_scene_files::freeze_source_with_original;
    use feathrise_editor_scene_model::source_glbs::SourceGlbEdits;
    use feathrise_scene_content::SCENE_MANIFEST_FILE_NAME;
    use feathrise_scene_save::authoring_transaction::commit_prepared_writes_checked;

    let dir = TemporaryDirectory::new();
    let root = &dir.0;
    let relative = "scene.glb";
    let path = root.join(relative);
    write_directory_clip_fixture(&path, "门扇");
    let original = fs::read(&path).unwrap();
    let target = SourceGlbTarget { path: relative.into(), node: None, world: Mat4::IDENTITY };
    let stage = |mut edits: SourceGlbEdits| {
        let loaded = block_on(freeze_source_with_original(root, &edits, relative)).unwrap();
        // 给目录动作夹具补齐 Scene0，生成真实可解析、与原件不同的写入内容。
        let bytes = loaded
            .document()
            .unwrap()
            .encode_scene_clips([], |json, _, _| {
                json["scene"] = json!(0);
                json["scenes"] = json!([{"nodes":[0]}]);
                json["animations"].as_array_mut().unwrap().remove(0);
                Ok(())
            })
            .unwrap();
        let document = loaded.external().open_document(bytes.clone()).unwrap();
        let checked = CheckedSourceFile {
            preview_requires_rewrite: document.requires_self_contained_preview(),
            document,
            file: MountedFile::from_bytes(&path, &bytes).unwrap(),
            file_hash: bytes_hash(&bytes),
            bytes: Arc::new(bytes),
            cleanup: None,
            material_changes: Arc::default(),
        };
        edits.record_file(relative.into(), loaded, checked, Arc::default(), &target, false);
        edits
    };
    let standalone = stage(SourceGlbEdits::default());
    let mut batch = SourceGlbSave::prepare(root, &standalone).unwrap();
    assert_eq!(batch.writes.len(), 1);
    batch.check_source(&path).unwrap();

    // 批次已冻结，只有旁边的清单出现，路径、文件内容、外链均未改变。
    fs::write(root.join(SCENE_MANIFEST_FILE_NAME), b"{}").unwrap();
    assert!(SourceGlbSave::prepare(root, &standalone).is_err());
    let previous = root.join("previous.json");
    fs::write(&previous, b"original").unwrap();
    batch.writes.insert(0, PreparedWrite::borrowed(previous.clone(), b"prepared"));
    let mut verified = false;
    let failure = commit_prepared_writes_checked(std::mem::take(&mut batch.writes), |_, output| {
        if output == previous { return batch.check_source(output); }
        assert_eq!(output, path.as_path());
        assert_eq!(fs::read(&previous).unwrap(), b"prepared");
        let result = batch.check_source(output);
        verified = result.is_err();
        result
    })
    .unwrap_err();
    assert!(verified && failure.rollback_complete());
    assert_eq!(failure.rollback_targets(), std::slice::from_ref(&previous));
    assert_eq!(fs::read(&previous).unwrap(), b"original");
    assert_eq!(fs::read(&path).unwrap(), original);

    // 主草稿可以复核同一文件，最终写入权留给场景合并事务。
    let hash = bytes_hash(&original);
    let external = block_on(GlbExternalSnapshot::capture_async(&path, Arc::new(original))).unwrap();
    let scene = stage(SourceGlbEdits::for_scene(relative.into(), hash, external));
    let managed = SourceGlbSave::prepare(root, &scene).unwrap();
    assert_eq!(managed.paths, [relative]);
    assert!(managed.writes.is_empty());
    managed.check_source(&path).unwrap();
    write_directory_clip_fixture(&path, "外改");
    assert!(managed.check_source(&path).is_err());
}
