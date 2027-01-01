//! 文件窗口真实改名和搬移事务，核对模型相对外链、作者配方及不属于本次操作的原始块。
use super::*;
use feathrise_editor_assets::glb_metadata::{split_json, write_json_prefix};
use serde_json::Value;

fn confirm(request: &mut FileOperationRequest, count: usize) {
    let preview = inspect(request);
    assert_eq!(preview.documents.len(), count);
    request.references = Some(ReferenceUpdate::Confirm(preview));
    let (receipt, result) = run(request.clone(), false);
    result.unwrap();
    assert_eq!(receipt.repaired_documents, count);
}

#[test]
fn gltf_external_buffer_rename_rejects_a_literal_hash_that_changes_the_loaded_file() {
    let f = Fixture::new();
    prepare(&f);
    let base = f.path("assets/models");
    let model = base.join("tree.gltf");
    let original = r#"{"asset":{"version":"2.0"},"buffers":[{"uri":"b.bin","byteLength":4}]}"#;
    fs::write(&model, original).unwrap();
    fs::write(base.join("b.bin"), b"mesh").unwrap();
    let mut rename = request(&f, FileOperation::Rename { source: base.join("b.bin"),
        name: "b#1.bin".into(), stamp: FileEntryStamp::Untracked });
    let plan = inspect(&rename);
    assert!(plan.unrepresentable);
    rename.references = Some(ReferenceUpdate::Confirm(plan.clone()));
    assert!(run(rename.clone(), false).1.is_err());
    assert_eq!(fs::read(base.join("b.bin")).unwrap(), b"mesh");
    assert!(!base.join("b#1.bin").exists());
    rename.references = Some(ReferenceUpdate::FilesOnly(plan));
    run(rename, false).1.unwrap();
    assert_eq!(fs::read(base.join("b#1.bin")).unwrap(), b"mesh");
    assert_eq!(fs::read_to_string(model).unwrap(), original);
}

#[test]
fn gltf_external_image_rename_and_model_move_rebase_only_standard_uri_fields() {
    let f = Fixture::new();
    prepare(&f);
    let base = f.path("assets/models");
    fs::write(base.join("leaf a.png"), b"texture").unwrap();
    fs::write(base.join("tree.bin"), b"mesh").unwrap();
    let text = r#"{ "asset":{"version":"2.0"}, "buffers":[{"uri":"tree.bin","byteLength":4}],
        "images":[{"uri":"leaf%20a.png"},{"uri":"data:image/png;base64,AA=="}],
        "extras":{"uri":"leaf%20a.png","asset_path":"models/leaf a.png","作者":"叶片"} }"#;
    let model = base.join("tree.glb");
    let other = base.join("tree.gltf");
    let tail = b"\x04\0\0\0TESTsame";
    let mut bytes = Vec::new();
    write_json_prefix(&mut bytes, &serde_json::from_str(text).unwrap(), tail.len() as u64).unwrap();
    bytes.extend_from_slice(tail);
    fs::write(&model, &bytes).unwrap();
    fs::write(&other, text).unwrap();
    let mut rename = request(&f, FileOperation::Rename { source: base.join("leaf a.png"),
        name: "叶 片.png".into(), stamp: FileEntryStamp::Untracked });
    confirm(&mut rename, 2);
    let escaped = "%E5%8F%B6%20%E7%89%87.png";
    assert_eq!(fs::read_to_string(other).unwrap(), text.replacen("leaf%20a.png", escaped, 1));
    let mut moving = request(&f, FileOperation::Move { sources: vec![model].into(),
        destination: f.path("assets/out"), conflict: ConflictPolicy::Fail });
    confirm(&mut moving, 1);
    let bytes = fs::read(f.path("assets/out/tree.glb")).unwrap();
    let (json, rest) = split_json(&bytes).unwrap();
    assert_eq!(rest, tail);
    let mut expected: Value = serde_json::from_str(text).unwrap();
    expected["images"][0]["uri"] = json!(format!("../models/{escaped}"));
    expected["buffers"][0]["uri"] = json!("../models/tree.bin");
    assert_eq!(serde_json::from_slice::<Value>(json).unwrap(), expected);
}

#[test]
fn gltf_copy_rebases_only_the_new_model_and_cross_root_copy_requires_the_complete_tree() {
    let f = Fixture::new();
    prepare(&f);
    let dir = f.path("assets/models/trees");
    fs::create_dir(&dir).unwrap();
    let tree = dir.join("tree.glb");
    let make = |source: &Path, destination: &str| request(&f, FileOperation::Copy {
        sources: vec![source.to_owned()].into(), destination: f.path(destination), conflict: ConflictPolicy::Fail,
    });
    let model = json!({"asset":{"version":"2.0"},"images":[{"uri":"leaf%20a.png"},{"uri":"data:image/png;base64,AQ=="}]});
    let mut binary = Vec::new();
    write_json_prefix(&mut binary, &model, 12).unwrap();
    binary.extend_from_slice(b"\x04\0\0\0TESTkeep");
    fs::write(&tree, &binary).unwrap();
    let texture = dir.join("leaf a.png");
    fs::write(&texture, b"image").unwrap();
    run(make(&tree, "assets/out"), false).1.unwrap();
    assert_eq!(fs::read(&tree).unwrap(), binary);
    let copy = fs::read(f.path("assets/out/tree.glb")).unwrap();
    let (json, tail) = split_json(&copy).unwrap();
    assert_eq!(tail, b"\x04\0\0\0TESTkeep");
    let mut expected = model;
    expected["images"][0]["uri"] = json!("../models/trees/leaf%20a.png");
    assert_eq!(serde_json::from_slice::<Value>(json).unwrap(), expected);

    let error = run(make(&tree, "destination"), false).1.unwrap_err();
    assert!(error.contains("跨资产根"), "{error}");
    assert!(!f.path("destination/tree.glb").exists());
    run(make(&dir, "destination"), false).1.unwrap();
    assert_eq!(fs::read(f.path("destination/trees/tree.glb")).unwrap(), binary);
    assert_eq!(fs::read(f.path("destination/trees/leaf a.png")).unwrap(), b"image");
    run(make(&f.path("destination/trees"), "assets/out"), false).1.unwrap();
    assert_eq!(fs::read(f.path("assets/out/trees/tree.glb")).unwrap(), binary);
    // 不能用离开复制树后按旧名绕回的路径冒充自足目录，冲突改名后会误用旧目录。
    let escaped = dir.join("escaped.gltf");
    fs::write(&escaped, r#"{"images":[{"uri":"../trees/leaf%20a.png"}]}"#).unwrap();
    assert!(run(make(&dir, "source"), false).1.unwrap_err().contains("越出资产根"));
    fs::remove_file(escaped).unwrap();
    fs::remove_file(&texture).unwrap();
    assert!(run(make(&dir, "source"), false).1.unwrap_err().contains("跨资产根"));
    assert!(!f.path("source/trees").exists());
    let binding = f.path("assets/scenes/a/scene.glb");
    let original = fs::read(&binding).unwrap();
    let error = run(make(&binding, "destination"), false).1.unwrap_err();
    assert!(error.contains("工程引用"), "{error}");
    assert!(!f.path("destination/scene.glb").exists());
    assert_eq!(fs::read(binding).unwrap(), original);
}

#[test]
fn gltf_scene_rename_refreshes_only_a_verified_geometry_hash() {
    let f = Fixture::new();
    prepare(&f);
    let old = f.path("assets/models/tree.png");
    fs::write(&old, b"image").unwrap();
    let scene = f.path("assets/scenes/a/scene.glb");
    let original = fs::read(&scene).unwrap();
    let (json, tail) = split_json(&original).unwrap();
    let mut doc: Value = serde_json::from_slice(json).unwrap();
    doc["images"] = json!([{"uri":"../../models/tree.png"}]);
    doc["nodes"][0]["extras"]["feathrise_geometry_hash"] = json!(feathrise_scene_glb::scene_geometry_hash(&doc, []));
    let mut bytes = Vec::new();
    write_json_prefix(&mut bytes, &doc, tail.len() as u64).unwrap();
    bytes.extend_from_slice(tail);
    fs::write(&scene, &bytes).unwrap();
    let mut rename = request(&f, FileOperation::Rename { source: old,
        name: "green.png".into(), stamp: FileEntryStamp::Untracked });
    confirm(&mut rename, 1);
    let changed = fs::read(&scene).unwrap();
    let (json, rest) = split_json(&changed).unwrap();
    assert_eq!(rest, tail);
    doc["images"][0]["uri"] = json!("../../models/green.png");
    doc["nodes"][0]["extras"]["feathrise_geometry_hash"] = json!(feathrise_scene_glb::scene_geometry_hash(&doc, []));
    assert_eq!(serde_json::from_slice::<Value>(json).unwrap(), doc);
}
