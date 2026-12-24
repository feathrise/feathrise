//! 选区、工具和指针各处理一次。文档操作在本帧结束前交回唯一持有者。
pub(crate) mod active;
pub(crate) mod interrupt;
mod actions;
mod motion;
mod picking;
mod precision;

use super::{
    BoxSelectionTools, MeshEditState, SelectElements, modeling::Modeling, uv_input::UvTools,
    mesh_geometry::*, jobs::{IMMEDIATE_VERTICES, JobKind, Prepared},
    selection::MeshSelection, selection_geometry::SelectionTransform, types::*,
};
use bevy::prelude::*;
use feathrise_editor_animation_model::gizmo::handles::pick_placement_handle;
use feathrise_editor_core::viewport::ViewportMode;
use feathrise_editor_mesh_model::{SubdivisionOptions, gesture::Intent};
use feathrise_editor_scene_model::mesh_session::{input::{DocumentAction, Interaction, PreviewWorld, Ready, SurfaceCommit}, uv_input::Pointer};
use std::sync::{Arc, atomic::AtomicBool};
use super::native_source::NativeOrigin;
