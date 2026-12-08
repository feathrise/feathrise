//! 当前 GLB 的蒙皮草稿、单个后台任务及画布手势身份。

use feathrise_editor_core::view_projection::ViewProjection;
use feathrise_editor_animation_model::{data::AnimationDocument, resources::ModelEditOwner};
use feathrise_editor_glb_model::weights::{Brush, Prepared, Tool, VertexWeights, WeightDocument};
use super::{posed::{Bookmark, Capture, Gesture}, scene_source::{FrozenSceneSource, SceneCommit}};
use bevy::{gltf::Gltf, prelude::*, tasks::Task};
use std::{
    collections::{BTreeMap, VecDeque},
    path::PathBuf,
    sync::{Arc, atomic::AtomicBool},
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
    pub joint: u16,
    pub surface: usize,
    pub meshes: BTreeMap<usize, Handle<Mesh>>,
}

pub(super) struct Session {
    pub key: Key,
    /// 权重空间索引从同一作者草稿冻结，异步提交和画布投影都必须认领此版本。
    pub source: Source,
    pub doc: Arc<dyn WeightDocument>,
    pub gltf: Handle<Gltf>,
    pub drafts: Vec<Draft>,
    pub surface: usize,
    pub joint: u16,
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
    pub locks: BTreeMap<usize, Arc<[bool]>>,
}

impl Session {
    pub fn new(key: Key, gltf: Handle<Gltf>, doc: Arc<dyn WeightDocument>, source: Arc<AnimationDocument>, owner: ModelEditOwner) -> Self {
        Self::with_source(key, gltf, doc, Source::Asset { document: source, owner })
    }

    pub fn with_source(key: Key, gltf: Handle<Gltf>, doc: Arc<dyn WeightDocument>, source: Source) -> Self {
        let drafts = doc
            .surfaces()
            .map(|surface| Draft {
                weights: surface.original.clone(),
                saved: surface.original.clone(),
                original: surface.original.clone(),
                selection: Arc::from([]),
                shaded: None,
            })
            .collect();
        let locks = doc
            .surfaces()
            .map(|surface| {
                (
                    surface.skin.index,
                    vec![false; surface.skin.joints.len()].into(),
                )
            })
            .collect();
        let joint = doc.surface(0)
            .skin
            .joints
            .iter()
            .position(|joint| {
                joint
                    .name
                    .rsplit(':')
                    .next()
                    .is_some_and(|name| name.eq_ignore_ascii_case("hips"))
            })
            .unwrap_or(0) as u16;
        Self {
            key,
            source,
            doc,
            gltf,
            drafts,
            surface: 0,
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
        }
    }

    pub fn asset_source(&self) -> Option<(&Arc<AnimationDocument>, ModelEditOwner)> {
        match &self.source { Source::Asset { document, owner } => Some((document, *owner)), _ => None }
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

    /// 仅相同拓扑的权重提交可延续顶点选区；其他历史操作只保留工具偏好与骨骼身份。
    pub fn inherit_settings(&mut self, previous: &Session, selection: bool) {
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
        let selected_node = previous.doc.surface(previous.surface).skin.joints[previous.joint as usize].node;
        if let Some((surface, joint)) = self.locate_joint(selected_node) {
            self.surface = surface;
            self.joint = joint;
        }
        for (skin, locks) in &previous.locks {
            if let Some(current) = self.locks.get_mut(skin).filter(|current| current.len() == locks.len()) {
                *current = locks.clone();
            }
        }
        if selection && self.doc.surface_count() == previous.doc.surface_count() {
            for index in 0..self.doc.surface_count() {
                let new = self.doc.surface(index);
                let old = previous.doc.surface(index);
                if (new.mesh, new.primitive, new.original.len()) == (old.mesh, old.primitive, old.original.len()) {
                    self.drafts[index].selection = previous.drafts[index].selection.clone();
                    self.drafts[index].original = previous.drafts[index].original.clone();
                }
            }
        }
    }

    /// 场景树和动作属性都按模型节点找权重槽，优先保留正在编辑的图元。
    pub fn locate_joint(&self, model_node: usize) -> Option<(usize, u16)> {
        let locate = |surface: usize| {
            let joints = &self.doc.surface(surface).skin.joints;
            let slot = joints.iter().position(|joint| joint.node == model_node)?;
            Some((surface, u16::try_from(slot).ok()?))
        };
        locate(self.surface).or_else(|| (0..self.doc.surface_count()).find_map(locate))
    }

    pub fn dirty(&self) -> bool {
        self.drafts
            .iter()
            .any(|draft| !Arc::ptr_eq(&draft.weights, &draft.saved))
    }

    pub fn current_locks(&self) -> &Arc<[bool]> {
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
    Mesh(usize),
    Skin(usize),
}

pub(super) struct Stroke {
    pub surface: usize,
    pub before: Arc<[VertexWeights]>,
    pub brush: Brush,
    pub view: ViewProjection,
    pub start: Vec2,
    pub latest: Vec2,
    pub last_queued: Vec2,
    pub dabs: VecDeque<Vec2>,
    pub extend: bool,
    pub released: bool,
    pub cancelled: bool,
    pub problem: Option<Gesture>,
}

impl Stroke {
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

pub(super) enum Reason {
    Display,
    Problem(Bookmark),
    Edit,
    Stroke,
    Rollback,
}

pub(super) enum Outcome {
    Open {
        key: Key,
        gltf: Handle<Gltf>,
        doc: Arc<dyn WeightDocument>,
        source: Arc<AnimationDocument>,
        owner: ModelEditOwner,
    },
    Apply {
        result: Prepared,
        reason: Reason,
    },
    OpenScene {
        key: Key,
        source: Arc<FrozenSceneSource>,
        doc: Arc<dyn WeightDocument>,
    },
    SceneEncoded {
        key: Key,
        source: Arc<FrozenSceneSource>,
        bytes: Arc<Vec<u8>>,
    },
}

pub(super) struct Work {
    pub key: Key,
    pub cancel: Arc<AtomicBool>,
    pub phase: WorkPhase,
}

pub(super) enum WorkPhase {
    Compute(Task<Result<Outcome, String>>),
    RegisterHeat {
        result: Prepared,
        reason: Reason,
        handles: Vec<(usize, Handle<Mesh>)>,
    },
}

/// 框选、切骨和转动视图都可以继续进行；完成时回到从动作属性进入的那一刻。
pub(super) struct PoseReturn {
    pub key: Key,
    pub bookmark: Bookmark,
    pub source_node: usize,
    pub model_node: usize,
}

pub(super) enum Commit {
    Asset { key: Key, source: Arc<AnimationDocument>, cursor: usize },
    Scene { key: Key, commit: SceneCommit },
}

pub(super) struct AwaitingScene {
    pub key: Key,
    pub source: Arc<FrozenSceneSource>,
    pub doc: Arc<dyn WeightDocument>,
}

#[derive(Resource, Default)]
pub(crate) struct WeightEditor {
    pub(super) session: Option<Session>,
    pub(super) opening: Option<(PathBuf, String)>,
    pub(super) awaiting_scene: Option<AwaitingScene>,
    pub(super) work: Option<Work>,
    pub(super) commit: Option<Commit>,
    pub(super) commit_failed: bool,
    pub(super) stroke: Option<Stroke>,
    pub(super) capture: Option<Capture>,
    pub(super) problem: Option<Bookmark>,
    pub(super) pose_return: Option<PoseReturn>,
    pub(super) notice: String,
    pub(super) refresh: bool,
    /// 只有调权事务自身保证拓扑未变，才可把顶点选区带入下一版。
    pub(super) refresh_selection: bool,
    pub(super) baseline_revision: u64,
    pub(super) revision: u64,
    pub(super) mouse: bool,
}

impl WeightEditor {
    /// 仅同一场景实例中属于当前蒙皮的节点可以改变共同选骨状态。
    pub(crate) fn scene_joint(&self, scene: &feathrise_scene_content::SceneId, placement: &str, node: usize) -> bool {
        self.session.as_ref().is_some_and(|session| !session.stale
            && session.key.scene.as_ref().is_some_and(|(id, owner)| id == scene && owner == placement)
            && session.locate_joint(node).is_some())
    }

    pub(super) fn busy(&self) -> bool {
        self.work.is_some() || self.commit.is_some() || self.stroke.is_some() || self.capture.is_some()
    }

    /// 画布与场景树共用选中骨骼和热力图刷新路径。
    pub(super) fn select_joint(&mut self, surface: usize, joint: u16) {
        if let Some(session) = self.session.as_mut()
            && (session.surface, session.joint) != (surface, joint)
            && surface < session.doc.surface_count()
            && usize::from(joint) < session.doc.surface(surface).skin.joints.len()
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
    ) -> Option<[TreePick; 3]> {
        let session = self
            .session
            .as_ref()
            .filter(|session| Some(session.key.tab) == tab)?;
        let surface = session.doc.surface(session.surface);
        Some([
            TreePick::Mesh(surface.mesh),
            TreePick::Skin(surface.skin.index),
            TreePick::Joint(surface.skin.joints[session.joint as usize].node),
        ])
    }

    pub(super) fn bump(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }
}
