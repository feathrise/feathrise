//! 动画面板唯一的片段、姿势及数值控件，用会话修订核对实际编辑目标。

use bevy::prelude::*;

#[cfg(test)]
pub(super) use feathrise_editor_animation_model::constants::CHANNEL_SLOTS;

#[derive(Component, Clone, Copy, Default)]
pub struct AnimationPanel;

pub(super) use feathrise_editor_animation_model::assembly::AnimationTimelineClose;

#[derive(Component, Clone, Copy, Default)]
pub(super) enum AnimationWriteControls {
    #[default]
    Clip,
    History, // 撤销唯一动作后仍可重做或保存。
    Skeleton, // 仅直接编辑 GLB 骨架，场景摆放轨道与重定向模型不借用它的骨长。
    SkeletonTools,
    AutoFootLock,
    PoseLibrary,
    JointLimit,
    RigPanel,
    MixPanel,
    QualityPanel,
    SourceTools, // 试播时仅展示组合轨道，不显示源动作的姿势和帧范围。
    ModelClipMenu,
    RigButton(RigAction),
    MorphTrack,
    MorphValues,
}

/// 动作来源的切换和模型绑定仍由当前原文件预览提供。
#[derive(Component, Clone, Copy, Default)]
pub(super) struct AnimationDirectSourceControls;

#[derive(Component, Clone, Copy, Default)]
pub(super) struct ClipNavigation;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LibraryAction { Previous, Next, Save, Apply, Copy, Paste, Rename, Delete, Refresh }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RigAction {
    Toggle, Previous, Next, Controller, SetNode, SetTarget, SetPole, ClearPole, Kind, Enabled,
    Axis, Translation, Rotation, Scale, Add, Apply, Reset, Remove, Bake, Colliders, ClearEnd,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RigField { Weight, Length, Stiffness, Damping, Radius }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MixAction {
    Previous, Next, Add, Remove, Raise, Lower, PreviousSource, NextSource,
    Loop, Mask, Invert, FullBody, Preview, Bake, Close,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MixField { Start, Duration, InPoint, OutPoint, Speed, Weight, FadeIn, FadeOut }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QualityAction { Previous, Next, Locate, Preview, Confirm, Cancel, Close }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AnimationAction {
    CreateClip,
    CreateMorphTrack,
    PreviousMorphTarget,
    NextMorphTarget,
    ToggleEditing,
    CloseTimeline,
    PreviousClip,
    NextClip,
    #[default]
    TogglePlayback,
    ToggleLoop,
    Reload,
    Undo,
    Redo,
    InsertKey,
    DeleteKey,
    CycleInterpolation,
    PreviousBone,
    NextBone,
    SelectPose,
    MovePose,
    RotatePose,
    ScalePose,
    TransformPose,
    ToggleIk,
    LockFoot,
    AutoFootLock,
    MirrorPose,
    ToggleSkeletonTools,
    TogglePoseLibrary,
    ToggleMotionPath,
    ToggleOnion,
    ToggleJointLimit,
    Hinge(usize),
    ClearJointLimit,
    KeyJointLimit,
    Library(LibraryAction),
    Rig(RigAction),
    Mix(MixAction),
    Quality(QualityAction),
    InsertPose,
    ToggleAutoKey,
    ResetPose,
    BindSelectedModel,
    UnbindModel,
    CopyKeys,
    PasteKeys,
}

impl AnimationAction {
    /// 文件和场景按各自的片段目录导航，按钮可用性和实际执行共用边界判断。
    pub(super) fn adjacent_clip(self, index: usize, count: usize) -> Option<usize> {
        if index >= count { return None; }
        match self {
            Self::PreviousClip => index.checked_sub(1),
            Self::NextClip => (index + 1 < count).then_some(index + 1),
            _ => None,
        }
    }

    pub(super) fn pose_tool(self) -> Option<super::types::PoseTool> {
        use super::types::PoseTool;
        Some(match self {
            Self::SelectPose => PoseTool::Select,
            Self::MovePose => PoseTool::Move,
            Self::RotatePose => PoseTool::Rotate,
            Self::ScalePose => PoseTool::Scale,
            Self::TransformPose => PoseTool::Transform,
            _ => return None,
        })
    }
}

#[derive(Component, Clone, Copy, Default)]
pub struct AnimationButton {
    pub action: AnimationAction,
    pub binding: u64,
}

/// 添加轨道的按钮同时冻结场景树选区，防止换节点后的迟到点击写入错误对象。
#[derive(Component, Clone, Copy, Default)]
pub(super) struct MorphTrackTarget(pub Option<(u64, usize)>);

#[derive(Component, Clone, Copy, Default)]
pub(super) enum AnimationLabel {
    #[default]
    Clip,
    ClipParameters,
    ClipSummary,
    PoseSummary,
    RigSummary,
    MixSummary,
    QualitySummary,
    Status,
    Bone,
    Model,
    MorphTarget,
    Hint,
    Interpolation,
    Button(AnimationAction),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AnimationNumericField {
    #[default]
    Frame,
    Range(feathrise_editor_animation_model::assembly::ClipFrameField),
    Color(usize),
    Roughness,
    MorphWeight,
    OnionStep,
    FootStride,
    MinAngle,
    MaxAngle,
    Rig(RigField),
    Mix(MixField),
}

impl AnimationNumericField {
    /// 只有匹配的材质轨道才能显示并接收对应数值，切回变换轨时立即撤销绑定。
    pub(super) fn material_axis(self, path: Option<&str>) -> Option<usize> {
        match (self, path) {
            (Self::Color(axis), Some("baseColorFactor")) if axis < 3 => Some(axis),
            (Self::Roughness, Some("roughnessFactor")) => Some(0),
            _ => None,
        }
    }

    /// 当前帧和结束帧属于片段，暂停播放后的最后一次时钟更新不能使输入失效。
    /// 键时间与材质输入还依赖所选轨道、键和播放头，必须按更细的身份核对。
    pub(super) fn scene_binding(self, scene: &feathrise_editor_animation_model::assembly::SceneTimelineHost) -> u64 {
        if matches!(self, Self::Range(_)) { scene.button_binding() } else { scene.view.binding }
    }
}

#[derive(Component, Clone, Copy, Default)]
pub(super) struct AnimationNumericSlot(pub AnimationNumericField);

#[derive(Component, Clone, Copy, Default)]
pub struct AnimationNumericInput {
    pub field: AnimationNumericField,
    pub binding: u64,
}

#[derive(Component)]
pub(super) struct BoundModel(pub usize);
