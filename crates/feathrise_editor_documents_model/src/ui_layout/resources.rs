//! 单一布局、单一后台槽。文档适配系统只传递当帧的编辑资格和显示状态。
use super::types::{Edit, Edited, Identity, Prepared, Request};
use bevy::{prelude::*, tasks::Task};
use feathrise_ui_bsn::UiLayout;
use std::sync::Arc;

/// 文档插件提供实际系统与计算。只有独立宿主安装画布，工程内的普通文本预览不安装。
#[derive(Resource)]
pub struct LayoutEditor {
    pub install: fn(&mut App),
    pub edit: fn(&UiLayout, &str, String, Edit) -> Result<Option<Edited>, String>,
}

pub struct Job {
    pub key: Identity,
    pub editing: bool,
    pub task: Task<Result<Prepared, String>>,
}

#[derive(Resource, Default)]
pub struct UiLayouts {
    pub key: Option<Identity>,
    pub layout: Option<Arc<UiLayout>>,
    pub job: Option<Job>,
    pub selected: String,
    pub interactive: bool,
    pub narrow: bool,
    pub design: bool,
    pub notice: String,
}

impl UiLayouts {
    pub fn edit_pending(&self) -> bool {
        self.job.as_ref().is_some_and(|job| job.editing)
    }

    pub fn edit_pending_for(&self, path: &str, generation: u64) -> bool {
        self.job.as_ref().is_some_and(|job| job.editing
            && path == job.key.path && generation == job.key.generation)
    }
}

#[derive(Resource, Default)]
pub struct LayoutInput {
    /// 独立宿主在控件输入、命令交接、后台采用前分别刷新，防止关闭边沿复用旧命令。
    pub open: bool,
    pub close_requested: bool,
    pub active: bool,
    pub editable: bool,
    pub request: Option<Request>,
}

#[derive(Resource, Default)]
pub struct LayoutHeader {
    /// 按钮和画布的输入只属于上一次已挂载的文档，换代后必须等新版面板接管。
    pub target: Option<Identity>,
    pub current: bool,
    pub receipt: String,
    pub conflict: bool,
    pub confirm_reload: bool,
}
