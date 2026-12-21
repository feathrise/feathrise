//! F12编辑器工具、视图、资产、虚拟场景文件夹和异步阶段普通类型。

use bevy::prelude::Vec3;
use feathrise_scene_content::{SceneId, SceneSkyMode, SceneTerrainKind}; // 编辑器与运行时共享场景ID、天空模式和地形类型。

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

/// 单个场景离开时的观察状态；只记会话视角，不包含世界实体、纹理或作者草稿。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SceneEditorViewSnapshot {
    pub(crate) shading: feathrise_editor_core::viewport::ViewportShading,
    pub(crate) view: EditorView,
    pub(crate) orthographic: bool,
    pub(crate) center: Vec3,
    pub(crate) extent: f32,
    pub(crate) yaw: f32,
    pub(crate) pitch: f32,
}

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

/// 新建场景可选择的地形作者路线；只影响本次创建，不迁移或改写现有场景。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum NewSceneTerrainMode {
    /// 新图只创建容器；地形由后续对象操作独立添加。
    #[default]
    Empty,
    /// 稀疏高度块由固定拓扑 Clipmap 显示；作为唯一高度地形路线。
    SparseClipmap,
}

impl NewSceneTerrainMode {
    /// 转为场景清单持久化的权威作者源类型。
    pub(crate) const fn terrain_kind(self) -> SceneTerrainKind {
        match self {
            Self::Empty => SceneTerrainKind::Empty,
            Self::SparseClipmap => SceneTerrainKind::SparseClipmap,
        }
    }

    /// 创建过程和完成状态使用同一短标签，避免把两条路线混称为“高度图”。
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Empty => "空白场景",
            Self::SparseClipmap => "Geometry Clipmap（实验）",
        }
    }
}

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

/// F12左栏水域对象列表中的作者对象类别；只属于当前编辑会话，不写入场景文件。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WaterAuthoringFeatureKind {
    /// 拥有独立R8覆盖与世界Y水位的水平静水体。
    StillWater,
    /// 按上游到下游保存控制点的河流或急流样条。
    River,
    /// 显式连接上下游端点的瀑布水幕。
    Waterfall,
}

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

/// 新场景后台任务完成值。
#[derive(Debug)]
pub struct CreatedScene {
    /// 新建稳定场景ID。
    pub scene_id: SceneId,
    /// UI显示名称。
    pub display_name: String,
    /// 已发布的场景私有目录，资产面板直接使用此路径。
    pub(crate) folder: String,
    /// 已写入清单的世界X轴宽度，供完成状态明确回显。
    pub width_meters: f32,
    /// 已写入清单的世界Z轴长度，供完成状态明确回显。
    pub length_meters: f32,
    /// 本次创建实际写入清单的地形路线，供完成反馈准确描述。
    pub(crate) terrain_mode: NewSceneTerrainMode,
    /// 创建弹框沿用的格点回显；新格式不写入对应整图GLB。
    pub terrain_mesh_resolution: [u32; 2],
    /// 新场景自动归入确认时虚拟文件夹后，已发布的编辑器归类文件快照。
    pub(crate) folder_snapshot: Option<SceneFolderFileSnapshot>,
}

/// 已通过UI校验、可在当前场景保存完成后继续执行的新建请求快照。
///
/// 名称和尺寸必须在作者点击确认时冻结，不能让后台保存期间继续输入的字符改变原请求。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SceneCreationRequest {
    /// 已去除首尾空白的场景显示名称。
    pub(crate) display_name: String,
    /// 点击创建时冻结的可选作者备注。
    pub(crate) notes: String,
    /// 世界X轴东西宽度，单位为米。
    pub(crate) width_meters: f32,
    /// 世界Z轴南北长度，单位为米。
    pub(crate) length_meters: f32,
    /// 点击确认时冻结的地形作者路线；后台保存等待期间不得随 UI 改变。
    pub(crate) terrain_mode: NewSceneTerrainMode,
    /// Clipmap新图的物理路线与地形方案一起冻结，旧GLB不读取。
    pub(crate) collision_lods: Vec<feathrise_scene_content::SceneCollisionLod>, // 冻结新模式全部层级。
    /// Clipmap新图必须保存显式显示LOD默认值；旧GLB固定为None。
    pub(crate) display_lods: Option<Vec<feathrise_scene_content::SceneTerrainDisplayLod>>, // 后台再次执行量化与双预算预检。
    /// 未触碰时保留旧方案32个当前Mip格的兼容值。
    /// 地形每格目标边长，单位为米；两条路线分别执行自己的容量校验。
    pub(crate) terrain_cell_meters: f32,
    /// 点击确认时冻结的当前虚拟文件夹；`None`表示根目录。
    pub(crate) folder_id: Option<String>,
    /// 点击确认时归类文件的精确有效字节；后台发布前用于外部并发检测。
    pub(crate) folder_source_bytes: Option<Vec<u8>>,
}

/// 已通过UI和目录校验、可在离开目标场景后执行的删除请求快照。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SceneDeletionRequest {
    /// 只允许编辑器创建的`MAP-*`稳定身份。
    pub(crate) scene_id: SceneId,
    /// 确认框与最终状态使用的作者显示名称。
    pub(crate) display_name: String,
    /// 必须严格等于`scenes/<SceneId>`的私有目录，禁止宽路径或自定义目录进入移动事务。
    pub(crate) folder: String,
}

/// 删除方式随确认计划冻结，不能在等待卸载或后台执行时改变。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SceneDeletionMode {
    Recycle,
    Permanent,
}

impl SceneDeletionMode {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Recycle => "放入回收站",
            Self::Permanent => "直接删除",
        }
    }
}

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

/// 场景私有目录与全局目录入口均完成更新后的后台结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DeletedScene {
    /// 已从正式目录移除的场景身份。
    pub(crate) scene_id: SceneId,
    /// 状态栏回显的原作者显示名称。
    pub(crate) display_name: String,
    /// 可恢复回收的相对路径；永久删除或仅清理记录时为`None`。
    pub(crate) trash_folder: Option<String>,
    /// 永久删除成功与原目录缺失必须分别回显，不能混淆为清理记录。
    pub(crate) permanently_deleted: bool,
    /// 目录入口已移除但永久清理失败时保留残余路径，不能把半删目录重新登记。
    pub(crate) cleanup_warning: Option<String>,
    /// 删除前的私有目录，用于刷新可能仍浏览该路径的资产面板。
    pub(crate) source_folder: String,
    /// 删除归属键后已发布的编辑器归类文件快照；根目录场景为`None`。
    pub(crate) folder_snapshot: Option<SceneFolderFileSnapshot>,
}
