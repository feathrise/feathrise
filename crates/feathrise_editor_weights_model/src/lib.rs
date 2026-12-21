//! 共享权重会话和跨插件数据。视口、文件交接和工具读取同一份会话。
pub mod session;
pub mod snapshot;
pub mod capture;
pub mod host;
pub mod handoff;
pub use session::{TreePick, WeightEditor};

pub mod components;
mod resources;
pub mod types;

pub use resources::WeightPanelScenes;
