//! 编辑中的私有草稿不出会话。保存后端只接收已经冻结的文件片段、来源检查与发布身份。
use crate::source_glbs::deletion::GlbDeletion;
use feathrise_editor_file_access::SceneSaveReservation;
use feathrise_scene_content::{
    SceneId, SceneManifestAsset, ScenePlacementsAsset, SceneWaterAsset, SurfaceSourceSaveIdentity,
    authoring_transaction::{PreparedWrite, TransactionFailure},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::Arc,
};

/// 场景保存序号由各标签独立维护，切回停放文档或重开同名场景都不能替原请求签收。
#[derive(Clone)]
pub struct SceneSaveWait {
    pub scene: Option<SceneId>,
    pub owner: Option<Arc<()>>,
    pub before: u64,
}

impl SceneSaveWait {
    pub fn succeeded(&self, successful_save_sequence: u64) -> bool {
        successful_save_sequence != self.before
    }
}

#[derive(Debug)]
pub struct DraftSaveError {
    message: String,                           // 面向作者的完整失败与回滚诊断。
    reload_asset_paths: Vec<String>, // 主线程必须显式重载，纠正文件监听可能缓存的中间新版本。
    rollback_complete: bool, // false表示磁盘仍可能混合新旧目标，只能进入不可关闭的待重试状态。
    terrain_conflict_sha256: Option<[u8; 32]>, // Blender并发版本供“采用/覆盖”弹框绑定一次性授权。
}

impl DraftSaveError {
    pub fn from_transaction(root: &std::path::Path, failure: TransactionFailure) -> Self {
        let canonical_root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
        let reload_asset_paths = failure
            .rollback_targets()
            .iter()
            .filter_map(|path| {
                path.strip_prefix(root)
                    .or_else(|_| path.strip_prefix(&canonical_root))
                    .ok()
            }) // 兼容旧编辑器词法根和外部文档服务的规范根。
            .map(|path| path.to_string_lossy().replace('\\', "/"))
            .collect(); // 所有保存目标已受assets根约束，转换后可直接交给AssetServer。
        Self {
            message: failure.message().to_owned(), // 保留事务原始失败和回滚完整性。
            reload_asset_paths,                    // 空集合表示正式目标从未开始发布。
            rollback_complete: failure.rollback_complete(),
            terrain_conflict_sha256: None,
        }
    }

    pub fn reload_asset_paths(&self) -> &[String] {
        &self.reload_asset_paths
    }

    pub fn rollback_complete(&self) -> bool {
        self.rollback_complete
    }

    pub fn terrain_conflict_sha256(&self) -> Option<[u8; 32]> {
        self.terrain_conflict_sha256
    }
}

impl From<String> for DraftSaveError {
    fn from(message: String) -> Self {
        Self {
            message,                        // 纯预检或批次构建失败的原始诊断。
            reload_asset_paths: Vec::new(), // 正式目标尚未提交，无需纠正AssetServer缓存。
            rollback_complete: true,
            terrain_conflict_sha256: None,
        }
    }
}

impl std::fmt::Display for DraftSaveError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

/// 保存成功后交给主线程的结构化发布决定。
pub struct DraftSaveSuccess {
    pub source_glb_reload_paths: Vec<String>,
    pub glb_deletions: crate::source_glbs::deletion::GlbDeletionReceipt,
    pub terrain_manifest: Option<feathrise_scene_content::SceneManifestAsset>,
    pub terrain_saved: Vec<feathrise_scene_content::TerrainId>,
    pub terrain_reload_paths: Vec<String>,
    pub terrain_digests: Vec<(feathrise_scene_content::TerrainId, [u8; 32])>,
    pub terrain_water_changed: std::collections::BTreeSet<feathrise_scene_content::TerrainId>, // 只为真实水定义/遮罩或依赖高度变化的画布建立正式水交接。
    pub root_water_changed: bool, // 根水与私有画布分别建立正式门，其他作者域保存不重发根水。
    pub domain_hash: Option<String>, // 本批真正写入的外部文档原字节基线。
    pub motion: Option<crate::motion::SceneMotionDocument>,
    pub motion_written: bool,
    pub scene_id: SceneId,                         // 本次原子事务所属场景。
    pub placements_changed: bool, // 只有语义内容相对磁盘真实变化时才允许发布正式摆放资产。
    pub placements_snapshot: ScenePlacementsAsset, // 与本批落盘同源，主线程接收所有权。
    pub adopted_placements: Option<ScenePlacementsAsset>, // 主场景原生网格换索引时同步作者草稿。
    pub placement_glb_hash: Option<(String, crate::source_glbs::MainPlacementBasis)>,
    pub surface_definition_changed: bool, // 地表JSON进入本批时才允许发布正式定义资产。
    pub surface_weights_changed: bool,    // RGBA作者源与KTX2实际进入本批时才允许重载权重纹理。
    pub active_terrain_surface_changes: Option<(bool, bool)>, // 当前独立画布的定义/像素真实写入回执，不能用空容器的false代替。
    pub surface_source_identity: Option<Arc<SurfaceSourceSaveIdentity>>, // 本次实际保存画布的内容证据，迟到资产通知不能冒充。
    pub global_environment_saved: bool, // true 表示全局配置与场景文件已在同一事务完整发布。
}

/// 水域保存预检的完整输入；调用方逐项编码到stage后立即释放派生结果。
pub struct PreparedWaterFile {
    pub source_path: PathBuf,  // 当前场景私有raw R8正式目标。
    pub texture_path: PathBuf, // 与raw一一对应的运行时KTX2目标。
    pub mask: Arc<Vec<u8>>,    // 保存任务冻结的不可变作者画布。
    pub resolution: [u32; 2],  // 延迟编码使用已经通过schema验收的声明尺寸。
}

pub type WaterPreflight = fn(
    &Path,
    &SceneId,
    &str,
    Option<&SceneWaterAsset>,
    &BTreeSet<String>,
    &BTreeMap<String, Arc<Vec<u8>>>,
    &BTreeSet<String>,
) -> Result<Vec<PreparedWaterFile>, String>;

/// 保存域提供只读版本检查。目录在所有来源写入后发布，删除计划与所有输出共用一份占用许可。
pub struct SaveBatch<'a, 'data> {
    pub root: &'a Path,
    pub writes: Vec<PreparedWrite<'data>>,
    pub deletions: &'a [&'a GlbDeletion],
    pub access: Option<&'a SceneSaveReservation>,
    pub check_source: &'a dyn Fn(&Path) -> Result<(), String>,
}

pub type CheckReferences =
    fn(&Path, &SceneManifestAsset, &ScenePlacementsAsset) -> Result<(), String>;
