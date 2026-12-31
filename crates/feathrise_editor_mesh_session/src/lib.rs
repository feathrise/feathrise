//! 三个网格入口只提供已核验的画面和文档身份。选区、手势及任务在本插件内统一推进。
use bevy::prelude::*;
use feathrise_editor_scene_model::mesh_session::{
    MeshEditState, MeshElementKind, MeshIssue, input::MeshSessionOps, jobs, native_source,
    resources, selection, types, types::{MeshEditAction, MeshSurfaceAction, UvAction, UvMode},
};

mod box_selection;
mod input;
mod mesh_geometry;
mod modeling;
mod paint;
mod surface;
mod modifiers;
pub use modifiers::evaluate as evaluate_mesh_modifiers;
mod operation_preview;
mod selection_geometry;
mod uv_input;
mod uv_preview;
use box_selection::BoxSelectionTools;
use selection_geometry::SelectElements;

/// 场景集成回归可直接驱动真实选区逻辑，普通构建仅开放插件入口。
#[cfg(feature = "test-support")]
pub mod test_support {
    pub use super::{box_selection::BoxSelectionTools, mesh_geometry::{boundary_record, selection_center},
        selection_geometry::SelectElements};
}

const SESSION_OPS: MeshSessionOps = MeshSessionOps {
    sync_uv: uv_preview::sync,
    dispatch: input::active::dispatch,
    interrupt: input::interrupt::interrupt,
    resume_pick: input::interrupt::resume_pick,
};

pub struct MeshSessionPlugin;
impl Plugin for MeshSessionPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(SESSION_OPS);
    }
}
