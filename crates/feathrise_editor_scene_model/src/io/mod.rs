//! 场景目录事务只接收冻结请求，完成值由场景会话按票据采用。
pub mod creation_input;
mod density_png;
pub use density_png::encode_density_png;
pub mod load;
pub mod main_glb;
pub mod publish;
pub mod rollback;
pub mod save;
pub mod vegetation_defaults;
pub mod water_defaults;

use crate::browser::types::SceneFolderFileSnapshot;
use bevy::prelude::Resource;
use feathrise_scene_content::{
    GENERATED_SCENE_ID_PREFIX, SceneCatalogEntry, SceneId, SceneTerrainKind,
};
use std::{path::Path, sync::atomic::AtomicBool};

#[derive(Resource, Clone, Copy)]
pub struct SceneIo {
    pub load: load::LoadScene,
    pub read_main_scene_glb: main_glb::ReadMainSceneGlb,
    pub check_references: save::CheckReferences,
    pub prepare_water: save::WaterPreflight,
    pub commit: fn(save::SaveBatch<'_, '_>) -> Result<(), save::DraftSaveError>,
    pub save_global_environment:
        fn(&feathrise_scene_content::WorldEnvironmentAsset) -> Result<(), save::DraftSaveError>,
    pub publish: publish::AssetPublisher,
    pub rollback_water:
        fn(&rollback::WaterSaveHandoffSnapshot, &[String]) -> Option<rollback::RollbackWaterInputs>,
    pub create: fn(&Path, SceneCreationRequest) -> Result<CreatedScene, String>,
    pub copy: fn(
        &Path,
        &SceneId,
        &str,
        &AtomicBool,
        &mut dyn FnMut(&'static str),
    ) -> Result<CopiedScene, String>,
    pub delete: fn(&Path, &SceneDeletionRequest, SceneDeletionMode) -> Result<DeletedScene, String>,
}

/// 新建场景可选择的地形作者路线；只影响本次创建，不迁移或改写现有场景。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NewSceneTerrainMode {
    /// 新图只创建容器；地形由后续对象操作独立添加。
    #[default]
    Empty,
    /// 稀疏高度块由固定拓扑 Clipmap 显示；作为唯一高度地形路线。
    SparseClipmap,
}

impl NewSceneTerrainMode {
    /// 转为场景清单持久化的权威作者源类型。
    pub const fn terrain_kind(self) -> SceneTerrainKind {
        match self {
            Self::Empty => SceneTerrainKind::Empty,
            Self::SparseClipmap => SceneTerrainKind::SparseClipmap,
        }
    }

    /// 创建过程和完成状态使用同一短标签，避免把两条路线混称为“高度图”。
    pub const fn label(self) -> &'static str {
        match self {
            Self::Empty => "空白场景",
            Self::SparseClipmap => "Geometry Clipmap（实验）",
        }
    }
}

/// 新场景后台任务完成值。
#[derive(Debug)]
pub struct CreatedScene {
    /// 新建稳定场景ID。
    pub scene_id: SceneId,
    /// UI显示名称。
    pub display_name: String,
    /// 已发布的场景私有目录，资产面板直接使用此路径。
    pub folder: String,
    /// 已写入清单的世界X轴宽度，供完成状态明确回显。
    pub width_meters: f32,
    /// 已写入清单的世界Z轴长度，供完成状态明确回显。
    pub length_meters: f32,
    /// 本次创建实际写入清单的地形路线，供完成反馈准确描述。
    pub terrain_mode: NewSceneTerrainMode,
    /// 创建弹框沿用的格点回显；新格式不写入对应整图GLB。
    pub terrain_mesh_resolution: [u32; 2],
    /// 新场景自动归入确认时虚拟文件夹后，已发布的编辑器归类文件快照。
    pub folder_snapshot: Option<SceneFolderFileSnapshot>,
}

/// 已通过UI校验、可在当前场景保存完成后继续执行的新建请求快照。
///
/// 名称和尺寸必须在作者点击确认时冻结，不能让后台保存期间继续输入的字符改变原请求。
#[derive(Clone, Debug, PartialEq)]
pub struct SceneCreationRequest {
    /// 已去除首尾空白的场景显示名称。
    pub display_name: String,
    /// 点击创建时冻结的可选作者备注。
    pub notes: String,
    /// 世界X轴东西宽度，单位为米。
    pub width_meters: f32,
    /// 世界Z轴南北长度，单位为米。
    pub length_meters: f32,
    /// 点击确认时冻结的地形作者路线；后台保存等待期间不得随 UI 改变。
    pub terrain_mode: NewSceneTerrainMode,
    /// Clipmap新图的物理路线与地形方案一起冻结，旧GLB不读取。
    pub collision_lods: Vec<feathrise_scene_content::SceneCollisionLod>, // 冻结新模式全部层级。
    /// Clipmap新图必须保存显式显示LOD默认值；旧GLB固定为None。
    pub display_lods: Option<Vec<feathrise_scene_content::SceneTerrainDisplayLod>>, // 后台再次执行量化与双预算预检。
    /// 未触碰时保留旧方案32个当前Mip格的兼容值。
    /// 地形每格目标边长，单位为米；两条路线分别执行自己的容量校验。
    pub terrain_cell_meters: f32,
    /// 点击确认时冻结的当前虚拟文件夹；`None`表示根目录。
    pub folder_id: Option<String>,
    /// 点击确认时归类文件的精确有效字节；后台发布前用于外部并发检测。
    pub folder_source_bytes: Option<Vec<u8>>,
}

/// 已通过UI和目录校验、可在离开目标场景后执行的删除请求快照。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SceneDeletionRequest {
    /// 只允许编辑器创建的 `SCENE-*` 稳定身份。
    pub scene_id: SceneId,
    /// 确认框与最终状态使用的作者显示名称。
    pub display_name: String,
    /// 目录项指向的场景私有目录，必须是 `scenes/` 下的直接子目录。
    pub folder: String,
}

/// 删除方式随确认计划冻结，不能在等待卸载或后台执行时改变。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SceneDeletionMode {
    Recycle,
    Permanent,
}

impl SceneDeletionMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Recycle => "放入回收站",
            Self::Permanent => "直接删除",
        }
    }
}

/// 场景私有目录与全局目录入口均完成更新后的后台结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeletedScene {
    /// 已从正式目录移除的场景身份。
    pub scene_id: SceneId,
    /// 状态栏回显的原作者显示名称。
    pub display_name: String,
    /// 可恢复回收的相对路径；永久删除或仅清理记录时为`None`。
    pub trash_folder: Option<String>,
    /// 永久删除成功与原目录缺失必须分别回显，不能混淆为清理记录。
    pub permanently_deleted: bool,
    /// 目录入口已移除但永久清理失败时保留残余路径，不能把半删目录重新登记。
    pub cleanup_warning: Option<String>,
    /// 目录项原路径及经事务核实的独立地形目录，供资产面板退出已失效的路径。
    pub source_folders: Vec<String>,
    /// 删除归属键后已发布的编辑器归类文件快照；根目录场景为`None`。
    pub folder_snapshot: Option<SceneFolderFileSnapshot>,
}

#[derive(Debug)]
pub struct CopiedScene {
    pub scene_id: SceneId,
    pub display_name: String,
    pub folder: String,
    pub folder_snapshot: Option<SceneFolderFileSnapshot>,
}

/// 从正式目录入口构造受限删除请求；专用场景和自定义宽目录在弹框出现前即被拒绝。
pub fn scene_deletion_request(entry: &SceneCatalogEntry) -> Result<SceneDeletionRequest, String> {
    let scene_id = entry.id.as_str(); // 稳定 ID 决定保护规则，目录名取自正式目录项。
    if scene_id
        .strip_prefix(GENERATED_SCENE_ID_PREFIX)
        .is_none_or(str::is_empty)
    {
        return Err(format!(
            "场景{}受保护；只允许删除由编辑器创建的 {GENERATED_SCENE_ID_PREFIX}* 场景",
            entry.id
        )); // HN-01、HN-02和其他正式场景永远不能从F12删除。
    }
    let folder = entry.folder.trim_end_matches('/');
    if !folder.strip_prefix("scenes/").is_some_and(|name| {
        creation_input::scene_directory_name(name).is_ok_and(|clean| clean == name)
    }) {
        return Err(format!(
            "场景{}目录不是 scenes 下的独立子目录，已拒绝删除",
            entry.id
        )); // 禁止移动上级、嵌套或内部回收目录。
    }
    Ok(SceneDeletionRequest {
        scene_id: entry.id.clone(),               // 冻结作者确认时的稳定身份。
        display_name: entry.display_name.clone(), // 后台目录热更后仍能回显原名称。
        folder: folder.to_owned(),                // 后台再次按精确路径校验而不信任可变目录文件。
    })
}
