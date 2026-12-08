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
