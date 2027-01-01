//! 动画编辑器与场景宿主共享的数据和预览边界，具体系统由动画插件注册。

pub mod assembly;
pub mod constants;
pub use feathrise_editor_glb_edit::data;
pub mod edit_mode;
pub mod gizmo;
pub mod host;
pub mod media;
pub mod motion;
pub mod mounted;
pub mod preview;
pub mod recovery;
pub mod request;
pub mod resources;
pub mod retarget;
pub use feathrise_editor_glb_edit::rig;
pub mod skeleton;
pub mod surface;
pub mod types;
pub mod view_math;

// 依赖会话的用例放在会话一侧，纯文档测试不反向载入编辑器。
#[cfg(test)]
mod document_tests;
