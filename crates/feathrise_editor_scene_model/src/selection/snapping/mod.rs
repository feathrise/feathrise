//! 光标冻结真实地形、作者修订与偏好。网格绘制和吸附算法由选择插件安装。
mod target;
pub mod types;
pub use target::{DomainGroundTarget, GroundCursorTarget};
pub use types::{MeshSnapKey, ObjectSnapIdentity};

use bevy::{camera::visibility::RenderLayers, gizmos::config::GizmoConfigStore, prelude::*};
use feathrise_editor_core::{EditorSnapSettings, EditorTranslationSnap};

#[derive(Default, Reflect, GizmoConfigGroup)]
pub struct EditorGridGizmos;

#[derive(Default, Reflect, GizmoConfigGroup)]
pub struct EditorGridOutlineGizmos;

pub fn configure_grid(mut store: ResMut<GizmoConfigStore>) {
    let (config, _) = store.config_mut::<EditorGridGizmos>();
    config.line.width = 2.0; // 仅保留真实落点十字的清晰芯线；参考网格独立使用GPU细线。
    config.line.perspective = false;
    config.depth_bias = -1.0; // 真实落点十字需越过起伏地面前置显示；只改绘制深度，不抬高真实吸附落点。
    config.render_layers = RenderLayers::layer(crate::viewport::SCENE_EDITOR_BRUSH_RENDER_LAYER);
    let (outline, _) = store.config_mut::<EditorGridOutlineGizmos>();
    outline.line.width = 3.5;
    outline.line.perspective = false;
    outline.depth_bias = -0.98; // 分离两层深度，正交时也留足间距；配合深度写入稳定常规编辑范围的浅芯与深边。
    outline.render_layers = RenderLayers::layer(crate::viewport::SCENE_EDITOR_BRUSH_RENDER_LAYER);
}

pub struct GridMarker {
    pub snap: EditorSnapSettings,
    pub frozen: Option<EditorTranslationSnap>,
    pub selected: Option<Vec3>,
    pub control: bool,
    pub building: bool,
    pub building_step: f32,
    pub point: Vec3,
}
