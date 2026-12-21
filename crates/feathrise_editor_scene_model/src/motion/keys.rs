//! 场景时间轴、关键帧任务和撤销提交之间传递的不可变输入与候选结果。

use super::{SceneMotionClipChange, SceneMotionDocument, SceneMotionKey, SceneMotionTrack};
use bevy::{prelude::Resource, tasks::Task};
use feathrise_editor_animation_model::{data::{Keyframe, key_edit::TimedKey}, types::KeySelection};
use feathrise_scene_content::{SceneMotionMaterialSample, ScenePlacementRecord};
use std::{collections::BTreeMap, sync::Arc};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Channel { Position, Rotation, Scale, MaterialColor, MaterialRoughness }

impl Channel {
    pub const COUNT: usize = 5;
    pub const ALL: [Self; Self::COUNT] =
        [Self::Position, Self::Rotation, Self::Scale, Self::MaterialColor, Self::MaterialRoughness];

    pub fn index(self) -> usize {
        self as usize
    }

    pub fn is_material(self) -> bool {
        matches!(self, Self::MaterialColor | Self::MaterialRoughness)
    }

    pub fn supported_by(self, record: &ScenePlacementRecord) -> bool {
        !self.is_material() || supports_material(record)
    }

    pub fn path(self) -> &'static str {
        match self {
            Self::Position => "translation",
            Self::Rotation => "rotation",
            Self::Scale => "scale",
            Self::MaterialColor => "baseColorFactor",
            Self::MaterialRoughness => "roughnessFactor",
        }
    }

    pub fn keys(self, track: &SceneMotionTrack) -> &[SceneMotionKey] {
        match self {
            Self::Position => &track.position, Self::Rotation => &track.rotation, Self::Scale => &track.scale,
            Self::MaterialColor => &track.material.color, Self::MaterialRoughness => &track.material.roughness,
        }
    }

    pub fn keys_mut(self, track: &mut SceneMotionTrack) -> &mut Vec<SceneMotionKey> {
        match self {
            Self::Position => &mut track.position, Self::Rotation => &mut track.rotation, Self::Scale => &mut track.scale,
            Self::MaterialColor => &mut track.material.color, Self::MaterialRoughness => &mut track.material.roughness,
        }
    }
}

pub fn supports_material(record: &ScenePlacementRecord) -> bool {
    !SceneMotionMaterialSample::base(&record.asset_target).is_empty()
}

pub type Tracks = Arc<Vec<Arc<SceneMotionTrack>>>;
pub type Selection = Arc<BTreeMap<String, KeySelection>>;
pub type ChannelValues = [Option<[f32; 3]>; Channel::COUNT];
pub struct CopiedKeys {
    pub channels: BTreeMap<String, [Vec<StoredKey>; Channel::COUNT]>,
    pub origin: f32,
}

/// 编辑和剪贴板搬运整枚关键帧。时间以投影为准，原始值和切线始终同行，
/// 避免按欧拉角反推四元数而改变三次曲线的符号。
#[derive(Clone)]
pub struct StoredKey {
    pub time: f32,
    pub value: [f32; 3],
    pub native: Option<Keyframe>,
}

impl TimedKey for StoredKey {
    fn time(&self) -> f32 { self.time }
    fn set_time(&mut self, time: f32) { self.time = time; }
}

pub struct Tangent {
    pub time: f32,
    pub axis: usize,
    pub outgoing: bool,
    pub slope: f32,
}

pub enum Operation {
    Insert { base: SceneMotionTrack, time: f32, values: ChannelValues },
    Curve { placement: String, channel: Channel, tangent: Option<Tangent> },
    Trim { source: SceneMotionDocument, start: f32, end: f32 },
    ScaleDuration(f32),
    Delete,
    Move(f32),
    SetTime(f32),
    Copy,
    Paste { keys: Arc<CopiedKeys>, time: f32 },
}

pub enum Outcome {
    Copied(Arc<CopiedKeys>),
    Trimmed(SceneMotionClipChange),
    Edited { after: Tracks, selected: Selection },
}

/// 关键帧只在用户提交操作时进入后台。会话持有任务，回执到达后对照文档和选区再写历史。
#[derive(Resource)]
pub struct KeyWorker(pub fn(Tracks, Selection, Operation, f32) -> Task<Result<Outcome, String>>);
