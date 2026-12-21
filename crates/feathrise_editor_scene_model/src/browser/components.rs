//! 目录静态布局与场景作者系统共享的弹框和拖动标记。
use bevy::prelude::*;

/// 新建场景名称输入弹框。
#[derive(Component, Clone, Copy, Default)]
pub struct NewSceneDialog;

/// 新建与编辑场景模态中按可见字段自然收缩的实体面板。
#[derive(Component, Clone, Copy, Default)]
pub struct NewSceneDialogPanel;

/// 新建与编辑场景模态的可滚动正文；标题、状态与底部操作栏不在此容器内。
#[derive(Component, Clone, Copy, Default)]
pub struct NewSceneDialogBodyScroll;

/// 新建场景名称可见文本。
#[derive(Component, Clone, Copy, Default)]
pub struct NewSceneNameText;

/// 新建和编辑共用的可选多行场景备注官方输入实体。
#[derive(Component, Clone, Copy, Default)]
pub struct NewSceneNotesText;

/// 新建与编辑共用弹框的动态标题、只读提示和提交按钮文字。
#[derive(Component, Clone, Copy, Default)]
pub struct NewSceneDialogTitle;
#[derive(Component, Clone, Copy, Default)]
pub struct NewSceneDialogHint;
#[derive(Component, Clone, Copy, Default)]
pub struct NewSceneConfirmText;

/// 新建弹框内的校验、自动保存和后台创建状态；避免失败只出现在屏幕底栏。
#[derive(Component, Clone, Copy, Default)]
pub struct NewSceneStatusText;

/// 可恢复场景删除的全屏模态确认层。
#[derive(Component, Clone, Copy, Default)]
pub struct SceneDeletionDialog;

/// 删除确认框中冻结的场景显示名称、稳定ID与回收说明文本。
#[derive(Component, Clone, Copy, Default)]
pub struct SceneDeletionDialogText;

/// 虚拟场景文件夹创建、重命名与删除共用的全屏模态层。
#[derive(Component, Clone, Copy, Default)]
pub struct SceneFolderDialog;

/// 文件夹弹框当前模式标题。
#[derive(Component, Clone, Copy, Default)]
pub struct SceneFolderDialogTitle;

/// 文件夹弹框名称输入区域；删除确认时原地隐藏。
#[derive(Component, Clone, Copy, Default)]
pub struct SceneFolderDialogNameGroup;

/// 文件夹弹框已提交文字、IME预编辑文字和光标回显。
#[derive(Component, Clone, Copy, Default)]
pub struct SceneFolderDialogNameText;

/// 文件夹弹框校验、保存与确认说明文本。
#[derive(Component, Clone, Copy, Default)]
pub struct SceneFolderDialogStatusText;

/// 场景拖拽时跟随系统鼠标、且不参与命中的名称浮层。
#[derive(Component, Clone, Copy, Default)]
pub struct SceneBrowserDragPreview;

/// 场景拖拽浮层中的冻结场景名称。
#[derive(Component, Clone, Copy, Default)]
pub struct SceneBrowserDragPreviewText;

#[derive(Component, Clone, Copy, Default)]
pub struct DialogFeedbackScroll;

#[derive(Component, Clone, Copy, Default)]
pub struct DialogFooter;

/// 复制透过原名称输入框提交，只有创建和资料编辑能写备注。
#[derive(Component, Clone, Copy, Default)]
pub struct SceneNotesFields;

#[derive(Component, Clone, Copy, Default)]
pub struct SceneDialogPrimaryAction;

#[derive(Component, Clone, Copy, Default)]
pub struct CopySavedVersionAction;
