//! 文件窗浏览工具、锚定菜单和唯一原服务面板的挂载点。

use super::types::{BrowserAction, BrowserFilter};
use bevy::prelude::*;

#[derive(Component)]
pub struct BrowserButton {
    pub window: u64,
    pub action: BrowserAction,
}
#[derive(Component)]
pub struct BrowserButtonLabel(pub BrowserAction);
#[derive(Component)]
pub struct BrowserToolIcon(pub &'static str);
#[derive(Component)]
pub struct BrowserOverlay {
    pub window: u64,
    pub service: bool,
}
#[derive(Component)]
pub struct BrowserPopupViewport(pub u64);
#[derive(Component)]
pub struct BrowserPopupContent(pub u64);
#[derive(Component)]
pub struct BrowserChoice {
    pub window: u64,
    pub slot: usize,
    pub filter: Option<BrowserFilter>,
    pub clip: Option<usize>,
}
#[derive(Component)]
pub struct ChoiceLabel;
#[derive(Component)]
pub struct ClipExpander {
    pub row: Entity,
}
#[derive(Component)]
pub struct RowHint;
#[derive(Component)]
pub struct ServiceOrigin(pub Entity);

#[derive(Message)]
pub enum BrowserNavigate {
    InWindow { window: u64, path: String, directory: bool },
    RevealFile { context: u64, path: String },
}
