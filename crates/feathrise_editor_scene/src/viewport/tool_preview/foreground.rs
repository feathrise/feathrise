//! 场景与动画、网格工具绑定同一前景资源。生产入口由宿主并列安装视口插件。

pub(crate) use feathrise_editor_animation_model::gizmo::{foreground::Canvas, resources::Foreground};

#[cfg(test)]
#[path = "foreground_tests.rs"]
mod tests;
