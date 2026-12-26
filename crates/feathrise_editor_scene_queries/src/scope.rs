//! 跨地形笔划共享同一份几何快照、姿态和作者源。遮挡或缺页时整笔保留原输入。
use crate::terrain_ground::TerrainGroundSnapshot;
use feathrise_editor_scene_model::terrain::{TerrainCanvas, TerrainDocumentIdentity, LoadVegetation};
use bevy::{prelude::*, tasks::Task};
use feathrise_editor_surface_model::vegetation::{CompiledDensityImage, CompiledDensityStats};
use feathrise_scene_content::{SceneId, SceneVegetationAsset, SceneVegetationPaintGroup, TerrainId};
use std::{collections::{BTreeMap, BTreeSet, VecDeque}, sync::Arc};

#[derive(Clone, Copy, Resource)]
pub struct CrossBrush {
    pub load: fn(Transaction, Vec<Target>, LoadVegetation) -> Task<Result<Batch, String>>,
    pub paint: fn(Transaction, VecDeque<Dab>) -> Result<Batch, String>,
    pub prepare: fn(&TerrainId, &TerrainCanvas) -> Result<PreparedCanvas, String>,
}

/// 只持有植被域，历史应用不能覆盖后来移动的姿态、地表或雕刻结果。
#[derive(Clone, Default)]
pub struct VegetationValues {
    pub definition: Option<SceneVegetationAsset>,
    pub authors: BTreeMap<String, Arc<Vec<u8>>>,
    pub outputs: BTreeMap<String, Arc<Vec<u8>>>,
    pub nonzero: BTreeSet<String>,
    pub stats: BTreeMap<String, CompiledDensityStats>,
    pub conflicts: BTreeMap<String, CompiledDensityImage>,
}

impl VegetationValues {
    pub fn capture(canvas: &TerrainCanvas) -> Self {
        Self {
            definition: canvas.vegetation.clone(),
            authors: canvas.vegetation_author_densities.clone(),
            outputs: canvas.vegetation_densities.clone(),
            nonzero: canvas.vegetation_nonzero_layers.clone(),
            stats: canvas.vegetation_density_stats.clone(),
            conflicts: canvas.vegetation_conflicts.clone(),
        }
    }
    pub fn install(&self, canvas: &mut TerrainCanvas) {
        canvas.vegetation = self.definition.clone();
        canvas.vegetation_author_densities = self.authors.clone();
        canvas.vegetation_densities = self.outputs.clone();
        canvas.vegetation_nonzero_layers = self.nonzero.clone();
        canvas.vegetation_density_stats = self.stats.clone();
        canvas.vegetation_conflicts = self.conflicts.clone();
        canvas
            .vegetation_dirty_layers
            .extend(self.outputs.keys().cloned());
        canvas
            .vegetation_author_dirty_layers
            .extend(self.authors.keys().cloned());
        canvas.structural_dirty = true; // 删除最后成员同样必须保存空作者描述。
    }
}

pub struct Target {
    pub identity: TerrainDocumentIdentity,
    pub cached: Option<Arc<TerrainCanvas>>,
    pub saved: bool,
}
#[derive(Clone)]
pub struct Dab {
    pub from: Vec3,
    pub to: Vec3,
    pub radius: f32,
    pub amount: f32,
    pub exposure: f32,
    pub erase: bool,
    pub camera: Mat4,
    pub orthographic: bool,
}
#[derive(Clone)]
pub struct Transaction {
    // 一次跨网格按压的加载、刷段与末次编译使用同一个地形画布编译器。
    pub brush: CrossBrush,
    pub scene_id: SceneId,
    pub group: SceneVegetationPaintGroup,
    pub groups_before: Arc<[SceneVegetationPaintGroup]>,
    pub documents: BTreeMap<TerrainId, Arc<TerrainCanvas>>,
    pub before: BTreeMap<TerrainId, VegetationValues>,
    pub changed: BTreeSet<TerrainId>,
    pub ground: Arc<TerrainGroundSnapshot>,
    pub hidden: Arc<BTreeSet<TerrainId>>,
}
pub struct PreparedCanvas {
    pub id: TerrainId,
    pub definition: SceneVegetationAsset,
    pub images: VecDeque<(String, Image)>,
    pub handles: BTreeMap<String, Handle<Image>>,
    pub sources: BTreeMap<String, Arc<[u8]>>,
    pub nonzero: BTreeSet<String>,
}
pub struct Batch {
    pub transaction: Transaction,
    pub prepared: Vec<PreparedCanvas>,
    pub waiting: VecDeque<Dab>, // 同一作者源的高度页未就绪时保留整批刷段，不能漏掉跨缝半笔。
    pub remaining: VecDeque<Dab>, // 已处理固定前缀之后的原轨迹，采用后继续，不稀释成长间隔圆印。
}
