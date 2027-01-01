//! 作者草稿的公共快照契约。文档负责内容往返，主工作台统一管理存储、选择与外改保护。

use bevy::prelude::*;
use std::path::PathBuf;

/// 只记录正式来源与已知旧摘要。None 表示该来源原本不存在，不能跳过外改检查。
pub struct DraftPayload {
    pub bytes: Vec<u8>,
    pub sources: Vec<(PathBuf, Option<String>)>,
}

/// 主帧只取版本和冻结句柄，完整编码必须在后台进行。无编码器表示该版本已经干净。
pub struct DraftCapture {
    pub key: String,
    pub revision: u64,
    pub encode: Option<Box<dyn FnOnce() -> Result<DraftPayload, String> + Send>>,
}

/// 刚完成来源复核才可采用。若文档正忙，后续帧只探测就绪状态，不能消费候选或改动文档。
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum DraftStep { Probe, Adopt }

/// 接管时直接回传该文档此刻的采集修订。下一次采样之前用户可能已经输入，不能届时再认领修订。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DraftProgress { Busy, Ready, Adopted(u64) }

pub type ApplyDraft = Box<dyn FnMut(&mut World, DraftStep) -> Result<DraftProgress, String> + Send + Sync>;

/// 派发前冻结轻量会话身份。切走返回 None，切回原会话为 Some(true)，同路径换代为 Some(false)。
pub type DraftTarget = Box<dyn Fn(&World, &str) -> Option<bool> + Send + Sync>;

#[derive(Clone, Copy)]
pub struct DraftAdapter {
    pub kind: &'static str,
    pub collect: fn(&mut World, &mut Vec<DraftCapture>),
    /// 仅探测当前文档身份，未打开时不读取副本正文或创建大模型会话。
    pub bind: fn(&World, &str) -> Option<DraftTarget>,
    pub prepare: fn(&str, DraftPayload) -> Result<ApplyDraft, String>,
}

#[derive(Resource, Default, Clone)]
pub struct DraftAdapters(pub Vec<DraftAdapter>);

pub fn register(app: &mut App, adapter: DraftAdapter) {
    let mut adapters = app.world_mut().get_resource_or_init::<DraftAdapters>();
    if !adapters.0.iter().any(|item| item.kind == adapter.kind) {
        adapters.0.push(adapter);
    }
}
