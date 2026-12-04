//! 地表预设唯一会话、任务槽及原采用回执；宿主与实现借用同一资源。
use super::types::*;
use bevy::{prelude::*, tasks::Task};
use feathrise_editor_core::PresetWorkspaceTab;

#[derive(Resource)]
pub struct SurfacePresetEditorState {
    pub tabs: Vec<SurfaceTab>,
    pub next_tab_id: u64,
    pub ui_revision: u64,
    pub delete_confirmation_id: Option<String>,
    pub active_field: Option<SurfacePresetField>, // 只保留官方名称输入；数字的焦点由公共组件持有。
    pub input_buffer: String,
    /// 已二次确认且尚未写盘时冻结目录修订，作者草稿游标由场景宿主持有。
    pub delete_preflight: Option<u64>,
    pub write_task: Option<Task<Result<SurfaceCatalogWriteResult, String>>>,
    /// 只供实窗验收读取后台发布时点，不将主线程下一帧轮询计入写盘。
    #[cfg(feature = "validation")]
    pub last_write_published: Option<(u64, std::time::Instant)>,
    pub adoption: Option<SurfaceCatalogAdoption>,
    pub save_feedback_target: Option<feathrise_editor_core::EditorStatusTarget>,
    pub save_feedback_error: Option<std::sync::Arc<str>>,
    pub status: String,
}

impl Default for SurfacePresetEditorState {
    fn default() -> Self {
        Self {
            tabs: Vec::new(),
            next_tab_id: 1,
            ui_revision: 1,
            delete_confirmation_id: None,
            active_field: None,
            input_buffer: String::new(),
            delete_preflight: None,
            write_task: None,
            #[cfg(feature = "validation")]
            last_write_published: None,
            adoption: None,
            save_feedback_target: None,
            save_feedback_error: None,
            status: "选择预设后显式新建场景层；新建或编辑预设在中央标签完成".to_owned(),
        }
    }
}

impl SurfacePresetEditorState {
    /// 只读原任务和采用门；冻结对象不随标签切换变化，也不把落盘当作最终成功。
    pub fn save_feedback_task(&self) -> Option<String> {
        let target = self.save_feedback_target.as_ref()?;
        let phase = self.save_feedback_phase()?;
        Some(format!(
            "地表预设“{}” [{}] · {phase}",
            target.label, target.id
        ))
    }

    /// 公共保存按钮和状态栏读取同一个任务目标与采用门，删除任务没有保存目标。
    pub fn saving_preset(&self, id: &str) -> bool {
        self.save_feedback_target.as_ref().is_some_and(|target| target.id.as_ref() == id)
            && self.save_feedback_phase().is_some()
    }

    fn save_feedback_phase(&self) -> Option<&'static str> {
        if self.write_task.is_some() {
            Some("后台处理中")
        } else if self.adoption.is_some() {
            Some("等待运行时目录采用")
        } else {
            None
        }
    }

    pub fn record_save_warning(
        &self,
        editor: &mut dyn crate::host::SurfaceEditorHost,
        active: PresetWorkspaceTab,
    ) {
        if let Some(draft) = self.active_draft(active) {
            let target = feathrise_editor_core::EditorStatusTarget::new(
                &draft.descriptor.id,
                &draft.descriptor.label,
            );
            editor.record_operation_result(
                feathrise_editor_core::EditorStatusOperation::SurfacePresetSave,
                &target,
                feathrise_editor_core::EditorStatusKind::Warning,
            );
        }
    }

    pub fn save_feedback_failure(&self) -> Option<(&feathrise_editor_core::EditorStatusTarget, &str)> {
        self.adoption.as_ref()?;
        Some((
            self.save_feedback_target.as_ref()?,
            self.save_feedback_error.as_deref()?,
        ))
    }

    pub fn observe_save_adoption_error(
        &mut self,
        editor: &mut dyn crate::host::SurfaceEditorHost,
        error: Option<&str>,
    ) {
        let Some(error) = error else {
            self.save_feedback_error = None; // 只更新仍在等待的故障证据，不清除未读回执或解除采用门。
            return;
        };
        if let Some(target) = self.save_feedback_target.as_ref()
            && self.save_feedback_error.as_deref() != Some(error)
        {
            self.save_feedback_error = Some(std::sync::Arc::from(error));
            editor.record_operation_feedback(
                feathrise_editor_core::EditorStatusOperation::SurfacePresetSave,
                target,
                feathrise_editor_core::EditorStatusKind::Error,
                std::sync::Arc::from(format!(
                    "文件已发布，但运行时目录采用失败：{error}；原采用门仍在等待"
                )),
            );
        }
    }

    /// 中央文档还原前只检查打开标签，不读取或修改预设内容。
    pub fn has_tab(&self, id: u64) -> bool {
        self.tabs.iter().any(|tab| tab.id == id)
    }

    pub fn text_input_active(&self) -> bool {
        self.active_field.is_some()
    }

    pub fn busy(&self) -> bool {
        self.delete_preflight.is_some() || self.write_task.is_some() || self.adoption.is_some()
    }

    /// 工程退出和依赖资产改名共用原作者现场保护条件。
    pub fn exit_blocker(&self) -> Option<&'static str> {
        if self.busy() { return Some("地表预设写入或热采用尚未完成，请等待原事务完成"); }
        if self.active_field.is_some() { return Some("地表预设字段尚未完成，请先Enter提交或Esc取消"); }
        self.tabs.iter().any(|tab| tab.draft.dirty() || matches!(tab.draft.mode, SurfaceDraftMode::Create))
            .then_some("存在未保存的地表预设，请先保存或使用原标签关闭确认丢弃")
    }

    pub fn active_draft(&self, active: PresetWorkspaceTab) -> Option<&SurfaceDraft> {
        let PresetWorkspaceTab::Surface(id) = active else {
            return None;
        };
        self.tabs
            .iter()
            .find(|tab| tab.id == id)
            .map(|tab| &tab.draft)
    }

    pub fn texture_picker_tab(&self, active: PresetWorkspaceTab) -> Option<u64> {
        if self.busy() {
            return None;
        }
        self.tabs.iter().find(|tab| {
            active == PresetWorkspaceTab::Surface(tab.id) && tab.section == SurfaceSection::Textures
        }).map(|tab| tab.id)
    }

    pub fn active_draft_mut(&mut self, active: PresetWorkspaceTab) -> Option<&mut SurfaceDraft> {
        let PresetWorkspaceTab::Surface(id) = active else {
            return None;
        };
        self.tabs
            .iter_mut()
            .find(|tab| tab.id == id)
            .map(|tab| &mut tab.draft)
    }

    pub fn draft_mut(&mut self, tab_id: u64) -> Option<&mut SurfaceDraft> {
        self.tabs
            .iter_mut()
            .find(|tab| tab.id == tab_id)
            .map(|tab| &mut tab.draft)
    }

    /// 编辑同一稳定 ID 时聚焦已有标签；新建标签身份仅在本次 F12 会话内使用。
    pub fn open_draft(&mut self, draft: SurfaceDraft) -> u64 {
        if let SurfaceDraftMode::Edit { original_id } = &draft.mode
            && let Some(id) = self
                .tabs
                .iter()
                .find(|tab| {
                    matches!(&tab.draft.mode, SurfaceDraftMode::Edit { original_id: current } if current == original_id)
                })
                .map(|tab| tab.id)
        {
            return id;
        }
        let id = self.next_tab_id;
        self.next_tab_id = self.next_tab_id.wrapping_add(1).max(1);
        self.tabs.push(SurfaceTab {
            id,
            draft,
            section: SurfaceSection::default(),
            preview_grid_visible: true,
            close_confirmation: false,
            return_to_scene: false,
        });
        self.touch_ui();
        id
    }

    pub fn touch_ui(&mut self) {
        self.ui_revision = self.ui_revision.wrapping_add(1).max(1);
    }
}
