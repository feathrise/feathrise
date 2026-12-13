//! GLB 专属片段、姿势及数值控件，用会话修订核对实际编辑目标。

use bevy::prelude::*;

#[cfg(test)]
pub(super) use feathrise_editor_animation_model::constants::CHANNEL_SLOTS;

#[derive(Component, Clone, Copy, Default)]
pub struct AnimationPanel;

#[derive(Component, Clone, Copy, Default)]
pub(super) struct AnimationTimelineClose;

#[derive(Component, Clone, Copy, Default)]
pub struct AnimationPoseToolbar;

#[derive(Component, Clone, Copy, Default)]
pub(super) enum AnimationWriteControls {
    #[default]
    Clip,
    History, // 撤销唯一动作后仍可重做或保存。
    MorphTrack,
    MorphValues,
}

/// 动作来源的切换和模型绑定仍由当前原文件预览提供。
#[derive(Component, Clone, Copy, Default)]
pub(super) struct AnimationDirectSourceControls;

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
    Save,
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
    InsertPose,
    ToggleAutoKey,
    ResetPose,
    BindSelectedModel,
    UnbindModel,
    CopyKeys,
    PasteKeys,
}

impl AnimationAction {
    pub(super) fn pose_tool(self) -> Option<super::types::PoseTool> {
        use super::types::PoseTool;
        Some(match self {
            Self::SelectPose => PoseTool::Select,
            Self::MovePose => PoseTool::Move,
            Self::RotatePose => PoseTool::Rotate,
            Self::ScalePose => PoseTool::Scale,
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
pub(super) struct AnimationChannelFooter;

#[derive(Component, Clone, Copy, Default)]
pub(super) enum AnimationLabel {
    #[default]
    Clip,
    ClipParameters,
    ClipSummary,
    Status,
    Bone,
    Model,
    MorphTarget,
    Hint,
    Channel,
    Interpolation,
    Button(AnimationAction),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AnimationNumericField {
    #[default]
    Frame,
    Value(usize),
    MorphWeight,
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
