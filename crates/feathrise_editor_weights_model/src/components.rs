//! 权重布局生成与场景交互共用同一组 ECS 组件。

use crate::types::Tool;
use bevy::prelude::Component;

/// 模型属性、动作帧和权重页的按钮共用一套调权操作。
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Open,
    OpenFromPose,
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
    Remove,
}

#[derive(Component, Clone, Copy)]
pub enum Label {
    Notice,
    EntryNotice,
    Target,
    Geometry,
    Joint,
    Selection,
    Legend,
    Button(Action),
}

#[derive(Component, Clone, Copy)]
pub struct Entry(pub Action);

#[derive(Component, Clone, Copy, Default)]
pub struct EditControls;
