//! 帮助来源及打开时的页面身份；异步回显或残留正文不能把浮层带到别的工作页。

use feathrise_editor_scene_model::sidebars::{
    EditorLeftSidebarTab, EditorNavigatorTab, EditorRightSidebarTab, EditorSidebarHelp,
};
use feathrise_editor_core::PresetWorkspaceTab;
use bevy::prelude::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HelpTarget {
    Sidebar(EditorSidebarHelp),
    Section(Entity),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HelpPage {
    pub navigator: EditorNavigatorTab,
    pub module: EditorLeftSidebarTab,
    pub right: EditorRightSidebarTab,
    pub workspace: Option<PresetWorkspaceTab>,
    pub scene_id: Option<feathrise_scene_content::SceneId>,
    pub settings: Option<bool>, // 常规/快捷键是不同页面，切换时收回原帮助正文。
}
