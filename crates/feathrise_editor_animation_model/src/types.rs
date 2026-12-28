//! 连续动作表、选区与姿势手势的轻量契约；显示槽不再决定可编辑的数据范围。

use bevy::prelude::*;
use std::{collections::{BTreeMap, HashMap, HashSet, LinkedList}, path::PathBuf, sync::Arc};

// 保留原调用路径，同时与场景运行时认领同一种来源身份和加载器。
pub use feathrise_scene_content::gltf_source::{
    EmbeddedNodeIndex, EmbeddedPrimitive, EmbeddedSceneAnimations, install_gltf_source_identity,
};

pub use feathrise_editor_core::animation_timeline::KeySelection;

pub use feathrise_editor_core::viewport::ViewportMode as PoseTool;
use crate::gizmo::{GizmoCamera, transform::TransformHandle};

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum PoseProperty {
    Translation,
    Rotation,
    Scale,
}

impl PoseProperty {
    pub fn for_tool(tool: PoseTool) -> Option<Self> {
        match tool {
            PoseTool::Select | PoseTool::Edit | PoseTool::Transform => None,
            PoseTool::Move => Some(Self::Translation),
            PoseTool::Rotate => Some(Self::Rotation),
            PoseTool::Scale => Some(Self::Scale),
        }
    }

    pub const ALL: [Self; 3] = [Self::Translation, Self::Rotation, Self::Scale];

    pub fn from_path(path: &str) -> Option<Self> {
        match path {
            "translation" => Some(Self::Translation),
            "rotation" => Some(Self::Rotation),
            "scale" => Some(Self::Scale),
            _ => None,
        }
    }

    pub fn path(self) -> &'static str {
        match self {
            Self::Translation => "translation",
            Self::Rotation => "rotation",
            Self::Scale => "scale",
        }
    }

    fn bit(self) -> u8 {
        1 << self as u8
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BonePose {
    pub transform: Transform,
    properties: u8,
}

impl BonePose {
    pub fn contains(self, property: PoseProperty) -> bool {
        self.properties & property.bit() != 0
    }
}

/// 同一帧累积各骨局部变换。两节 IK 拖动只更新两个活动骨，避免每帧复制其他已摆好的骨骼。
#[derive(Clone, Debug, Default)]
pub struct PoseDraft {
    settled: Arc<BTreeMap<usize, BonePose>>,
    active: [Option<(usize, BonePose)>; 2],
}

impl PartialEq for PoseDraft {
    fn eq(&self, other: &Self) -> bool {
        // 发布快照共享同一份已完成姿势，逐帧核对无需遍历整个骨骼集合。
        self.active == other.active && Arc::ptr_eq(&self.settled, &other.settled)
    }
}

impl PoseDraft {
    pub fn get(&self, node: usize) -> Option<BonePose> {
        self.active.into_iter().flatten().find(|(index, _)| *index == node).map(|(_, value)| value)
            .or_else(|| self.settled.get(&node).copied())
    }

    pub fn set(&mut self, node: usize, transform: Transform, property: PoseProperty) -> bool {
        let previous = self.get(node);
        let value = BonePose {
            transform,
            properties: previous.map_or(0, |pose| pose.properties) | property.bit(),
        };
        if previous == Some(value) {
            return false;
        }
        if self.active[0].is_none_or(|(previous, _)| previous != node) {
            if let Some((old, pose)) = self.active[1] && old != node {
                Arc::make_mut(&mut self.settled).insert(old, pose);
            }
            self.active[1] = self.active[0];
        }
        self.active[0] = Some((node, value));
        true
    }

    pub fn len(&self) -> usize {
        self.settled.len() + self.active.iter().flatten().filter(|(node, _)| !self.settled.contains_key(node)).count()
    }

    pub fn is_empty(&self) -> bool {
        self.active[0].is_none() && self.settled.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (usize, BonePose)> + '_ {
        self.settled.iter()
            .filter(|(node, _)| !self.active.iter().flatten().any(|(index, _)| *index == **node))
            .map(|(&node, &value)| (node, value))
            .chain(self.active.into_iter().rev().flatten())
    }
}

/// 姿势只提供当帧目标，实际手柄由对象和网格共用的视口前景统一绘制。
#[derive(Resource, Default)]
pub struct PoseGizmo {
    pub frame: Option<PoseGizmoFrame>,
    pub submitted: bool,
}

pub struct PoseGizmoFrame {
    pub camera: GizmoCamera,
    pub origin: Vec3,
    pub basis: Mat3,
    pub mode: PoseTool,
    pub active: Option<TransformHandle>,
    pub guide: Option<TransformHandle>,
    pub cursor: Option<Vec2>,
}

pub use feathrise_scene_content::two_bone::PoseChain;

pub struct PoseGesture {
    pub chain: Option<PoseChain>,
    pub scene_frame: Option<(u64, Entity, Mat4)>,
    pub source: PathBuf,
    pub version: super::resources::AnimationDocumentVersion,
    pub revision: u64,
    pub source_revision: u64,
    pub clip: usize,
    pub node: usize,
    pub before: Transform,
    pub previous: Option<PoseDraft>,
    pub parent: Mat4,
    pub origin: Vec3,
    pub start: Vec2,
    pub camera: crate::gizmo::GizmoCamera,
    pub snapping: feathrise_editor_core::EditorSnapSettings,
    pub handle: TransformHandle,
    pub basis: Mat3,
}

#[derive(Default)]
pub struct AnimationView {
    pub visible: bool,
    pub binding: u64,
    pub status: String,
    pub dirty: bool,
    pub can_undo: bool,
    pub can_redo: bool,
    pub busy: bool,
    pub editable: bool,
    pub clip_name: String,
    pub clip_index: usize,
    pub clip_source_index: usize,
    pub clip_count: usize,
    pub playback: feathrise_editor_core::animation_timeline::PlaybackMode,
    pub duration: f32,
    pub position: f32,
    pub fps: u32,
    pub speed: f32,
    pub selected_channel: Option<usize>,
    pub key_time: Option<f32>,
    pub key_values: Vec<f32>,
    pub interpolation: String,
    pub bone_name: String,
    pub auto_key: bool,
    pub pose_tool: PoseTool,
    pub pose_dirty: bool,
    pub pose_bones: usize,
    pub model_path: Option<String>,
    pub model_status: String,
}

/// 原位动作必须绑定实际显示的完整模型文档；路径相同的旧目标不能复用。
#[derive(Clone)]
pub struct BindingTarget {
    pub root: Entity,
    pub generation: u64,
    pub scene: Handle<bevy::world_serialization::WorldAsset>,
    pub document: std::sync::Weak<super::data::AnimationDocument>,
}

impl PartialEq for BindingTarget {
    fn eq(&self, other: &Self) -> bool {
        self.root == other.root && self.generation == other.generation && self.scene == other.scene
            && std::sync::Weak::ptr_eq(&self.document, &other.document)
    }
}

impl Eq for BindingTarget {}

impl BindingTarget {
    pub fn matches(&self, document: &Arc<super::data::AnimationDocument>, root: Entity, generation: u64) -> bool {
        self.root == root && self.generation == generation
            && std::ptr::eq(self.document.as_ptr(), Arc::as_ptr(document))
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct BindingIdentity {
    pub source: PathBuf,
    pub revision: u64,
    pub request: u64,
    pub model: String,
    pub retarget: bool,
    /// 原位外部动作和内嵌动作均认领实际画面的文档、根与 Scene0 句柄。
    pub target: Option<BindingTarget>,
    /// 同一文件的动作直接写入本代 Scene0，热更新后不得复用旧节点索引。
    pub embedded_generation: Option<u64>,
}

pub struct SkeletonMapping {
    pub names: HashMap<String, usize>,
    pub retarget: Option<Arc<super::retarget::RigRetarget>>,
    pub embedded_nodes: HashSet<usize>,
}

#[derive(Default)]
pub struct ModelBank {
    pub root: Option<Entity>,
    pub ready: bool,
    pub scanned: bool,
    /// 深层或宽层模型逐项登记与回收，不在某一帧重分配完整实体数组。
    pub stack: LinkedList<(Entity, usize)>,
    pub entities: LinkedList<Entity>,
    pub nodes: BTreeMap<usize, Entity>,
    /// 目标 GLB 原节点编号；外部动作的 nodes 则以动作源编号索引。
    pub model_nodes: BTreeMap<usize, Entity>,
    /// 场景中用源节点和图元定位当前姿态表面，播放换帧不必重新遍历整棵模型树。
    pub primitives: BTreeMap<(usize, usize), Entity>,
    /// 隐藏容器上次覆盖的节点。切片段和取消未完成的候选时，按原预算归还各图元的材质。
    pub animated_nodes: std::collections::BTreeSet<usize>,
    pub mesh_count: usize,
}

#[derive(Default)]
pub struct RetiredModels {
    pub banks: Vec<ModelBank>,
    pub mappings: Vec<SkeletonMapping>,
    pub stacks: Vec<LinkedList<(Entity, usize)>>,
}

#[derive(Clone)]
pub struct Clipboard {
    pub source: PathBuf,
    /// 只持有轻量来源身份，避免为过期检测保留整份旧文档或二进制。
    pub source_identity: Arc<()>,
    pub origin: f32,
    pub keys: Vec<(usize, String, Vec<super::data::Keyframe>)>,
}

/// 起点可能落在两键之间，后续拖动末帧会改变插值。保留标记时的只读文档，
/// 确认区间后再在后台取脚掌世界姿态，避免主线程当场遍历整套骨架。
pub struct FootAnchor {
    pub node: usize,
    pub time: f32,
    pub document: Arc<super::data::AnimationDocument>,
}

/// 目标模型空间相对首帧的位移和连续偏航。时间保持原片段的秒值。
#[derive(Clone, Copy, Debug)]
pub struct RootMotionSample {
    pub time: f32,
    pub translation: Vec3,
    /// 弧度，允许越过 ±π 和整圈边界。
    pub yaw: f32,
}

#[derive(Clone, Debug)]
pub struct RootMotionClips {
    pub comparison: Option<Arc<crate::retarget::contact::Comparison>>,
    pub moving: Arc<super::data::Clip>,
    pub in_place: Arc<super::data::Clip>,
    pub target_node: usize,
    /// 模型空间首帧髋位置。轨迹围绕此点转动，不能绕场景原点转动。
    pub anchor: Vec3,
    pub samples: Arc<[RootMotionSample]>,
    pub baked: bool,
}

impl RootMotionClips {
    /// 接触试播的两版始终带同一份根运动。原地版仍单独供轨迹与运动还原使用。
    pub fn trial_clip(&self, primary: bool) -> &Arc<super::data::Clip> {
        if let Some(view) = &self.comparison {
            if primary { &view.corrected } else { &self.moving }
        } else {
            self.clip(primary)
        }
    }

    pub fn trial_status(&self, selected: &super::data::Clip) -> String {
        if let Some(view) = &self.comparison {
            let side = if std::ptr::eq(selected, view.corrected.as_ref()) { "修正后" } else { "修正前" };
            format!("正在试播{side} · {}", view.report.summary())
        } else {
            format!("正在试播「{}」，确认后追加为新动作", selected.name)
        }
    }

    pub fn clip(&self, moving: bool) -> &Arc<super::data::Clip> {
        if moving { &self.moving } else { &self.in_place }
    }

    /// 在同步采样点左乘原地模型矩阵，复原带运动姿势。帧间为位移与连续偏航的插值。
    pub fn transform_at(&self, time: f32) -> Option<Mat4> {
        let sample = self.sample_at(time)?;
        Some(Mat4::from_translation(self.anchor + sample.translation)
            * Mat4::from_rotation_y(sample.yaw) * Mat4::from_translation(-self.anchor))
    }

    /// 并排预览以同一秒值调用 sampled_local。偏航已展开，帧间插值不会折回 ±π。
    pub fn sample_at(&self, time: f32) -> Option<RootMotionSample> {
        if !time.is_finite() { return None; }
        let upper = self.samples.partition_point(|s| s.time <= time);
        if upper == 0 { return self.samples.first().copied(); }
        let a = self.samples[upper - 1];
        let Some(b) = self.samples.get(upper) else { return Some(a); };
        let t = (time - a.time) / (b.time - a.time);
        Some(RootMotionSample {
            time, translation: a.translation.lerp(b.translation, t), yaw: a.yaw + (b.yaw - a.yaw) * t,
        })
    }
}

/// 分层和根运动试播先产出只读候选，确认复用同一份曲线。
pub enum BakeTarget {
    Rig,
    /// 确认试看后只修复新副本的一个异常键，源片段与已有历史保留。
    RepairScale { channel: usize, key: usize },
    /// 在当前片段内修正双脚接地。None 按原地循环实测步幅，指定值的单位为米/步。
    AutoFootLock { stride: Option<f32> },
    PreviewMix(Arc<Vec<super::data::MixLayer>>),
    ConfirmMix(super::data::ClipSnapshot),
    /// 与烘焙共用任务身份和取消票据，结果只能作为报告发布。
    InspectQuality(Box<super::resources::QualityReport>),
    PreviewRootMotion { source: Arc<super::data::AnimationDocument>, position: usize, moving: bool },
    ConfirmRootMotion { clips: Arc<RootMotionClips>, moving: bool },
}

/// 来源和替换目标各自使用所在文档的稳定编号，名称只供显示和追加命名。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClipImportAction {
    Append(String),
    Skip,
    Replace(usize),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipImportRow {
    pub source: usize,
    pub action: ClipImportAction,
    pub conflict: bool,
    pub filtered: usize,
}

/// 预检只给面板交付决策所需的目录，不复制动作曲线。多套骨架时由作者明确选择目标。
#[derive(Clone, Debug)]
pub struct ClipImportPlan {
    pub rows: Vec<ClipImportRow>,
    pub skins: Vec<usize>,
    pub skin: Option<usize>,
    pub filtered: usize,
    pub conflicts: bool,
    pub adapt: bool,
    /// 预检、试播和确认各有票据，但一次跨标签导入始终共用原任务的取消信号。
    pub cancel: Arc<std::sync::atomic::AtomicBool>,
    pub source_identity: std::sync::Weak<()>,
    pub target_identity: std::sync::Weak<()>,
}

impl ClipImportPlan {
    pub fn requires_confirmation(&self) -> bool {
        self.conflicts || self.skins.len() > 1 || self.adapt
    }
}

pub enum Command {
    Bake { expected: Arc<super::data::AnimationDocument>, clip: usize, fps: u32, cancel: Arc<std::sync::atomic::AtomicBool>, target: BakeTarget },
    GenerateMotions { expected: Arc<super::data::AnimationDocument>, request: super::motion::MotionRequest },
    ImportClips {
        source: Arc<super::data::AnimationDocument>, rows: Arc<[super::data::ContentSpan]>, adapt: bool,
        plan: Option<Arc<ClipImportPlan>>,
        /// 预览已按当前方案构造全部动作。确认时沿用同一笔历史，避免重新映射或靠名称猜测目标。
        prepared: Option<super::resources::Edit>,
        ticket: std::sync::Weak<()>,
    },
    CreateClip,
    CreateMorphTrack { clip: usize, node: usize },
    RenameClip { id: usize, name: String },
    DuplicateClip { id: usize },
    DeleteClip { id: usize },
    /// 区间和目标时长均为 GLB 秒值，与显示帧率、预览倍速无关。
    TrimClip { id: usize, start: f32, end: f32 },
    ScaleClipDuration { id: usize, duration: f32 },
    MirrorPose { clip: usize, time: f32, draft: Option<PoseDraft> },
    ApplyStoredPose { clip: usize, time: f32, pose: Arc<serde_json::Value> },
    LimitPose { clip: usize, time: f32, node: usize },
    LockFoot { clip: usize, anchor: FootAnchor, end: f32, fps: u32 },
    /// 与场景「结束帧」一致，只设置末键后的停留，不改变动作速度。
    SetClipEnd { id: usize, duration: f32 },
    Copy {
        clip: usize,
        selection: KeySelection,
        source: PathBuf,
    },
    Move {
        clip: usize,
        selection: KeySelection,
        delta: f32,
    },
    KeyBatch { clip: usize, selection: KeySelection, tool: super::data::key_edit::KeyBatch },
    Delete {
        clip: usize,
        selection: KeySelection,
    },
    Paste {
        clip: usize,
        at: f32,
        source: PathBuf,
        clipboard: Arc<Clipboard>,
    },
    Pose {
        clip: usize,
        time: f32,
        draft: PoseDraft,
    },
    InsertKeys {
        clip: usize,
        time: f32,
        tracks: Vec<usize>,
        whole_pose: bool,
    },
}
