//! 虚拟目录、拖动和跨系统任务快照，独立于场景草稿。
use std::collections::BTreeMap;
use bevy::prelude::{Asset, TypePath};
use feathrise_scene_content::{SceneCatalogEntry, SceneId};
use serde::{Deserialize, Serialize};
use super::constants::SCENE_FOLDER_SCHEMA_VERSION;

/// F12编辑器专用的虚拟文件夹记录；不会映射为真实磁盘目录。
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SceneFolderRecord {
    /// 重命名后仍保持不变的稳定文件夹身份。
    pub id: String,
    /// 左栏显示的作者可读名称。
    pub display_name: String,
    /// 父文件夹稳定ID；`None`表示直接位于虚拟根目录。
    pub parent_id: Option<String>,
}

/// `assets/scenes/editor.scene_folders.json`的完整编辑器归类文档。
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SceneFolderDocument {
    /// 不兼容格式升级必须显式提高版本并提供迁移。
    pub schema_version: u32,
    /// 全部虚拟文件夹；数组顺序不承担显示排序或层级身份。
    pub folders: Vec<SceneFolderRecord>,
    /// 场景稳定ID到虚拟文件夹稳定ID的归属；缺少键表示根目录。
    pub scene_folders: BTreeMap<String, String>,
}

impl Default for SceneFolderDocument {
    fn default() -> Self {
        Self {
            schema_version: SCENE_FOLDER_SCHEMA_VERSION, // 缺失文件按当前版本空归类处理。
            folders: Vec::new(),                       // 初始不自动创建任何分类。
            scene_folders: BTreeMap::new(),              // 现有场景默认全部留在虚拟根目录。
        }
    }
}

/// AssetServer成功加载并严格校验后的编辑器归类资产。
#[derive(Asset, Clone, Debug, TypePath)]
pub struct SceneFolderAsset {
    /// 可直接原子采用的完整归类文档。
    pub document: SceneFolderDocument,
    /// 加载时的逐字节文件内容，用于后续写入前检测外部并发修改。
    pub source_bytes: Vec<u8>,
}

/// 左栏场景浏览器一行当前绑定的业务对象。
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum SceneBrowserItem {
    /// 固定根目录行；只用于会话选择和场景、文件夹拖回根目录，不写入归类文件。
    Root,
    /// 虚拟文件夹行，小箭头负责切换分支的展开状态。
    Folder(String),
    /// 正式目录场景行；显式进入仍复用原切换场景链。
    Scene(SceneId),
}

/// 场景目录多选只属于编辑器会话；浅共享给拖拽与后台连选，不复制场景或子树。
#[derive(Clone, Debug, Default)]
pub struct SceneBrowserSelection {
    pub items: std::sync::Arc<std::collections::BTreeSet<SceneBrowserItem>>,
    /// 与兼容单选字段绑定；创建、删除等旧入口改选后，多选自动失效。
    pub focus: Option<SceneBrowserItem>,
    pub anchor: Option<SceneBrowserItem>,
    pub scenes: usize,
    pub folders: usize,
    pub revision: u64,
}

/// Shift按当前完整可见投影连选；唯一计算槽结束前不创建第二份范围任务。
#[derive(Default)]
pub struct SceneBrowserSelectionWork {
    pub task: Option<bevy::tasks::Task<SceneBrowserSelection>>,
    pub projection: Option<(SceneBrowserIndexSignature, u64)>,
    pub start_physical: Option<bevy::math::Vec2>,
    pub cancelled: bool,
}

/// 批量整理先在后台准备完整结果，回到主线程核对身份后才进入原受检文件写入器。
pub enum SceneFolderBatchPhase {
    /// 选区与投影都是只读快照，在进入 Tasks 阶段之前就占用唯一结构写入槽。
    Queued {
        entries: std::sync::Arc<Vec<SceneBrowserEntry>>,
        selected: std::sync::Arc<std::collections::BTreeSet<SceneBrowserItem>>,
    },
    Preparing(bevy::tasks::Task<Result<Option<SceneFolderFileSnapshot>, String>>),
    Saving(bevy::tasks::Task<Result<SceneFolderFileSnapshot, SceneFolderWriteFailure>>),
}

pub struct SceneFolderBatchMove {
    pub ticket: u64,
    pub source: SceneBrowserIndexSignature,
    pub target: SceneBrowserDropTarget,
    pub expected_bytes: Option<std::sync::Arc<Vec<u8>>>,
    /// 与源字节一起冻结作者根，后台任务不在完成帧重新猜测写入路径。
    pub asset_root: std::path::PathBuf,
    pub cancelled: bool,
    pub phase: SceneFolderBatchPhase,
}

/// 后台整理完成后供滚动虚拟行池显示的一条轻量树记录。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SceneBrowserEntry {
    /// 文件夹或场景的稳定身份。
    pub item: SceneBrowserItem,
    /// 当前快照中的作者可读名称。
    pub display_name: String,
    /// 场景发布标记；文件夹始终使用`false`。
    pub published: bool,
    /// 相对固定根目录行的树深度；根目录直属项目从一开始。
    pub depth: usize,
    /// 该项目所在的直接虚拟文件夹；`None`表示根目录直属项目。
    pub parent_folder_id: Option<String>,
}

/// 场景浏览索引的完整输入身份；迟到后台结果必须逐字段匹配。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SceneBrowserIndexSignature {
    /// 归类文档每次原子采用或乐观修改后递增的修订。
    pub folder_revision: u64,
    /// 公共场景目录每次完整采用后递增的修订。
    pub catalog_revision: u64,
}

/// 分帧收集目录输入时持有的小型构建草稿。
#[derive(Clone, Debug)]
pub struct SceneBrowserIndexBuild {
    /// 本草稿对应的完整输入身份。
    pub signature: SceneBrowserIndexSignature,
    /// 下一条待检查虚拟文件夹记录下标。
    pub folder_cursor: usize,
    /// 下一条待检查正式场景目录记录下标。
    pub scene_cursor: usize,
    /// 已按受检归类文件顺序冻结的全部虚拟文件夹记录。
    pub folders: Vec<SceneFolderRecord>,
    /// 已按catalog作者顺序冻结的全部场景行及其直接父目录。
    pub scenes: Vec<SceneBrowserEntry>,
}

/// 场景浏览器文件夹弹框当前执行的结构操作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SceneFolderDialogMode {
    /// 在当前虚拟目录新建子文件夹。
    Create,
    /// 重命名当前高亮文件夹而不改变稳定ID。
    Rename,
    /// 二次确认删除当前高亮的空文件夹。
    Delete,
}

/// 文件夹模态框冻结的目标与字符输入状态。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SceneFolderDialogState {
    /// 创建、重命名或删除三种互斥模式。
    pub mode: SceneFolderDialogMode,
    /// 创建时冻结父目录ID，重命名和删除时冻结目标ID；根目录父级为`None`。
    pub target_folder_id: Option<String>,
    /// 已提交的Unicode文件夹名称或删除确认回显名称。
    pub name: String,
    // 未提交候选仅由官方EditableText维护。
}

/// 拖拽松开时可采用的虚拟目录目标。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SceneBrowserDropTarget {
    /// 拖入树中当前可见的任意虚拟文件夹。
    Folder(String),
    /// 拖到固定根目录行，清除场景归属或文件夹父级并移回虚拟根目录。
    Root,
}

/// 一次场景或文件夹行左键按下冻结的拖拽起点。
#[derive(Clone, Debug)]
pub struct SceneBrowserDragPress {
    /// 冻结场景或文件夹稳定身份；固定根目录不能作为拖动源。
    pub item: SceneBrowserItem,
    /// 外部归类换代后丢弃旧手势，不能把同名或已移动对象当成原目标。
    pub document_revision: u64,
    /// 浮层显示点击时冻结的中文名称。
    pub display_name: String,
    /// 按下位置换算后的物理像素坐标。
    pub start_physical: bevy::math::Vec2,
}

/// 拖拽悬停展开只保留一个短身份和真实时间，不缓存目录或建立后台队列。
pub struct SceneBrowserHoverExpand {
    pub source: SceneBrowserItem,
    pub document_revision: u64,
    pub folder_id: String,
    pub since: f64,
}

/// 文件事务成功后返回给主线程的完整归类文件快照。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SceneFolderFileSnapshot {
    /// 已通过全部结构约束的文档。
    pub document: SceneFolderDocument,
    /// 已原子发布的精确UTF-8字节。
    pub source_bytes: Vec<u8>,
}

/// 归类文件写入失败类别；并发变化与普通IO失败采用不同恢复策略。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SceneFolderWriteFailure {
    /// 目标字节不再等于任务启动时的原始快照，禁止覆盖外部修改。
    ConcurrentChange(String),
    /// 序列化、验证或原子写入失败，内存回滚后仍可重试。
    Io(String),
}

impl std::fmt::Display for SceneFolderWriteFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ConcurrentChange(message) | Self::Io(message) => formatter.write_str(message), // 用户状态栏显示具体失败原因。
        }
    }
}

/// 场景资料编辑只冻结名称和备注基线，网格与LOD由对象作者事务独立管理。
#[derive(Clone, Debug)]
pub struct SceneEditTarget {
    pub id: SceneId, // 名称和备注写入原SceneId，不受后续目录选择影响。
    pub original_name: String, // 弹框打开时目录与清单一致的并发基线。
    pub original_notes: String, // 外部备注修改不能被旧表单覆盖。
}

/// 进入后台前冻结项目根、目录项及原始名称备注，拒绝写入已换代的场景。
pub struct SceneEditRequest {
    pub root: std::path::PathBuf,
    pub entry: SceneCatalogEntry,
    pub target: SceneEditTarget,
    pub name: String,
    pub notes: String,
}

/// 请求一经提交即独占同一写入槽，排队期间也不能开始保存、重载或第二次编辑。
pub enum SceneEditTask {
    Queued(Box<SceneEditRequest>),
    Running(bevy::tasks::Task<SceneEditResult>),
}

pub type SceneEditResult = (String, Result<EditedScene, String>);
pub struct EditedScene {
    /// 只有主文件确实替换时才返回旧、新摘要，供同版本的活动场景采用。
    pub glb_hashes: Option<(String, String)>,
    pub id: SceneId,
    pub name: String,
    pub notes: String,
    pub name_changed: bool,
    pub manifest_path: String,
}
