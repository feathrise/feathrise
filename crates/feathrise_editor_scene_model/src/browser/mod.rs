//! 场景目录会话、按版本冻结的树和共享归类文件事务。场景切换仍由作者宿主仲裁。
pub mod components;
pub mod constants;
pub mod folders;
pub mod lookup;
pub mod resources;
pub mod selection;
pub mod transaction;
pub mod types;

use bevy::prelude::*;

/// 负责归类文件读取、元数据写入和目录树重建的执行顺序。
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DirectoryFiles;

#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DirectoryIndex;

/// 归类失败时保持上次有效目录，作者宿主只接收需要回显的诊断。
#[derive(Message)]
pub struct DirectoryLoadFailure(pub String);

/// 场景树和工作台提示共用显隐、参与和锁定三个动作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TreeRowToggle {
    Participation,
    Visibility,
    Lock,
}

impl TreeRowToggle {
    pub const ALL: [Self; 3] = [Self::Participation, Self::Visibility, Self::Lock];

    pub fn tooltip(self) -> crate::workbench::TooltipAction {
        match self {
            Self::Participation => crate::workbench::TooltipAction::SceneTreeParticipation,
            Self::Visibility => crate::workbench::TooltipAction::SceneTreeVisibility,
            Self::Lock => crate::workbench::TooltipAction::SceneTreeLock,
        }
    }
}

/// 由目录插件提供布局，作者宿主保持原有的遮罩顺序和根场景生命周期。
#[derive(Resource, Clone, Copy)]
pub struct BrowserScenes {
    pub create: fn() -> Box<dyn Scene>,
    pub delete: fn() -> Box<dyn Scene>,
    pub folder: fn() -> Box<dyn Scene>,
    pub drag: fn() -> Box<dyn Scene>,
}
