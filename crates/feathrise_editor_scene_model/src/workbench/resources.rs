//! 工作台面板状态、宿主覆盖和首选设置。

use super::{constants::*, types::*};
use crate::input::EditorAction;
use bevy::prelude::*;
use std::{path::PathBuf, sync::Arc};

/// 设置窗口属于UI会话；只有显式修改显示、操作或快捷键偏好才触发持久化。
#[derive(Resource, Default)]
pub struct SceneEditorSettingsState {
    pub open: bool,
    /// 同一设置框的顶部两页互斥，切页不叠加模态，关闭帧仍阻止点透。
    pub shortcuts: bool,
    pub listening: Option<feathrise_editor_core::EditorShortcutAction>,
    pub shortcut_notice: String,
    pub shortcut_notice_kind: EditorShortcutNoticeKind,
    pub owns_mouse_this_frame: bool,
}
/// F12布局运行状态；只将首选宽度和显式显隐同步到编辑器偏好。
#[derive(Resource, Clone, Debug)]
pub struct SceneEditorLayoutState {
    pub content_width: f32,
    pub inspector_width: f32,
    pub content_visible: bool,
    pub inspector_visible: bool,
    pub content_fits: bool, // 窄窗口临时隐藏导航时，旧场景树交互同样失效。
    pub inspector_fits: bool,
    pub focus_restore: Option<(bool, bool)>, // 只保留专注期间的持久化偏好；退出专注一律展开两侧。
    pub drag: Option<EditorPaneDrag>,
    pub owns_mouse_this_frame: bool,
}

impl Default for SceneEditorLayoutState {
    fn default() -> Self {
        Self {
            content_width: EDITOR_CONTENT_WIDTH,
            inspector_width: EDITOR_INSPECTOR_WIDTH,
            content_visible: true,
            inspector_visible: true,
            content_fits: true,
            inspector_fits: true,
            focus_restore: None,
            drag: None,
            owns_mouse_this_frame: false,
        }
    }
}

impl SceneEditorLayoutState {
    /// 专注模式保存进入前的显隐，窄窗是否容纳检查器不参与持久化。
    pub fn preferences(&self) -> feathrise_editor_core::EditorLayoutPreferences {
        let (content_visible, inspector_visible) = self.focus_restore
            .unwrap_or((self.content_visible, self.inspector_visible));
        feathrise_editor_core::EditorLayoutPreferences {
            content_width: self.content_width,
            inspector_width: self.inspector_width,
            content_visible,
            inspector_visible,
        }.sanitized()
    }

    /// 启动恢复和默认重置都退出临时专注/拖动，不重建文档或触碰作者数据。
    pub fn apply_preferences(&mut self, preferences: feathrise_editor_core::EditorLayoutPreferences) {
        let preferences = preferences.sanitized();
        self.content_width = preferences.content_width;
        self.inspector_width = preferences.inspector_width;
        self.content_visible = preferences.content_visible;
        self.inspector_visible = preferences.inspector_visible;
        self.focus_restore = None;
        self.drag = None;
    }

    pub fn inspector_shown(&self) -> bool {
        self.inspector_visible && self.inspector_fits
    }

    pub fn content_shown(&self) -> bool {
        self.content_visible && self.content_fits
    }

    /// 专注开关固定关闭／展开两侧；单侧按钮仍从当前显隐独立切换。
    pub fn toggle(&mut self, action: EditorLayoutAction) {
        if self.focus_restore.take().is_some() {
            if action == EditorLayoutAction::Focus {
                self.content_visible = true;
                self.inspector_visible = true;
                self.drag = None;
                self.owns_mouse_this_frame = true;
                return;
            }
            // 显式打开一侧即退出临时专注；保持另一侧当前关闭，后续偏好保存作者的新选择。
        } else if action == EditorLayoutAction::Focus {
            self.focus_restore = Some((self.content_visible, self.inspector_visible));
            self.content_visible = false;
            self.inspector_visible = false;
        }
        match action {
            EditorLayoutAction::Content => self.content_visible = !self.content_visible,
            EditorLayoutAction::Inspector => self.inspector_visible = !self.inspector_visible,
            EditorLayoutAction::Focus => {}
        }
        self.drag = None;
        self.owns_mouse_this_frame = true; // 布局变动的同次点击不能落到刚移过来的场景画布。
    }
}

#[derive(Resource, Default)]
pub struct WorkbenchHostPageState {
    pub active: bool,
    pub settings_open: bool,
    pub menu_open: bool,
    pub native_tab_revision: u64,
}

/// 主宿主发布的真实工程打开阶段。离开打开流程后，信息栏恢复采用原作者状态。
#[derive(Resource, Default, PartialEq, Eq)]
pub struct WorkbenchProjectOpenProgress(pub Option<&'static str>);

/// 无工程宿主交接偏好所有权时暂缓修改；不暴露宿主进程、文件或保存状态给共享工作台。
#[derive(Resource, Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorkbenchSettingsAccess {
    pub editable: bool,
}

impl Default for WorkbenchSettingsAccess {
    fn default() -> Self {
        Self { editable: true }
    }
}

/// 共享设置页请求宿主打开 Blender 文件选择器。路径本身仍由作者个人设置持有。
#[derive(Default, Resource)]
pub struct BlenderPathPicker {
    pub requested: bool,
    pub busy: bool,
    pub error: Option<String>,
    pub automatic: BlenderAutoPath,
}

/// 自动查找的回显属于当前设置页，个人偏好只保存手动路径。
#[derive(Default)]
pub enum BlenderAutoPath {
    #[default]
    Searching,
    Found(PathBuf),
    NotFound,
}

#[derive(Resource, Clone)]
pub struct WorkbenchModel {
    /// 工程切换代次；相同场景ID也不能接受前一工程的鼠标或后台结果。
    pub context: u64,
    pub visible: bool,
    pub modal: bool,
    pub busy: bool,
    pub active_scene: Option<String>,
    pub active_scene_label: Option<String>,
    pub selected_scene: Option<String>,
    pub scenes: Arc<Vec<WorkbenchScene>>,
    /// 宿主后台已核验的当前工程内容根；None时禁止回退到编辑器自身仓库。
    pub asset_root: Option<std::path::PathBuf>,
    /// 工程文件视图的显式根；不能从资产根的父目录推断，以兼容嵌套资产目录。
    pub project_root: Option<std::path::PathBuf>,
    pub status: String,
    /// 只有已接到真实宿主业务的动作才可点击，迁移期间不能伪装功能已接通。
    pub enabled_actions: Vec<EditorAction>,
}

impl Default for WorkbenchModel {
    fn default() -> Self {
        Self {
            context: 0,
            visible: true,
            modal: false,
            busy: false,
            active_scene: None,
            active_scene_label: None,
            selected_scene: None,
            scenes: Arc::default(),
            asset_root: None,
            project_root: None,
            status: String::new(),
            enabled_actions: Vec::new(),
        }
    }
}

#[derive(Resource, Default, Clone)]
pub struct WorkbenchProbe {
    pub asset_browser: AssetBrowserProbe,
    pub overlay: bool,
    /// 真实UI布局给出的物理像素矩形；原生游戏窗口跟随它，不猜固定边距。
    pub viewport: Option<[f32; 4]>,
    pub actions: Vec<(EditorAction, [f32; 4], bool)>,
    pub scenes: Vec<(usize, [f32; 4])>,
    pub selected_scene: Option<String>,
    pub selected_index: Option<usize>,
    pub context: u64,
}
