//! 空气墙借用当前场景文档和视口。辅助面缓存与碰撞捕获由空气墙插件独立管理。

mod pose;

use bevy::{ecs::system::SystemParam, prelude::*};
use feathrise_scene_content::{SceneBoundariesAsset, SceneBoundaryPath, SceneId};
use feathrise_scene::DynamicSceneBoundaryOverride;
use crate::viewport::{SceneEditorViewportState, plane_pointer::SceneEditorBrushGizmos};

pub use pose::{BoundaryPose, BoundaryShape};

#[derive(Component)]
pub struct BoundaryFace;

#[derive(SystemParam)]
pub struct BoundaryDraw<'w, 's> {
    pub commands: Commands<'w, 's>,
    pub meshes: ResMut<'w, Assets<Mesh>>,
    pub materials: ResMut<'w, Assets<StandardMaterial>>,
    pub nodes: Query<'w, 's, (&'static mut Transform, &'static mut Visibility, &'static mut Mesh3d), With<BoundaryFace>>,
    pub gizmos: Gizmos<'w, 's, SceneEditorBrushGizmos>,
}

/// 只借用当前帧已经通过身份检查的引用。不会为了插件边界深拷贝墙体点集。
pub struct BoundaryFrame<'a> {
    pub document: Option<&'a SceneBoundariesAsset>,
    pub revision: u64,
    pub viewport: Option<&'a SceneEditorViewportState>,
    pub sketch: Option<&'a SceneBoundaryPath>,
    pub cursor_segment: Option<([f32; 2], [f32; 2])>,
    pub show_all: bool,
    pub selected: Option<usize>,
    pub hovered: Option<usize>,
    pub moving: Option<&'a (Handle<Mesh>, Transform)>,
    pub pose: &'a dyn Fn(usize, &SceneBoundaryPath) -> Option<BoundaryPose>,
    pub outline: &'a mut Vec<Entity>,
}

#[derive(Resource)]
pub struct BoundaryPreview(
    pub Box<dyn FnMut(BoundaryFrame<'_>, BoundaryDraw<'_, '_>) + Send + Sync>,
);

/// F12未保存边界覆盖最近一次发布身份，稳定帧不重复写运行时资源。
#[derive(Resource, Default)]
pub struct BoundaryLiveOverrideState {
    /// 最近发布或清除的场景身份。
    pub scene_id: Option<SceneId>,
    /// 最近发布的作者边界修订。
    pub revision: u64,
    /// true表示正式动态场景当前由F12内存草稿接管。
    pub active: bool,
}

/// 同一场景文档在撤销、重开、保存时仍沿用自己的驻留身份。
#[derive(Resource)]
pub struct BoundaryOverride(
    pub Box<dyn FnMut(Option<&SceneId>, u64, Option<&SceneBoundariesAsset>, bool,
        ResMut<'_, BoundaryLiveOverrideState>, ResMut<'_, DynamicSceneBoundaryOverride>) + Send + Sync>,
);

/// 非当前玩法场景只核对完整作者文档。已发布的同修订覆盖可直接复用。
pub struct BoundaryCheck<'a> {
    pub scene_id: &'a SceneId,
    pub revision: u64,
    pub bounds: Rect,
    pub document: &'a SceneBoundariesAsset,
    pub source: Option<&'a DynamicSceneBoundaryOverride>,
}

#[derive(Resource)]
pub struct BoundaryValidation(
    pub Box<dyn FnMut(BoundaryCheck<'_>) -> std::task::Poll<Result<(), String>> + Send + Sync>,
);
