//! 根应用注册私有实现；场景宿主仅链接稳定函数表，常用表单修改不传播回宿主。
use super::{host::SurfaceEditorHost, layers::{SurfaceAuthoringSnapshot, SurfaceBrush}, resources::SurfacePresetEditorState, system_params::*};
use bevy::prelude::*;
use feathrise_editor_core::{PresetWorkspaceState, PresetWorkspaceTab};
#[derive(Resource, Clone, Copy)]
pub struct SurfaceEditorExtension {
    pub buttons: fn(&mut dyn SurfaceEditorHost, &mut PresetWorkspaceState, Option<(Entity, &str)>, ButtonsParams),
    pub text: fn(bool, bool, &mut PresetWorkspaceState, TextParams),
    pub persistence: fn(&mut dyn SurfaceEditorHost, &mut PresetWorkspaceState, PersistenceParams),
    pub panel: fn(Option<&str>, PanelParams),
    pub badge: fn(&PresetWorkspaceState, BadgeParams),
    pub styles: fn(Option<&str>, &PresetWorkspaceState, StylesParams),
    pub spawn: fn(
        &mut Commands,
        Entity,
        &Handle<Font>,
        &SurfacePresetEditorState,
        PresetWorkspaceTab,
    ) -> bool,
}

/// 画布写入独立于预设表单。删层只按层读取一次锁定状态，笔刷每次落印跨一次插件边界。
#[derive(Resource, Clone, Copy)]
pub struct SurfaceLayerWrites {
    pub remove_layer: fn(&SurfaceAuthoringSnapshot, usize, &dyn Fn(&str) -> (bool, bool))
        -> Result<SurfaceAuthoringSnapshot, String>,
    pub materialize: fn(&SurfaceAuthoringSnapshot) -> Result<SurfaceAuthoringSnapshot, String>,
    pub paint: fn(SurfaceBrush<'_>) -> Result<bool, String>,
    // 只把后台计算交给地表插件。场景会话仍独占画布、撤销和换代后的采用权。
    pub paint_puddles: fn(&mut [u8], [u32; 2], [f32; 2], [f32; 2], Vec3, crate::puddles::PuddleSample) -> bool,
    pub puddle_preview: fn(&[u8], [u32; 2]) -> Result<Image, String>,
}
