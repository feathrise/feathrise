//! 画布读写只产生完整数据和保存计划，场景会话复核来源后才允许发布。
mod create;
mod load;
mod save;

pub(crate) use create::prepare_sources;
pub(crate) use load::{load, load_vegetation};
pub(crate) use save::prepare as plan_save;
