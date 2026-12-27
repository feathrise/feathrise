//! 保存回执与发布许可均通过真实的隔离文件事务验证。

use super::*;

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
