//! 地形植被的作者画布编译与贡献查询契约。预设交互、选区和画布会话由各自的编辑器持有。

pub mod preset;
mod preview;
pub use preview::{PreparedDensityImages, PreviousDensities};

use bevy::prelude::{Resource, Vec2, Vec3};
use feathrise_scene_content::SceneVegetationAsset;
use std::collections::{BTreeMap, BTreeSet}; // 正式输出、非零身份和冲突图按稳定ID保存，结果采用顺序确定。
use std::sync::Arc; // 完成值移动共享像素，不在主线程复制整张密度图。

/// 一张带显式分辨率的R8完成图。
#[derive(Clone)]
pub struct CompiledDensityImage {
    /// R8宽高。
    pub resolution: [u32; 2],
    /// 完整连续R8像素。
    pub pixels: Arc<Vec<u8>>,
}

/// 一张正式R8密度图在后台编译完成时顺带得到的常数大小统计。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CompiledDensityStats {
    /// 正式输出包含的全部像素数。
    pub total_pixels: u64,
    /// 密度大于零的像素数。
    pub nonzero_pixels: u64,
    /// 全图R8密度值之和；用于无损计算全图与非零区域平均值。
    pub density_sum: u64,
    /// 非零像素中的最小R8值；全零图保持None。
    pub min_nonzero: Option<u8>,
    /// 全图最大R8值；全零图为零。
    pub max_value: u8,
}

/// 一次作者图层编译的原子完整结果。
pub struct CompiledVegetation {
    /// 正式运行时层ID到最终R8密度。
    pub outputs: BTreeMap<String, Arc<Vec<u8>>>,
    /// 至少包含一个非零像素的正式输出ID；由后台顺带计算，主线程不得重扫整图。
    pub nonzero_output_ids: BTreeSet<String>,
    /// 每个正式输出的密度统计与R8像素来自同一次后台编译完成值。
    pub output_stats: BTreeMap<String, CompiledDensityStats>,
    /// 作者组ID到“同像素至少两层有需求”的诊断覆盖。
    pub conflicts: BTreeMap<String, CompiledDensityImage>,
}

/// 规则圆刷已按当前地形变换裁剪，前值差分由原笔划或跨画布事务持有。
pub struct DensityBrush<'a> {
    pub density: &'a mut [u8],
    pub width: u32,
    pub bounds: crate::layers::BrushBounds,
    pub radius: f32,
    pub erase: bool,
    pub amount: f32,
    pub flow_exposure: f32,
    pub before: &'a mut BTreeMap<usize, u8>,
}

/// 局部笔刷只操作已裁剪的范围。整图编译和单点拾取在后台共用竞争、覆盖与重采样规则。
#[derive(Resource, Clone, Copy)]
pub struct VegetationCompiler {
    pub paint: fn(DensityBrush<'_>) -> bool,
    /// 正式草稿、跨地形和临时眼睛覆盖共用同一 R8 准备与模型预览失效规则。
    pub prepare: fn(&SceneVegetationAsset, &BTreeMap<String, Arc<Vec<u8>>>,
        Option<PreviousDensities<'_>>, Option<&BTreeSet<String>>) -> Result<PreparedDensityImages, String>,
    pub compile: fn(&SceneVegetationAsset, &BTreeMap<String, Arc<Vec<u8>>>, [f32; 2], [f32; 2])
        -> Result<CompiledVegetation, String>,
    pub contributors: fn(&SceneVegetationAsset, &BTreeMap<String, Arc<Vec<u8>>>, [f32; 2], [f32; 2], Vec2)
        -> Vec<String>,
}

/// 选中地形和跨地形笔划共用裁剪规则，事务只掌握本笔首次修改的像素。
#[allow(clippy::too_many_arguments)]
pub fn paint_density_neighborhood_with_flow(
    compiler: &VegetationCompiler,
    density: &mut [u8],
    resolution: [u32; 2],
    world_min: [f32; 2],
    world_max: [f32; 2],
    world: Vec3,
    radius: f32,
    erase: bool,
    amount: f32,
    flow_exposure: f32,
    before: &mut BTreeMap<usize, u8>,
) -> bool {
    let Some(bounds) = feathrise_editor_core::brush::brush_bounds(world, radius, resolution, world_min, world_max) else {
        return false;
    };
    (compiler.paint)(DensityBrush {
        density, width: resolution[0], bounds, radius, erase, amount, flow_exposure, before,
    })
}
