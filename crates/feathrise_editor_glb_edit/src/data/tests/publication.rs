//! 保存回执与发布许可均通过真实的隔离文件事务验证。

use super::*;

#[test]
fn save_archives_only_preexisting_orphans_and_keeps_other_scenes_exact() {
    let folder = TemporaryDirectory::new();
    let path = folder.0.join("保留场景.glb");
    let (mut json, binary) = fixture_parts();
    json["nodes"][0].as_object_mut().unwrap().remove("children");
    json["nodes"].as_array_mut().unwrap().push(json!({"name":"非活动根"}));
    json["scene"] = json!(1);
    json["scenes"] = json!([{"name":"外部","nodes":[2]}, {"name":"主场景","nodes":[0]}]);
    json["animations"][1]["channels"][0]["target"]["node"] = json!(2);
    std::fs::write(&path, glb(&json, &binary)).unwrap();
    let document = AnimationDocument::load(&path).unwrap();
    let (saved, published) = document.save_rebased_with_publication(&path);
    let saved = saved.unwrap();
    assert!(published);
    let result = saved.source_structure().json();
    for key in ["scene", "nodes", "animations", "accessors"] { assert_eq!(result[key], json[key]); }
    assert_eq!(&result["scenes"].as_array().unwrap()[..2], json["scenes"].as_array().unwrap());
    assert_eq!(result["scenes"][2]["nodes"], json!([1]));
    assert!(feathrise_scene_glb::references::is_archive_scene(&result["scenes"][2]));
    assert_unknown_chunk(&saved);
    assert_eq!(saved.source.binary.as_ref(), binary);
    let (again, published) = saved.save_rebased_with_publication(&path);
    assert!(again.is_ok() && !published);
}

#[test]
fn animation_only_file_without_a_scene_is_not_silently_promoted_to_a_model() {
    let folder = TemporaryDirectory::new();
    let path = folder.0.join("纯动作.glb");
    let (mut json, binary) = fixture_parts();
    json.as_object_mut().unwrap().remove("scenes");
    let before = glb(&json, &binary);
    std::fs::write(&path, &before).unwrap();
    let mut draft = AnimationDocument::load(&path).unwrap();
    draft.clips[0].name = "修改".into();
    let (saved, published) = draft.save_rebased_with_publication(&path);
    assert!(saved.unwrap_err().contains("场景"));
    assert!(!published);
    assert_eq!(std::fs::read(&path).unwrap(), before);
}

#[test]
fn save_rejects_freshly_detached_animation_and_never_publishes_invalid_references() {
    let folder = TemporaryDirectory::new();
    let path = folder.0.join("保留原件.glb");
    let (json, binary) = fixture_parts();
    let before = glb(&json, &binary);
    std::fs::write(&path, &before).unwrap();
    let document = AnimationDocument::load(&path).unwrap();
    for roots in [json!([]), json!([9])] {
        let mut draft = document.clone();
        Arc::make_mut(&mut Arc::make_mut(&mut draft.source).structure).json["scenes"][0]["nodes"] = roots;
        draft.clips[0].name = "未提交".into();
        let (result, published) = draft.save_rebased_with_publication(&path);
        assert!(result.is_err() && !published);
        assert!(draft.save(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }
}

#[test]
fn save_reports_only_real_disk_publications() {
    let folder = TemporaryDirectory::new();
    let path = folder.0.join("model.glb");
    write_directory_clip_fixture(&path, "原动作");
    let document = AnimationDocument::load(&path).unwrap();

    let (unchanged, published) = document.save_rebased_with_publication(&path);
    assert!(!published, "字节不变时不能制造刷新");
    let mut document = unchanged.unwrap();
    document.clips[0].name = "已保存".into();
    let (saved, published) = document.save_rebased_with_publication(&path);
    assert!(published);
    let mut saved = saved.unwrap();
    assert_eq!(AnimationDocument::load(&path).unwrap().clips[0].name, "已保存");

    saved.clips[0].name = "未提交".into();
    std::fs::write(&path, "外部导出".as_bytes()).unwrap();
    let (conflict, published) = saved.save_rebased_with_publication(&path);
    assert!(conflict.is_err());
    assert!(!published, "发布前的冲突不能刷新");
    assert_eq!(saved.clips[0].name, "未提交");
}

#[test]
fn revoked_permit_after_staging_keeps_the_original_glb() {
    use std::cell::Cell;

    let folder = TemporaryDirectory::new();
    let path = folder.0.join("受检组合.glb");
    write_directory_clip_fixture(&path, "原动作");
    let before = std::fs::read(&path).unwrap();
    let mut document = AnimationDocument::load(&path).unwrap();
    document.clips[0].name = "未获发布许可".into();
    let checks = Cell::new(0);
    let (result, published) = document.save_rebased_checked(&path, || {
        checks.set(checks.get() + 1);
        // 编码和首轮磁盘检查通过，仅在正式替换门撤销许可。
        if checks.get() >= 3 { Err("已撤销".into()) } else { Ok(()) }
    });
    assert!(result.unwrap_err().contains("已撤销"));
    assert!(!published);
    assert_eq!(std::fs::read(path).unwrap(), before);
    assert_eq!(std::fs::read_dir(&folder.0).unwrap().count(), 1);
}
