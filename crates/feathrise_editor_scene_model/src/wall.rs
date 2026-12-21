//! 场景只持有不可变围墙路线。预览和后台生成使用同一份已按连接点压缩的排布。
use crate::viewport::plane_pointer::SceneEditorBrushGizmos;
use bevy::prelude::*;
use feathrise_scene_content::{BuildingPresetDescriptor, ScenePlacementRecord};
use std::sync::Arc;

#[derive(Clone)]
pub struct Module {
    pub preset: Arc<BuildingPresetDescriptor>,
    pub incoming: Vec3,
    pub yaw: f32,
    pub length: f32,
    pub kind: String,
}

pub type WallCandidate = (ScenePlacementRecord, Option<Arc<BuildingPresetDescriptor>>);

/// 确认前按连续区段绘制，确认后才在原地基任务中展开成独立的建筑记录。
pub trait WallPlan: Send + Sync {
    fn count(&self) -> usize;
    fn end(&self, first: Vec3) -> Vec3;
    fn guide(&self, first: Vec3, point: Vec3, wall: &Module) -> Option<(Vec3, Vec3)>;
    fn nearest(&self, point: Vec3) -> Option<(usize, f32)>;
    fn draw(&self, gizmos: &mut Gizmos<SceneEditorBrushGizmos>);
    fn candidates(&self, prefix: &str) -> Result<Vec<WallCandidate>, String>;
}

#[derive(Resource, Clone, Copy)]
pub struct WallPlanner {
    pub resolve: fn(&BuildingPresetDescriptor, Option<&str>) -> Option<Module>,
    pub build: fn(&[Vec3], &Module, Option<(&Module, usize, f32)>) -> Result<Arc<dyn WallPlan>, String>,
}
