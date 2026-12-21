//! 资产菜单与文件窗口共用打开引用页的请求，根目录参与身份校验。
use bevy::prelude::Message;
use std::path::PathBuf;

#[derive(Message)]
pub struct OpenAssetReferences {
    pub path: String,
    pub root: PathBuf,
}
