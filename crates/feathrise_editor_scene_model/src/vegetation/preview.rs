//! 每个驻留场景独立保留植被上传进度。场景会话只借出同一代的只读画布。
use bevy::{prelude::*, tasks::Task};
use feathrise_editor_surface_model::vegetation::PreparedDensityImages;
use feathrise_scene::DynamicBladeDraft;
use feathrise_scene_content::{SceneId, SceneVegetationAsset, TerrainId};
use std::{collections::BTreeMap, sync::Arc};

/// 像素刷印不改变来源；结构或画布换代后，旧完整结果也不能借用新网格的预览槽。
#[derive(Clone, PartialEq, Eq)]
pub struct VegetationCompileSource {
    pub scene_id: SceneId,
    pub terrain: Option<TerrainId>,
    pub structure_revision: u64,
}

pub type Identity = (VegetationCompileSource, u64);
pub type Prepared = (Identity, SceneVegetationAsset, PreparedDensityImages);

pub struct DensityView<'a> {
    pub definition: &'a SceneVegetationAsset,
    pub densities: &'a BTreeMap<String, Arc<Vec<u8>>>,
    pub revision: u64,
}

/// 等待期间保留旧的完整窗口，卸载时立即清除。固定图只使用已加载的纹理。
pub enum PreviewFrame<'a> {
    Offline,
    Waiting,
    Dynamic {
        source: VegetationCompileSource,
        view: DensityView<'a>,
        planar: bool,
    },
    Fixed(DensityView<'a>),
}

#[derive(Resource)]
pub struct VegetationPublisher {
    pub sync: fn(
        &mut LiveBladeDensityState,
        PreviewFrame<'_>,
        &AssetServer,
        &mut Assets<Image>,
        &mut DynamicBladeDraft,
    ),
}

/// 单个正式Blade输出的强句柄与已同步修订。
#[derive(Default)]
pub struct LiveBladeLayerState {
    pub path: String,          // 当前正式密度KTX2路径，热换路径时重建强句柄。
    pub handle: Handle<Image>, // 直接修改运行时已经消费的同一Image资产。
    pub applied_revision: u64, // 该正式输出最近一次完整写入的作者编译修订。
}

/// 当前场景全部正式Blade输出的有界同步状态；删除最后作者层后仍可把旧Image归零。
#[derive(Resource, Default)]
pub struct LiveBladeDensityState {
    pub dynamic: DynamicLiveDensityState, // 同图草稿任务在关闭F12后继续完成。
    pub scene_id: Option<SceneId>,        // 切换场景时整表失效，旧句柄不得接管新场景。
    pub prepared_revision: u64,           // 已为哪个编译修订建立正式层句柄集合。
    pub completed_revision: u64,          // 全部Blade输出均写入后的完整修订门。
    pub layers: BTreeMap<String, LiveBladeLayerState>, // 固定正式层数决定上限，不随作者图数量增长。
}

#[derive(Default)]
pub struct DynamicLiveDensityState {
    pub task: Option<Task<Result<Prepared, String>>>, // 在途任务必须真正结束后才归还唯一槽。
    pub staging: Option<Prepared>,                    // 未登记图片按一帧一张限流。
    pub handles: BTreeMap<String, Handle<Image>>,     // 完整登记前不能暴露给正式窗口。
    pub applied: Option<Identity>,                    // 稳定帧只比较常数身份。
    pub attempted: Option<Identity>,                  // 同一失败修订不重复启动。
}
