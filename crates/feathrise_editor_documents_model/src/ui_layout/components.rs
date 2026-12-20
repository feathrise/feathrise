//! 原生布局控件的输入身份。单一字段类型同时服务画布编辑、公共命令和实窗验收。
use bevy::prelude::*;
use feathrise_ui_bsn::WidgetKind;

#[derive(Component)]
pub struct CanvasItem(pub String);

#[derive(Component)]
pub struct Panel;

#[derive(Component, Clone, Debug, PartialEq)]
pub enum Action {
    KeepDraft,
    Reload,
    Source,
    Preview(bool),
    Narrow(bool),
    Design,
    Select(String),
    Insert(WidgetKind),
    Remove,
    Shift(i32),
    Direction,
    Properties,
}

#[derive(Clone, Copy, Component, Debug, PartialEq, Eq, Hash)]
pub enum Field {
    Id,
    Parent,
    Width,
    Height,
    Gap,
    Padding,
    X,
    Y,
    Background,
    Content,
    FontSize,
    Action,
    Binding,
    Right,
    Bottom,
    Border,
    Radius,
    BorderColor,
    TextColor,
    TextShadow,
    Hidden,
    AlignItems,
    JustifyContent,
    TextJustify,
}
