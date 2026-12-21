//! 编辑器外壳的动作、提示和布局身份，不保存业务草稿。

use crate::input::EditorAction;
use feathrise_editor_core::{EditorStatusKind, EditorStatusOperation, EditorStatusTarget};
use feathrise_scene_content::SceneId;

/// 设置动作只修改编辑器及玩法偏好，不进入作者事务。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EditorSettingsAction {
    #[default]
    Open,
    OpenShortcuts,
    Close,
    RebindShortcut(feathrise_editor_core::EditorShortcutAction),
    UnbindShortcut(feathrise_editor_core::EditorShortcutAction),
    ResetShortcuts,
    ResetSnapping,
    DecreaseScale,
    IncreaseScale,
    SetAutoScale,
    SetScale(u16),
    SetLocale(feathrise_editor_core::EditorLocalePreference),
    ChooseBlenderPath,
    UseAutomaticBlenderPath,
    SetColorTheme(feathrise_editor_core::EditorColorTheme),
    SetMaxFps(u32),
    ToggleBuildFrameLimit,
    ToggleEditorFpsDisplay,
    ToggleTerrainBackfaces,
    ResetLayout,
}

/// 快捷键反馈按录入结果着色，不解析可能变更的中文提示，也不写入偏好文件。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EditorShortcutNoticeKind {
    #[default]
    Idle,
    Listening,
    Success,
    Warning,
}

/// 固定两侧区域的布局身份；不引入任意停靠或新的作者数据。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EditorPane {
    #[default]
    Content,
    Inspector,
}

/// 顶栏布局操作与场景、预设保存动作相互独立。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EditorLayoutAction {
    #[default]
    Content,
    Inspector,
    Focus,
}

#[derive(Clone, Copy, Debug)]
pub struct EditorPaneDrag {
    pub pane: EditorPane,
    pub origin_x: f32,
    pub origin_width: f32,
    /// 未真正移动时保留首选宽度，避免单击把窄窗临时压缩写回偏好。
    pub moved: bool,
}

/// 实际可见宽度由窗口与 UI 缩放共同决定，不覆盖作者记忆的首选宽度。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EditorPaneLayout {
    pub content: Option<f32>,
    pub inspector: Option<f32>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DialogKind {
    #[default]
    SceneDeletion,
    Folder,
    TerrainConflict,
}

impl DialogKind {
    pub fn index(self) -> usize {
        match self {
            Self::SceneDeletion => 0,
            Self::Folder => 1,
            Self::TerrainConflict => 2,
        }
    }
}

/// 原生child留孔必须读取提示最终定位后的同帧物理边界。
#[derive(bevy::prelude::SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TooltipPositioned;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TooltipAction {
    Editor(EditorAction),
    Layout(EditorLayoutAction),
    #[default]
    Settings,
    SceneTreeBranch,
    SceneTreeFollow,
    SceneTreeSearch,
    SceneTreeCompact,
    SceneTreeName,
    TimelineControl(&'static str),
    SceneTreeParticipation,
    SceneTreeVisibility,
    SceneTreeLock,
    SceneTreeMixed(crate::browser::TreeRowToggle),
    SceneTreeInherited(crate::browser::TreeRowToggle),
    EditRulesRecord,
    DeleteRulesRecord,
    RulesPreviousPage,
    RulesNextPage,
    ViewportMode(feathrise_editor_core::viewport::ViewportMode),
    WeightSelect,
    WeightEdit,
    ViewportOptions,
    AssetThumbnails,
    AssetSearch,
    AssetMissingCheck,
    AssetFavorites,
    AssetRecent,
    MeshSubdivide,
    MeshJoinTriangles,
    MeshShape(feathrise_editor_mesh_model::ShapeEdit),
    MeshSculpt,
    MeshUvCheck,
    MeshSymmetry,
    MeshProportional,
    MeshRadius(bool),
    MeshFalloff,
    MeshExtrude,
    ViewShading(feathrise_editor_core::viewport::ShadingMode),
    OrientationAxis,
    OrientationProjection,
}

// 直接借用生产目录类型，后台打开工程后即可O(1)交接，不在宿主消息泵复制整个场景表。
pub use feathrise_scene_content::SceneCatalogEntry as WorkbenchScene;

/// 有界可见行和真实UI矩形，供宿主验证原目录交互；不复制完整资产目录。
#[derive(Clone, Default, serde::Serialize)]
pub struct AssetBrowserProbe {
    pub root: Option<std::path::PathBuf>,
    pub folder: String,
    pub selected: Option<String>,
    pub active: bool,
    pub ready: bool,
    /// 场景目录和资产导航按钮的物理矩形。
    pub tabs: [Option<[f32; 4]>; 2],
    pub entries: Vec<(String, bool, [f32; 4])>,
}

/// 每类操作只记录最近一次真实回执，不进入作者历史、配置或存档。
#[derive(Clone, Debug)]
pub struct EditorStatusResult {
    pub sequence: u64,
    pub operation: EditorStatusOperation,
    pub target: EditorStatusTarget,
    pub scene_id: Option<SceneId>,
    pub kind: EditorStatusKind,
    pub status_text: std::sync::Arc<str>,
    pub detail: std::sync::Arc<str>,
}
