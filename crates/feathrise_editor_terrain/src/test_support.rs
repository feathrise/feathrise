//! 地形插件和场景工作台的稀疏高度回归共用一个真实作者源。
use std::path::PathBuf; // 每项测试独占临时资产根。
use std::sync::atomic::{AtomicU64, Ordering}; // 并行测试目录不复用。

use feathrise_scene_content::{SceneId, SparseHeightDocument, SparseHeightSpec}; // 用生产清单创建空白场景。
use feathrise_scene_save::SparseHeightSave as _;

static TEST_COUNTER: AtomicU64 = AtomicU64::new(0); // 当前进程中的测试目录流水号。

pub(crate) fn new_root() -> PathBuf {
    let serial = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let root = std::env::temp_dir().join(format!("bevy-editor-sparse-terrain-{}-{stamp}-{serial}", std::process::id()));
    std::fs::create_dir(&root).expect("测试应独占自己创建的资产根");
    root
}

pub fn test_scene() -> (PathBuf, SceneId) {
    let root = new_root();
    let scene_id = SceneId::parse("MAP-sparse-brush-test").unwrap();
    let spec = SparseHeightSpec::new([-32.0, -32.0], [32.0, 32.0], 0.125, -80.0, 160.0).unwrap();
    let mut author = SparseHeightDocument::create_empty(&root, scene_id.clone(), spec).unwrap();
    author.save_dirty().expect("空白测试场景只写小清单");
    (root, scene_id)
}
