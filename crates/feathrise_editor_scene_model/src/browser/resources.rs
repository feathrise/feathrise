//! 场景目录的共享焦点、索引、拖动和磁盘写入席位。
use std::{collections::BTreeSet, sync::Arc};
use bevy::{prelude::*, tasks::Task};
use feathrise_scene_content::SceneId;
use super::types::*;

/// 虚拟文件夹原子写入的带票据结果。
pub type SceneFolderWriteTaskResult = (
    u64, // 迟到任务只有匹配当前single-flight票据时才可采用。
    u64, // 乐观文档修订也必须匹配，防止异常状态换代后采用迟到结果。
    Result<SceneFolderFileSnapshot, SceneFolderWriteFailure>, // 成功返回新基线，失败区分并发与普通IO。
);

/// 交给目录插件的是已校验的准确字节，不能在启动 IO 时用后来变化的文档重新编码。
pub enum SceneFolderWriteTask {
    Queued {
        ticket: u64,
        revision: u64,
        root: std::path::PathBuf,
        expected: Option<Vec<u8>>,
        snapshot: SceneFolderFileSnapshot,
    },
    Running(Task<SceneFolderWriteTaskResult>),
}

/// 场景浏览索引后台排序的完整身份与结果。
pub type SceneBrowserIndexTaskResult = (
    SceneBrowserIndexSignature,  // 后台任务启动时冻结的目录与归类修订。
    Arc<Vec<SceneBrowserEntry>>, // 文件夹优先、场景保持catalog顺序的完整深度优先树。
);

/// 场景树展开集合后台投影的完整身份与结果。
pub type SceneBrowserProjectionTaskResult = (
    SceneBrowserIndexSignature, // 投影必须属于当前完整树双修订。
    u64,                      // 展开集合修订用于拒收快速连续点击产生的迟到结果。
    Arc<Vec<SceneBrowserEntry>>, // 可见投影也以Arc供Shift连选O(1)共享。
);

/// F12左栏虚拟场景文件夹的当前权威内存状态。
#[derive(Resource, Debug)]
pub struct SceneBrowserState {
    /// 最近一次有效文件或乐观操作形成的完整归类文档。
    pub document: SceneFolderDocument,
    /// 最近一次有效磁盘文件的精确字节；`None`表示文件缺失时的合法空分类。
    pub source_bytes: Option<Vec<u8>>,
    /// 首次有效资产或明确加载失败是否已经收口；只用于弥补启动帧早到事件。
    pub initial_load_resolved: bool,
    /// 每次文档或回滚变化时供完整树索引拒收迟到结果的归类修订。
    pub document_revision: u64,
    /// 当前会话已经展开的文件夹稳定ID；根目录固定展开且不写入本集合。
    pub expanded_folder_ids: BTreeSet<String>,
    /// 展开集合每次真实变化后递增，后台可见投影按此拒收迟到结果。
    pub expansion_revision: u64,
    /// 当前高亮的根目录、文件夹或场景；高亮与实际已进入场景保持独立。
    pub selected_item: Option<SceneBrowserItem>,
    /// Ctrl/Shift选集与单个焦点分开；场景进入、资料和删除仍要求单选。
    pub selection: SceneBrowserSelection,
    pub selection_pending: bool,
    /// 创建、重命名和删除空文件夹共用的模态输入状态。
    pub dialog: Option<SceneFolderDialogState>,
    /// 损坏文件或并发变化等待重新加载期间的写入禁用原因。
    pub write_blocked: Option<String>,
    /// 最近一次非致命写入或热更新诊断。
    pub last_error: Option<String>,
}

impl SceneBrowserState {
    /// 应用作者只观察模态门，文件夹表单的内容与所有权仍归编辑器。
    pub fn modal_open(&self) -> bool { self.dialog.is_some() }
}

impl Default for SceneBrowserState {
    fn default() -> Self {
        Self {
            document: SceneFolderDocument::default(), // 首帧安全显示全部场景在根目录。
            source_bytes: None,                     // AssetServer成功或明确缺失后再建立写入基线。
            initial_load_resolved: false, // 首次Update还需主动采用已在Startup完成的有效资产。
            document_revision: 0,         // 首个资产事件会推进到非零修订。
            expanded_folder_ids: BTreeSet::new(), // 初始只显示根目录直属项目，目录由作者逐项展开。
            expansion_revision: 0,        // 首个展开动作推进投影身份。
            selected_item: None,          // 不猜测任意场景作为结构操作目标。
            selection: default(),
            selection_pending: false,
            dialog: None,                 // 初始没有模态文件夹操作。
            write_blocked: Some("正在加载场景归类文件".to_owned()), // 防止首载完成前覆盖已有文件。
            last_error: None,             // 正常启动没有诊断。
        }
    }
}

/// 保持编辑器归类Asset强句柄并接收文件热更新。
#[derive(Resource)]
pub struct SceneFolderAssetHandle {
    /// 唯一`editor.scene_folders.json`强句柄。
    pub handle: Handle<SceneFolderAsset>,
}

/// 乐观结构修改的回滚快照与唯一后台写入槽。
#[derive(Resource, Default)]
pub struct SceneFolderPersistence {
    /// 每次真实文件写入递增，迟到结果不得覆盖较新状态。
    pub ticket: u64,
    /// 同一时间最多一个归类文件写入任务。
    pub task: Option<SceneFolderWriteTask>,
    // 场景名称与备注共用既有single-flight写入槽，加载和保存继续据此互斥。
    pub rename_task: Option<SceneEditTask>,
    /// 与单项保存共用互斥门；批量校验和写入串行占用一个后台槽。
    pub batch: Option<SceneFolderBatchMove>,
    /// 写入失败时恢复的完整归类文档。
    pub rollback_document: Option<SceneFolderDocument>,
    /// 写入失败时恢复的高亮行。
    pub rollback_selected_item: Option<Option<SceneBrowserItem>>,
    /// 写入失败时恢复的会话展开集合。
    pub rollback_expanded_folder_ids: Option<BTreeSet<String>>,
    /// 写入失败时恢复的磁盘字节基线。
    pub rollback_source_bytes: Option<Option<Vec<u8>>>,
    /// 写入失败时恢复的旧场景按钮目标。
    pub rollback_scene_selection_id: Option<Option<SceneId>>,
}

impl SceneFolderPersistence {
    /// 当前是否已有结构写入占用唯一文件槽。
    pub fn busy(&self) -> bool {
        self.task.is_some() || self.rename_task.is_some() || self.batch.is_some() // 所有结构写入共享互斥门。
    }
}

/// 分帧目录快照与后台排序的场景浏览索引状态。
#[derive(Resource, Default)]
pub struct SceneBrowserIndexState {
    /// 当前希望构建的完整输入身份。
    pub desired_signature: Option<SceneBrowserIndexSignature>,
    /// 当前分帧推进的目录快照。
    pub build: Option<SceneBrowserIndexBuild>,
    /// 同一时间最多一个不可协作取消的后台完整树整理任务。
    pub task: Option<Task<SceneBrowserIndexTaskResult>>,
    /// 已完整整理树对应的双修订身份。
    pub applied_signature: Option<SceneBrowserIndexSignature>,
    /// 完整深度优先树以Arc供后台展开投影O(1)共享。
    pub full_entries: Arc<Vec<SceneBrowserEntry>>,
    /// 当前希望采用的“完整树 + 展开集合”身份。
    pub desired_projection: Option<(SceneBrowserIndexSignature, u64)>,
    /// 同一时间最多一个展开过滤任务，快速连点只换代而不并发堆积。
    pub projection_task: Option<Task<SceneBrowserProjectionTaskResult>>,
    /// 当前公开可见行对应的“完整树 + 展开集合”身份。
    pub applied_projection: Option<(SceneBrowserIndexSignature, u64)>,
    /// 当前展开路径下的完整可见行；滚动虚拟行池只读取视口附近片段。
    pub entries: Arc<Vec<SceneBrowserEntry>>,
    /// 与当前公开可见行同一次原子采用的完整树项目总数。
    pub total_entries: usize,
    /// 构建或排序尚未完成时为`true`，摘要明确显示整理状态。
    pub rebuilding: bool,
}

/// 场景与文件夹左键阈值拖拽、落点和延迟鼠标释放状态。
#[derive(Resource, Debug, Default)]
pub struct SceneBrowserDragState {
    /// 尚未超过六物理像素阈值的按下候选。
    pub press: Option<SceneBrowserDragPress>,
    /// 仅多选拖拽持有浅共享快照；单项继续使用原press身份。
    pub selection: Option<SceneBrowserSelection>,
    pub catalog_revision: Option<u64>,
    /// 普通按下已选组时先保留整组，未拖动的松开才回到单选。
    pub collapse_on_release: bool,
    /// 超过阈值后正在显示浮层并独占编辑器鼠标。
    pub active: bool,
    /// 当前光标下可接受松开的可见文件夹或固定根目录目标。
    pub drop_target: Option<SceneBrowserDropTarget>,
    /// 当前无效文件夹落点的原因，浮层明确提示且不高亮为可放置。
    pub drop_error: Option<String>,
    /// 拖拽及其release帧是否仍阻止其他作者鼠标入口。
    pub blocked: bool,
}

impl SceneBrowserDragState {
    /// 当前帧是否必须让其他场景编辑器鼠标系统完全让位。
    pub fn blocks_other_mouse(&self) -> bool {
        self.blocked // 延迟清理保证松键边沿不会补触发视口、按钮或数值框。
    }
}
