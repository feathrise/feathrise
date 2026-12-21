//! 工程文件窗口与选择器的共享会话。目录扫描与绘制由文件插件驱动，作者写保护由宿主裁决。
pub mod asset_icons;
pub mod browser;
pub mod catalog;
pub mod fixed;
pub mod project_files;
pub mod components;
pub mod context_menu;
pub mod file_activation;
pub mod messages;
pub mod paths;
pub mod resources;
pub mod shortcuts;
pub mod types;
#[cfg(feature = "validation")]
pub mod validation;

use bevy::prelude::*;

/// 先采纳目录回执，再由宿主处理文件变更，最后启动刷新。
#[derive(SystemSet, Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct WindowPoll;

#[derive(SystemSet, Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct WindowStart;

/// 搜索面板与收藏列表先借出或归还实体，随后更新文件窗及有限行池。
#[derive(SystemSet, Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct WindowPresentation;

/// 固定文件栏先发布本帧选区，再统一裁决所有窗口的鼠标、键盘和拖放。
#[derive(SystemSet, Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct FileManagerInput;

#[derive(SystemSet, Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct WindowControls;
