//! 编辑会话持有的网格、选区、工具与在途候选。文档归属和最终写回仍由各自的作者事务负责。
pub mod input;
mod lifecycle;
pub mod jobs;
pub mod material_nodes;
pub mod modeling;
pub mod native_source;
pub mod paint;
pub mod resources;
pub mod surface;
pub mod types;
pub mod uv_input;
pub mod uv_preview;

pub use feathrise_editor_mesh_model::{geometry as mesh_geometry, quality, quality::Issue as MeshIssue,
    selection, tools::*, MeshElementKind};
pub use resources::MeshEditState;
pub use uv_preview::MeshUvPreview;
pub mod selection_geometry {
    pub use feathrise_editor_mesh_model::{gesture::{PickElement, SelectionTransform},
        selection_geometry::{PendingSelection, PickSequence, SelectionGeometry, SelectionInput}};
}
