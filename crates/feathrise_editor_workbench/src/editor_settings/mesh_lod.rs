//! 全局静态网格LOD的常规设置卡；专业数值控件与原唯一自动保存链共享。

pub mod components;
pub mod scene;
pub mod systems;

pub use components::MeshLodField;
pub(super) use scene::panel;
pub use systems::{LodInput, LodPresentation, handle_mesh_lod_inputs, setup_mesh_lod_inputs, sync_mesh_lod_inputs};
