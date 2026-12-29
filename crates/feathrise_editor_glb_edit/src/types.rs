//! 文档导入决策使用会话内稳定编号，姿势与曲线沿用公共动画数据。

use std::sync::Arc;
pub use feathrise_editor_animation_data::data::{PoseDraft, PoseProperty};
pub use feathrise_scene_content::two_bone::PoseChain;

/// 来源和替换目标各自使用所在文档的稳定编号，名称只供显示和追加命名。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClipImportAction {
    Append(String),
    Skip,
    Replace(usize),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipImportRow {
    pub source: usize,
    pub action: ClipImportAction,
    pub conflict: bool,
    pub filtered: usize,
}

/// 预检只给面板交付决策所需的目录，不复制动作曲线。多套骨架时由作者明确选择目标。
#[derive(Clone, Debug)]
pub struct ClipImportPlan {
    pub rows: Vec<ClipImportRow>,
    pub skins: Vec<usize>,
    pub skin: Option<usize>,
    pub filtered: usize,
    pub conflicts: bool,
    pub adapt: bool,
    /// 预检、试播和确认各有票据，但一次跨标签导入始终共用原任务的取消信号。
    pub cancel: Arc<std::sync::atomic::AtomicBool>,
    pub source_identity: std::sync::Weak<()>,
    pub target_identity: std::sync::Weak<()>,
}

impl ClipImportPlan {
    pub fn requires_confirmation(&self) -> bool {
        self.conflicts || self.skins.len() > 1 || self.adapt
    }
}
