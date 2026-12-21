//! 有界状态快照及统一阻塞原因；不代替作者事务的最终身份与范围校验。

use feathrise_editor_scene_model::input::{EditorAction, UiDocumentCommandStatus, WeightCommandStatus};
use feathrise_editor_core::{EditorShortcutAction, PresetWorkspaceTab};

pub struct PresetSaveStatus {
    pub tab: PresetWorkspaceTab,
    pub busy_reason: Option<&'static str>,
    pub dirty: bool,
    pub saving: bool,
}

#[derive(Default)]
pub struct EditorActionAvailability {
    pub blocked: bool,
    pub environment_save_only: bool,
    pub mesh_editing: bool,
    pub mesh_busy: bool,
    pub mesh_reloading: bool,
    pub scene_mesh_committing: bool,
    pub other_workspace: bool,
    pub weights: Option<WeightCommandStatus>,
    pub document: Option<UiDocumentCommandStatus>,
    pub preset: Option<PresetSaveStatus>,
    pub current_scene: bool,
    pub scene_dirty: bool,
    pub viewport_ready: bool,
    pub wind_preview_unavailable: bool,
    pub saving: bool,
    pub undo_empty: bool,
    pub redo_empty: bool,
    pub deletion_busy: bool,
    pub focus_available: bool,
}

impl EditorActionAvailability {
    /// 只有正在确认的同一文档可以预约保存。切换标签后不能把旧手势的命令交给新标签。
    pub fn confirming_mesh(&self) -> bool {
        if let Some(document) = self.document { return document.mesh_confirming; }
        self.current_scene && !self.other_workspace && self.weights.is_none() && self.scene_mesh_committing
    }

    pub fn needs_save(&self) -> bool {
        if self.confirming_mesh() { return true; }
        if let Some(preset) = &self.preset { return preset.dirty; }
        if let Some(document) = self.document { return document.dirty; }
        self.weights.map_or(
            self.current_scene && !self.other_workspace && self.scene_dirty,
            WeightCommandStatus::dirty,
        )
    }

    pub fn preset_save_in_progress(&self) -> bool {
        self.preset.as_ref().is_some_and(|preset| preset.saving)
    }

    pub fn uses_weight_context(&self, action: EditorAction) -> bool {
        self.weights.is_some() && action.is_document_command()
    }

    pub fn uses_document_context(&self, action: EditorAction) -> bool {
        self.document.is_some() && action.is_document_command()
    }

    pub fn preset_save_tab(&self) -> Option<PresetWorkspaceTab> {
        self.preset.as_ref().map(|preset| preset.tab)
    }

    /// 顶栏事务与视口命令共享资格检查，新建、关闭、布局和设置沿用独立入口。
    pub fn supports(action: EditorAction) -> bool {
        action.is_document_command() || matches!(
            action,
            EditorAction::ViewPerspective
                | EditorAction::ViewTop
                | EditorAction::ViewFront
                | EditorAction::ViewSide
                | EditorAction::ToggleOrthographic
                | EditorAction::ToggleWindPreview
                | EditorAction::FocusSelected
                | EditorAction::FrameScene
        )
    }

    pub fn shortcut_action(action: EditorShortcutAction) -> Option<EditorAction> {
        match action {
            EditorShortcutAction::Save => Some(EditorAction::Save),
            EditorShortcutAction::Undo => Some(EditorAction::Undo),
            EditorShortcutAction::Redo => Some(EditorAction::Redo),
            EditorShortcutAction::FocusSelected => Some(EditorAction::FocusSelected),
            EditorShortcutAction::FrameScene => Some(EditorAction::FrameScene),
            _ => None,
        }
    }

    pub fn reason(&self, action: EditorAction) -> Option<&'static str> {
        if !Self::supports(action) {
            return None;
        }

        // 回收确认同时属于模态输入。场景命令优先显示具体事务原因，后台回收不占用其他文档。
        if self.deletion_busy && !self.other_workspace {
            return Some("场景回收事务尚未完成");
        }
        // 工作网格重读期间，历史必须等选区换代，保存可以直接使用已采用的草稿。
        let mesh_allows = self.mesh_reloading && action == EditorAction::Save
            || self.confirming_mesh() && action.is_document_command();
        if self.blocked || self.mesh_busy && !mesh_allows
            || (self.environment_save_only && (action != EditorAction::Save
            || self.other_workspace || self.preset.is_some() || self.document.is_some() || self.weights.is_some())) {
            return Some("请先结束当前弹窗或编辑操作");
        }
        if self.mesh_editing && !matches!(action, EditorAction::Save | EditorAction::Undo | EditorAction::Redo
            | EditorAction::ViewPerspective | EditorAction::ViewTop | EditorAction::ViewFront | EditorAction::ViewSide
            | EditorAction::ToggleOrthographic | EditorAction::ToggleWindPreview) {
            return Some("请先按 Tab 返回对象模式");
        }
        if let Some(preset) = &self.preset && action == EditorAction::Save {
            // 显式保存也可重建同路径地表源图，或初始化旧植被预设的备注。
            return preset.busy_reason;
        }
        // 直到对应的历史回执到达，含首次转换前的干净游标也可预约保存，撤销重做均不能抢跑。
        if self.confirming_mesh() && matches!(action, EditorAction::Undo | EditorAction::Redo) {
            return Some("正在确认网格修改");
        }
        if let Some(document) = self.document
            && self.uses_document_context(action)
        {
            return document.reason(action); // 画布、源码与交互预览使用同一文档保存点和历史。
        }
        if let Some(weights) = self.weights
            && self.uses_weight_context(action)
        {
            return weights.reason(action); // 中央 GLB 的权重事务不依赖地图草稿和地图历史。
        }
        if self.other_workspace {
            return Some("请先切换到场景页");
        }
        if !self.current_scene {
            return Some("尚未进入就绪场景");
        }
        match action {
            EditorAction::Save | EditorAction::Undo | EditorAction::Redo if self.saving => {
                Some("当前场景正在保存")
            }
            EditorAction::Save if !self.needs_save() => Some("当前场景没有未保存变更"),
            EditorAction::Undo if self.undo_empty => Some("当前场景没有可撤销操作"),
            EditorAction::Redo if self.redo_empty => Some("当前场景没有可重做操作"),
            EditorAction::ViewPerspective
            | EditorAction::ViewTop
            | EditorAction::ViewFront
            | EditorAction::ViewSide
            | EditorAction::ToggleOrthographic
            | EditorAction::ToggleWindPreview
            | EditorAction::FocusSelected
            | EditorAction::FrameScene
                if !self.viewport_ready =>
            {
                Some("场景视口尚未就绪")
            }
            EditorAction::FocusSelected if !self.focus_available => {
                Some("请先选择可聚焦的资产、水体或传送点")
            }
            EditorAction::ToggleWindPreview if self.wind_preview_unavailable => {
                Some("工程 3D 风摆预览需配套 SDK")
            }
            _ => None,
        }
    }
}

/// 场景适配器先核对绑定实体和修订，再把本帧的命令来源交给统一分派规则。
pub enum CommandSource {
    Button,
    Shortcut { local_owner: bool },
    AnimationTimeline { has_glb: bool },
    SceneTimeline { current: bool },
}

#[derive(Debug, PartialEq, Eq)]
pub enum CommandTarget {
    Preset(PresetWorkspaceTab),
    ConfirmingMesh,
    Document,
    Weights,
    Scene,
}

impl EditorActionAvailability {
    /// 命令被一个域认领后不再回落。即使该域本帧没有接收器，也不能误写场景。
    pub fn target(&self, action: EditorAction, source: CommandSource) -> Option<CommandTarget> {
        if !action.is_document_command() || self.reason(action).is_some() {
            return None;
        }
        let document = self.uses_document_context(action);
        let weights = self.uses_weight_context(action);
        match source {
            CommandSource::AnimationTimeline { has_glb: false } => return None,
            CommandSource::SceneTimeline { current }
                if !current || self.other_workspace || document || weights => return None,
            _ => {}
        }
        if action == EditorAction::Save && let Some(tab) = self.preset_save_tab() {
            return Some(CommandTarget::Preset(tab));
        }
        // 侧栏文本和原生插件可独占快捷键，顶栏仍按中央工作区分派。
        if !document && matches!(source, CommandSource::Shortcut { local_owner: true }) {
            return None;
        }
        if self.confirming_mesh() {
            return (action == EditorAction::Save).then_some(CommandTarget::ConfirmingMesh);
        }
        Some(if document {
            CommandTarget::Document
        } else if weights {
            CommandTarget::Weights
        } else {
            CommandTarget::Scene
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_timeline_and_local_shortcut_do_not_reach_the_scene() {
        let status = EditorActionAvailability { current_scene: true, scene_dirty: true, ..Default::default() };
        let save = |source| status.target(EditorAction::Save, source);
        assert_eq!(save(CommandSource::Button), Some(CommandTarget::Scene));
        assert_eq!(save(CommandSource::SceneTimeline { current: true }), Some(CommandTarget::Scene));
        assert_eq!(save(CommandSource::SceneTimeline { current: false }), None);
        assert_eq!(save(CommandSource::AnimationTimeline { has_glb: false }), None);
        assert_eq!(save(CommandSource::Shortcut { local_owner: true }), None);
    }

    #[test]
    fn pending_mesh_accepts_only_save_and_never_replays_history() {
        let status = EditorActionAvailability { current_scene: true, mesh_busy: true, scene_mesh_committing: true, ..Default::default() };
        assert_eq!(status.target(EditorAction::Save, CommandSource::Button), Some(CommandTarget::ConfirmingMesh));
        assert_eq!(status.target(EditorAction::Undo, CommandSource::Button), None);
        assert_eq!(status.target(EditorAction::Redo, CommandSource::Button), None);
    }
}
