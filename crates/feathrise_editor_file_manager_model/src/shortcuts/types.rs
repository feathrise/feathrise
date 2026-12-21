//! 收藏、访问记录与后台回执的纯数据；持久身份统一相对于当前项目。

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShortcutTarget {
    pub path: String, // 持久化为 assets/…，不保存工作树绝对路径或 glTF 子资产标签。
    pub is_directory: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShortcutEntry {
    pub target: ShortcutTarget,
    pub available: bool, // 仅后台校验或真实目录条目提供存在证据。
}

#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub favorites: Vec<ShortcutEntry>,
    pub recent: Vec<ShortcutEntry>,
}

#[derive(Serialize, Deserialize)]
pub struct SavedNavigation {
    pub version: u32,
    pub favorites: Vec<ShortcutTarget>,
    pub recent: Vec<ShortcutTarget>,
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub enum Section {
    #[default]
    Favorites,
    Recent,
}

#[derive(Clone, Debug)]
pub enum Change {
    Favorite(ShortcutTarget, bool), // 显式期望状态，迟到载入不能反转按钮上显示的“收藏”意图。
    Visit(ShortcutTarget),
    Remove(Section, ShortcutTarget),
    ClearRecent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobKind {
    Load,
    Save,
    Check,
}

pub struct Job {
    pub root: PathBuf,
    pub revision: u64,
    pub kind: JobKind,
    pub snapshot: Snapshot,
}

pub struct Completion {
    pub root: PathBuf,
    pub revision: u64,
    pub kind: JobKind,
    pub result: Result<Snapshot, String>,
}
