//! 资产菜单与文件窗口共用打开引用页的请求，根目录参与身份校验。
use bevy::prelude::Message;
use std::path::PathBuf;

#[derive(Message)]
pub struct OpenAssetReferences {
    pub path: String,
    pub root: PathBuf,
}

/// 问题面板明确要求检查。重新关联的自动刷新仍只影响原来打开的缺失查询。
#[derive(Message)]
pub struct CheckMissingAssets {
    pub root: PathBuf,
    /// 点击时的工程代次。相同目录重开也不能接收上次复查。
    pub context: Option<u64>,
}

/// 原场景事务确实重写了主 GLB。只撤销读旧文件的检查，不代表草稿或运行时已采用。
#[derive(Message, Clone)]
pub struct SceneGlbWritten {
    pub root: PathBuf,
    pub source: String,
}

/// 行号属于只读问题列表，不是带文件标题和虚拟滚动的搜索界面槽号。
#[derive(Message)]
pub struct LocateMissingAsset {
    pub ticket: u64,
    pub row: usize,
}
