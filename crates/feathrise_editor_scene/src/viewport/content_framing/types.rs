//! 一次内容取景的有界捕获票据；大块只持有Arc，完成前不改变相机。
use bevy::{prelude::*, tasks::Task};
use feathrise_scene_content::{SceneId};
use feathrise_scene_core::residency::ResidentSceneToken;

pub(super) use feathrise_editor_scene_model::selection::framing::*;
#[derive(Clone, PartialEq)]
pub(super) struct Identity {
    pub scene_id: SceneId,
    pub revision: u64,
    pub terrain_revision: u64,
    pub token: Option<ResidentSceneToken>,
    pub index_revision: u64,
    pub content_revision: [u64; 4], // 热重载可原位复用Entity，必须同时核对运行时采用代次。
    pub content_layers: bevy::camera::visibility::RenderLayers, // 应用取景资格变更后旧捕获与后台结果同样失效。
    pub camera: (Vec3, f32, f32, f32, UVec2, bool),
}

pub(super) struct Scan {
    pub identity: Identity,
    pub cursor: usize,
    pub bounds: Option<Bounds>,
    pub sources: Vec<SparseSource>,
    pub capturing: bool,
}

#[derive(Default)]
pub(crate) struct ContentFraming {
    pub(super) scan: Option<Scan>,
    pub(super) running: Option<Identity>,
    pub(super) task: Option<Task<Result<Option<Bounds>, String>>>,
    pub(super) requested: bool,
    pub(super) refocus: bool,
}
