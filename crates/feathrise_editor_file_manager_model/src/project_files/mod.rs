//! 工程文件的完整目录、浏览历史和后台请求身份，与 assets 目录分开校验。
pub mod resources;
pub mod types;

pub use resources::EditorProjectFileCatalog;
pub use types::{ProjectFileIdentity, ProjectFileNavigation};
