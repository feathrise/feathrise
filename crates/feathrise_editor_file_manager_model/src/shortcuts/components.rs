//! 固定收藏/最近访问行槽；绑定完整路径防止列表重排后误点另一文件。

use super::types::{Section, ShortcutTarget};
use bevy::prelude::*;

#[derive(Component, Clone, Default)]
pub struct ShortcutRoot;

#[derive(Component, Clone, Default)]
pub struct ShortcutList(pub Section);
#[derive(Component, Clone, Default)]
pub struct ShortcutCount(pub Section);
#[derive(Component, Clone, Default)]
pub struct ShortcutPanel(pub Section);
#[derive(Component, Clone, Default)]
pub struct ShortcutFeedback;
#[derive(Component, Clone, Default)]
pub struct ShortcutEmpty(pub Section);
#[derive(Component)]
pub struct ShortcutRow {
    pub section: Section,
    pub slot: usize,
}
#[derive(Component)]
pub struct ShortcutLabel;
#[derive(Component, Default)]
pub struct ShortcutBinding(pub Option<ShortcutTarget>);

#[derive(Component, Clone, Default)]
pub enum ShortcutAction {
    #[default]
    Refresh,
    Collapse(Section),
    ClearRecent,
    Locate(Section),
    Remove(Section),
}

impl ShortcutAction {
    pub fn is_toolbar(&self) -> bool {
        matches!(self, Self::Collapse(_))
    }
}
