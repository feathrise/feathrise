//! 文档界面与业务共享同一稳定契约，不创建重复组件身份。
pub(crate) use feathrise_editor_documents_model::components::*;

/// 正文和共享控件都绑定文档代次、标签与修订，避免切回同一路径后误用旧输入。
#[derive(Clone, PartialEq)]
pub(super) struct TextTarget {
    pub key: super::types::SourceKey,
    pub revision: u64,
    pub tab: Option<u64>,
    pub mode: super::types::ViewMode,
}

/// 随顶栏手势冻结编辑目标。场景和权重也要参与比对，否则切页会继承旧按下。
#[derive(bevy::prelude::Component, Clone, Default, PartialEq)]
pub(crate) struct SharedDocumentTarget {
    pub(super) text: Option<TextTarget>,
    pub(super) glb: Option<(Option<u64>, u64, usize)>, // GLB 标签、动作源代与历史游标。
    pub(super) preset_tab: Option<feathrise_editor_core::PresetWorkspaceTab>,
    pub(super) weights: Option<(feathrise_editor_animation_model::resources::ModelEditOwner, u64)>,
    pub(super) scene: Option<(feathrise_scene_content::SceneId, u64)>,
}
