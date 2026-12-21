//! 三维雕刻与宿主会话之间只传递刷印、冻结来源和完整候选，场景历史由宿主确认后推进。
mod frame;
mod resources;
mod spatial_batches;
mod types;

pub use frame::*;
pub use resources::*;
pub use types::*;
