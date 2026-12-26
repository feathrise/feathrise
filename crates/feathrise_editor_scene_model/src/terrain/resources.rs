//! 跨网格绘制和批量换预设只在已有 IO 任务中读取需要的植被画布。
use super::{TerrainCanvas, TerrainDocumentIdentity};
use std::sync::Arc;

pub type LoadVegetation = fn(TerrainDocumentIdentity, Option<Arc<TerrainCanvas>>, bool) -> Result<TerrainCanvas, String>;
