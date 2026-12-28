//! 领域快照只能参与本次取景的候选查询，后台工作不借用工作台资源。
use crate::{subscenes, terrain_ground::TerrainGroundSnapshot};
use feathrise_editor_domain_api::scene_interaction::SceneInteractionSnapshot;
use bevy::{ecs::system::SystemParam, prelude::*, tasks::Task};
use feathrise_editor_scene_model::selection::{gameplay, query::{Canvas, Identity, LayerCandidate, PlacementViewportHit}};
use feathrise_editor_surface_model::vegetation::VegetationCompiler;
use {feathrise_scene::{ClipmapGroundHit, ClipmapGroundSnapshot, DynamicClipmapGroundSurface, TerrainGroundEpoch}, feathrise_scene_queries::TerrainObjectQueries};
use feathrise_scene_content::{SceneId, SceneManifestAsset, SceneTerrainKind, SceneTerrainObject, TerrainId};
use std::{collections::BTreeSet, sync::{Arc, Weak}};

/// 父图地面在点击时冻结。旧场景直接使用根 Clipmap，多对象索引另由同一请求持有。
#[derive(Clone, Default)]
pub struct GroundStamp {
    epoch: TerrainGroundEpoch,
    clipmap: Option<Arc<ClipmapGroundSnapshot>>,
    root: Option<([u64; 7], bool)>, // 隐藏根地形时，静水只依赖同代水深，不把根页交给后台做遮挡。
}

/// 候选发布后仅留轻量凭据。不能让一张跨帧卡片固定点击时的地形 BVH 或高度页。
pub struct PickTicket {
    pub placements: Option<PlacementStamp>,
    epoch: TerrainGroundEpoch,
    subscenes: Option<subscenes::Epoch>,
    root: Option<([u64; 7], bool)>,
    terrain: Option<(u64, Arc<()>)>,
    objects: Option<Weak<[SceneTerrainObject]>>,
    hidden: Option<Weak<BTreeSet<TerrainId>>>, // 卡片不延长旧集合寿命，也不迫使下次切换眼睛复制整棵树。
}

impl PickTicket {
    /// 已分帧复核过完整引用。确认时只重读活动标记，没有子场景的输入不锁定子图批次。
    pub fn subscenes_current(&self, scene: &SceneId, activity: &subscenes::PickActivity) -> bool {
        self.subscenes.is_none_or(|epoch| activity.epoch(scene) == Some(epoch))
    }
}

impl Request {
    pub fn pick_ticket(&self) -> PickTicket {
        PickTicket {
            placements: self.placement_stamp.clone(),
            epoch: self.ground_stamp.epoch,
            subscenes: self.subscenes.epoch,
            root: self.ground_stamp.root,
            terrain: self.terrain_ground.as_ref().map(|snapshot| (snapshot.revision, snapshot.content_ticket())),
            objects: (!self.terrain_objects.is_empty()).then(|| Arc::downgrade(&self.terrain_objects)),
            hidden: (!self.hidden_terrains.is_empty()).then(|| Arc::downgrade(&self.hidden_terrains)),
        }
    }
}

/// 旧单根的眼睛只隐藏地形，独立对象清单中的同名 ID 由对象射线自行判断。
pub fn legacy_hidden(manifest: &SceneManifestAsset, hidden: &BTreeSet<TerrainId>) -> bool {
    manifest.terrains.is_none() && !hidden.is_empty() && hidden.contains(&TerrainId::legacy())
}

fn sparse_root(manifest: &SceneManifestAsset) -> bool {
    manifest.terrains.is_none() && manifest.terrain.kind == SceneTerrainKind::SparseClipmap
}

impl GroundStamp {
    /// 后台旧场景射线与主线程复核共用点击时的根地面，纯 GLB 不提供高度资源。
    pub fn clipmap(&self) -> Option<&ClipmapGroundSnapshot> {
        self.clipmap.as_deref()
    }
}

#[derive(SystemParam)]
pub struct PickGround<'w, 's> {
    objects: TerrainObjectQueries<'w, 's>,
    root: Option<Res<'w, DynamicClipmapGroundSurface>>,
}

impl PickGround<'_, '_> {
    pub fn clipmap(&self) -> Option<&ClipmapGroundSnapshot> {
        self.root.as_ref()?.snapshot.as_ref()
    }

    pub fn stamp(&self, manifest: &SceneManifestAsset, hidden: &BTreeSet<TerrainId>,
        water_depth: bool) -> Option<GroundStamp> {
        let epoch = self.objects.ground_epoch(&manifest.id)?;
        let mut stamp = GroundStamp { epoch, ..Default::default() };
        if sparse_root(manifest) {
            let occludes = !legacy_hidden(manifest, hidden);
            if occludes || water_depth {
                let ground = self.clipmap().filter(|ground| ground.scene_id == manifest.id)?;
                stamp.root = Some(ground.content_key());
                if occludes { stamp.clipmap = Some(Arc::new(ground.clone())); }
            }
        }
        Some(stamp)
    }

    /// 只核对活动批次和稳定地面身份。分页与观察中心变化可换查询快照，不能撤销原点击。
    pub fn current(&self, ticket: &PickTicket, manifest: &SceneManifestAsset,
        current: Option<&TerrainGroundSnapshot>, hidden: &Arc<BTreeSet<TerrainId>>) -> bool {
        let visible = ticket.hidden.as_ref().map_or_else(|| hidden.is_empty(),
            |old| std::ptr::eq(old.as_ptr(), Arc::as_ptr(hidden)));
        // 同一作者修订下也可能先换清单，随后才由采集系统撤下旧索引。卡片不能借这段间隙确认。
        let same_objects = match (&ticket.objects, manifest.terrains.as_ref().filter(|list| !list.is_empty())) {
            (Some(old), Some(now)) => std::ptr::eq(old.as_ptr(), Arc::as_ptr(now)),
            (None, None) => true,
            _ => false,
        };
        if !visible || !same_objects || self.objects.ground_epoch(&manifest.id) != Some(ticket.epoch)
            || (sparse_root(manifest) && !legacy_hidden(manifest, hidden) && ticket.root.is_none()) { return false; }
        if let Some(key) = ticket.root
            && (!sparse_root(manifest) || self.clipmap().is_none_or(|now| now.scene_id != manifest.id || now.content_key() != key)) {
            return false;
        }
        match (&ticket.terrain, current) {
            (Some((revision, content)), Some(now)) => now.scene_id == manifest.id && now.revision == *revision
                && now.matches_ticket(ticket.epoch, content),
            (None, None) => true, // 无独立地面的 GLB 场景仍可拾取网格。
            _ => false,
        }
    }
}

/// 整条射线共享一份凭据。即使没有命中，换源、退役再激活也会改变可选集合。
#[derive(Clone, PartialEq)]
pub struct PlacementStamp {
    pub membership: Option<u64>,
    pub gate: Option<feathrise_scene::ScenePlacementGateTicket>,
}

/// 同 ID、同实体也可能热重载 World。确认时还要复核所选根的具体修订和活动状态。
#[derive(Clone)]
pub struct PlacementHit {
    pub root: Entity,
    pub revision: u64,
    pub hit: PlacementViewportHit,
}

#[derive(Clone)] // 至多合并一项最新点击，无任务队列增长。
pub struct Request {
    pub canvas_terrain: Option<feathrise_scene_content::TerrainId>, // 本次作者快照所属画布，不能借用另一网格同名层。
    pub canvas_definition: Option<std::sync::Arc<feathrise_scene_content::SceneTerrainObject>>, // 与候选同批冻结完整来源，换槽后不得借同ID的新定义续接。
    pub water_canvas_definition: Option<std::sync::Arc<feathrise_scene_content::SceneTerrainObject>>, // 水在输入时采集，可能早于所点地表画布恢复，来源不得随后台重采样改派。
    pub hit_terrain: Option<(feathrise_scene_content::TerrainId, usize)>, // 后台真实最近网格，驱动同次点击载入作者画布。
    pub ground_stamp: GroundStamp,
    pub placement_stamp: Option<PlacementStamp>, // 仅在筛选包含摆放时冻结，其他图层独立点选。
    pub terrain_ground: Option<Arc<TerrainGroundSnapshot>>,
    pub incomplete: Option<ClipmapGroundHit>, // 地面未就绪或查询失败不能当作空命中。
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
    pub placement_hits: std::collections::HashMap<String, PlacementHit>, // 保留每实例最近网格供场景树同步。
    pub ticket: u64, // 请求替换淘汰旧任务。
}

pub struct PickBatch {
    pub key: Identity,
    pub request: Request,
    pub canvas: Canvas,
    pub hidden_vegetation: Option<Arc<BTreeSet<String>>>,
    pub asset: Option<Arc<SceneInteractionSnapshot>>,
    pub compiler: Option<VegetationCompiler>,
}

pub type PickResult = (Identity, Request, Vec<LayerCandidate>);

#[derive(Resource)]
pub struct LayerQuery(pub fn(PickBatch) -> Task<PickResult>);
