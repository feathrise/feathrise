//! 编译诊断直达当前作者实例中央文档的定位请求。

use bevy::prelude::*;

/// 编译诊断只能定位本作者实例的原中央文档；路径相对工程根，不读取或覆盖未保存草稿。
#[derive(Message, Clone, Debug)]
pub struct OpenProjectSourceLocation {
    pub context: u64,
    pub project_root: std::path::PathBuf,
    pub path: std::path::PathBuf,
    /// 从 1 开始的已保存源码行列；现有草稿有修改时仍定位草稿，并明确显示版本提示。
    pub line: u32,
    pub column: u32,
}
