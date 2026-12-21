//! 跨图层点选冻结世界射线、来源和身份。命中、候选面板、场景树共用原子结果。
use super::{gameplay, subscenes};
use crate::tree::{EditorGltfMeshSelection,WaterAuthoringFeatureKind};
use bevy::prelude::*;
use feathrise_scene_content::{SceneId, TerrainId, SceneSurfaceAsset, SceneVegetationAsset, ScenePlacementAssetTarget};
use std::{collections::{BTreeMap,BTreeSet},sync::Arc};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SelectionFilter {
    #[default]
    All, // 所有可见类别参与同位置候选。
    Surface,    // 只选择地表作者层。
    Vegetation, // 只选择植被作者层。
    Domain,     // 只选择当前已装配应用的作者层。
    Water,      // 静水、河流与瀑布共同进入水体候选。
    Placements, // 单独摆放的GLB实例，按实例ID与刷制植被区分。
    Gameplay,   // 传送点与区域边界共用玩法对象筛选。
}

/// 中央视口命中的两种显式摆放语义。
#[derive(Clone)] // 后台候选只携带稳定身份，不持有ECS实体借用。
pub enum PlacementViewportHit {
    /// 完整Scene0中的真实Blender网格，按节点路径恢复精确高亮身份。
    SceneMesh(EditorGltfMeshSelection),
    /// 直接primitive只选中所属完整摆放记录，不制造不存在的场景节点身份。
    Primitive {
        placement_id: String,            // 资产变换、复制和删除使用稳定记录ID。
        target: ScenePlacementAssetTarget, // 状态栏回显确切MeshN/PrimitiveN目标。
    },
}

#[derive(Clone, Debug, PartialEq, Eq)] // 作者ID而非预设ID构成单选身份。
pub enum LayerTarget {
    TerrainObject(String), // 独立地形与普通摆放、子场景使用不同稳定身份。
    Subscene(String), // 父图只选完整引用，内部成员保持只读。
    Portal(String),     // 传送点以作者稳定ID选择，绝不触发传送。
    Boundary(String),   // 边界选择整条路径而非开始拖动控制点。
    Placement(String),  // 单独摆放资产以整实例稳定ID参与统一轮选。
    Surface(String),    // 地表作者层。
    Vegetation(String), // 植被独立作者画布。
    Domain(String),  // 角色作者层。
    Water(WaterAuthoringFeatureKind, String), // 水域类别与稳定作者ID共同构成身份。
    RootWater(WaterAuthoringFeatureKind, String), // 根水候选始终冻结根来源；正式采用恢复根槽后转为原Water身份。
}

/// 仅由视口确认选择发布，由场景树消费同一正式对象与作者来源。
pub struct ViewportTreeSelection {
    pub revision: u64,
    pub scene_id: SceneId,
    pub terrain: Option<TerrainId>,
    pub target: LayerTarget,
    pub author_index: Option<usize>,
}

#[derive(Clone, Debug)] // 完整后台候选不会携带ECS借用。
pub struct LayerCandidate {
    pub author_index: Option<usize>, // 后台解析的作者数组位置，覆盖侧常数访问。
    pub target: LayerTarget,         // 点击与预高亮共用稳定身份。
    pub label: String,               // 类型前缀与作者名称。
    pub rank: u8,                    // 仅同一深度时区分覆盖层：可见草、地表、承载网格。
    pub distance: f32,               // 真实射线深度优先，不能让类型优先级穿过前景。
}

#[derive(Clone, Debug, PartialEq)] // 每次请求及草稿换代都必须重新验证。
pub struct Identity {
    pub scene_id: SceneId,              // 草稿场景。
    pub revision: u64,           // 联合作者修订。
    pub placement_derived_pose_revision: u64, // 同一作者修订内迟到的贴地仍会改变命中与距离顺序。
    pub domain_hash: String,  // 角色版本可独立于普通图层修订变化。
    pub generation: u64,         // 同图重进隔离。
    pub ticket: u64,             // 后来的点击淘汰旧结果。
    pub filter: SelectionFilter, // 切筛选不采用旧类型列表。
}

#[derive(Clone)] // 至多合并一项最新点击，无任务队列增长。
pub struct Request {
    pub canvas_terrain: Option<feathrise_scene_content::TerrainId>, // 本次作者快照所属画布，不能借用另一网格同名层。
    pub canvas_definition: Option<std::sync::Arc<feathrise_scene_content::SceneTerrainObject>>, // 与候选同批冻结完整来源，换槽后不得借同ID的新定义续接。
    pub water_canvas_definition: Option<std::sync::Arc<feathrise_scene_content::SceneTerrainObject>>, // 水在输入时采集，可能早于所点地表画布恢复，来源不得随后台重采样改派。
    pub hit_terrain: Option<(feathrise_scene_content::TerrainId, usize)>, // 后台真实最近网格，驱动同次点击载入作者画布。
    pub terrain_ground: Option<std::sync::Arc<crate::terrain_ground::TerrainGroundSnapshot>>,
    pub terrain_objects: std::sync::Arc<[feathrise_scene_content::SceneTerrainObject]>,
    pub hidden_terrains: std::sync::Arc<std::collections::BTreeSet<feathrise_scene_content::TerrainId>>,
    pub subscenes: subscenes::Capture,
    pub additive: bool, // Shift在按下时冻结；异步结果不能读取松手后的修饰键。
    pub gameplay: gameplay::Snapshot, // 有界分帧冻结后交付同一个查询worker。
    pub identity: Identity,                  // 点击当帧冻结场景和代次，排队不能迁移到新图。
    pub ray: Ray3d,                          // 点击相机姿态已经冻结。
    pub world: Option<Vec3>,                 // 地形实际三角形命中。
    pub pixel: Vec2,                         // 同位置轮选使用RTT像素。
    pub radius: f32,                         // 角色标记的屏幕点击容差换算世界值。
    pub preferred: Option<u64>,              // 逐株Mesh射线强命中。
    pub vegetation_world: Option<Vec2>,      // 冠层命中以实际Mesh的XZ采样，避免斜视落到树后。
    pub preferred_distance: Option<f32>,     // 真实Mesh射线距离，与角色近远一致比较。
    pub water_candidates: Vec<LayerCandidate>, // 本次点击的全部可见水体，异步合并而不抢占其他图层。
    pub placement_candidates: Vec<LayerCandidate>, // 同一射线全部真实命中的独立资产。
    pub placement_hits: std::collections::HashMap<String, PlacementViewportHit>, // 保留每实例最近网格供场景树同步。
    pub ticket: u64, // 请求替换淘汰旧任务。
}

/// 一份参与和显隐输入同时服务着色候选与后台点选。眼睛按会话共享，作者图不进入此快照。
#[derive(Clone, Default)]
pub struct SurfaceLayerVisibility {
    pub disabled: Option<Arc<BTreeSet<String>>>,
    pub hidden: Option<(Arc<BTreeMap<Option<TerrainId>, BTreeSet<String>>>, Option<TerrainId>)>,
}

impl SurfaceLayerVisibility {
    pub fn enabled(&self, id: &str) -> bool {
        !self.disabled.as_ref().is_some_and(|ids| ids.contains(id))
    }

    pub fn visible(&self, id: &str) -> bool {
        self.enabled(id) && !self.hidden.as_ref().and_then(|(eyes, terrain)| eyes.get(terrain))
            .is_some_and(|ids| ids.contains(id))
    }

    pub fn uses_editor_eyes(&self) -> bool { self.hidden.is_some() }

    pub fn matches(&self, other: &Self) -> bool {
        fn same<T>(a: &Option<Arc<T>>, b: &Option<Arc<T>>) -> bool {
            match (a, b) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            }
        }
        same(&self.disabled, &other.disabled) && match (&self.hidden, &other.hidden) {
            (Some((a, terrain)), Some((b, other))) => terrain == other
                && Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        }
    }
}

pub struct Canvas {
    pub terrain: Option<TerrainId>,
    pub inverse: Mat4,
    pub min: [f32; 2],
    pub max: [f32; 2],
    pub surface: Option<SceneSurfaceAsset>,
    pub surface_visibility: SurfaceLayerVisibility,
    pub indices: Option<Arc<Vec<u8>>>,
    pub weights: Option<Arc<Vec<u8>>>,
    pub vegetation: Option<SceneVegetationAsset>,
    pub densities: BTreeMap<String, Arc<Vec<u8>>>,
}

/// 只过滤预览副本中的作者贡献，由同一组规则重新决定其他层的实际密度。
pub fn hide_layers_in_preview(vegetation: &mut SceneVegetationAsset, hidden: &BTreeSet<String>) -> bool {
    let mut changed = false;
    if let Some(authoring) = &mut vegetation.authoring {
        for layer in &mut authoring.layers {
            if layer.enabled && hidden.contains(&layer.id) {
                layer.enabled = false;
                changed = true;
            }
        }
    }
    changed
}
