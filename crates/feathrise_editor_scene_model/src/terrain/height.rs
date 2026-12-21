//! 稀疏高度的请求和完成值。所有权随单个任务移动，不能在画笔在途时另起保存或回放。
use bevy::tasks::Task;
use feathrise_scene_content::*;
use std::{path::PathBuf, sync::Arc};

pub type HeightWorker = fn(HeightRequest) -> Task<HeightOutcome>;

pub enum HeightRequest {
    Load {
        root: PathBuf,
        scene: SceneId,
        source: Option<(Option<TerrainId>, String)>,
    },
    Prefetch(SparseTerrainAuthorSession, [f64; 2]),
    Brush(SparseTerrainAuthorSession, SparseTerrainBrushInput, [f32; 2]),
    Replay(SparseTerrainAuthorSession, Arc<Vec<SparseTerrainHeightChange>>, bool),
    Building(SparseTerrainAuthorSession, Arc<Vec<SparseTerrainHeightChange>>, bool),
    Rollback(SparseTerrainAuthorSession, SparseTerrainEditRollback, Vec<Arc<SparseHeightTile>>),
    Save(SparseTerrainAuthorSession),
}

/// 除首次加载失败和纯退役外，失败也必须归还作者及此前未保存的局部页。
pub struct HeightOutcome {
    pub author: Option<SparseTerrainAuthorSession>,
    pub result: Result<SparseTerrainTaskSuccess, String>,
}

/// 成功结果只携带采用所需的小型元数据和局部差分。
pub enum SparseTerrainTaskSuccess {
    Loaded,
    CursorPrefetched, // 至多四个世界采样邻块已经完整载入作者会话。
    Brushed {
        changes: Vec<SparseTerrainHeightChange>, // 当前 dab 的实际量化变化。
        dirty_tiles: usize,                      // 当前会话实际脏块总数，不统计隐式空白全图。
        flatten_target_meters: Option<f32>,      // 首次压平任务解析出的真实高度。
        tiles: Vec<Arc<SparseHeightTile>>,       // 触及块的完整同代快照，含撤销后平地。
    },
    Replayed {
        tiles: Vec<Arc<SparseHeightTile>>, // 历史恢复后的局部块快照。
        rollback: feathrise_scene_content::SparseTerrainEditRollback,
    },
    ReplayRolledBack,
    ReplayRetired,
    BuildingReplayed(feathrise_scene_content::SparseTerrainPreparedEdit),
    Saved {
        dirty_tiles: usize,
    }, // 诊断显示本次真正提交的局部块数。
}
