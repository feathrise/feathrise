//! 设置弹窗的固定表现节点；不建立第二份偏好或作者数据。

use bevy::prelude::*;

#[derive(Component, Clone, Copy, Default)]
pub struct SettingsFrame;
#[derive(Component, Clone, Copy, Default)]
pub struct SettingsHeader;
#[derive(Component, Clone, Copy, Default)]
pub struct SettingsBody;
#[derive(Component, Clone, Copy, Default)]
pub struct SettingsFooter;
#[derive(Component, Clone, Copy, Default)]
pub struct SettingsGroup;
#[derive(Component, Clone, Copy, Default)]
pub struct BlenderPathGroup;
#[derive(Component, Clone, Copy, Default)]
pub struct BlenderPathValue;
#[derive(Component, Clone, Copy, Default)]
pub struct SettingsThemeText;
/// 关闭和重置是操作，不是可选档位；关闭遮罩不能被按钮样式染成实体面板。
#[derive(Component, Clone, Copy, Default)]
pub struct SettingsUtilityButton;

#[derive(Component, Clone, Copy, Default)]
pub struct SettingsGeneralOnly;
#[derive(Component, Clone, Copy, Default)]
pub struct SettingsShortcutsOnly;
/// 页签与顶栏入口复用动作，但顶栏在任一设置页打开时都保持选中。
#[derive(Component, Clone, Copy, Default)]
pub struct SettingsPageButton;
#[derive(Component, Clone, Copy, Default)]
pub struct SettingsTabs;
#[derive(Component, Clone, Copy, Default)]
pub struct ShortcutSettingsGroup;
#[derive(Component, Clone, Copy, Default)]
pub struct ShortcutSettingsRow(pub feathrise_editor_core::EditorShortcutAction);
#[derive(Component, Clone, Copy, Default)]
pub struct ShortcutNoticeCard;
