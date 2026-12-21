//! 提示沿用按钮的原动作身份；文案与键位来源不参与业务分派。

use feathrise_editor_core::EditorShortcutAction;

pub(crate) use feathrise_editor_scene_model::workbench::{TooltipPositioned, TooltipAction};

pub(super) struct TooltipCopy {
    pub(super) title: &'static str,
    pub(super) description: &'static str,
    pub(super) shortcut: Option<EditorShortcutAction>,
    pub(super) fixed_key: Option<&'static str>,
}
