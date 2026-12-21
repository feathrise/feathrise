//! 只使用词法路径，两个方向都通过正式租约和回执接口获取写入权。
use super::*;
use feathrise_editor_project_browser_model::file_operations::FileOperationKind;

#[test]
fn a_scene_save_and_blender_cannot_reserve_the_same_output_in_either_order() {
    let mut files = FileWriteReservations::default();
    let path = Path::new("assets/a/Tree.GLB");
    let other = Path::new("assets/b/Tree.GLB");
    let save = files.begin_scene_save();
    let lease = Arc::new(());
    files.extend_blender(path, &lease).unwrap();
    assert_eq!(save.reserve_outputs([path].into_iter()).unwrap_err(), BLENDER_FILE_BLOCKER);
    save.reserve_outputs([other].into_iter()).unwrap();
    assert_eq!(files.extend_blender(other, &lease).unwrap_err(), SCENE_SAVE_BLOCKER);
    drop(save);
    files.extend_blender(other, &lease).unwrap();
    let second = files.begin_scene_save();
    assert_eq!(second.reserve_outputs([path].into_iter()).unwrap_err(), BLENDER_FILE_BLOCKER);
    drop(lease);
    second.reserve_outputs([path, other].into_iter()).unwrap();
    assert_eq!(files.extend_blender(path, &Arc::new(())).unwrap_err(), SCENE_SAVE_BLOCKER);
}

#[test]
fn documents_block_only_the_outputs_of_the_live_scene_transaction() {
    let mut files = FileWriteReservations::default();
    let mut documents = files.clone();
    let scene = Path::new("assets/main.glb");
    let save = files.begin_scene_save();
    documents.observe_scene_save(&save);
    assert!(!documents.blocks_write(scene));
    save.reserve_outputs([scene].into_iter()).unwrap();
    for view in [&files, &documents] {
        assert_eq!(view.write_blocker(scene), Some(SCENE_SAVE_BLOCKER));
        assert!(!view.blocks(scene));
        assert!(!view.blocks_write(Path::new("assets/other.glb")));
    }
    drop(save);
    assert!(!documents.blocks_write(scene));
}

#[test]
fn a_receipt_only_releases_its_own_context_after_the_reader_scan_finishes() {
    let mut files = FileWriteReservations::default();
    let path = PathBuf::from("assets/model.glb");
    files.add(8, 1, [vec![path.clone()].into()], 17);
    let receipt = |context| Arc::new(FileOperationReceipt::new(1, context, FileOperationKind::Move));
    files.acknowledge(&[receipt(7)]);
    assert!(files.release_ready(|_, _, _| panic!("旧工程无权释放新任务")).is_none());
    files.acknowledge(&[receipt(8)]);
    assert!(files.release_ready(|_, generation, cursor| {
        assert_eq!(generation, 17);
        *cursor = Some(path.clone());
        false
    }).is_none());
    assert!(files.blocks_write(&path));
    assert!(files.extend_blender(&path, &Arc::new(())).is_err());
    let (completed, _) = files.release_ready(|_, _, cursor| cursor.as_ref() == Some(&path)).unwrap();
    assert_eq!(completed.context, 8);
    assert!(!files.blocks_write(&path));
    assert!(files.release_ready(|_, _, _| true).is_none());
}
