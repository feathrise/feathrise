//! 场景及各类预设共用这组挂载点。各表单只提供标签描述、草稿和活动正文。
mod components;
mod layout;
pub mod numeric;
mod presentation;
pub mod references;
pub mod collision;

pub use components::{PresetWorkspaceScenePage, PresetWorkspaceTabBar};
pub use layout::{editor_page, tab_bar};
pub use presentation::PresetWorkspace;
