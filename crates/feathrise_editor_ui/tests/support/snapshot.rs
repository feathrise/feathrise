//! 同一次离屏验收的截图和像素断言共享输出目录。
use std::path::PathBuf;

/// 像素断言和快照写入必须指向本轮同一目录，避免读取上次验收文件。
pub fn gpu_snapshot_dir() -> PathBuf {
    std::env::var_os("RPG_EDITOR_VALIDATION_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.local/validation"))
}
