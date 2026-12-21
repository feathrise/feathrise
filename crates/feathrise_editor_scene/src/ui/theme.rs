//! F12 与空工作台共用标准工作台色板；控件继续使用 UI 库语义色。

pub(crate) use feathrise_editor_ui::colors::*;
#[cfg(test)]
pub(crate) use feathrise_editor_workbench::theme::install;
#[cfg(test)]
pub(super) use feathrise_editor_workbench::theme::sync_editor_theme;
