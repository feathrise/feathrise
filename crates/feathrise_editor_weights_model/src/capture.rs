//! 在画面改变前记录模型、已发布姿态、骨骼层级和形态采样凭据。
use crate::{snapshot::SurfaceChunks, session::Session};
use bevy::{ecs::change_detection::Tick, mesh::skinning::SkinnedMeshInverseBindposes, prelude::*};
use feathrise_editor_animation_model::{
    preview::{Pose, PreviewRuntime as AnimationPreviewRuntime},
    resources::{AnimationEditorState, BindingState as WeightBinding, WeightFrame},
    view_math::AssetPreviewView,
};
use feathrise_editor_core::view_projection::ViewProjection;
use feathrise_editor_glb_model::weights::{Brush, FrozenSkinPose, Operation, PoseSample, Selection};
use std::{collections::BTreeMap, sync::{Arc, OnceLock, Weak, atomic::{AtomicBool, Ordering}}};

pub struct Row {
    pub entity: Entity,
    pub render: Entity,
    pub mesh: AssetId<Mesh>,
    pub values: Arc<[f32]>,
}

pub struct Batch {
    pub camera: Entity,
    pub rows: Vec<Row>,
    pub result: OnceLock<bool>,
}

#[derive(Default)]
pub struct Evidence {
    pub rows: Vec<Row>,
    pub pending: Option<Arc<Batch>>,
}

#[derive(Clone, Copy)]
pub struct Bookmark {
    pub frame: WeightFrame,
    pub view: AssetPreviewView,
}

#[derive(Clone)]
pub struct Gesture {
    pub bookmark: Bookmark,
    pub root: Entity,
    /// 弱身份不延长大型姿态数组的寿命，退役仍由动画后台回收。
    pub pose: Weak<Pose>,
    pub proof: Option<FrameProof>,
}

impl Gesture {
    pub fn new(bookmark: Bookmark, root: Entity, pose: Weak<Pose>) -> Self {
        Self { bookmark, root, pose, proof: None }
    }

    /// 帧号相同也可能已发布了另一份姿态；完整比对容器和实际发布的姿态身份。
    pub fn current(&self, animation: &AnimationEditorState, motion: &AnimationPreviewRuntime,
        binding: &WeightBinding, path: &str) -> bool
    {
        motion.weight_pose_matches(animation, binding, path, self.bookmark.frame, self.root, &self.pose)
    }
}

pub enum Captured {
    Problem(Selection),
    Paint { view: ViewProjection, dabs: Vec<Vec2>, brush: Brush },
}

impl Captured {
    pub fn visible(&self) -> bool {
        match self { Self::Problem(query) => query.visible, Self::Paint { brush, .. } => brush.visible_only }
    }
}

pub enum Sampling {
    Motion(Capture),
    Rest(Rest),
}

pub struct Rest {
    pub action: Captured,
    pub root: Entity,
    pub surface: usize,
    pub revision: u64,
    pub epoch: Option<u64>,
    pub next: usize,
    pub geometry: SurfaceChunks<PoseSample>,
    pub evidence: Evidence,
}

impl Sampling {
    pub fn rest(session: &Session, action: Captured) -> Self {
        Self::Rest(Rest { action, root: session.owner.root, surface: session.surface,
            revision: session.weights_revision(), epoch: None, next: 0, geometry: Default::default(), evidence: default() })
    }

    pub fn evidence(&self) -> &Evidence {
        match self { Self::Motion(m) => &m.evidence, Self::Rest(r) => &r.evidence }
    }
}

pub struct Capture {
    pub evidence: Evidence,
    pub gesture: Gesture,
    pub action: Captured,
    pub next: usize,
    pub epoch: Option<u64>,
    pub stamp: Option<FrameStamp>,
    pub pending: Option<PendingSkin>,
    pub selected: Option<SkinStamp>,
    pub skins: BTreeMap<usize, CapturedSkin>,
    pub geometry: SurfaceChunks<PoseSample>,
}

#[derive(Clone, Copy, PartialEq)]
pub struct FrameStamp {
    pub tree: Tick,
    pub inverse_assets: Tick,
    pub binding: u64,
    pub visibility: u64,
    pub root_world: Mat4,
}

#[derive(Clone, Copy)]
pub struct SkinStamp {
    pub entity: Entity,
    pub revision: Tick,
    pub inverse: AssetId<SkinnedMeshInverseBindposes>,
    pub visibility: Option<(Tick, bool)>,
}

#[derive(Clone, Copy)]
pub struct FrameProof {
    pub frame: FrameStamp,
    pub selected: SkinStamp,
}

pub struct CapturedSkin {
    pub inverse: AssetId<SkinnedMeshInverseBindposes>,
    pub pose: Arc<FrozenSkinPose>,
}

pub struct PendingSkin {
    pub morph_weights: Option<Arc<[f32]>>,
    pub entity: Entity,
    pub surface: usize,
    pub revision: Tick,
    pub inverse: AssetId<SkinnedMeshInverseBindposes>,
    pub visibility: Option<(Tick, bool)>,
    pub cursor: usize,
}

impl Capture {
    pub fn new(gesture: Gesture, selection: Selection) -> Self {
        Self {
            evidence: default(),
            gesture,
            action: Captured::Problem(selection),
            next: 0,
            epoch: None,
            stamp: None,
            pending: None,
            selected: None,
            skins: BTreeMap::new(),
            geometry: SurfaceChunks::default(),
        }
    }

    pub fn paint(gesture: Gesture, view: ViewProjection, dabs: Vec<Vec2>, brush: Brush) -> Self {
        Self {
            evidence: default(),
            gesture, action: Captured::Paint { view, dabs, brush }, next: 0, epoch: None,
            stamp: None, pending: None, selected: None, skins: BTreeMap::new(), geometry: SurfaceChunks::default(),
        }
    }
}

/// 姿态图元先按帧冻结成块，只有进入原有后台工作槽后才拼成 GLB 编辑器所需数组。
pub enum PendingOperation {
    Ready(Operation),
    Posed { action: Captured, geometry: SurfaceChunks<PoseSample> },
}

impl PendingOperation {
    pub fn prepare(self, cancel: &AtomicBool) -> Result<Operation, String> {
        self.prepare_with(cancel, || {})
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn prepare_observed(self, cancel: &AtomicBool, after_batch: impl FnMut()) -> Result<Operation, String> {
        self.prepare_with(cancel, after_batch)
    }

    fn prepare_with(self, cancel: &AtomicBool, mut after_batch: impl FnMut()) -> Result<Operation, String> {
        match self {
            Self::Ready(operation) => Ok(operation),
            Self::Posed { action, geometry } => {
                if cancel.load(Ordering::Acquire) { return Err("权重姿态采样已取消".into()); }
                let mut pose = Vec::new();
                pose.try_reserve_exact(geometry.len()).map_err(|_| "无法为姿态采样分配空间")?;
                for batch in geometry.into_batches() {
                    if cancel.load(Ordering::Acquire) { return Err("权重姿态采样已取消".into()); }
                    pose.extend(batch);
                    after_batch();
                }
                if cancel.load(Ordering::Acquire) { return Err("权重姿态采样已取消".into()); }
                Ok(match action {
                    Captured::Problem(selection) => Operation::Select(selection, Some(pose)),
                    Captured::Paint { view, dabs, brush } => Operation::Paint { view, dabs, brush, pose: Some(pose) },
                })
            }
        }
    }
}
