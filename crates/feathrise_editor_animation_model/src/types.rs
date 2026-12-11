//! 连续动作表、选区与姿势手势的轻量契约；显示槽不再决定可编辑的数据范围。

use bevy::prelude::*;
use std::{collections::{BTreeMap, HashMap, HashSet, LinkedList}, path::PathBuf, sync::Arc};

// 保留原调用路径，同时与场景运行时认领同一种来源身份和加载器。
pub use feathrise_scene_content::gltf_source::{
    EmbeddedNodeIndex, EmbeddedPrimitive, EmbeddedSceneAnimations, install_gltf_source_identity,
};

/// 时间闭区间描述选区，框选十万个键也只保存最多八条可见轨道的范围。
#[derive(Clone, Default, Debug, PartialEq)]
pub struct KeySelection(pub Vec<(usize, f32, f32)>);

impl KeySelection {
    pub fn contains(&self, channel: usize, time: f32) -> bool {
        self.0
            .iter()
            .any(|&(row, start, end)| row == channel && time >= start && time <= end)
    }
    pub fn single(channel: usize, time: f32) -> Self {
        Self(vec![(channel, time, time)])
    }
    pub fn toggle(&mut self, channel: usize, time: f32) {
        if self.contains(channel, time) {
            let old = std::mem::take(&mut self.0);
            for (row, start, end) in old {
                if row != channel || time < start || time > end {
                    self.0.push((row, start, end));
                } else {
                    if start < time {
                        self.0.push((row, start, time.next_down()));
                    }
                    if end > time {
                        self.0.push((row, time.next_up(), end));
                    }
                }
            }
        } else {
            self.0.push((channel, time, time));
        }
    }
}

pub use crate::gizmo::MeshEditTool as PoseTool;

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum PoseProperty {
    Translation,
    Rotation,
    Scale,
}

impl PoseProperty {
    pub fn for_tool(tool: PoseTool) -> Option<Self> {
        match tool {
            PoseTool::Select => None,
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

/// 同一帧累积各骨局部变换。指针拖动只更新当前骨，换骨首次修改才合入已完成的草稿。
#[derive(Clone, Debug, Default)]
pub struct PoseDraft {
    settled: Arc<BTreeMap<usize, BonePose>>,
    active: Option<(usize, BonePose)>,
}

impl PartialEq for PoseDraft {
    fn eq(&self, other: &Self) -> bool {
        // 发布快照共享同一份已完成姿势，逐帧核对无需遍历整个骨骼集合。
        self.active == other.active && Arc::ptr_eq(&self.settled, &other.settled)
    }
}

impl PoseDraft {
    pub fn get(&self, node: usize) -> Option<BonePose> {
        self.active.filter(|(index, _)| *index == node).map(|(_, value)| value)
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
        if let Some((previous_node, previous_pose)) = self.active.filter(|(index, _)| *index != node) {
            Arc::make_mut(&mut self.settled).insert(previous_node, previous_pose);
        }
        self.active = Some((node, value));
        true
    }

    pub fn len(&self) -> usize {
        self.settled.len() + usize::from(self.active.is_some_and(|(node, _)| !self.settled.contains_key(&node)))
    }

    pub fn is_empty(&self) -> bool {
        self.active.is_none() && self.settled.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (usize, BonePose)> + '_ {
        self.settled.iter()
            .filter(|(node, _)| self.active.is_none_or(|(index, _)| index != **node))
            .map(|(&node, &value)| (node, value))
            .chain(self.active)
    }
}

#[derive(Default, Reflect, GizmoConfigGroup)]
pub struct AnimationGizmos;

#[derive(Default, Reflect, GizmoConfigGroup)]
pub struct AnimationHighlightGizmos;

pub struct PoseGesture {
    pub source: PathBuf,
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
    pub constraint: crate::gizmo::MoveConstraint,
    pub tool: PoseTool,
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
    pub looping: bool,
    pub duration: f32,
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

pub enum Command {
    ImportClips { source: Arc<super::data::AnimationDocument>, rows: Arc<[super::data::ContentSpan]>, adapt: bool },
    CreateClip,
    CreateMorphTrack { clip: usize, node: usize },
    RenameClip { id: usize, name: String },
    DuplicateClip { id: usize },
    DeleteClip { id: usize },
    /// 区间和目标时长均为 GLB 秒值，与显示帧率、预览倍速无关。
    TrimClip { id: usize, start: f32, end: f32 },
    ScaleClipDuration { id: usize, duration: f32 },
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
    CapturePose {
        clip: usize,
        time: f32,
        node: usize,
    },
}
