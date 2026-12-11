//! 当前 GLB 的蒙皮草稿、单个后台任务及画布手势身份。

use feathrise_editor_core::view_projection::ViewProjection;
use feathrise_editor_animation_model::{data::AnimationDocument, resources::{AnimationEditorState, ModelEditOwner}};
use feathrise_editor_glb_model::weights::{Brush, Prepared, Tool, VertexWeights, WeightDocument};
use super::{posed::{Bookmark, Capture, Gesture}, scene_source::{FrozenSceneSource, SavedSceneProof, SceneCommit, SceneSource}};
use bevy::{gltf::Gltf, prelude::*, tasks::Task};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    path::PathBuf,
    sync::{Arc, atomic::{AtomicBool, Ordering}},
};

pub(super) const STROKE_QUEUE: usize = 128;
pub(super) const BATCH_DABS: usize = 12;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Key {
    pub root: PathBuf,
    pub path: String,
    pub tab: u64,
    pub scene: Option<(feathrise_scene_content::SceneId, String)>,
}

/// 两种入口共享权重索引、工具和手势；这里只区分提交事务的来源身份。
pub(super) enum Source {
    Asset { document: Arc<AnimationDocument>, owner: ModelEditOwner },
    Scene { frozen: Arc<FrozenSceneSource>, root: Entity, world: Mat4 },
}

pub(super) struct Draft {
    pub weights: Arc<[VertexWeights]>,
    pub saved: Arc<[VertexWeights]>,
    /// 会话开始时的原始权重，用于跨权重提交继续进行 A/B 对照。
    pub original: Arc<[VertexWeights]>,
    pub selection: Arc<[u32]>,
    pub shaded: Option<Handle<Mesh>>,
}

pub(super) struct HeatMap {
    pub skin: usize,
    pub joint: usize,
    pub surface: usize,
    pub meshes: BTreeMap<usize, Handle<Mesh>>,
}

/// 大骨架的锁表和默认选骨在现有读取任务内准备，不在画面采用帧同步分配。
pub(super) struct PreparedSession {
    pub(super) doc: Arc<dyn WeightDocument>,
    pub(super) drafts: Vec<Draft>,
    pub(super) locks: BTreeMap<usize, Arc<Vec<bool>>>,
    skin_first: BTreeMap<usize, usize>,
    node_slots: BTreeMap<(usize, usize), usize>,
    surface_by_node: BTreeMap<(usize, usize), usize>,
    skin_surfaces: BTreeMap<usize, Arc<[usize]>>,
    surface: usize,
    joint: usize,
    /// 换序后的对照网格在主世界逐个登记，完整后才采用新会话。
    pub(super) baseline_meshes: Vec<(usize, Mesh)>,
    pub(super) baseline_handles: HashMap<usize, Handle<Mesh>>,
    pub(super) restored_from: Option<Arc<dyn WeightDocument>>,
    /// 同一权重事务的模型和动作来源已在后台重新核对磁盘与外链。
    pub(super) pose_sources_verified: bool,
}

impl PreparedSession {
    pub fn new(doc: Arc<dyn WeightDocument>, cancel: &AtomicBool) -> Result<Self, String> {
        if cancel.load(Ordering::Acquire) { return Err("权重读取已取消".into()); }
        let mut drafts = Vec::new();
        drafts.try_reserve_exact(doc.surface_count()).map_err(|_| "无法为权重图元分配空间")?;
        // 预览按帧登记原始对照；完整容量由后台读取任务准备，避免主线程扩容重排已登记图元。
        let mut baseline_handles = HashMap::new();
        baseline_handles.try_reserve(doc.surface_count()).map_err(|_| "无法为原始对照分配句柄表")?;
        if cancel.load(Ordering::Acquire) { return Err("权重读取已取消".into()); }
        let mut locks = BTreeMap::new();
        let mut skin_first = BTreeMap::new();
        let mut node_slots = BTreeMap::new();
        let mut surface_by_node = BTreeMap::new();
        let mut skin_surfaces = BTreeMap::<usize, Vec<usize>>::new();
        let mut joint = None;
        for (index, surface) in doc.surfaces().enumerate() {
            if index % 256 == 0 && cancel.load(Ordering::Acquire) { return Err("权重读取已取消".into()); }
            drafts.push(Draft { weights: surface.original.clone(), saved: surface.original.clone(),
                original: surface.original.clone(), selection: Arc::from([]), shaded: None });
            // 网格可被多个节点复用；节点与图元共同决定实际编辑对象。
            surface_by_node.entry((surface.node, surface.primitive)).or_insert(index);
            skin_surfaces.entry(surface.skin.index).or_default().push(index);
            if !locks.contains_key(&surface.skin.index) {
                let mut values = Vec::new();
                values.try_reserve_exact(surface.skin.joints.len()).map_err(|_| "无法为骨骼锁定状态分配空间")?;
                while values.len() < surface.skin.joints.len() {
                    if cancel.load(Ordering::Acquire) { return Err("权重读取已取消".into()); }
                    values.resize(values.len().saturating_add(256).min(surface.skin.joints.len()), false);
                }
                skin_first.insert(surface.skin.index, index);
                for (slot, candidate) in surface.skin.joints.iter().enumerate() {
                    if slot % 256 == 0 && cancel.load(Ordering::Acquire) { return Err("权重读取已取消".into()); }
                    node_slots.entry((candidate.node, index)).or_insert(slot);
                    if index == 0 && joint.is_none()
                        && candidate.name.rsplit(':').next().is_some_and(|name| name.eq_ignore_ascii_case("hips"))
                    { joint = Some(slot); }
                }
                locks.insert(surface.skin.index, Arc::new(values));
            }
        }
        if cancel.load(Ordering::Acquire) { return Err("权重读取已取消".into()); }
        let skin_surfaces = skin_surfaces.into_iter().map(|(skin, surfaces)| (skin, surfaces.into())).collect();
        Ok(Self { doc, drafts, locks, skin_first, node_slots, surface_by_node, skin_surfaces,
            surface: 0, joint: joint.unwrap_or(0),
            baseline_meshes: Vec::new(), baseline_handles, restored_from: None,
            pose_sources_verified: false })
    }

    /// 在后台定位实际选中的源节点和图元，不把同一场景文档的首个蒙皮当作目标。
    pub fn select_scene_surface(&mut self, node: usize, mesh: usize, primitive: Option<usize>,
        cancel: &AtomicBool) -> Result<(), String> {
        let index = if let Some(primitive) = primitive {
            self.surface_by_node.get(&(node, primitive)).copied()
        } else {
            self.surface_by_node.range((node, 0)..=(node, usize::MAX)).next().map(|(_, &index)| index)
        }.ok_or("所选场景节点没有可编辑的蒙皮图元")?;
        let info = self.doc.surface(index);
        if info.mesh != mesh { return Err("所选场景节点的蒙皮网格已变化".into()); }
        let mut joint = 0;
        for (slot, candidate) in info.skin.joints.iter().enumerate() {
            if slot % 256 == 0 && cancel.load(Ordering::Acquire) { return Err("权重读取已取消".into()); }
            if candidate.name.rsplit(':').next().is_some_and(|name| name.eq_ignore_ascii_case("hips")) {
                joint = slot;
                break;
            }
        }
        self.surface = index;
        self.joint = joint;
        Ok(())
    }
}

pub(super) struct Session {
    pub key: Key,
    /// 权重空间索引从同一作者草稿冻结，异步提交和画布投影都必须认领此版本。
    pub source: Source,
    pub doc: Arc<dyn WeightDocument>,
    pub gltf: Handle<Gltf>,
    pub drafts: Vec<Draft>,
    /// 只登记与提交基线不同的图元；画布和保存门无需每帧扫描全部图元。
    dirty_surfaces: BTreeSet<usize>,
    weights_revision: u64,
    pub surface: usize,
    pub joint: usize,
    pub heatmap: Option<HeatMap>,
    pub original: bool,
    pub heat: bool,
    pub show_skeleton: bool,
    pub visible_only: bool,
    pub mirror: bool,
    pub mask: bool,
    pub tool: Tool,
    pub edit_tool: Tool,
    pub radius: f32,
    pub strength: f32,
    pub amount: f32,
    pub stale: bool,
    pub locks: BTreeMap<usize, Arc<Vec<bool>>>,
    skin_first: BTreeMap<usize, usize>,
    node_slots: BTreeMap<(usize, usize), usize>,
    surface_by_node: BTreeMap<(usize, usize), usize>,
    pub(super) skin_surfaces: BTreeMap<usize, Arc<[usize]>>,
}

impl Session {
    #[cfg(test)]
    pub fn new(key: Key, gltf: Handle<Gltf>, doc: Arc<dyn WeightDocument>, source: Arc<AnimationDocument>, owner: ModelEditOwner) -> Self {
        Self::with_prepared(key, gltf, PreparedSession::new(doc, &AtomicBool::new(false)).unwrap(),
            Source::Asset { document: source, owner })
    }

    pub fn with_prepared(key: Key, gltf: Handle<Gltf>, prepared: PreparedSession, source: Source) -> Self {
        let PreparedSession { doc, drafts, locks, skin_first, node_slots, surface_by_node, skin_surfaces, surface, joint, .. } = prepared;
        Self {
            key,
            source,
            doc,
            gltf,
            drafts,
            dirty_surfaces: BTreeSet::new(),
            weights_revision: 0,
            surface,
            joint,
            heatmap: None,
            original: false,
            heat: true,
            show_skeleton: true,
            visible_only: true,
            mirror: false,
            mask: false,
            tool: Tool::Bone,
            edit_tool: Tool::Point,
            radius: 32.0,
            strength: 0.3,
            amount: 0.5,
            stale: false,
            locks,
            skin_first,
            node_slots,
            surface_by_node,
            skin_surfaces,
        }
    }

    pub fn asset_source(&self) -> Option<(&Arc<AnimationDocument>, ModelEditOwner)> {
        match &self.source { Source::Asset { document, owner } => Some((document, *owner)), _ => None }
    }

    /// 资产动画只属于独立 GLB；场景实例的姿态必须由自己的实例来源认领。
    pub fn asset_motion_active(&self, animation: Option<&AnimationEditorState>) -> bool {
        self.asset_source().is_some() && animation.is_some_and(AnimationEditorState::weight_motion_active)
    }

    pub fn root(&self) -> Entity {
        match &self.source { Source::Asset { owner, .. } => owner.root, Source::Scene { root, .. } => *root }
    }

    pub fn host(&self) -> crate::viewport::components::ViewportHost {
        match self.source { Source::Asset { .. } => crate::viewport::components::ViewportHost::Asset,
            Source::Scene { .. } => crate::viewport::components::ViewportHost::Scene }
    }

    pub fn world_from_model(&self) -> Mat4 {
        match &self.source { Source::Asset { .. } => Mat4::IDENTITY, Source::Scene { world, .. } => *world }
    }

    pub fn generation(&self) -> u64 {
        match &self.source { Source::Asset { owner, .. } => owner.generation, Source::Scene { .. } => 0 }
    }

    pub fn set_tool(&mut self, tool: Tool) {
        self.tool = tool;
        if tool != Tool::Bone {
            self.edit_tool = tool;
        }
    }

    /// 同步继承工具偏好及活动身份；选区、锁表和对照由后台核对后整体交接。
    pub fn inherit_settings(&mut self, previous: &Session) {
        self.heat = previous.heat;
        self.show_skeleton = previous.show_skeleton;
        self.visible_only = previous.visible_only;
        self.mirror = previous.mirror;
        self.mask = previous.mask;
        self.tool = previous.tool;
        self.edit_tool = previous.edit_tool;
        self.radius = previous.radius;
        self.strength = previous.strength;
        self.amount = previous.amount;
        let old_surface = previous.doc.surface(previous.surface);
        let selected_node = old_surface.skin.joints[previous.joint].node;
        // 写时复制可能改变 Mesh/skin 编号，但同一节点的原图元身份不变。
        if let Some(&surface) = self.surface_by_node.get(&(old_surface.node, old_surface.primitive)) {
            self.surface = surface;
        }
        if let Some((surface, joint)) = self.locate_joint(selected_node) {
            self.surface = surface;
            self.joint = joint;
        }
    }

    /// 场景树和动作属性都按模型节点找权重槽，优先保留正在编辑的图元。
    pub fn locate_joint(&self, model_node: usize) -> Option<(usize, usize)> {
        let skin = self.doc.surface(self.surface).skin.index;
        if let Some(first) = self.skin_first.get(&skin)
            && let Some(&slot) = self.node_slots.get(&(model_node, *first))
        { return Some((self.surface, slot)); }
        let (&(_, surface), &slot) = self.node_slots.range((model_node, 0)..=(model_node, usize::MAX)).next()?;
        Some((surface, slot))
    }

    pub fn locate_surface(&self, node: usize, mesh: usize, primitive: Option<usize>) -> Option<usize> {
        let index = if let Some(primitive) = primitive {
            *self.surface_by_node.get(&(node, primitive))?
        } else {
            *self.surface_by_node.range((node, 0)..=(node, usize::MAX)).next()?.1
        };
        (self.doc.surface(index).mesh == mesh).then_some(index)
    }

    pub fn locate_skin(&self, node: usize, skin: usize) -> Option<usize> {
        let index = *self.surface_by_node.range((node, 0)..=(node, usize::MAX)).next()?.1;
        (self.doc.surface(index).skin.index == skin).then_some(index)
    }

    pub fn dirty(&self) -> bool {
        !self.dirty_surfaces.is_empty()
    }

    pub fn set_weights(&mut self, surface: usize, weights: Arc<[VertexWeights]>) -> Option<Arc<[VertexWeights]>> {
        let draft = &mut self.drafts[surface];
        if Arc::ptr_eq(&draft.weights, &weights) { return None; }
        let previous = std::mem::replace(&mut draft.weights, weights);
        self.weights_revision = self.weights_revision.wrapping_add(1);
        if Arc::ptr_eq(&draft.weights, &draft.saved) {
            self.dirty_surfaces.remove(&surface);
        } else {
            self.dirty_surfaces.insert(surface);
        }
        Some(previous)
    }

    pub fn weights_revision(&self) -> u64 { self.weights_revision }

    /// 仅已确认的提交可以推进基线；多图元按预算接纳，期间仍占用原事务槽。
    pub fn accept_submitted(&mut self, revision: u64, budget: usize,
        retired: &mut Vec<Arc<[VertexWeights]>>) -> Result<bool, String> {
        if self.weights_revision != revision {
            return Err("权重提交期间草稿已变化，新修改仍保留".into());
        }
        for _ in 0..budget {
            let Some(surface) = self.dirty_surfaces.pop_first() else { break };
            let draft = &mut self.drafts[surface];
            retired.push(std::mem::replace(&mut draft.saved, draft.weights.clone()));
        }
        Ok(self.dirty_surfaces.is_empty())
    }

    pub fn current_locks(&self) -> &Arc<Vec<bool>> {
        &self.locks[&self.doc.surface(self.surface).skin.index]
    }

    pub fn brush(&self) -> Brush {
        Brush {
            tool: self.tool,
            joint: self.joint,
            radius: self.radius,
            strength: self.strength,
            visible_only: self.visible_only,
            mirror: self.mirror,
            restrict_selection: self.mask,
            locks: self.current_locks().clone(),
        }
    }

}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Message)]
pub(crate) enum TreePick {
    Joint(usize),
    Mesh { node: usize, mesh: usize, primitive: Option<usize> },
    Skin { node: usize, skin: usize },
}

pub(super) struct Stroke {
    pub surface: usize,
    pub document: std::sync::Weak<dyn WeightDocument>,
    pub before: Arc<[VertexWeights]>,
    pub brush: Brush,
    pub view: ViewProjection,
    pub latest: Vec2,
    pub last_queued: Vec2,
    pub dabs: VecDeque<Vec2>,
    pub extend: bool,
    pub released: bool,
    pub cancelled: bool,
    pub cancelled_by_user: bool,
    pub problem: Option<Gesture>,
}

impl Stroke {
    /// 侧栏切换不能认领另一笔动作、另一个容器或同一时间的新姿态。
    pub fn matches_pose(&self, gesture: &Gesture) -> bool {
        self.problem.as_ref().is_some_and(|active| active.root == gesture.root
            && active.bookmark.frame == gesture.bookmark.frame
            && std::sync::Weak::ptr_eq(&active.pose, &gesture.pose))
    }

    pub fn advance(&mut self, position: Vec2, force_end: bool) {
        self.latest = position;
        if !self.brush.tool.paint() {
            return;
        }
        let pixels = self.view.size * self.view.inverse_scale;
        let distance = ((position - self.last_queued) * pixels).length();
        if distance < 0.01 {
            return;
        }
        let spacing = (self.brush.radius * 0.25).max(2.0);
        let count = (distance / spacing).floor() as usize;
        let count = if force_end { count.max(1) } else { count };
        if count == 0 {
            return;
        }
        let first = self.last_queued;
        let capacity = (STROKE_QUEUE - self.dabs.len()).min(count);
        for step in 1..=capacity {
            let t = if force_end {
                step as f32 / count as f32
            } else {
                (step as f32 * spacing / distance).min(1.0)
            };
            self.last_queued = first.lerp(position, t);
            self.dabs.push_back(self.last_queued);
        }
    }
}

/// 已松手的动作帧笔画等待模型事务槽时，仅保留轻量来源身份，不另建历史。
pub(super) struct ConfirmedPoseStroke {
    pub key: Key,
    pub document: std::sync::Weak<dyn WeightDocument>,
    pub revision: u64,
    pub gesture: Gesture,
}

pub(super) enum Reason {
    Display,
    Problem(Gesture, u64),
    PosedStroke(Gesture, u64),
    Edit,
    Stroke,
    Rollback,
}

/// 后台笔画只能应用到开始计算时的同一文档及图元草稿。
pub(super) struct ApplyIdentity {
    pub document: std::sync::Weak<dyn WeightDocument>,
    pub before: std::sync::Weak<[VertexWeights]>,
    pub full_heat: bool,
}

pub(super) enum Outcome {
    Open {
        key: Key,
        gltf: Handle<Gltf>,
        prepared: PreparedSession,
        source: Arc<AnimationDocument>,
        owner: ModelEditOwner,
    },
    Apply {
        result: Prepared,
        reason: Reason,
        identity: ApplyIdentity,
    },
    Locks {
        document: std::sync::Weak<dyn WeightDocument>,
        skin: usize,
        before: Arc<Vec<bool>>,
        result: Result<Arc<Vec<bool>>, String>,
    },
    OpenScene {
        key: Key,
        source: Arc<FrozenSceneSource>,
        prepared: PreparedSession,
    },
    SceneEncoded {
        key: Key,
        source: Arc<FrozenSceneSource>,
        bytes: Arc<Vec<u8>>,
        revision: u64,
    },
}

pub(super) struct Work {
    pub key: Key,
    pub cancel: Arc<AtomicBool>,
    pub phase: WorkPhase,
    /// 恢复任务需持续占用单槽，直到取消后的后台计算真正退出。
    pub reload: Option<ReloadIdentity>,
}

pub(super) struct ReloadIdentity {
    pub source: std::sync::Weak<AnimationDocument>,
    pub document: std::sync::Weak<dyn WeightDocument>,
    pub gltf: Handle<Gltf>,
    pub owner: ModelEditOwner,
    pub revision: u64,
}

pub(super) struct ReloadSnapshot {
    pub source: Arc<AnimationDocument>,
    pub gltf: Handle<Gltf>,
    pub owner: ModelEditOwner,
    pub snapshot: super::restore::Snapshot,
    pub pose_motion: Option<Arc<AnimationDocument>>,
}

pub(super) struct SceneReloadSnapshot {
    pub origin: SceneSource,
    pub snapshot: super::restore::Snapshot,
    pub saved: Option<Arc<SavedSceneProof>>,
}

/// 热图关联图元只冻结已有权重引用，按帧预算进入同一后台工作槽。
pub(super) struct PeerSnapshot {
    pub doc: Arc<dyn WeightDocument>,
    pub revision: u64,
    pub surface: usize,
    pub joint: usize,
    pub before: Arc<[VertexWeights]>,
    pub selection: Arc<[u32]>,
    pub operation: super::systems::PendingOperation,
    pub reason: Reason,
    pub identity: ApplyIdentity,
    pub indices: Arc<[usize]>,
    pub peers: super::restore::SurfaceChunks<Option<(usize, Arc<[VertexWeights]>)>>,
}

/// 文件和场景共用同一分批冻结器；事务来源只决定随后进入哪条既有历史。
pub(super) enum CommitSource {
    Asset { source: Arc<AnimationDocument>, owner: ModelEditOwner, cursor: usize, pose: Option<Gesture> },
    Scene { source: Arc<FrozenSceneSource> },
}

pub(super) struct CommitSnapshot {
    pub document: Arc<dyn WeightDocument>,
    pub revision: u64,
    pub surfaces: super::restore::SurfaceChunks<Arc<[VertexWeights]>>,
    pub source: CommitSource,
}

pub(super) enum WorkPhase {
    SnapshotReload(Option<ReloadSnapshot>),
    SnapshotSceneReload(Option<SceneReloadSnapshot>),
    SnapshotPeers(Option<PeerSnapshot>),
    SnapshotCommit(Option<CommitSnapshot>),
    Compute(Task<Result<Outcome, String>>),
    RegisterBaseline {
        outcome: Outcome,
    },
    RegisterHeat {
        result: Prepared,
        reason: Reason,
        identity: ApplyIdentity,
        handles: BTreeMap<usize, Handle<Mesh>>,
    },
}

/// 点选、切骨和转动视图都可以继续进行；完成时回到从动作属性进入的那一刻。
pub(super) struct PoseReturn {
    pub key: Key,
    pub bookmark: Bookmark,
    pub source_node: usize,
    pub model_node: usize,
}

/// 自己的权重事务换模型根时，保留书签意图直到新文档、来源和绑定共同确认。
pub(super) struct PoseHandoff {
    pub key: Key,
    pub generation: u64,
    pub cursor: usize,
    pub model: std::sync::Weak<AnimationDocument>,
    pub motion: std::sync::Weak<AnimationDocument>,
    pub motion_path: PathBuf,
    pub rest: Option<feathrise_editor_animation_model::resources::WeightFrame>,
    pub verified: bool,
}

/// 场景权重只继承本次已确认历史的源版本；磁盘与外链仍由后台重读复核。
pub(super) struct SceneHandoff {
    pub key: Key,
    pub source: std::sync::Weak<FrozenSceneSource>,
    pub document: std::sync::Weak<dyn WeightDocument>,
    pub edits: crate::authoring::source_glbs::SourceGlbEdits,
    pub revision: u64,
    pub save_sequence: u64,
    pub expected_hash: String,
    pub saved: Option<Arc<SavedSceneProof>>,
}

pub(super) enum Commit {
    Asset { key: Key, source: Arc<AnimationDocument>, cursor: usize, revision: u64 },
    /// 顶栏 Undo/Redo 必须确认同一条权重历史实际被动画文档采用。
    History { key: Key, source: Arc<AnimationDocument>, cursor: usize, undo: bool,
        before: std::sync::Weak<AnimationDocument>, after: std::sync::Weak<AnimationDocument> },
    Scene { key: Key, commit: SceneCommit, source: std::sync::Weak<FrozenSceneSource>, revision: u64 },
    /// 已取得精确场景回执，分帧更新权重基线前不能放开事务槽。
    SceneAdopting { key: Key, source: std::sync::Weak<FrozenSceneSource>, revision: u64,
        edits: crate::authoring::source_glbs::SourceGlbEdits, authoring_revision: u64,
        save_sequence: u64, expected_hash: String },
}

pub(super) struct AwaitingScene {
    pub key: Key,
    pub source: Arc<FrozenSceneSource>,
    pub prepared: PreparedSession,
    pub selected_node: bool,
    pub restore: Option<SceneRestoreIdentity>,
}

#[derive(Clone)]
pub(super) struct SceneRestoreIdentity {
    pub document: std::sync::Weak<dyn WeightDocument>,
    pub revision: u64,
    pub expected_hash: String,
    /// 界面回执只保存弱身份；大来源由当前交接或后台任务持有并在后台退休。
    pub saved: Option<std::sync::Weak<SavedSceneProof>>,
}

pub(super) struct SceneOpening {
    pub source: SceneSource,
    /// 首次进入要求原网格仍被选中；会话刷新期间允许改选同实例内的骨骼。
    pub selected_node: bool,
    pub restore: Option<SceneRestoreIdentity>,
}

#[derive(Resource, Default)]
pub(crate) struct WeightEditor {
    pub(super) session: Option<Session>,
    pub(super) opening: Option<(PathBuf, String)>,
    pub(super) scene_opening: Option<SceneOpening>,
    pub(super) awaiting_scene: Option<AwaitingScene>,
    pub(super) work: Option<Work>,
    pub(super) commit: Option<Commit>,
    pub(super) commit_failed: bool,
    pub(super) stroke: Option<Stroke>,
    pub(super) confirmed_pose_stroke: Option<ConfirmedPoseStroke>,
    pub(super) capture: Option<Capture>,
    pub(super) problem: Option<Bookmark>,
    pub(super) pose_return: Option<PoseReturn>,
    pub(super) pose_handoff: Option<PoseHandoff>,
    pub(super) scene_handoff: Option<SceneHandoff>,
    pub(super) notice: String,
    pub(super) refresh: bool,
    /// 只有调权事务自身保证拓扑未变，才可把顶点选区带入下一版。
    pub(super) refresh_selection: bool,
    /// 文件权重事务的精确目标，保存回执可把资格传给同一文档的重读版本。
    pub(super) asset_selection_source: Option<std::sync::Weak<AnimationDocument>>,
    pub(super) baseline_revision: u64,
    pub(super) revision: u64,
    pub(super) mouse: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SceneWeightGate { Ready, Pending, Failed }

impl WeightEditor {
    /// 场景保存和历史共用此门，直到当前实例的权重整笔进入同一场景历史。
    pub(crate) fn scene_gate(&self, scene: &feathrise_scene_content::SceneId) -> SceneWeightGate {
        let Some(session) = self.session.as_ref().filter(|session| matches!(&session.source, Source::Scene { .. })
            && session.key.scene.as_ref().is_some_and(|(id, _)| id == scene)) else { return SceneWeightGate::Ready };
        if session.dirty() && (self.commit_failed || session.stale) { return SceneWeightGate::Failed; }
        if session.dirty() || self.busy() { SceneWeightGate::Pending } else { SceneWeightGate::Ready }
    }

    /// 仅同一场景实例中属于当前蒙皮的节点可以改变共同选骨状态。
    pub(crate) fn scene_joint(&self, scene: &feathrise_scene_content::SceneId, placement: &str, node: usize) -> bool {
        self.session.as_ref().is_some_and(|session| !session.stale
            && session.key.scene.as_ref().is_some_and(|(id, owner)| id == scene && owner == placement)
            && session.locate_joint(node).is_some())
    }

    pub(super) fn processing(&self) -> bool {
        self.work.is_some() || self.commit.is_some() || self.stroke.is_some() || self.capture.is_some()
    }

    pub(super) fn busy(&self) -> bool {
        self.processing() || self.confirmed_pose_stroke.is_some()
    }

    /// 同一回滚流程区分用户主动取消和真实后台失败，不覆盖来源换代等错误。
    pub(super) fn stroke_error(&self, error: String) -> String {
        if self.stroke.as_ref().is_some_and(|stroke| stroke.cancelled_by_user)
            && matches!(error.as_str(), "已取消人形绑骨任务" | "权重图元准备已取消"
                | "热力图登记已取消" | "权重姿态采样已取消")
        {
            "本笔已取消，正在恢复原有权重".into()
        } else {
            error
        }
    }

    /// 画布与场景树共用选中骨骼和热力图刷新路径。
    pub(super) fn select_joint(&mut self, surface: usize, joint: usize) {
        if let Some(session) = self.session.as_mut()
            && (session.surface, session.joint) != (surface, joint)
            && surface < session.doc.surface_count()
            && joint < session.doc.surface(surface).skin.joints.len()
        {
            session.surface = surface;
            session.joint = joint;
            self.refresh = true;
            self.bump();
        }
    }

    pub(crate) fn owns_mouse(&self) -> bool {
        self.mouse
    }
    pub(crate) fn dirty(&self) -> bool {
        self.session.as_ref().is_some_and(Session::dirty)
    }

    pub(crate) fn protects_file_changes(&self, sources: &feathrise_editor_project_browser_model::file_operations::FileSources) -> bool {
        let overlaps = |key: &Key| sources.overlaps(&key.root.join(&key.path));
        self.work.as_ref().is_some_and(|work| overlaps(&work.key))
            || self.session.as_ref().is_some_and(|session| (session.dirty() || self.busy()) && overlaps(&session.key))
    }

    pub(crate) fn apply_file_receipt(&mut self, receipt: &feathrise_editor_project_browser_model::file_operations::FileOperationReceipt) {
        if let Some(session) = self.session.as_mut()
            && receipt.change_for(&session.key.root.join(&session.key.path)).is_some_and(|(change, _)| !change.source_retained)
        {
            // 源路径实际消失即停用旧笔刷和保存入口，不依赖异步热更新恰好先于鼠标输入。
            session.stale = true;
            self.notice = "调权源 GLB 已移动或删除，请在新位置打开模型".into();
            self.bump();
        }
    }

    pub(in crate::ui::asset_preview) fn selected_tree(
        &self,
        tab: Option<u64>,
    ) -> Option<[TreePick; 4]> {
        let session = self
            .session
            .as_ref()
            .filter(|session| Some(session.key.tab) == tab)?;
        let surface = session.doc.surface(session.surface);
        Some([
            TreePick::Mesh { node: surface.node, mesh: surface.mesh, primitive: None },
            TreePick::Mesh { node: surface.node, mesh: surface.mesh, primitive: Some(surface.primitive) },
            TreePick::Skin { node: surface.node, skin: surface.skin.index },
            TreePick::Joint(surface.skin.joints[session.joint as usize].node),
        ])
    }

    pub(super) fn bump(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use feathrise_editor_glb_model::weights::{EditRequest, Joint, Prepared, Skin, SurfaceInfo};

    struct SharedSkin(SurfaceInfo);
    impl WeightDocument for SharedSkin {
        fn surface_count(&self) -> usize { 3 }
        fn surface(&self, _: usize) -> &SurfaceInfo { &self.0 }
        fn rigid_count(&self) -> usize { 0 }
        fn rigid_primitive(&self, _: usize) -> (usize, usize) { unreachable!() }
        fn rest_positions(&self, _: usize) -> &[Vec3] { &[] }
        fn rest_visible(&self, _: Ray3d, _: Vec3, _: f32) -> bool { false }
        fn prepare(&self, _: EditRequest, _: &AtomicBool) -> Result<Prepared, String> { unreachable!() }
        fn encode_bytes(&self, _: &[Arc<[VertexWeights]>], _: &AtomicBool) -> Result<Arc<Vec<u8>>, String> { unreachable!() }
    }

    #[test]
    fn large_shared_skin_prepares_one_lock_table_and_observes_cancellation() {
        let count = 65_537;
        let joints = (0..count).map(|index| Joint { node: index,
            name: if index == count - 1 { "hips".into() } else { String::new() },
            parent: None, opposite: None, rest: Vec3::ZERO }).collect();
        let skin = Arc::new(Skin { index: 3, joints, inverse_bindposes: Vec::new(), mirror: None });
        let doc: Arc<dyn WeightDocument> = Arc::new(SharedSkin(SurfaceInfo {
            node: 0, mesh: 0, primitive: 0, name: String::new(), skin, original: Arc::from([]),
        }));
        assert!(PreparedSession::new(doc.clone(), &AtomicBool::new(true)).is_err());
        let prepared = PreparedSession::new(doc, &AtomicBool::new(false)).unwrap();
        assert_eq!(prepared.drafts.len(), 3);
        assert_eq!(prepared.locks.len(), 1);
        assert_eq!(prepared.locks[&3].len(), count);
        assert_eq!(prepared.joint, count - 1);
        assert_eq!(prepared.node_slots.len(), count);
        assert_eq!(prepared.node_slots.get(&(count - 1, 0)), Some(&(count - 1)));
    }

    struct MultipleSkins(Vec<SurfaceInfo>);
    impl WeightDocument for MultipleSkins {
        fn surface_count(&self) -> usize { self.0.len() }
        fn surface(&self, index: usize) -> &SurfaceInfo { &self.0[index] }
        fn rigid_count(&self) -> usize { 0 }
        fn rigid_primitive(&self, _: usize) -> (usize, usize) { unreachable!() }
        fn rest_positions(&self, _: usize) -> &[Vec3] { &[] }
        fn rest_visible(&self, _: Ray3d, _: Vec3, _: f32) -> bool { false }
        fn prepare(&self, _: EditRequest, _: &AtomicBool) -> Result<Prepared, String> { unreachable!() }
        fn encode_bytes(&self, _: &[Arc<[VertexWeights]>], _: &AtomicBool) -> Result<Arc<Vec<u8>>, String> { unreachable!() }
    }

    #[test]
    fn baseline_handle_table_is_reserved_before_incremental_mesh_registration() {
        let skin = Arc::new(Skin { index: 0, joints: vec![Joint { node: 0, name: String::new(),
            parent: None, opposite: None, rest: Vec3::ZERO }], inverse_bindposes: vec![Mat4::IDENTITY], mirror: None });
        let surfaces = (0..513).map(|node| SurfaceInfo { node, mesh: node, primitive: 0,
            name: String::new(), skin: skin.clone(), original: Arc::from([]) }).collect();
        let doc: Arc<dyn WeightDocument> = Arc::new(MultipleSkins(surfaces));
        let mut prepared = PreparedSession::new(doc, &AtomicBool::new(false)).unwrap();
        let capacity = prepared.baseline_handles.capacity();
        assert!(capacity >= 513);
        let meshes = Assets::<Mesh>::default();
        for surface in 0..513 {
            prepared.baseline_handles.insert(surface, meshes.reserve_handle());
            assert_eq!(prepared.baseline_handles.capacity(), capacity, "分帧登记不应重新扩容句柄表");
        }
    }

    #[test]
    fn dirty_surfaces_are_incremental_and_only_the_submitted_revision_advances() {
        let skin = Arc::new(Skin { index: 0, joints: vec![Joint { node: 0, name: String::new(),
            parent: None, opposite: None, rest: Vec3::ZERO }], inverse_bindposes: vec![Mat4::IDENTITY], mirror: None });
        let baseline: Arc<[VertexWeights]> = vec![VertexWeights { joints: [0; 4], weights: [1., 0., 0., 0.] }].into();
        let surfaces = (0..513).map(|node| SurfaceInfo { node, mesh: node, primitive: 0,
            name: String::new(), skin: skin.clone(), original: baseline.clone() }).collect();
        let doc: Arc<dyn WeightDocument> = Arc::new(MultipleSkins(surfaces));
        let mut json = br#"{"asset":{"version":"2.0"},"scenes":[{"nodes":[0]}],"nodes":[{}]}"#.to_vec();
        json.resize(json.len().next_multiple_of(4), b' ');
        let mut bytes = b"glTF".to_vec();
        bytes.extend(2_u32.to_le_bytes()); bytes.extend((20_u32 + json.len() as u32).to_le_bytes());
        bytes.extend((json.len() as u32).to_le_bytes()); bytes.extend(b"JSON"); bytes.extend(json);
        let document = Arc::new(AnimationDocument::from_glb_bytes(std::path::Path::new("fixture.glb"), bytes).unwrap());
        let key = Key { root: Default::default(), path: "fixture.glb".into(), tab: 1, scene: None };
        let owner = ModelEditOwner { tab: 1, root: Entity::PLACEHOLDER, generation: 1 };
        let mut session = Session::new(key, Handle::default(), doc, document, owner);
        let _ = session.set_weights(0, baseline.clone());
        assert!(!session.dirty());
        let equal_content: Arc<[VertexWeights]> = baseline.to_vec().into();
        let _ = session.set_weights(0, equal_content);
        assert!(session.dirty(), "保留原先的 Arc 身份语义");
        let _ = session.set_weights(0, baseline.clone());
        assert!(!session.dirty(), "回到原始基线必须清除脏位");
        let edited: Arc<[VertexWeights]> = vec![VertexWeights { joints: [0; 4], weights: [0.5, 0.5, 0., 0.] }].into();
        for surface in 0..513 { let _ = session.set_weights(surface, edited.clone()); }
        let submitted = session.weights_revision();
        let mut retired = Vec::new();
        assert!(!session.accept_submitted(submitted, 256, &mut retired).unwrap());
        assert_eq!(retired.len(), 256);
        assert_eq!(session.dirty_surfaces.len(), 257);
        assert!(Arc::ptr_eq(&session.drafts[0].saved, &edited));
        assert!(Arc::ptr_eq(&session.drafts[512].saved, &baseline));
        let _ = session.set_weights(0, baseline.clone()); // 迟到回执不能把较新的修改误认作已提交。
        assert!(session.accept_submitted(submitted, 256, &mut retired).is_err());
        assert!(session.dirty_surfaces.contains(&0) && session.dirty_surfaces.contains(&512));
        let current = session.weights_revision();
        assert!(!session.accept_submitted(current, 256, &mut retired).unwrap());
        assert!(session.accept_submitted(current, 256, &mut retired).unwrap());
        assert!(!session.dirty());
    }

    #[test]
    fn node_index_prefers_the_current_surface_and_then_the_first_matching_skin() {
        let skin = |index, nodes: &[usize]| Arc::new(Skin { index, joints: nodes.iter().map(|&node| Joint {
            node, name: String::new(), parent: None, opposite: None, rest: Vec3::ZERO,
        }).collect(), inverse_bindposes: Vec::new(), mirror: None });
        let first = skin(8, &[5, 7]);
        let second = skin(4, &[7, 9]);
        let surface = |skin| SurfaceInfo { node: 0, mesh: 0, primitive: 0, name: String::new(), skin, original: Arc::from([]) };
        let doc: Arc<dyn WeightDocument> = Arc::new(MultipleSkins(vec![surface(first.clone()), surface(second), surface(first)]));
        let mut json = br#"{"asset":{"version":"2.0"},"scenes":[{"nodes":[0]}],"nodes":[{}]}"#.to_vec();
        json.resize(json.len().next_multiple_of(4), b' ');
        let mut bytes = b"glTF".to_vec();
        bytes.extend(2_u32.to_le_bytes());
        bytes.extend((20_u32 + json.len() as u32).to_le_bytes());
        bytes.extend((json.len() as u32).to_le_bytes());
        bytes.extend(b"JSON");
        bytes.extend(json);
        let document = Arc::new(AnimationDocument::from_glb_bytes(std::path::Path::new("fixture.glb"), bytes).unwrap());
        let key = Key { root: Default::default(), path: "fixture.glb".into(), tab: 1, scene: None };
        let owner = ModelEditOwner { tab: 1, root: Entity::PLACEHOLDER, generation: 1 };
        let mut session = Session::new(key, Handle::default(), doc, document, owner);
        session.surface = 2;
        assert_eq!(session.locate_joint(7), Some((2, 1)));
        session.surface = 1;
        assert_eq!(session.locate_joint(7), Some((1, 0)));
        assert_eq!(session.locate_joint(5), Some((0, 0)));
        session.surface = 0;
        assert_eq!(session.locate_joint(9), Some((1, 1)));
        assert_eq!(session.locate_joint(99), None);
    }

    #[test]
    fn scene_entry_selects_exact_node_mesh_and_primitive() {
        let skin = Arc::new(Skin { index: 4, joints: vec![
            Joint { node: 9, name: "root".into(), parent: None, opposite: None, rest: Vec3::ZERO },
            Joint { node: 10, name: "rig:Hips".into(), parent: Some(0), opposite: None, rest: Vec3::ZERO },
        ], inverse_bindposes: Vec::new(), mirror: None });
        let surface = |node, mesh, primitive| SurfaceInfo { node, mesh, primitive,
            name: String::new(), skin: skin.clone(), original: Arc::from([]) };
        let doc: Arc<dyn WeightDocument> = Arc::new(MultipleSkins(vec![
            surface(3, 0, 0), surface(5, 4, 0), surface(5, 4, 1),
        ]));
        let cancel = AtomicBool::new(false);
        let mut prepared = PreparedSession::new(doc, &cancel).unwrap();
        assert!(prepared.select_scene_surface(5, 4, Some(1), &cancel).is_ok());
        assert_eq!((prepared.surface, prepared.joint), (2, 1));
        assert!(prepared.select_scene_surface(5, 0, Some(1), &cancel).is_err(), "同节点的其他 mesh 不能冒充");
        assert!(prepared.select_scene_surface(3, 0, Some(1), &cancel).is_err(), "不同节点的同号图元不能冒充");
        assert!(prepared.select_scene_surface(5, 4, None, &cancel).is_ok());
        assert_eq!(prepared.surface, 1, "选择完整网格时从该节点的首个图元开始");
        cancel.store(true, Ordering::Release);
        assert!(prepared.select_scene_surface(5, 4, Some(1), &cancel).is_err());
    }

    #[test]
    fn shared_mesh_lookup_and_refresh_keep_the_selected_node_and_primitive() {
        let skin = |index, nodes: &[usize]| Arc::new(Skin { index, joints: nodes.iter().map(|&node| Joint {
            node, name: String::new(), parent: None, opposite: None, rest: Vec3::ZERO,
        }).collect(), inverse_bindposes: Vec::new(), mirror: None });
        let surface = |node, mesh, primitive, skin| SurfaceInfo {
            node, mesh, primitive, name: String::new(), skin, original: Arc::from([]),
        };
        let first = skin(0, &[7, 9]);
        let second = skin(1, &[7, 9]);
        let doc: Arc<dyn WeightDocument> = Arc::new(MultipleSkins(vec![
            surface(3, 0, 0, first.clone()), surface(3, 0, 1, first),
            surface(5, 0, 0, second.clone()), surface(5, 0, 1, second),
        ]));
        let mut json = br#"{"asset":{"version":"2.0"},"scenes":[{"nodes":[0]}],"nodes":[{}]}"#.to_vec();
        json.resize(json.len().next_multiple_of(4), b' ');
        let mut bytes = b"glTF".to_vec();
        bytes.extend(2_u32.to_le_bytes()); bytes.extend((20_u32 + json.len() as u32).to_le_bytes());
        bytes.extend((json.len() as u32).to_le_bytes()); bytes.extend(b"JSON"); bytes.extend(json);
        let document = Arc::new(AnimationDocument::from_glb_bytes(std::path::Path::new("fixture.glb"), bytes).unwrap());
        let key = Key { root: Default::default(), path: "fixture.glb".into(), tab: 1, scene: None };
        let owner = ModelEditOwner { tab: 1, root: Entity::PLACEHOLDER, generation: 1 };
        let mut previous = Session::new(key.clone(), Handle::default(), doc, document.clone(), owner);
        assert_eq!(previous.locate_surface(3, 0, Some(1)), Some(1));
        assert_eq!(previous.locate_surface(5, 0, Some(1)), Some(3));
        assert_eq!(previous.locate_skin(5, 1), Some(2));
        assert_eq!(previous.locate_surface(5, 4, Some(1)), None);
        assert_eq!(previous.locate_skin(5, 0), None);
        previous.surface = 3;
        previous.joint = 1;
        let first = skin(0, &[7, 9]);
        let reordered = skin(2, &[9, 7]);
        let next_doc: Arc<dyn WeightDocument> = Arc::new(MultipleSkins(vec![
            surface(3, 0, 0, first.clone()), surface(3, 0, 1, first),
            surface(5, 4, 0, reordered.clone()), surface(5, 4, 1, reordered),
        ]));
        let mut next = Session::new(key, Handle::default(), next_doc, document, owner);
        next.inherit_settings(&previous);
        assert_eq!((next.surface, next.joint), (3, 0), "保留节点和图元，并按骨骼节点恢复关节");
    }
}
