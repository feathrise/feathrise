//! 从场景文件库外核对同一份来源身份在捕获、交接和提交前的有效范围。

use bevy::tasks::block_on;
use feathrise_editor_animation_model::data::{
    AnimationDocument, GlbExternalSnapshot,
    tests::{TemporaryDirectory, write_directory_clip_fixture},
};
use feathrise_editor_scene_files::{
    SourceCheck, check_scene_external, freeze_baseline_async, freeze_source_async,
    freeze_source_with_original, source_path, capture_deletion, verify_deletion,
};
use feathrise_editor_scene_model::{
    io::encode_density_png,
    source_glbs::SourceGlbEdits,
};
use feathrise_scene_content::{SCENE_MANIFEST_FILE_NAME, authoring_io::bytes_hash};
use serde_json::json;
use std::{fs, sync::Arc};

#[test]
fn pending_deletion_rechecks_the_exact_path_and_same_length_rewrites() {
    let dir = TemporaryDirectory::new();
    let root = &dir.0;
    let relative = "models/gate.glb";
    let path = root.join(relative);
    fs::create_dir(path.parent().unwrap()).unwrap();
    write_directory_clip_fixture(&path, "甲");
    let capture = |name: &str| capture_deletion(root, "gate".into(), name.into());
    let pending = capture(relative).unwrap();
    assert_eq!(source_path(root, relative).unwrap(), path);
    assert_eq!(verify_deletion(root, &pending).unwrap(), path);
    let edits = SourceGlbEdits::default();
    for alias in ["models/./gate.glb", "models//gate.glb", "models/../models/gate.glb", r"models\gate.glb"]
    {
        assert!(source_path(root, alias).is_err(), "{alias}");
        assert!(capture(alias).is_err(), "{alias}");
        assert!(block_on(freeze_source_async(root, &edits, alias)).is_err(), "{alias}");
    }

    // 正常可读、内容完全相同的另一份文件也不能接走原计算的复核凭据。
    let source = block_on(freeze_source_with_original(root, &edits, relative)).unwrap();
    let check = SourceCheck::capture(&source);
    check.verify(root, relative, &edits).unwrap();
    let other = "models/other.glb";
    fs::copy(&path, root.join(other)).unwrap();
    source_path(root, other).unwrap();
    assert!(check.verify(root, other, &edits).is_err());
    assert!(!pending.same_version(&capture(other).unwrap()));

    write_directory_clip_fixture(&path, "乙");
    let changed = fs::read(&path).unwrap();
    let original = source.file_bytes().unwrap();
    assert_eq!(original.len(), changed.len());
    assert_ne!(original.as_ref(), &changed);
    let current = capture(relative).unwrap();
    assert!(!pending.same_version(&current));
    assert!(verify_deletion(root, &pending).is_err());
    assert!(check.verify(root, relative, &edits).is_err());
    assert_eq!(verify_deletion(root, &current).unwrap(), path);
    assert_eq!(fs::read(path).unwrap(), changed);
}

#[test]
fn pending_deletion_does_not_follow_identical_bytes_to_another_project() {
    let first = TemporaryDirectory::new();
    let second = TemporaryDirectory::new();
    let relative = "gate.glb";
    let path = first.0.join(relative);
    let other = second.0.join(relative);
    write_directory_clip_fixture(&path, "门扇");
    fs::copy(&path, &other).unwrap();
    let capture = |root: &std::path::Path| capture_deletion(root, "gate".into(), relative.into()).unwrap();
    let pending = capture(&first.0);
    let current = capture(&second.0);
    assert_eq!(verify_deletion(&first.0, &pending).unwrap(), path);
    assert_eq!(verify_deletion(&second.0, &current).unwrap(), other);
    assert!(pending.same_version(&capture(&first.0.canonicalize().unwrap())));

    // 换工程后，即使摆放 ID、相对路径和文件内容都没变，也不能消费上一工程的删除请求。
    assert!(verify_deletion(&second.0, &pending).is_err());
    assert!(!pending.same_version(&current));
    assert_eq!(fs::read(path).unwrap(), fs::read(other).unwrap());
}

#[test]
fn becoming_a_main_file_revokes_pending_deletion_and_scopes_the_external_snapshot() {
    let dir = TemporaryDirectory::new();
    let root = &dir.0;
    let relative = "院门/scene.glb";
    let other = "客栈/scene.glb";
    let path = root.join(relative);
    fs::create_dir(path.parent().unwrap()).unwrap();
    let second = root.join(other);
    fs::create_dir(second.parent().unwrap()).unwrap();
    write_directory_clip_fixture(&path, "门扇");
    let bytes = AnimationDocument::from_glb_bytes(&path, fs::read(&path).unwrap())
        .unwrap()
        .encode_scene_clips([], |json, _, _| {
            json["images"] = json!([{"uri":"tile.png"}]);
            Ok(())
        })
        .unwrap();
    let tile = path.with_file_name("tile.png");
    for file in [&path, &second] {
        fs::write(file, &bytes).unwrap();
        fs::write(file.with_file_name("tile.png"), encode_density_png(&[64], [1, 1]).unwrap()).unwrap();
    }
    let ordinary = SourceGlbEdits::default();
    let pending = capture_deletion(root, "gate".into(), relative.into()).unwrap();
    let opened = block_on(freeze_source_with_original(root, &ordinary, relative)).unwrap();
    assert!(!opened.external().is_empty());
    let check = SourceCheck::capture(&opened);

    // 清单刚出现、尚未写完时也不能再把同名主文件当普通来源编辑或删除。
    for file in [&path, &second] {
        fs::write(file.with_file_name(SCENE_MANIFEST_FILE_NAME), b"{}").unwrap();
    }
    assert!(source_path(root, relative).is_err());
    assert!(verify_deletion(root, &pending).is_err());
    assert!(check.verify(root, relative, &ordinary).is_err());
    assert!(block_on(freeze_source_async(root, &ordinary, relative)).is_err());
    let hash = bytes_hash(&bytes);
    let scene = |external| SourceGlbEdits::for_scene(relative.into(), hash.clone(), external);
    let edits = scene(opened.external().clone());
    let (_, initial, _) = block_on(freeze_baseline_async(root, &edits, relative)).unwrap();
    assert_eq!(initial, opened.hash());
    check.verify(root, relative, &edits).unwrap();
    check_scene_external(&edits, relative).unwrap();
    assert!(block_on(freeze_source_async(root, &edits, other)).is_err());

    // 主文件字节相同，只有本场景的贴图发生变化。无关保存仍可继续，重新打开后取得新版本。
    fs::write(&tile, encode_density_png(&[128], [1, 1]).unwrap()).unwrap();
    check_scene_external(&edits, other).unwrap();
    assert!(check_scene_external(&edits, relative).is_err());
    assert!(check.verify(root, relative, &edits).is_err());
    // 双冲突时先报告外链，下一次恢复贴图后仍须按冻结正文复核，不能采用旧结果。
    let mut changed = bytes.clone();
    *changed.last_mut().unwrap() ^= 1;
    fs::write(&path, &changed).unwrap();
    let conflict = check.verify(root, relative, &edits).unwrap_err();
    assert!(conflict.find("外部资源").unwrap() < conflict.find("外部修改").unwrap());
    fs::write(&tile, encode_density_png(&[64], [1, 1]).unwrap()).unwrap();
    assert!(check.verify(root, relative, &edits).unwrap_err().contains("外部修改"));
    fs::write(&path, &bytes).unwrap();
    fs::write(&tile, encode_density_png(&[128], [1, 1]).unwrap()).unwrap();
    assert!(block_on(freeze_baseline_async(root, &edits, relative)).is_err());
    assert_eq!(fs::read(&path).unwrap(), bytes);
    let external = block_on(GlbExternalSnapshot::capture_async(&path, Arc::new(bytes))).unwrap();
    let (_, refreshed, _) = block_on(freeze_source_async(root, &scene(external), relative)).unwrap();
    assert_ne!(refreshed, initial);
}
