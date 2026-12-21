//! 作者监控使用的借用视图和固定大小的 LOD 身份。只暴露报告实际读取的字段。

use feathrise_atmosphere::{WeatherDebugOverride, WeatherState};
use feathrise_editor_surface_model::vegetation::CompiledDensityStats;
use feathrise_fps_display::{LodControlContent, LodControlPresetBindings};
use feathrise_scene_content::{
    SceneBoundariesAsset, SceneBoundaryPath, SceneId, SceneManifestAsset, ScenePlacementsAsset,
    ScenePortalsAsset, SceneSurfaceAsset, SceneVegetationAsset, SceneVegetationAuthorGroup,
    SceneVegetationAuthorLayer, SceneVegetationLayer, SceneWaterAsset, WorldEnvironmentAsset,
};
use std::{collections::BTreeMap, sync::Arc};

/// 诊断、拾取与作者预览共用的层标记，运行时 ID 本身不变。
pub const EDITOR_VEGETATION_PREVIEW_LAYER_BIT: u64 = 1 << 63;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CurrentMeshTarget {
    pub content: LodControlContent,
    pub runtime_layer_id: u64,
    pub prototype_id: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CurrentVegetationTargets {
    pub ordinary_grass: Option<u64>,
    pub wheat: Option<u64>,
    pub mixed_grain: Option<u64>,
    pub meshes: [Option<CurrentMeshTarget>; 3],
}

#[derive(Clone, Copy)]
pub struct SelectedVegetationLayer<'a> {
    pub author: &'a SceneVegetationAuthorLayer,
    pub group: &'a SceneVegetationAuthorGroup,
    pub output: &'a SceneVegetationLayer,
}

#[derive(Clone, Copy, Default)]
pub struct VegetationSource<'a> {
    pub asset: Option<&'a SceneVegetationAsset>,
    pub selected: Option<SelectedVegetationLayer<'a>>,
}

pub struct ReportInput<'a> {
    pub editor: EditorView,
    pub session: SessionView<'a>,
    pub bindings: Option<&'a LodControlPresetBindings>,
    pub environment: Option<&'a WorldEnvironmentAsset>,
    pub weather: &'a WeatherState,
    pub weather_override: &'a WeatherDebugOverride,
}

#[derive(Default)]
pub struct EditorView {
    pub open: bool,
    pub dirty: bool,
    pub brush_radius: f32,
    pub brush_strength: f32,
}

#[derive(Default)]
pub struct SessionView<'a> {
    pub draft: Option<DraftView<'a>>,
    pub revision: u64,
    pub saving: bool,
    pub placement_structure_revision: u64,
    pub placement_previews: usize,
    pub portal_previews: usize,
    pub undo: usize,
    pub redo: usize,
    pub boundary_revision: u64,
    pub terrain_revision: u64,
    pub surface_revision: u64,
    pub vegetation_revision: u64,
    pub vegetation_compiled_revision: u64,
    pub water_revision: u64,
    pub environment_revision: u64,
}

pub struct DraftView<'a> {
    pub scene_id: &'a SceneId,
    pub folder: &'a str,
    pub manifest: &'a SceneManifestAsset,
    pub placements: &'a ScenePlacementsAsset,
    pub portals: &'a ScenePortalsAsset,
    pub boundaries: Option<&'a SceneBoundariesAsset>,
    pub boundary_heights: fn(&SceneBoundaryPath) -> (f32, f32),
    pub boundaries_dirty: bool,
    pub environment_dirty: bool,
    pub terrain_dirty: bool,
    pub height_samples: Option<usize>,
    pub surface: Option<&'a SceneSurfaceAsset>,
    pub surface_dirty: bool,
    pub weight_bytes: Option<usize>,
    pub index_bytes: Option<usize>,
    pub vegetation: VegetationSource<'a>,
    pub vegetation_density_stats: &'a BTreeMap<String, CompiledDensityStats>,
    pub vegetation_nonzero_layers: usize,
    pub vegetation_preview: &'a dyn VegetationPreview,
    pub water: Option<&'a SceneWaterAsset>,
    pub water_masks: &'a BTreeMap<String, Arc<Vec<u8>>>,
    pub water_dirty_layers: usize,
    pub water_preview: WaterPreview,
}

/// 预览缓存只在总览或对应植被页查询。调用者不接触实体清单和后台任务句柄。
pub trait VegetationPreview {
    fn totals(&self, scene: &SceneId) -> (usize, u64);
    fn layer(&self, scene: &SceneId, id: &str, revision: u64) -> MeshPreview;
}

pub struct MeshPreview {
    pub active: Option<ActiveMesh>,
    pub installing: Option<(usize, usize)>,
    pub computing: bool,
}

pub struct ActiveMesh {
    pub applied_revision: u64,
    pub instance_count: usize,
    pub batch_count: usize,
    pub render_node_count: usize,
}

pub struct WaterPreview {
    pub ready: bool,
    pub failed: bool,
    pub in_flight: bool,
    pub computing: bool,
    pub pending: Option<WaterInstall>,
    pub spawns: usize,
}

pub struct WaterInstall {
    pub remaining: usize,
    pub staged: usize,
    pub triangle_count: usize,
}
