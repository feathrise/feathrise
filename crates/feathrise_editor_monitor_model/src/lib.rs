//! F4 刷新时临时借用作者数据。逐档应用只保留数值身份，报告不复制草稿、像素或预览实例。

mod types;
pub use types::*;

use bevy::prelude::*;
use feathrise_fps_display::LodControlPresetBindings;

/// 场景侧在预览任务更新后交付当前可见页的只读视图，插件负责正文的全部解释与排版。
#[derive(Event)]
pub struct RefreshReport {
    pub text: Entity,
    pub render: Box<dyn Fn(&ReportInput<'_>) -> String + Send + Sync>,
}

#[derive(SystemSet, Debug, Clone, Copy, Hash, PartialEq, Eq)]
pub struct MonitorRefreshSet;

#[derive(SystemSet, Debug, Clone, Copy, Hash, PartialEq, Eq)]
pub struct MonitorLodSet;

/// 绑定、编辑图层或文档变化时解析一次，已有节点与 Added 节点共用当帧目标。
#[derive(Resource)]
pub struct AuthorLods {
    pub resolve: fn(VegetationSource<'_>, Option<&LodControlPresetBindings>) -> CurrentVegetationTargets,
    pub targets: CurrentVegetationTargets,
}
