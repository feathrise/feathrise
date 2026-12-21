//! 静态挂点、正式按钮和输入框与实窗验收共用组件身份，字段值仍由演出表单持有。
use bevy::prelude::*;

#[derive(Component, Clone, Copy, Default)]
pub struct Panel;
#[derive(Component, Clone, Copy, Default)]
pub struct Splitter;
#[derive(Component, Clone, Copy, Default)]
pub struct TimelineHost;
#[derive(Component, Clone, Copy, Default)]
pub struct PropertiesHost;
#[derive(Component, Clone, Copy, Default)]
pub struct PropertiesBody;
#[derive(Component)]
pub struct Subtitle;
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    PreviewFrame,
    Stop,
    Export,
    Close,
    Settings,
    New,
    Replace,
    Remove,
    Capture,
    Pose,
    Clip,
    Subtitle,
    Yarn,
    Smooth,
    Wait,
    ControlCamera,
    ControlPlayer,
    ApplySettings,
    Discard,
    UseSelection,
    PickClip,
    PickSceneAnimation,
    SceneAnimationAction(feathrise_cinematic::SceneAnimationAction),
    Go,
    Policy(super::policy::Action),
}
#[derive(Component, Clone, Copy, PartialEq, Eq, Debug)]
pub enum Field {
    At,
    Length,
    Target,
    Instance,
    Name,
    Position,
    Rotation,
    Scale,
    Fov,
    Policy(super::policy::Field),
}
#[derive(Component, Clone, Copy, PartialEq)]
pub enum BindingField {
    Event,
    Target,
}
#[derive(Component, Clone, Default)]
pub struct Bind;
#[derive(Component, Clone, Default)]
pub struct ToggleBinding;
#[derive(Component, Clone, Copy, PartialEq, Eq)]
pub enum Entry {
    Clip(usize),
    Previous,
    Next,
}


#[derive(Component)]
pub struct StoryboardCard;
