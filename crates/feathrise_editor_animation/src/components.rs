//! 动作编辑器的固定槽位和冻结交互身份；翻页只改绑定，不重建输入实体。

use bevy::prelude::*;

pub(super) use feathrise_editor_animation_model::constants::{KEY_SLOTS, RULER_TICK_WIDTH};
#[cfg(test)]
pub(super) use feathrise_editor_animation_model::constants::CHANNEL_SLOTS;

#[derive(Component, Clone, Copy, Default)]
pub struct AnimationPanel;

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
    PreviousClip,
    NextClip,
    FirstFrame,
    PreviousFrame,
    PreviousKey,
    #[default]
    TogglePlayback,
    NextFrame,
    NextKey,
    LastFrame,
    ToggleLoop,
    Save,
    Reload,
    Undo,
    Redo,
    ToggleFps,
    CycleSpeed,
    PreviousChannelPage,
    NextChannelPage,
    InsertKey,
    DeleteKey,
    CycleInterpolation,
    FitTimeline,
    ZoomIn,
    ZoomOut,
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
pub struct AnimationTrack {
    pub binding: u64,
    /// None为帧尺；有行号时支持关键帧拾取、拖动和跨行框选。
    pub row: Option<usize>,
}

#[derive(Component, Clone, Copy, Default)]
pub(super) struct AnimationSelectionBox(pub usize);

#[derive(Component, Clone, Copy, Default)]
pub struct AnimationChannelButton {
    pub slot: usize,
    pub binding: u64,
    pub index: Option<usize>,
    pub group: Option<usize>,
}

#[derive(Component, Clone, Copy, Default)]
pub(super) struct AnimationChannels;

#[derive(Component, Clone, Copy, Default)]
pub(super) struct AnimationChannelContent;

#[derive(Component, Clone, Copy, Default)]
pub(super) struct AnimationChannelRows;

#[derive(Component, Clone, Copy, Default)]
pub(super) struct AnimationChannelFooter;

#[derive(Component, Clone, Copy, Default)]
pub struct AnimationKeyButton {
    pub row: usize,
    pub slot: usize,
    pub binding: u64,
    pub channel: Option<usize>,
    pub index: Option<usize>,
}

#[derive(Component, Clone, Copy, Default)]
pub(super) struct AnimationRow(pub usize);

#[derive(Component, Clone, Copy, Default)]
pub(super) struct AnimationPlayhead;

#[derive(Component, Clone, Copy, Default)]
pub(super) struct AnimationRulerTick(pub usize);

#[derive(Component, Clone, Copy, Default)]
pub(super) enum AnimationLabel {
    #[default]
    Clip,
    ClipParameters,
    Time,
    Pages,
    Status,
    Bone,
    Model,
    MorphTarget,
    Hint,
    Disclosure(usize),
    Channel(usize),
    Tick(usize),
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
