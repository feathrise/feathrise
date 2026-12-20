//! 地表作者图的完整快照、落印输入与宿主共享的图层读取契约。

use feathrise_scene_content::{SceneManifestAsset, SceneSurfaceAsset, TerrainId};
use std::{collections::BTreeMap, sync::Arc};

#[derive(Clone)] // 克隆只复制小型地表定义及两个Arc句柄。
pub struct SurfaceAuthoringSnapshot {
    // 完成当前地表作者事务的受检参数或值转换。
    // 定义、索引和权重必须作为一个版本发布。
    pub surface: SceneSurfaceAsset, // 完整地表作者文档。
    pub weights: Arc<Vec<u8>>,    // RGBA8权重源的只读共享快照。
    pub indices: Arc<Vec<u8>>,    // RGBA32_UINT小端局部层索引源。
} // 完整快照结束。

impl SurfaceAuthoringSnapshot {
    /// 后台整图操作、主线程提交和历史恢复都先按原格式核对两张画布，只做固定次数的长度检查。
    pub fn validate(&self) -> Result<usize, String> {
        let [width, height] = self.surface.resolution;
        let texels = (width as usize).checked_mul(height as usize)
            .filter(|count| *count > 0)
            .ok_or("地表分辨率为空或超出平台范围")?;
        let weight_bytes = texels.checked_mul(4).ok_or("地表权重字节数超出平台范围")?;
        let index_bytes = texels.checked_mul(16).ok_or("地表索引字节数超出平台范围")?;
        if self.weights.len() != weight_bytes || self.indices.len() != index_bytes {
            return Err("地表要求尺寸一致的完整索引/权重作者源".into());
        }
        Ok(texels) // 空层仍保留完整画布供撤销和重新绘制。
    }
}

/// 一次笔刷换算后的离散包围盒与世界步长；具名字段避免调用侧依赖长元组顺序。
pub struct BrushBounds {
    pub min_x: i32,
    pub max_x: i32,
    pub min_z: i32,
    pub max_z: i32,
    pub step_x: f32,
    pub step_z: f32,
    pub center_x: f32,
    pub center_z: f32,
}

/// 场景已经按统一圆刷规则裁剪实际落印范围。地表插件只借用本次写侧和原笔划的首次字节差分。
pub struct SurfaceBrush<'a> {
    pub bounds: BrushBounds,
    pub radius: f32,
    pub layer: u32,
    pub erase: bool,
    pub amount: f32,
    pub surface: &'a SceneSurfaceAsset,
    pub manifest: &'a SceneManifestAsset,
    pub owner: Option<&'a TerrainId>,
    pub indices: &'a mut [u8],
    pub weights: &'a mut [u8],
    pub before_indices: &'a mut BTreeMap<usize, u8>,
    pub before_weights: &'a mut BTreeMap<usize, u8>,
}

// 公开编辑器继续兼容没有逐地表层状态的旧 SDK，新 SDK 优先解析固有方法。
#[allow(dead_code)]
trait LegacySurfaceLayerState {
    fn surface_layer_state(&self, _terrain: Option<&TerrainId>, _id: &str) -> (bool, bool) { (true, false) }
}
impl LegacySurfaceLayerState for SceneManifestAsset {}

/// 只读同一份清单，场景选择、删除和局部写入共用参与和锁定语义。
pub fn surface_source_layer_state(manifest: &SceneManifestAsset, terrain: Option<&TerrainId>, id: &str) -> (bool, bool) {
    manifest.surface_layer_state(terrain, id)
}
