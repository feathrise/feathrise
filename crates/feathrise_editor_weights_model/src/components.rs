//! 权重布局生成与场景交互共用同一组 ECS 组件。

use crate::types::Tool;
use bevy::prelude::Component;

/// 模型属性、动作帧和权重页的按钮共用一套调权操作。
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Open,
    OpenFromPose,
    Close,
    Discard,
    FinishPose,
    Rest,
    Compare,
    Heat,
    Skeleton,
    Visible,
    Mirror,
    Mask,
    Edit,
    Mode(Tool),
    Mesh(i8),
    Lock,
    Clear,
    Apply,
    Assign,
    TransferSource,
    Transfer,
    BindGarment,
    MarkGarment,
    UnmarkGarment,
    Inspect,
    Clean,
    Remove,
}

impl Action {
    /// 关闭和放弃草稿不能共享一个点击目标。显示和松键执行时都按当前草稿重新核对。
    pub fn exit_for(dirty: bool) -> Self {
        if dirty { Self::Discard } else { Self::Close }
    }
}

#[derive(Component, Clone, Copy)]
pub enum Label {
    Notice,
    EntryNotice,
    Target,
    Mode,
    Geometry,
    Surface,
    TransferSource,
    Garment,
    Wearable,
    Joint,
    JointIndex,
    Selection,
    Influence(usize),
    Percent(usize),
    Displayed,
    Caption(&'static str, &'static str),
    Button(Action),
}

/// 四个槽对应标准 GLB 的四项影响。状态变化只更新现有行和条宽，不重建控件。
#[derive(Component, Clone, Copy)]
pub enum PanelPart {
    Wearable,
    Influence(usize),
    Fill(usize),
    LockIcon(bool),
    Legend,
}

#[derive(Component, Clone, Copy)]
pub struct Entry(pub Action);

#[derive(Component, Clone, Copy, Default)]
pub struct EditControls;

#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Amount,
    Radius,
    Strength,
    TransferStrength,
    CleanThreshold,
}

#[derive(Component, Clone, Copy, Default)]
pub struct ParameterToolbar;

#[derive(Component, Clone, Copy)]
pub struct Slot(pub Field);

/// 部件属于当前网格节点，不能为每个图元重复保存。多行文本逐行保留原始节点名。
#[derive(Component, Clone, Copy, PartialEq, Eq)]
pub enum GarmentField { Hide, Tint }
