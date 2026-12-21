//! 子场景列表、整体数值字段和源场景操作；不提供内部内容覆写入口。

use bevy::prelude::*;
#[derive(Component, Clone, Copy, Default)]
pub struct SceneBranch;
#[derive(Component, Clone, Copy, Default)]
pub struct CreationSlot;
#[derive(Component, Clone, Copy, Default)]
pub struct Summary;
#[derive(Component, Clone, Copy, Default)]
pub struct ListViewport;
#[derive(Component, Clone, Copy, Default)]
pub struct ListContent;
#[derive(Component, Clone, Copy, Default)]
pub struct Row(pub usize);
#[derive(Component, Clone, Copy, Default)]
pub struct RowText(pub usize);
#[derive(Component, Clone, Copy, Default)]
pub struct Field(pub usize); // 位置XYZ与绕Y轴朝向；缩放固定为一。
#[derive(Component, Clone, Copy, Default)]
pub struct Slot(pub usize);
#[derive(Clone, Copy, Default)]
pub enum Action { #[default] Add, Duplicate, Remove, OpenSource }
#[derive(Component, Clone, Copy, Default)]
pub struct ActionButton(pub Action);
