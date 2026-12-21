//! 固定工具栏、双侧栏和底栏的共用尺寸。

// 保存、恢复和鼠标拖动共用设置层边界，避免三处默认宽度各自演变。
pub const EDITOR_CONTENT_WIDTH: f32 = feathrise_editor_core::EditorLayoutPreferences::DEFAULT_CONTENT_WIDTH;
pub const EDITOR_INSPECTOR_WIDTH: f32 = feathrise_editor_core::EditorLayoutPreferences::DEFAULT_INSPECTOR_WIDTH;
pub const EDITOR_CONTENT_MIN_WIDTH: f32 = feathrise_editor_core::EditorLayoutPreferences::CONTENT_MIN_WIDTH;
pub const EDITOR_INSPECTOR_MIN_WIDTH: f32 = feathrise_editor_core::EditorLayoutPreferences::INSPECTOR_MIN_WIDTH;
pub const EDITOR_CONTENT_MAX_WIDTH: f32 = feathrise_editor_core::EditorLayoutPreferences::CONTENT_MAX_WIDTH;
pub const EDITOR_INSPECTOR_MAX_WIDTH: f32 = feathrise_editor_core::EditorLayoutPreferences::INSPECTOR_MAX_WIDTH;
pub const EDITOR_WORKSPACE_MIN_WIDTH: f32 = 360.0;
pub const EDITOR_SPLITTER_WIDTH: f32 = 6.0;

pub const STATUS_BAR_HEIGHT: f32 = 24.0;

/// 与 24px 紧凑工具按钮及行距一致，侧栏和独立文档弹窗共用。
pub const EDITOR_SCROLL_LINE_HEIGHT: f32 = 27.0;
