//! 真实目录选择和右键菜单只发布轻量意图，不承担磁盘记录工作。

use bevy::prelude::Message;

#[derive(Message)]
pub struct SetAssetFavorite {
    pub path: String, // 相对 assets 根，由真实条目冻结。
    pub is_directory: bool,
    pub favorite: bool, // 冻结菜单显示的收藏/取消意图，而非对未知磁盘基线执行反转。
}

#[derive(Message)]
pub struct AssetVisited {
    pub path: String,
    pub is_directory: bool,
}
