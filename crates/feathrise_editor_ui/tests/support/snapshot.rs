//! 同一次离屏验收的截图和像素断言共享输出目录。
use std::path::{Path, PathBuf};

/// 专项验收给每个用例分配独占目录，未指定时沿用各用例相对于编辑器工作区的原路径。
/// 读取像素与写入截图共用此入口，避免误读上轮文件。
pub fn gpu_snapshot_dir(default: impl AsRef<Path>) -> PathBuf {
    let output = std::env::var_os("RPG_EDITOR_VALIDATION_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..").join(default));
    std::fs::create_dir_all(&output).unwrap();
    output
}
