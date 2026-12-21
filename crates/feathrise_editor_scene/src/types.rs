//! F12编辑器工具、视图、资产、虚拟场景文件夹和异步阶段普通类型。

use feathrise_scene_content::{SceneId, SceneSkyMode}; // 编辑器与运行时共享场景ID、天空模式和地形类型。

pub(crate) use feathrise_editor_core::{EditorStatusKind, EditorStatusOperation, EditorStatusTarget};

pub(crate) use feathrise_editor_scene_model::workbench::EditorStatusResult;

pub(crate) use feathrise_editor_scene_model::workbench::EditorSettingsAction;
#[cfg(test)]
pub(crate) use feathrise_editor_scene_model::workbench::{EditorShortcutNoticeKind, EditorPaneDrag};

/// 导航请求只改变现有编辑相机，不能制造作者脏位或撤销记录。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EditorViewportFraming {
    Selected,
    TreePlacement, // 树行显式取景以已冻结的摆放为准，保留当前作者工具。
    Scene,
    RefreshDepth, // 恢复旧视角时仅更新实际内容的裁剪范围，保留用户镜头。
}

pub(crate) use feathrise_editor_scene_model::workbench::{EditorPane, EditorLayoutAction};

pub(crate) use feathrise_editor_scene_model::browser::types::*;

pub use feathrise_editor_scene_model::EditorTool;

/// 独立编辑视口的方向快捷键；投影由正交开关独立决定。
pub use feathrise_editor_core::viewport::EditorView;

#[cfg(test)]
pub(crate) use feathrise_editor_scene_model::viewport::SceneEditorViewSnapshot;

/// F12植被覆盖图显示作者源、最终运行时结果或组内冲突。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum VegetationPreviewMode {
    /// 当前作者R8当帧回显，适合精确绘制笔刷痕迹。
    #[default]
    Source,
    /// 当前作者层所指profile的最终编译R8，适合检查覆盖与共享结果。
    Compiled,
    /// 当前所属组内至少两张作者图重叠的位置，适合排查规则输入。
    Conflict,
}

impl VegetationPreviewMode {
    /// 按固定顺序循环三个互补诊断视图。
    pub(crate) fn next(self) -> Self {
        match self {
            Self::Source => Self::Compiled,   // 从原始刷印检查最终结果。
            Self::Compiled => Self::Conflict, // 从最终结果定位重叠输入。
            Self::Conflict => Self::Source,   // 回到可即时局部更新的绘制视图。
        }
    }

    /// 返回左栏状态使用的中文短标签。
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Source => "作者源",
            Self::Compiled => "最终结果",
            Self::Conflict => "组内冲突",
        }
    }
}

/// 新建场景弹框当前接收键盘输入的字段。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum NewSceneInputField {
    /// 中文显示名称字段默认获得焦点并启用IME。
    #[default]
    Name,
    /// 可选多行备注，由官方文本组件处理Unicode与换行。
    Notes,
}

pub(crate) use feathrise_editor_scene_model::io::{DeletedScene, NewSceneTerrainMode, SceneCreationRequest, SceneDeletionMode, SceneDeletionRequest};
pub use feathrise_editor_scene_model::io::CreatedScene;

/// 水位输入聚焦时冻结的完整作者目标，防止切换场景、重载或同名层串写。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WaterLevelInputTarget {
    /// 输入开始时草稿所属场景；新场景通常都会使用`lake`静水体ID。
    pub(crate) scene_id: SceneId,
    /// 场景内稳定层ID，不依赖提交时的当前选择序号。
    pub(crate) layer_id: String,
    /// 输入开始时作者修订；任何并发作者修改都会使旧输入明确失效。
    pub(crate) authoring_revision: u64,
}

/// 输入框提交给作者域的一次精确水位修改请求。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct WaterLevelSetRequest {
    /// 完整目标身份必须在作者应用时再次核对。
    pub(crate) target: WaterLevelInputTarget,
    /// 已通过有限性和编辑器业务范围校验的世界Y米数。
    pub(crate) water_level: f32,
}

impl NewSceneInputField {
    pub(crate) fn next(self) -> Self {
        match self { Self::Name => Self::Notes, Self::Notes => Self::Name }
    }
}

pub(crate) use feathrise_editor_scene_model::tree::WaterAuthoringFeatureKind;

pub(crate) use feathrise_editor_scene_model::sessions::{SceneSwitchConfirmation, SceneSwitchStage};

/// 复制表单冻结目录中的源身份；脏位属于该场景，而非此刻显示的任意文档。
#[derive(Clone, Debug)]
pub(crate) struct SceneCopyTarget {
    pub(crate) scene_id: SceneId,
    pub(crate) display_name: String,
    pub(crate) dirty: bool,
}

pub use feathrise_editor_scene_model::input::EditorAction;

/// 水网面板提交给作者域的一帧动作；选择与修改都在同一有序入口消费。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WaterNetworkAction {
    /// 新建空河流并等待作者在视口逐点绘制。
    RiverAdd,
    /// 删除当前河流及失效的瀑布端点引用。
    RiverDelete,
    /// 新建瀑布并等待至少两个控制点。
    WaterfallAdd,
    /// 删除当前瀑布。
    WaterfallDelete,
    /// 选择当前路径的上一个控制点。
    PointPrevious,
    /// 删除当前控制点。
    PointDelete,
    /// 在普通河流段与急流段之间切换。
    ToggleSegmentKind,
    /// 循环当前路径的上游连接并吸附首点高度。
    SourceNext,
    /// 循环当前路径的下游连接并吸附末点高度。
    TargetNext,
}

/// 右栏离散环境按钮写入的一帧作者动作；连续数值统一由公共专业字段处理。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum EnvironmentEditAction {
    /// 显式选择场景可见天空来源；天空盒模式仍需已有主 KTX2 路径。
    SetSkyMode(SceneSkyMode),
    /// 只接收浮动文件窗确认的工程资产相对路径。
    SetSkybox(String),
    /// 清除场景私有天空资源，并自动切回动态天空及相机原环境贴图。
    ClearSkybox,
}

pub use feathrise_editor_project_browser_model::EditorAssetEntry;

/// 用户确认后等待安全场景身份的删除启动计划。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SceneDeletionPlan {
    /// 二次确认时冻结的精确目录请求。
    pub(crate) request: SceneDeletionRequest,
    /// 两个确认按钮分别授权可恢复回收或永久删除。
    pub(crate) mode: SceneDeletionMode,
    /// Some要求指定玩法场景稳定运行；None只允许已退出世界、且不在加载或驻留交接中的空工作台。
    pub(crate) safe_active_scene_id: Option<SceneId>,
}
