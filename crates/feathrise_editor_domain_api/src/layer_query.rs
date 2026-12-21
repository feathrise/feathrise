//! 领域快照只能参与本次取景的候选查询，后台工作不借用工作台资源。
use crate::scene_interaction::SceneInteractionSnapshot;
use bevy::{prelude::Resource, tasks::Task};
use feathrise_editor_scene_model::selection::query::{Canvas,Identity,Request,LayerCandidate};
use feathrise_editor_surface_model::vegetation::VegetationCompiler;
use std::{collections::BTreeSet, sync::Arc};

pub struct PickBatch {
    pub key: Identity,
    pub request: Request,
    pub canvas: Canvas,
    pub hidden_vegetation: Option<Arc<BTreeSet<String>>>,
    pub asset: Option<Arc<SceneInteractionSnapshot>>,
    pub compiler: Option<VegetationCompiler>,
}

pub type PickResult = (Identity, Request, Vec<LayerCandidate>);

#[derive(Resource)]
pub struct LayerQuery(pub fn(PickBatch) -> Task<PickResult>);
