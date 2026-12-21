//! 独立视口与原作者共用的只读数据。宿主只能借用本帧来源，不能持有或替换作者草稿。
use bevy::prelude::*;
use feathrise_author_tools::AuthorToolPreview;
use feathrise_scene_content::{SceneId, TerrainId, embedded_surface_trail::SURFACE_TRAIL_BLOCKS};

#[derive(Resource)]
pub struct OverlaySources {
    pub scene: fn(&World) -> Option<PreviewScene<'_>>,
    pub surface: fn(&World) -> Option<&dyn SurfaceTrailRead>,
    pub tree_visible: fn(&World) -> bool,
    pub animation_selection: fn(&World) -> Option<&str>,
}

pub struct PreviewScene<'a> {
    pub id: Option<&'a str>,
    pub revision: u64,
    pub surface_revision: u64,
}

/// 先按固定大小的版本表定位脏块，再从原画布读取单个行块。
pub trait SurfaceTrailRead {
    fn projection_source(&self) -> Option<&SurfaceTrailSource>;
    fn projection_versions(&self) -> &[u64; SURFACE_TRAIL_BLOCKS];
    fn projection_block(&self, block: usize) -> Option<Vec<u8>>;
}

#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SurfaceTrailDrawn;

#[derive(Clone, Debug, PartialEq)]
pub struct SurfaceTrailSource {
    pub scene_id: SceneId, pub terrain: Option<TerrainId>, pub terrain_revision: u64,
    pub transform: [f32;16], pub kind: feathrise_scene_content::SceneTerrainKind,
}

/// 场景树只提供挂载点，独立预览插件负责只读工程对象行。
#[derive(Component, Clone, Copy, Default)]
pub struct ProjectTreeMount;

#[derive(serde::Deserialize)]
pub struct AnimationDiagnostic {
    pub placement_id: String,
    pub summary: String,
}

#[derive(Resource, Default)]
pub struct ProjectAnimationDiagnostic(pub Option<AnimationDiagnostic>);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OverlayLineData {
    pub start: [f32; 3],
    pub end: [f32; 3],
    pub start_color: [f32; 4],
    pub end_color: [f32; 4],
}

/// revision 与快照身份相同；generation 只在画线数据或诊断变化时递增，供宿主合并发送。
#[derive(Resource, Default)]
pub struct EmbeddedOverlay {
    pub revision: u64,
    pub generation: u64,
    pub lines: Vec<OverlayLineData>,
    pub error: Option<String>,
}

#[derive(Resource, Default)]
pub struct EmbeddedAuthorTools {
    pub revision: u64,
    pub scene_id: Option<String>,
    pub generation: u64,
    pub preview: AuthorToolPreview,
    pub error: Option<String>,
}
