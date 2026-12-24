//! 工具栏、参数控件与场景会话之间只传递命令和控件标记。
use crate::tools::MeshEditAction;
use bevy::{prelude::*, ui_widgets::{Slider, SliderPrecision, SliderStep, SliderThumb, TrackClick}};
use feathrise_editor_core::viewport::ViewportHost;

/// 两个工作区在创建画布时立即挂载相同的工具栏，UV 和材质面板复用同一按钮。
pub struct Toolbar {
    pub spawn: fn(&mut ChildSpawnerCommands, &Handle<Font>, ViewportHost),
    pub button: fn(&mut ChildSpawnerCommands, &Handle<Font>, &str, MeshEditAction, f32, bool, bool),
}

#[derive(Component)]
pub struct MeshEditToolbarRoot;

#[derive(Component, Clone, Copy)]
pub struct MeshEditButton(pub MeshEditAction);

#[derive(Component)]
pub struct MeshEditToggleCaption;

#[derive(Component)]
pub struct PrecisionAxis(pub usize);

#[derive(Component)]
pub enum MeshEditInfo {
    Selection,
    PrecisionControls,
    PrecisionPosition,
    JoinControls,
    TopologyControls,
    ModifierControls,
    ModifierCaption,
    OperandCaption,
    ModifierSteps,
    SolidifyCaption,
    BevelCaption,
    ArrayCaption,
    InspectionControls,
    InspectionCaption,
    AdjustmentControls,
    AdjustmentCaption,
    DynamicLabel(MeshEditAction),
    JoinDegrees,
    JoinCounts,
    Source,
    SurfaceMaterial,
    SurfaceSource,
    UvStatus,
    UvThumbnail,
    UvTools,
    UvSummary,
    UvHint,
    SurfacePreview,
    NodePanel,
    NodeStatus,
    PaintPanel,
    PaintStatus,
    ToggleIcon(bool),
}

#[derive(Component)]
pub struct MeshEditOnly;

#[derive(Component)]
pub struct MeshMoveOnly;

#[derive(Component)]
pub struct MeshAdvancedToggle;

#[derive(Component)]
pub struct MeshAdvancedMenuRoot;

#[derive(Component)]
pub struct MeshSubdivisionControls;

#[derive(Component)]
pub struct MeshSubdivisionValue;

#[derive(Component)]
#[require(Slider { track_click: TrackClick::Snap, ..default() }, SliderStep(1. / 180.), SliderPrecision(4))]
pub struct AngleTrack;

#[derive(Component)]
#[require(SliderThumb)]
pub struct AngleThumb;
