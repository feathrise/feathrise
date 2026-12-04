//! 显式验收唯一资源；保留有限工作阶段与证据，不拥有领域草稿或文件保存实现。

use super::types::{AuthoringReport, Phase, Pulse};
#[cfg(feature = "validation")]
use super::domains::TileGesture;
#[cfg(feature = "validation")]
use super::layout::LayoutCapture;
#[cfg(feature = "validation")]
use feathrise_editor_scene::game_authoring::scene_api::validation::{ActiveSurfaceMaterial, SurfaceTreeStartup};
use bevy::prelude::Resource;
use std::time::Instant;

#[cfg(feature = "validation")]
pub(super) struct SurfaceSaveTiming {
    pub(super) clicked: Instant,
    pub(super) material_before: ActiveSurfaceMaterial,
}

/// 仅验收入口安装；正常编辑器不构造此资源，也没有自动改作者内容的系统。
#[derive(Resource)]
pub(crate) struct NativeAuthoringValidation {
    pub(super) report: AuthoringReport,
    pub(super) edit: bool,
    pub(super) marker: String,
    pub(super) phase: Phase,
    pub(super) index: usize,
    pub(super) tab: Option<u64>,
    pub(super) pulse: Option<Pulse>,
    #[cfg(feature = "validation")]
    pub(super) tile_gesture: Option<TileGesture>,
    #[cfg(feature = "validation")]
    pub(super) layout_capture: Option<LayoutCapture>,
    #[cfg(feature = "validation")]
    pub(super) surface_tree_startup: Option<SurfaceTreeStartup>,
    #[cfg(feature = "validation")]
    pub(super) surface_paint: bool,
    #[cfg(feature = "validation")]
    pub(super) measure_surface_save: bool,
    #[cfg(feature = "validation")]
    pub(super) surface_save_timing: Option<SurfaceSaveTiming>,
    pub(super) started: Instant,
    pub(super) phase_frames: u16,
}
