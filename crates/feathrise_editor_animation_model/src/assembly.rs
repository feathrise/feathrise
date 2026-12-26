//! 根应用并列安装场景和动画，两边只通过原调度阶段、场景工厂和显式操作交接。

use crate::{media::{AssetPreviewWorkspace, SceneAnimationTarget}, host::AnimationProjectIdentity, request::PreviewRigAnimation, resources::AnimationEditorState, types::AnimationView};
use bevy::prelude::*;
use std::path::{Path, PathBuf};

/// 动画实现构造 BSN，宿主只拿已装箱的布局并挂到原有实体。
#[derive(Resource, Clone, Copy)]
pub struct AnimationScenes {
    pub inline_panel: fn() -> Box<dyn Scene>,
    pub timeline_dock: fn() -> Box<dyn Scene>,
    pub properties_host: fn() -> Box<dyn Scene>,
    pub binding_properties_host: fn() -> Box<dyn Scene>,
    pub material_slots: fn() -> Box<dyn Scene>,
}

/// 同一按钮在场景引用上负责定位源文件，在文件工作区直接展开其图元槽。
#[derive(Component, Clone, Copy, Default)]
pub struct MaterialSlotsButton;

/// 播放头和片段区间使用同一对输入。底栏的“帧”则移动所选关键帧。
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipFrameField { Frame, EndFrame }

/// 曲线图只借用轨道快照，按可见窗口采样，避免每帧复制整条轨道。
pub trait SceneCurveTrack: Send + Sync {
    fn sample_xyz(&self, path: &str, time: f32) -> [f32; 3];
    fn channel(&self, _path: &str) -> Option<&crate::data::Channel> { None }
    fn linear_neighbors(&self, _path: &str, _time: f32) -> Option<crate::data::Channel> { None }
    fn linear_rotation_key(&self, _index: usize) -> Option<(f32, Vec3)> { None }
}

pub struct SceneCurve {
    pub row: usize,
    pub path: &'static str,
    pub key_time: Option<f32>,
    pub start: f32,
    pub span: f32,
    pub track: std::sync::Arc<dyn SceneCurveTrack>,
}

/// 场景把当前片段投影给同一动画工作台。切换来源即撤回旧输入，选区和播放时钟仍留在各文档。
#[derive(Resource, Default)]
pub struct SceneTimelineHost {
    pub open: bool,
    pub editable: bool,
    pub identity: Option<u64>,
    pub can_reset: bool,
    pub can_create: bool,
    pub editing: bool,
    pub view: AnimationView,
    pub path: Option<&'static str>,
    pub curve: Option<SceneCurve>,
    pub can_step: [bool; 2],
    pub can_insert: bool,
    pub can_interpolate: bool,
    pub command: Option<SceneClipCommand>,
}

impl SceneTimelineHost {
    /// 共享按钮沿用原绑定字段，场景从高端分配代次，进入、退出和换片都会撤销旧按下。
    pub fn button_binding(&self) -> u64 { !self.identity.unwrap_or(0) }
}

pub enum SceneClipCommand {
    Create,
    Select(usize),
    Close,
    ResetPose,
    ToggleEditing,
    ToggleAutoKey,
    InsertPose,
    StepNode(bool),
    CycleInterpolation,
    KeyBatch(crate::data::key_edit::KeyBatch),
    SetCurveKey { time: f32, key: crate::data::Keyframe },
    Frame(ClipFrameField, f32),
    SetKeyFrame(f32),
    SetMaterial(usize, f32),
    Trim { start: f32, end: f32 },
    ScaleDuration(f32),
    Rename(String),
    Duplicate,
    Delete,
}

#[derive(Component, Clone, Copy, Default)]
pub struct AnimationDock;

#[derive(Component, Clone, Copy, Default)]
pub struct AnimationSplitter;

#[derive(Component, Clone, Copy, Default)]
pub struct AnimationTimelineClose;

/// 独立 GLB 属性的更多菜单为原新建动画按钮提供唯一挂载点。
#[derive(Component, Clone, Copy, Default)]
pub struct AnimationCreateClipMenu;

/// 场景解析放置实体和工作台归属，动画插件统一处理目标代次、动作选择和保存。
#[derive(Resource, Clone, Copy)]
pub struct AnimationOperations {
    pub mount: fn(&mut AssetPreviewWorkspace, &mut AnimationEditorState, SceneAnimationTarget) -> u64,
    pub release: fn(&mut AssetPreviewWorkspace, &mut AnimationEditorState),
    pub rebind: fn(&mut AssetPreviewWorkspace, &mut AnimationEditorState, Entity, Mat4),
    pub select: fn(&mut AnimationEditorState, PreviewRigAnimation, PathBuf),
    pub save: fn(&mut AnimationEditorState, &Path, Option<&AnimationProjectIdentity>) -> Result<(), String>,
}

#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnimationSystems {
    ProjectTimeline,
    Input,
    Drive,
    Preview,
    Presentation,
}
