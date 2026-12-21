//! 共享表面、实例来源、候选槽与显示回执。标签、历史和同源广播留在文档适配器中。

pub mod candidate_asset;
pub mod candidate_lifecycle;
pub mod group_watch;
pub mod instance_scan;
pub mod mesh_equivalence;
pub mod subassets;
mod builtin_source;
mod components;
mod operations;
pub mod primitive_copy;
mod surfaces;

#[cfg(any(test, feature = "test-support"))]
pub mod test_glb;

pub use candidate_lifecycle::Gesture;
pub use components::SceneMember;
pub use feathrise_editor_animation_model::surface::{CandidateSource, NodeSurfaceCandidate, NodeSurfaceGroup};
pub use feathrise_scene_core::mesh_asset_versions;
pub use operations::*;
pub use primitive_copy::{CandidatePrimitive, PrimitiveAssembler, PrimitiveCopy};
pub use surfaces::*;

pub const BUDGET: usize = 128;
pub const COMPARISON_BYTES_PER_FRAME: usize = 256 * 1024;
