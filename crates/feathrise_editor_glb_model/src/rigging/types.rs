//! 人形关节点和受检后台结果的内部合同。

use std::{
    future::Future,
    path::{Path,PathBuf},
    sync::{Arc, atomic::AtomicBool},
};

use bevy::{
    prelude::*,
    tasks::{IoTaskPool, Task},
};

use super::{Inspection, Landmarks, PreparedRig, PublishedRig};
use feathrise_editor_animation_model::gizmo::handles::MoveCamera;

pub const LANDMARKS: [(&str, &str); 17] = [
    ("head", "rig.point.head"),
    ("neck", "rig.point.neck"),
    ("hips", "rig.point.hips"),
    ("left_shoulder", "rig.point.left_shoulder"),
    ("left_elbow", "rig.point.left_elbow"),
    ("left_wrist", "rig.point.left_wrist"),
    ("left_hip", "rig.point.left_hip"),
    ("left_knee", "rig.point.left_knee"),
    ("left_ankle", "rig.point.left_ankle"),
    ("left_toe", "rig.point.left_toe"),
    ("right_shoulder", "rig.point.right_shoulder"),
    ("right_elbow", "rig.point.right_elbow"),
    ("right_wrist", "rig.point.right_wrist"),
    ("right_hip", "rig.point.right_hip"),
    ("right_knee", "rig.point.right_knee"),
    ("right_ankle", "rig.point.right_ankle"),
    ("right_toe", "rig.point.right_toe"),
];

#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub enum RigAction {
    Manual(ManualAction),
    Launch,
    ChooseProjectMotion,
    Close,
    Retry,
    SwitchBackend,
    UseHumanoid,
    ToggleMirror,
    ResetMarks,
    Bind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ManualAction {
    Open, FromMarkers, Close, Root, Extrude, Previous, Next, Parent, Apply, Mirror, Delete, Bind,
    Structure, RestPanel, Rename, RenameBranch, Insert, Roll, Dissolve, MergeParent, Collections,
}

/// 各页共享同一活动骨骼和操作票据，切页不修改静置姿态。
#[derive(Component, Clone, Copy, PartialEq, Eq)]
pub enum ManualPage { Rest, Structure, Collections }

#[derive(Component, Clone, Copy, PartialEq, Eq)]
pub enum ManualText { Name, Prefix, Suffix, Collection }

/// 色板和文件都使用 sRGB 字节，加载自定义颜色时无需量化到色板。
pub const COLLECTION_COLORS: [[u8; 3]; 6] = [
    [83, 169, 255], [246, 171, 67], [88, 207, 143], [211, 146, 253], [249, 106, 120], [85, 215, 224],
];

#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub enum CollectionAction {
    Create, Rename, Delete, Add, Remove, Select, Visible, Locked, Solo, Previous, Next, Color(usize),
}

#[derive(Component, Clone, Copy, Default)]
pub struct ManualPanel;

#[derive(Component, Clone, Copy, Default)]
pub struct ManualFields;

#[derive(Component, Clone, Copy)]
pub struct ManualField(pub usize);

#[derive(Component, Clone, Copy, Default)]
pub struct RigPanel;

#[derive(Component, Clone, Copy, Default)]
pub struct RigMarkerTools;

#[derive(Component, Clone, Copy)]
pub enum RigText {
    Manual,
    Collection,
    Launch,
    Close,
    Backend,
    SwitchBackend,
    MirrorHint,
    Model,
    Coordinates,
    Notice,
    Warning,
    SelectedMarker,
    Reference,
}

#[derive(Component, Clone, Copy)]
pub struct RigLandmarkDot(pub usize);

#[derive(Component, Clone, Copy, Default)]
pub struct RigLandmarkCaption;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceKey {
    pub root: PathBuf,
    pub path: String,
    pub generation: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Entry {
    Unskinned,
    Skinned,
}

#[derive(Clone, Copy, Debug, Default)]
pub enum Notice {
    #[default]
    Inspecting,
    Review,
    Binding,
    Publishing,
    Saved {
        joints: usize,
        vertices: usize,
    },
    NoReference,
    Cancelled,
    Failed,
}

pub enum Completion {
    Inspection(Result<(Inspection, bool), String>),
    Binding(Result<PreparedRig, String>),
    Publish {
        result: Result<PublishedRig, String>,
        joints: usize,
        vertices: usize,
    },
    Disposed,
}

pub struct Work {
    pub source: Option<SourceKey>,
    pub cancelled: Arc<AtomicBool>,
    pub task: Task<Completion>,
}

impl Work {
    pub fn start(
        source: Option<SourceKey>,
        operation: impl FnOnce(&AtomicBool) -> Completion + Send + 'static,
    ) -> Self {
        Self::start_async(source, |token| async move { operation(&token) })
    }

    pub fn start_async<F>(
        source: Option<SourceKey>,
        operation: impl FnOnce(Arc<AtomicBool>) -> F + Send + 'static,
    ) -> Self
    where
        F: Future<Output = Completion> + Send + 'static,
    {
        let cancelled = Arc::new(AtomicBool::new(false));
        let token = Arc::clone(&cancelled);
        Self {
            source,
            cancelled,
            task: IoTaskPool::get().spawn(async move { operation(token).await }),
        }
    }
}

/// 站姿的稳定左右中线，来源是初次检测的两肩，不随被编辑的点旋转或漂移。
#[derive(Clone, Copy)]
pub struct RigFrame {
    center: Vec3,
    left: Dir3,
}

impl RigFrame {
    pub fn from_landmarks(points: &Landmarks) -> Option<Self> {
        let left = Vec3::from_array(*points.get("left_shoulder")?);
        let right = Vec3::from_array(*points.get("right_shoulder")?);
        Some(Self { center: left.midpoint(right), left: Dir3::new((left - right).with_y(0.0)).ok()? })
    }

    pub fn reflect(self, point: Vec3) -> Vec3 {
        point - *self.left * (2.0 * (point - self.center).dot(*self.left))
    }

    pub fn yaw(self) -> f32 {
        let front = self.left.cross(Vec3::Y);
        front.x.atan2(front.z)
    }
}

pub struct MirrorDrag {
    pub index: usize,
    pub before: Vec3,
    pub frame: RigFrame,
}

pub struct LandmarkDrag {
    pub index: usize,
    pub before: Vec3,
    /// 参考姿势、对称面和输出都用模型坐标；拖动和网格吸附使用画布的世界坐标。
    pub world_from_model: Mat4,
    pub start: Vec3,
    pub normal: Dir3,
    pub camera: MoveCamera,
    pub snap: Option<(feathrise_editor_core::EditorTranslationSnap, Vec3, Vec3)>,
    pub mirror: Option<MirrorDrag>,
}

#[derive(Clone, Copy)]
pub struct Candidate<'a> {
    pub root: &'a Path,
    pub path: &'a str,
    pub generation: u64,
    pub entry: Entry,
}

impl Candidate<'_> {
    pub fn key(self) -> SourceKey {
        SourceKey {
            root: self.root.to_path_buf(),
            path: self.path.to_owned(),
            generation: self.generation,
        }
    }

    pub fn same_file(self, key: &SourceKey) -> bool {
        self.root == key.root && self.path == key.path
    }

    pub fn same_generation(self, key: &SourceKey) -> bool {
        self.same_file(key) && self.generation == key.generation
    }
}
