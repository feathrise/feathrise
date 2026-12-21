//! 保存开始时冻结的水域交接身份。发布与回滚都只读取本批快照。

use bevy::prelude::Entity;
use feathrise_scene_content::SceneId;

#[derive(Debug)]
pub struct WaterSaveHandoffSnapshot {
    pub scene_id: SceneId,           // IO启动时当前玩法场景的稳定身份。
    pub water_revision: u64,         // 成功发布门只接受这次冻结的作者水修订。
    pub root_water_revision: u64,    // 根水停放期间不随私有笔划换代，正式根门冻结其自身修订。
    pub terrain_revision: u64,       // 水面构建同时依赖的GLB地形作者修订。
    pub baseline_generation: u64,    // 后续正式水域必须严格越过的运行时代次。
    pub manifest_asset_path: String, // 水网世界范围与高度参数也必须完成同批交接。
    pub water_asset_path: String,    // 目录实际声明的自定义water JSON路径。
    /// 本批真正改写的(layer id, raw R8路径, KTX2路径)；正式采用和回滚必须同时验证两份遮罩。
    pub dirty_layers: Vec<(String, String, String)>,
    pub dirty_height_path: Option<String>, // 仅供静态/专用兼容场景记录真正改写的raw R16。
    pub catalog_registration_required: bool, // 首次水体登记失败时正式状态仍应保持无水。
    /// 显式场景冻结本批脏画布；完成路径再按后台真实水改动回执筛选，不能借当前选择代替整个保存批次。
    pub terrains: Vec<TerrainWaterSaveHandoffSnapshot>,
}

/// 独立画布的水域交接身份；一个旧活动实例和一个在途候选分别保留自己的代次下限。
#[derive(Clone, Debug)]
pub struct TerrainWaterSaveHandoffSnapshot {
    pub terrain_id: feathrise_scene_content::TerrainId,
    pub water_asset_path: String,
    pub baselines: Vec<(Entity, u64)>,
    pub dirty_layers: Vec<(String, String, String)>,
    pub catalog_registration_required: bool,
    pub retry_required: bool,
    /// 本批清单仍启用该对象时才等待运行时采用；禁用或删除目标只承担完整正式文件责任。
    pub runtime_required: bool,
}

/// 只等待失败事务确实发布后回滚的重型输入；manifest和water JSON总是显式重载作联合屏障。
pub struct RollbackWaterInputs {
    pub manifest_path: String,
    pub water_path: String,
    pub mask_paths: Vec<String>,
    pub texture_paths: Vec<String>,
    pub height_path: Option<String>,
}
