//! 独占资产根内通过同一个后台事务读写实际场景、预设和文件；另行解析保存结果。

use super::*;
use crate::file_operations::tests::{Fixture, execute as run};
use serde_json::json;

#[path = "structured_targets.rs"]
mod structured_targets;
#[path = "uri_tests.rs"]
mod uri_tests;

fn make_scene(asset_path: &str, scene_id: &str) -> Vec<u8> {
    let node = json!({"name":"实例", "extras":{"feathrise_id":"i",
        "feathrise_placement": json!({"asset_path":asset_path,"editor":{"label":asset_path}}).to_string()}});
    let mut text = serde_json::to_vec(&json!({"asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0,1]}],"materials":[{}],
        "nodes":[{"name":"Feathrise","extras":{"feathrise_scene_id":scene_id,"feathrise_scene_version":2}},node]})).unwrap();
    text.resize(text.len().next_multiple_of(4), b' ');
    let total = 20 + text.len() + 12;
    let mut bytes = b"glTF".to_vec();
    for n in [2, total as u32, text.len() as u32] { bytes.extend_from_slice(&n.to_le_bytes()); }
    bytes.extend_from_slice(b"JSON"); bytes.extend(text);
    bytes.extend_from_slice(&4u32.to_le_bytes()); bytes.extend_from_slice(b"TESTsame");
    bytes
}

fn request(f: &Fixture, op: FileOperation) -> FileOperationRequest {
    let mut r = f.request(op);
    r.references = Some(ReferenceUpdate::Inspect(f.path("assets")));
    r
}

fn missing_fixture(f: &Fixture) -> FileOperationRequest {
    prepare(f);
    fs::remove_file(f.path("assets/models/门.glb")).unwrap();
    let target = f.path("assets/out/新门.glb");
    fs::write(&target, make_scene("models/其他.glb", "new-model")).unwrap();
    request(f, FileOperation::Relink { missing: "models/门.glb".into(), target, stamp: FileEntryStamp::Untracked })
}

#[test]
fn relink_missing_updates_all_documents_and_preserves_distinct_fragments_and_unrelated_strings() {
    let f = Fixture::new();
    let mut r = missing_fixture(&f);
    fs::write(f.path("assets/out/新门.glb"), structured_targets::mirrored_model(-1., 1., 0, true)).unwrap();
    let preset = f.path("assets/config/显式字段.json");
    fs::write(&preset, r#"{"model_paths":["models/门.glb#Scene0","models/门.glb#Node0","models/门.glb#Material0/std","models/门.glb#DefaultMaterial/std","models/门.glb#Material0 (inverted)/std"],"model_path":"models/门.glb/后代","label":"models/门.glb"}"#).unwrap();
    let plan = inspect(&r);
    assert_eq!(plan.documents.len(), 4);
    assert_eq!(plan.documents.iter().map(|d| d.matches).sum::<usize>(), 8);
    let target_bytes = fs::read(f.path("assets/out/新门.glb")).unwrap();
    r.references = Some(ReferenceUpdate::Confirm(plan));
    let (receipt, result) = run(r, false);
    result.unwrap();
    assert!(receipt.completed.is_empty());
    assert_eq!(receipt.repaired_documents, 4);
    assert!(!f.path("assets/models/门.glb").exists());
    assert_eq!(fs::read(f.path("assets/out/新门.glb")).unwrap(), target_bytes);
    assert_eq!(fs::read_to_string(preset).unwrap(), r#"{"model_paths":["out/新门.glb#Scene0","out/新门.glb#Node0","out/新门.glb#Material0/std","out/新门.glb#DefaultMaterial/std","out/新门.glb#Material0 (inverted)/std"],"model_path":"models/门.glb/后代","label":"models/门.glb"}"#);
}

#[test]
fn relink_missing_rejects_restored_source_changed_target_stale_document_and_unavailable_glb_fragment() {
    let f = Fixture::new();
    let mut r = missing_fixture(&f);
    let target = f.path("assets/out/新门.glb");
    let missing = f.path("assets/models/门.glb");
    let linked = f.path("assets/scenes/a/scene.glb");
    let baseline = fs::read(&linked).unwrap();
    let bytes = fs::read(&target).unwrap();
    let plan = inspect(&r);
    r.references = Some(ReferenceUpdate::Confirm(plan.clone()));
    fs::write(&missing, b"external").unwrap();
    assert!(run(r.clone(), false).1.is_err());
    fs::remove_file(missing).unwrap();
    fs::write(&target, make_scene("changed.glb", "other")).unwrap();
    assert!(run(r.clone(), false).1.is_err());
    fs::write(&target, &bytes).unwrap();
    fs::write(f.path("assets/config/new.preset.json"), r#"{"model_path":"models/门.glb"}"#).unwrap();
    assert!(run(r.clone(), false).1.is_err());
    fs::write(f.path("assets/config/new.preset.json"), r#"{"model_path":"models/门.glb#Scene4"}"#).unwrap();
    r.references = Some(ReferenceUpdate::Inspect(f.path("assets")));
    assert!(run(r.clone(), false).1.unwrap_err().contains("Scene4"));
    assert_eq!(fs::read(linked).unwrap(), baseline);
    let outside = f.path("outside.glb");
    fs::write(&outside, &bytes).unwrap();
    r.operation = FileOperation::Relink { missing: "models/门.glb".into(), target: outside, stamp: FileEntryStamp::Untracked };
    assert!(run(r, false).1.is_err());
}

fn inspect(r: &FileOperationRequest) -> Arc<ReferencePreview> {
    let (receipt, result) = run(r.clone(), false);
    result.unwrap();
    assert!(receipt.completed.is_empty());
    receipt.reference_preview.as_ref().expect("操作没有产生引用预览").clone()
}

fn prepare(f: &Fixture) {
    for dir in ["assets/models", "assets/scenes/a", "assets/scenes/b", "assets/config", "assets/out"] {
        fs::create_dir_all(f.path(dir)).unwrap();
    }
    fs::write(f.path("assets/models/门.glb"), b"model").unwrap();
    fs::write(f.path("assets/scenes/a/scene.glb"), make_scene("models/门.glb", "SCENE-a")).unwrap();
    fs::write(f.path("assets/scenes/b/placements.scene_placements.json"), r#"{"placements":[{"asset_path":"models/门.glb"}]}"#).unwrap();
    fs::write(f.path("assets/config/example.building_presets.json"), "\u{feff}{ \"asset_path\" : \"models/门.glb#Scene0\", \"label\": \"models/门.glb\" }\r\n").unwrap();
}

#[test]
fn reference_move_previews_and_repairs_two_scenes_and_a_preset_without_touching_other_bytes() {
    let f = Fixture::new();
    prepare(&f);
    let mut r = request(&f, FileOperation::Rename { source: f.path("assets/models/门.glb"), stamp: FileEntryStamp::Untracked, name: "门#1#楼.glb".into() });
    let p = inspect(&r);
    assert_eq!(p.documents.len(), 3);
    assert!(f.path("assets/models/门.glb").exists());
    r.references = Some(ReferenceUpdate::Confirm(p));
    let (receipt, result) = run(r, false);
    result.unwrap();
    assert_eq!(receipt.repaired_documents, 3);
    let glb = fs::read(f.path("assets/scenes/a/scene.glb")).unwrap();
    assert!(glb.ends_with(b"TESTsame"));
    let (raw, ..) = feathrise_editor_assets::glb_metadata::json_prefix(&f.path("assets/scenes/a/scene.glb"), u64::MAX, None).unwrap();
    let outer: serde_json::Value = serde_json::from_slice(&raw).unwrap();
    let fields: serde_json::Value = serde_json::from_str(outer["nodes"][1]["extras"]["feathrise_placement"].as_str().unwrap()).unwrap();
    assert_eq!(fields["asset_path"], "models/门#1#楼.glb");
    assert_eq!(fields["editor"]["label"], "models/门.glb");
    assert_eq!(fs::read_to_string(f.path("assets/scenes/b/placements.scene_placements.json")).unwrap(), r#"{"placements":[{"asset_path":"models/门#1#楼.glb"}]}"#);
    assert_eq!(fs::read_to_string(f.path("assets/config/example.building_presets.json")).unwrap(),
        "\u{feff}{ \"asset_path\" : \"models/门#1#楼.glb#Scene0\", \"label\": \"models/门.glb\" }\r\n");
    assert_eq!(fs::read(f.path("assets/models/门#1#楼.glb")).unwrap(), b"model");
}

#[cfg(windows)]
#[test]
fn reference_move_verifies_case_alias_before_preserving_suffix_and_fragment() {
    let f = Fixture::new();
    prepare(&f);
    let preset = f.path("assets/config/alias.preset.json");
    let original = r#"{"model_path":"MODELS/门.glb#Scene0","label":"MODELS/门.glb#Scene0"}"#;
    fs::write(&preset, original).unwrap();
    let source = f.path("assets/models");
    let alias = f.path("assets/MODELS");
    assert_ne!(source, alias);
    assert_eq!(source.canonicalize().unwrap(), alias.canonicalize().unwrap());
    let mut r = request(&f, FileOperation::Rename { source, stamp: FileEntryStamp::Untracked, name: "迁移".into() });
    let plan = inspect(&r);
    let doc = plan.documents.iter().find(|doc| doc.path.ends_with("alias.preset.json")).unwrap();
    assert!(doc.sources.values().any(Option::is_some));
    r.references = Some(ReferenceUpdate::Confirm(plan));
    let (receipt, result) = run(r, false);
    result.unwrap();
    assert_eq!(receipt.repaired_documents, 4);
    assert_eq!(fs::read_to_string(preset).unwrap(),
        r#"{"model_path":"迁移/门.glb#Scene0","label":"MODELS/门.glb#Scene0"}"#);
}

#[cfg(windows)]
#[test]
fn reference_move_distinguishes_separate_files_with_the_same_folded_key() {
    let f = Fixture::new();
    prepare(&f);
    let source = f.path("assets/models/K.glb");
    let separate = f.path("assets/models/K.glb");
    fs::write(&source, b"source").unwrap();
    use std::io::Write;
    match fs::OpenOptions::new().create_new(true).write(true).open(&separate) {
        Ok(mut file) => file.write_all(b"independent").unwrap(),
        // 某些卷会把 Kelvin 符号也视为同名，无法用这对文件验证折叠键冲突。
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => return,
        Err(error) => panic!("{error}"),
    }
    assert_eq!(path_key(&source), path_key(&separate));
    assert_ne!(source.canonicalize().unwrap(), separate.canonicalize().unwrap());
    let preset = f.path("assets/config/identity.preset.json");
    fs::write(&preset, r#"{"model_paths":["models/k.glb","models/K.glb"]}"#).unwrap();
    let mut r = request(&f, FileOperation::Rename { source, stamp: FileEntryStamp::Untracked, name: "Moved.glb".into() });
    let plan = inspect(&r);
    assert_eq!(plan.documents.len(), 1);
    assert_eq!(plan.documents[0].matches, 1);
    r.references = Some(ReferenceUpdate::Confirm(plan));
    run(r, false).1.unwrap();
    assert_eq!(fs::read_to_string(preset).unwrap(), r#"{"model_paths":["models/Moved.glb","models/K.glb"]}"#);
    assert_eq!(fs::read(separate).unwrap(), b"independent");
}

#[test]
fn reference_move_directory_uses_actual_conflict_name_and_preserves_external_changes() {
    let f = Fixture::new();
    prepare(&f);
    fs::create_dir(f.path("assets/out/models")).unwrap();
    let mut r = request(&f, FileOperation::Move { sources: vec![f.path("assets/models")].into(), destination: f.path("assets/out"), conflict: ConflictPolicy::KeepBoth });
    let p = inspect(&r);
    let old = f.path("assets/config/example.building_presets.json");
    let changed = "{\"asset_path\":\"models/门.glb\",\"label\":\"作者外部修改\"}";
    fs::write(&old, changed).unwrap();
    r.references = Some(ReferenceUpdate::Confirm(p));
    let (receipt, result) = run(r.clone(), false);
    assert!(result.is_err());
    assert!(receipt.failed.is_none());
    assert_eq!(receipt.unprocessed, [f.path("assets/models")]);
    assert_eq!(fs::read_to_string(&old).unwrap(), changed);
    assert!(f.path("assets/models/门.glb").exists());
    r.references = Some(ReferenceUpdate::Inspect(f.path("assets")));
    r.references = Some(ReferenceUpdate::Confirm(inspect(&r)));
    run(r, false).1.unwrap();
    assert!(f.path("assets/out/models (2)/门.glb").exists());
    assert!(fs::read_to_string(old).unwrap().contains("out/models (2)/门.glb"));
}

#[test]
fn reference_move_keeps_legacy_scene_catalog_folder_resolvable() {
    use feathrise_scene_content::{SCENE_CATALOG_ASSET_PATH, SceneCatalogAsset};
    use feathrise_scene_glb::read_scene_placements;

    let f = Fixture::new();
    let root = f.path("assets");
    let source = root.join("scenes/场景.版本#1/旧渡");
    let destination = root.join("场景.版本#归档");
    fs::create_dir_all(&source).unwrap();
    fs::create_dir_all(destination.join("旧渡")).unwrap();
    let catalog = root.join(SCENE_CATALOG_ASSET_PATH);
    let original = r#"{
  "schema_version": 2,
  "scenes": [{"id":"SCENE-legacy","display_name":"旧渡","folder":"scenes/场景.版本#1/旧渡///",
              "published":true,"metadata":{"folder":"scenes/场景.版本#1/旧渡///"}}]
}"#;
    fs::write(&catalog, original).unwrap();
    let read_entry = || {
        let catalog: SceneCatalogAsset = serde_json::from_slice(&fs::read(&catalog).unwrap()).unwrap();
        catalog.scenes.into_iter().next().unwrap()
    };
    let placements = br#"{"schema_version":2,"scene_id":"SCENE-legacy","placements":[]}"#;
    fs::write(root.join(read_entry().placements_path()), placements).unwrap();
    let mut r = request(&f, FileOperation::Move {
        sources: vec![source.clone()].into(), destination, conflict: ConflictPolicy::KeepBoth,
    });
    let (inspected, result) = run(r.clone(), false);
    result.unwrap();
    let plan = inspected.reference_preview.as_ref()
        .expect("旧场景目录应先预览引用，搬动必须等待确认").clone();
    assert!(inspected.completed.is_empty() && source.is_dir());
    assert_eq!(fs::read_to_string(&catalog).unwrap(), original);
    assert_eq!(plan.documents.len(), 1);
    assert!(plan.documents[0].path.ends_with(SCENE_CATALOG_ASSET_PATH));
    assert_eq!(plan.documents[0].matches, 1);

    r.references = Some(ReferenceUpdate::Confirm(plan));
    let (receipt, result) = run(r, false);
    result.unwrap();
    assert_eq!(receipt.repaired_documents, 1);
    assert!(!source.exists());
    let entry = read_entry();
    assert_eq!(entry.folder, "场景.版本#归档/旧渡 (2)///");
    assert_eq!(fs::read_to_string(catalog).unwrap(), original.replacen(
        r#""folder":"scenes/场景.版本#1/旧渡///""#, r#""folder":"场景.版本#归档/旧渡 (2)///""#, 1,
    ));
    let placements_path = entry.placements_path();
    let relocated = fs::read(root.join(&placements_path)).unwrap();
    assert_eq!(relocated, placements);
    assert_eq!(read_scene_placements(&relocated, &placements_path).unwrap().scene_id, entry.id);
}

#[test]
fn reference_move_reports_replaced_file_as_failed_without_moving_the_batch() {
    let f = Fixture::new();
    let directory = f.path("assets/models");
    let destination = f.path("assets/out");
    fs::create_dir_all(&directory).unwrap();
    fs::create_dir_all(&destination).unwrap();
    let snapshot = Arc::new(FileDirectory::with_stamps(&directory, ["a.txt", "b.txt"].map(|name| {
        let path = directory.join(name);
        fs::write(&path, b"original bytes").unwrap();
        let metadata = fs::metadata(&path).unwrap();
        (FileEntry { path, name: name.into(), directory: false, bytes: metadata.len() },
            FileEntryStamp::from_metadata(Some(&metadata)))
    })));
    let mut sources = FileSources::default();
    sources.select(&snapshot, 0..snapshot.len(), false);

    let replaced = directory.join("b.txt");
    let original = f.path("original-b.txt");
    // 保留原对象，确保替换能按文件身份或长度识别，不依赖操作系统的时间戳精度。
    fs::rename(&replaced, &original).unwrap();
    fs::write(&replaced, b"replacement").unwrap();
    let (receipt, result) = run(request(&f, FileOperation::Move {
        sources, destination: destination.clone(), conflict: ConflictPolicy::Fail,
    }), false);

    assert!(result.unwrap_err().contains("文件已变化"));
    assert_eq!(receipt.failed.as_deref(), Some(replaced.as_path()));
    assert_eq!(receipt.unprocessed, [directory.join("a.txt")]);
    assert!(receipt.completed.is_empty());
    assert_eq!(fs::read(directory.join("a.txt")).unwrap(), b"original bytes");
    assert_eq!(fs::read(replaced).unwrap(), b"replacement");
    assert_eq!(fs::read(original).unwrap(), b"original bytes");
    assert_eq!(fs::read_dir(destination).unwrap().count(), 0);
}

#[test]
fn reference_rename_reports_the_source_replaced_after_opening_rename() {
    let f = Fixture::new();
    prepare(&f);
    let source = f.path("assets/models/门.glb");
    let target = f.path("assets/models/新名称.glb");
    let metadata = fs::metadata(&source).unwrap();
    let stamp = FileEntryStamp::from_metadata(Some(&metadata));
    let request = request(&f, FileOperation::Rename { source: source.clone(), stamp, name: "新名称.glb".into() });

    // 改名弹窗持有原磁盘身份。重写长度，避免依赖时间戳分辨率。
    let replacement = vec![b'x'; usize::try_from(metadata.len()).unwrap() + 1];
    fs::write(&source, &replacement).unwrap();
    let (receipt, result) = run(request, false);

    assert!(result.unwrap_err().contains("文件已变化"));
    assert_eq!(receipt.failed.as_deref(), Some(source.as_path()));
    assert!(receipt.unprocessed.is_empty());
    assert_eq!(fs::read(source).unwrap(), replacement);
    assert!(!target.exists());
}

#[test]
fn rename_without_a_legacy_label_cannot_change_the_model_file_format() {
    let f = Fixture::new();
    prepare(&f);
    let source = f.path("assets/models/无标签.glb");
    let record = f.path("assets/scenes/a/scene.scene_placements.json");
    let before = r#"{"placements":[{"asset_path":"models/无标签.glb"}]}"#;
    fs::write(&source, make_scene("", "plain")).unwrap();
    fs::write(&record, before).unwrap();
    for name in ["新门", "门#1.png", "门.gltf"] {
        let mut rename = request(&f, FileOperation::Rename { source: source.clone(), stamp: FileEntryStamp::Untracked, name: name.into() });
        let plan = inspect(&rename);
        assert!(plan.unrepresentable, "{name}");
        rename.references = Some(ReferenceUpdate::Confirm(plan));
        assert!(run(rename, false).1.is_err());
        assert!(source.exists());
        assert_eq!(fs::read_to_string(&record).unwrap(), before);
    }
    let rename = request(&f, FileOperation::Rename { source, stamp: FileEntryStamp::Untracked, name: "门#1.GLB".into() });
    assert!(!inspect(&rename).unrepresentable);
}

#[test]
fn reference_move_rejects_replaced_source_and_requires_a_separate_files_only_choice_for_unrepresentable_paths() {
    let f = Fixture::new();
    prepare(&f);
    let source = f.path("assets/models/门.glb");
    // 无扩展名时，物理井号和原有 #Scene0 都可能失去原义，不能静默生成新引用。
    for name in ["门#1", "新门"] {
        let rename = request(&f, FileOperation::Rename { source: source.clone(), stamp: FileEntryStamp::Untracked, name: name.into() });
        assert!(inspect(&rename).unrepresentable, "{name}");
    }
    let mut r = request(&f, FileOperation::Rename { source: source.clone(), stamp: FileEntryStamp::Untracked, name: "门.glb#Scene0".into() });
    let plan = inspect(&r);
    assert!(plan.unrepresentable);
    r.references = Some(ReferenceUpdate::Confirm(plan.clone()));
    assert!(run(r.clone(), false).1.is_err());
    fs::write(&source, b"replacement model").unwrap();
    r.references = Some(ReferenceUpdate::FilesOnly(plan));
    assert!(run(r.clone(), false).1.is_err());
    r.references = Some(ReferenceUpdate::Inspect(f.path("assets")));
    r.references = Some(ReferenceUpdate::FilesOnly(inspect(&r)));
    let (receipt, result) = run(r, false);
    result.unwrap();
    assert_eq!(receipt.repaired_documents, 0);
    assert!(f.path("assets/models/门.glb#Scene0").is_file());
    assert!(fs::read_to_string(f.path("assets/scenes/b/placements.scene_placements.json")).unwrap().contains("models/门.glb"));
}

#[test]
fn reference_rename_and_move_keep_animation_controller_bindings() {
    use feathrise_scene_content::ScenePlacementsAsset;
    use feathrise_scene_glb::{read_scene_placements, write_scene_placements_glb};

    let f = Fixture::new();
    let root = f.path("assets");
    let scene_path = "scenes/a/scene.glb";
    let legacy_path = "scenes/b/placements.scene_placements.json";
    let controller = "scenes/a/旧角色.animation_controller.json";
    let renamed = "scenes/a/新#角色.animation_controller.json";
    let rig = "scenes/a/动作#一.glb";
    let moved_rig = "models/动作#一.glb";
    let public_rig = "models/公共动作.glb";
    for dir in ["scenes/a", "scenes/b", "models"] {
        fs::create_dir_all(root.join(dir)).unwrap();
    }
    let mut controller_doc = json!({"schema_version":1,"preview_model":rig,"upper_body_root":rig,
        "parameters":[],"layers":[{"kind":"base","initial":"turn","transitions":[],"states":[
            {"id":"turn","name":"转身","clip":{"path":rig,"name":"转身"},"looping":true,"position":[0,0],"mask":"full_body"},
            {"id":"idle","name":"待机","clip":{"path":public_rig,"name":"待机"},"looping":true,"position":[0,0],"mask":"full_body"}
        ]}]});
    let controller_bytes = serde_json::to_vec_pretty(&controller_doc).unwrap();
    fs::write(root.join(controller), &controller_bytes).unwrap();
    // 文件整理只迁移资产字节，动作模型沿用可解析的标准夹具。
    let rig_bytes = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"),
        "/../feathrise_editor_animation/tests/fixtures/animation_preview/skinned_animated_rig.glb"));
    fs::write(root.join(rig), rig_bytes).unwrap();
    fs::write(root.join(public_rig), rig_bytes).unwrap();
    let mut placements: ScenePlacementsAsset = serde_json::from_value(json!({
        "schema_version":2, "scene_id":"SCENE-a", "placements":[{
            "id":"character","asset_path":public_rig,"asset_target":{"kind":"scene0","animation_controller":controller},
            "translation":[0,0,0],"yaw_degrees":0,"scale":[1,1,1]
        }]
    })).unwrap();
    fs::write(root.join(scene_path), write_scene_placements_glb(&placements, scene_path, None).unwrap()).unwrap();
    placements.scene_id = feathrise_scene_content::SceneId::parse("SCENE-b").unwrap();
    let mut legacy = serde_json::to_value(&placements).unwrap();
    legacy["placements"][0]["notes"] = json!({"asset_target":{"animation_controller":controller}});
    legacy["placements"][0]["asset_target/animation_controller"] = json!(controller);
    fs::write(root.join(legacy_path), serde_json::to_vec(&legacy).unwrap()).unwrap();

    let mut rename = request(&f, FileOperation::Rename { source: root.join(controller),
        stamp: FileEntryStamp::Untracked, name: "新#角色.animation_controller.json".into() });
    let preview = inspect(&rename);
    assert_eq!(preview.documents.len(), 2);
    assert!(preview.documents.iter().all(|entry| entry.matches == 1));
    rename.references = Some(ReferenceUpdate::Confirm(preview));
    let (receipt, result) = run(rename, false);
    result.unwrap();
    assert_eq!(receipt.repaired_documents, 2);
    assert!(!root.join(controller).exists());
    assert_eq!(fs::read(root.join(renamed)).unwrap(), controller_bytes);
    legacy["placements"][0]["asset_target"]["animation_controller"] = json!(renamed);
    assert_eq!(fs::read(root.join(legacy_path)).unwrap(), serde_json::to_vec(&legacy).unwrap());
    for path in [scene_path, legacy_path] {
        let loaded = read_scene_placements(&fs::read(root.join(path)).unwrap(), path).unwrap();
        assert_eq!(loaded.scene_id.as_str(), if path == scene_path { "SCENE-a" } else { "SCENE-b" });
        assert_eq!(loaded.placements[0].id, placements.placements[0].id);
        assert_eq!(loaded.placements[0].asset_path, public_rig);
        assert_eq!(loaded.placements[0].asset_target.animation_controller(), Some(renamed));
    }

    let mut move_rig = request(&f, FileOperation::Move { sources: vec![root.join(rig)].into(),
        destination: root.join("models"), conflict: ConflictPolicy::KeepBoth });
    let preview = inspect(&move_rig);
    assert_eq!(preview.documents.len(), 1);
    assert!(preview.documents[0].path.ends_with(renamed));
    assert_eq!(preview.documents[0].matches, 2);
    move_rig.references = Some(ReferenceUpdate::Confirm(preview));
    let (receipt, result) = run(move_rig, false);
    result.unwrap();
    assert_eq!(receipt.repaired_documents, 1);
    assert!(!root.join(rig).exists());
    assert_eq!(fs::read(root.join(moved_rig)).unwrap(), rig_bytes);
    controller_doc["preview_model"] = json!(moved_rig);
    controller_doc["layers"][0]["states"][0]["clip"]["path"] = json!(moved_rig);
    let moved_controller_bytes = serde_json::to_vec_pretty(&controller_doc).unwrap();
    assert_eq!(fs::read(root.join(renamed)).unwrap(), moved_controller_bytes);

    // 引用的格式由运行时约束。作者仍能明确选择只改物理名称，场景和控制器文档不被写坏。
    for (source, invalid, count) in [(moved_rig, "动作.txt", 1), (renamed, "角色.txt", 2)] {
        let mut rename = request(&f, FileOperation::Rename { source: root.join(source),
            stamp: FileEntryStamp::Untracked, name: invalid.into() });
        let preview = inspect(&rename);
        assert!(preview.unrepresentable);
        assert_eq!(preview.documents.len(), count);
        rename.references = Some(ReferenceUpdate::Confirm(preview.clone()));
        assert!(run(rename.clone(), false).1.unwrap_err().contains("文件格式"));
        assert!(root.join(source).is_file());
        rename.references = Some(ReferenceUpdate::FilesOnly(preview));
        let (receipt, result) = run(rename, false);
        result.unwrap();
        assert_eq!(receipt.repaired_documents, 0);
        assert!(!root.join(source).exists());
        let path = root.join(source).with_file_name(invalid);
        assert_eq!(fs::read(path).unwrap(), if source == renamed { &moved_controller_bytes[..] } else { rig_bytes });
    }
    for path in [scene_path, legacy_path] {
        let loaded = read_scene_placements(&fs::read(root.join(path)).unwrap(), path).unwrap();
        assert_eq!(loaded.placements[0].asset_target.animation_controller(), Some(renamed));
    }

    let mut relink = request(&f, FileOperation::Relink { missing: renamed.into(),
        target: root.join("scenes/a/角色.txt"), stamp: FileEntryStamp::Untracked });
    assert!(run(relink.clone(), false).1.unwrap_err().contains("文件格式"));
    let relinked = "scenes/a/已恢复.animation_controller.json";
    fs::write(root.join(relinked), &moved_controller_bytes).unwrap();
    relink.operation = FileOperation::Relink { missing: renamed.into(), target: root.join(relinked), stamp: FileEntryStamp::Untracked };
    let preview = inspect(&relink);
    assert_eq!(preview.documents.len(), 2);
    relink.references = Some(ReferenceUpdate::Confirm(preview));
    let (receipt, result) = run(relink, false);
    result.unwrap();
    assert_eq!(receipt.repaired_documents, 2);
    assert!(receipt.completed.is_empty());
    for path in [scene_path, legacy_path] {
        let loaded = read_scene_placements(&fs::read(root.join(path)).unwrap(), path).unwrap();
        assert_eq!(loaded.placements[0].asset_target.animation_controller(), Some(relinked));
    }

    let mut relink = request(&f, FileOperation::Relink { missing: moved_rig.into(),
        target: root.join(public_rig), stamp: FileEntryStamp::Untracked });
    let preview = inspect(&relink);
    assert_eq!(preview.documents.len(), 1);
    assert_eq!(preview.documents[0].matches, 2);
    relink.references = Some(ReferenceUpdate::Confirm(preview));
    let (receipt, result) = run(relink, false);
    result.unwrap();
    assert_eq!(receipt.repaired_documents, 1);
    controller_doc["preview_model"] = json!(public_rig);
    controller_doc["layers"][0]["states"][0]["clip"]["path"] = json!(public_rig);
    assert_eq!(fs::read(root.join(relinked)).unwrap(), serde_json::to_vec_pretty(&controller_doc).unwrap());
}
