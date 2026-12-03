//! 文档界面与业务共享同一稳定契约，不创建重复组件身份。
pub(crate) use feathrise_editor_documents_model::components::*;

/// 公共工具栏绑定当前文档、GLB 动作源或预设标签；切标签或重载换代会作废已经按下的旧手势。
#[derive(bevy::prelude::Component, Clone, Default, PartialEq)]
pub(super) struct SharedDocumentTarget {
    pub(super) ui_layout: Option<super::types::SourceKey>,
    pub(super) visual_document: Option<super::types::SourceKey>,
    pub(super) glb: Option<(Option<u64>, u64)>, // GLB 标签及动作源代，侧栏没有中央标签。
    pub(super) preset_tab: Option<crate::ui::vegetation_preset_editor::PresetWorkspaceTab>,
}
