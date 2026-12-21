//! F4 常驻面板、页签和正文实体标记。

use bevy::prelude::Component;
use crate::resources::{EditorSceneMonitorGroup, EditorSceneMonitorPage};

/// F4编辑器场景数据监控面板根节点。
#[derive(Component, Clone, Copy, Default)]
pub(crate) struct SceneEditorMonitorPanel;

/// F4 顶层功能组按钮。
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SceneEditorMonitorGroupButton {
    pub(crate) group: EditorSceneMonitorGroup,
}

/// F4 二级叶子分页按钮。
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SceneEditorMonitorTabButton {
    pub(crate) page: EditorSceneMonitorPage,
}

/// F4 二级页签行。
#[derive(Component, Clone, Copy, Default)]
pub(crate) struct SceneEditorMonitorSubTabRow;

/// F4 单个分页的正文文字；只刷新当前可见页。
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SceneEditorMonitorPageText {
    pub(crate) page: EditorSceneMonitorPage,
}
