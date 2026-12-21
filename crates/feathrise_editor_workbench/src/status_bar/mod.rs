//! 固定底栏、按页读取的文件任务回执与详情窗口。场景只汇总当前真实业务结果。
pub mod components;
pub mod file_receipts;
pub mod helpers;
pub mod resources;
mod scene;
pub mod systems;
pub mod types;

use feathrise_editor_scene_model::workbench::STATUS_BAR_HEIGHT;
pub use scene::{footer, popup};
