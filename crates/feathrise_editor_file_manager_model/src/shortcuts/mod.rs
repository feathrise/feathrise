//! 收藏与最近访问按工程合用一份状态，固定栏与浮动窗口通过同一套消息读写。
pub mod components;
pub mod constants;
pub mod helpers;
pub mod messages;
pub mod resources;
pub mod types;

use bevy::prelude::*;

/// 作者宿主只同步开关，目录插件负责加载、写入和重开时的可用性检查。
#[derive(SystemSet, Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct ShortcutDrive;
