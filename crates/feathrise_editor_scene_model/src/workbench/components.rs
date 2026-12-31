//! 工作台公共布局、宿主页和弹窗的唯一 ECS 组件身份。

use bevy::prelude::*;
use super::{EditorPane, EditorLayoutAction, EditorSettingsAction, TooltipAction, DialogKind};
use crate::input::EditorAction;

/// 全屏编辑器根节点。
#[derive(Component, Clone, Copy, Default)]
#[require(feathrise_editor_ui::EditorThemeRoot)] // 所有F12子页继承主题所有权；游戏HUD不参与。
pub struct SceneEditorRoot;

/// 窗口UI承载者独立于各场景三维相机，切换场景暂停不能改变F12布局的DPI和物理尺寸。
#[derive(Component)]
pub struct SceneEditorUiCamera;

#[derive(Component, Clone, Copy, Default)]
pub struct SceneEditorPane(pub EditorPane);

#[derive(Component, Clone, Copy, Default)]
pub struct SceneEditorPaneSplitter(pub EditorPane);

#[derive(Component, Clone, Copy, Default)]
pub struct SceneEditorLayoutButton(pub EditorLayoutAction);

#[derive(Component, Clone, Copy, Default)]
pub struct SceneEditorLayoutButtonText(pub EditorLayoutAction);

/// 场景树与场景对象属性整体退出预设编辑布局，唯一作者预览仍留在右栏。
#[derive(Component, Clone, Copy, Default)]
pub struct SceneEditorSceneContext;

/// 独立预设正在编辑时，左侧场景导航显示返回场景提示，避免留下空白栏。
#[derive(Component, Clone, Copy, Default)]
pub struct SceneEditorSceneContextHint;

#[derive(Component, Clone, Copy, Default)]
pub struct SceneEditorSettingsButton(pub EditorSettingsAction);

#[derive(Component, Clone, Copy, Default)]
pub struct SceneEditorSettingsPanel;

#[derive(Component, Clone, Copy, Default)]
pub struct SceneEditorSettingsScaleText;

/// 设置框内的快捷键页与固定行原位回显，不创建第二个模态或随场景数量增删节点。
#[derive(Component, Clone, Default)]
pub struct SceneEditorShortcutSettingsPanel;
#[derive(Component, Clone, Default)]
pub struct SceneEditorShortcutSettingsBody;
#[derive(Component, Clone, Default)]
pub struct SceneEditorShortcutBindingText(pub feathrise_editor_core::EditorShortcutAction);
#[derive(Component, Clone, Default)]
pub struct SceneEditorShortcutNoticeText;

/// 编辑器底部状态文本。
#[derive(Component, Clone, Copy, Default)]
pub struct SceneEditorStatusText;

/// BSN静态按钮动作。
#[derive(Component, Clone, Copy)]
pub struct SceneEditorActionButton(pub EditorAction);

/// 按钮保留通用动作分派，但由所属工具页独占视觉；公共样式系统不反向依赖具体工具域。
#[derive(Component, Clone, Copy, Default)]
pub struct SceneEditorCustomActionStyle;

impl Default for SceneEditorActionButton {
    fn default() -> Self {
        Self(EditorAction::Close) // BSN模板先构造默认组件，再覆盖括号内的实际动作。
    }
}

#[derive(Component, Clone, Copy, Default)]
pub struct EditorTooltipTarget(pub TooltipAction);

/// 指向场景树已布局的原始名称，悬停提示直接复用可见行的当前绑定。
#[derive(Component, Clone, Copy, Default)]
pub struct SceneTreeName;

#[derive(Component, Clone, Copy, Default)]
pub struct TooltipHeader;

/// 工程入口挂在原顶栏；独立宿主可整合窗口控制，不能复制另一套工作台。
#[derive(Component, Default, Clone)]
pub struct WorkbenchHeader;

/// 顶栏的呈现槽位；宿主只移动原控件实体，不复制保存、历史、布局或设置的业务入口。
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WorkbenchHeaderItem {
    Save,
    Undo,
    Redo,
    History,
    Selection,
    Navigation,
    Inspector,
    Focus,
    Settings,
    #[default]
    Spacer,
}

/// 底栏日志入口由独立宿主接管；未安装真实进程日志源时保持隐藏。
#[derive(Component, Default, Clone)]
pub struct WorkbenchProjectLogButton;

/// 宿主非模态面板的实际边界，同时用于鼠标命中与原生工程视口留孔。
#[derive(Component, Clone, Default)]
#[require(bevy::ui::RelativeCursorPosition)]
pub struct WorkbenchFloatingPanel;

/// 宿主标签与原场景、预设标签同处一行，具体工程字段仍由独立宿主定义。
#[derive(Component, Default, Clone)]
pub struct WorkbenchDocumentTabs;

/// 位于原中央正文内的宿主页面；不另建窗口或第二套工作台。
#[derive(Component, Default, Clone)]
pub struct WorkbenchCentralPageHost;

/// 原“设置 → 常规”的宿主扩展位置，个人路径设置不写入游戏配置。
#[derive(Component, Default, Clone)]
pub struct WorkbenchSettingsBody;

/// 宿主的标签根用于区分工程标签点击和原作者文档点击。
#[derive(Component, Default, Clone)]
pub struct WorkbenchHostTabs;

#[derive(Component, Clone, Default)]
pub struct StatusPopup;
#[derive(Component, Clone, Default)]
pub struct ContextHelpPopup;

#[derive(Component, Clone, Copy, Default)]
pub struct ManagementPanel(pub DialogKind);

#[derive(Component, Clone, Copy, Default)]
pub struct ManagementScroll(pub DialogKind);

#[derive(Component, Clone, Copy, Default)]
pub struct ManagementFeedback(pub DialogKind);

#[derive(Component, Clone, Copy, Default)]
pub struct ManagementFooter(pub DialogKind);

#[derive(Component, Clone, Copy, Default)]
pub struct ManagementButton;

#[derive(Component, Clone, Copy, Default)]
pub struct ManagementButtonText;

#[derive(Component, Clone, Copy, Default)]
pub struct FolderTargetText;

#[derive(Component, Clone, Copy, Default)]
pub struct FolderConsequencesText;

#[derive(Component, Clone, Copy, Default)]
pub struct FolderConfirmText;

#[derive(Component, Clone, Copy, Default)]
pub struct TerrainConflictFeedbackText;

#[derive(Component, Clone, Copy, Default)]
pub struct TooltipElement;

#[derive(Component, Clone, Copy, Default)]
#[require(TooltipElement)]
pub struct TooltipPopup; // 原生 child 遮挡投影只读此浮层显隐，不获取提示会话写权限。
