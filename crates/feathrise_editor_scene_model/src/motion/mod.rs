//! 主场景的作者动画、变换曲线与材质轨道。场景 GLB 库在后台读写同一份草稿。

use bevy::math::{EulerRot, Quat, Vec3};
use feathrise_editor_animation_model::data::{Channel, Keyframe};
use feathrise_scene_content::SceneMotionMaterialTrack;
pub use feathrise_scene_content::SceneMotionKey;
use serde::{Deserialize, Serialize};
use std::{collections::{BTreeMap, HashSet}, sync::Arc};

pub const OWNER: &str = "feathrise_scene_animation";
pub const DEFAULT_SCENE_ANIMATION_NAME: &str = "场景动画";
pub const SCENE_ANIMATION_DRAFT_EXTRA: &str = "feathrise_scene_animation_draft";

pub use feathrise_editor_core::animation_timeline::PlaybackMode as SceneMotionPlayback;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SceneMotionTiming {
    pub duration_seconds: f32,
    pub playback: SceneMotionPlayback,
    /// 进入工程预览或游戏后是否开始。编辑时间轴的播放始终由作者控制。
    pub auto_play: bool,
}

/// 作者数据以主场景的局部米保存，进入与离开分别选择运行时播放指令。
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct MotionRegion {
    pub center: Vec3,
    pub half_extents: Vec3,
    pub enter: MotionRegionAction,
    pub exit: MotionRegionAction,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MotionRegionAction { None, Play, Reverse, Pause, Stop }

impl MotionRegionAction {
    pub fn next(self) -> Self {
        use MotionRegionAction::*;
        match self {
            None => Play,
            Play => Reverse,
            Reverse => Pause,
            Pause => Stop,
            Stop => None,
        }
    }
    pub fn label(self) -> &'static str {
        use MotionRegionAction::*;
        match self {
            None => "无",
            Play => "正向播放",
            Reverse => "反向播放",
            Pause => "暂停",
            Stop => "停止",
        }
    }
}

impl MotionRegion {
    pub fn valid(self) -> bool {
        self.half_extents.is_finite() && self.half_extents.min_element() > 0.0
            && (self.center - self.half_extents).is_finite() && (self.center + self.half_extents).is_finite()
    }
}

impl Default for SceneMotionTiming {
    fn default() -> Self {
        Self { duration_seconds: 2.0, playback: SceneMotionPlayback::Once, auto_play: false }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SceneMotionCollider {
    pub center: [f32; 3],
    pub half_extents: [f32; 3],
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SceneMotionTrack {
    pub placement_id: String,
    pub duration_seconds: f32,
    pub playback: SceneMotionPlayback,
    pub position: Vec<SceneMotionKey>,
    /// 面板使用 XYZ 角度。GLB 关键帧和旋转插值使用标准单位四元数。
    pub rotation: Vec<SceneMotionKey>,
    pub scale: Vec<SceneMotionKey>,
    /// 时间轴仍使用 XYZ 投影，非线性采样器和带符号的四元数保留原 GLB 通道。
    /// 撤销共享未改动的通道，保存时按稳定摆放 ID 重绑节点。
    #[serde(skip)]
    pub curves: BTreeMap<&'static str, Arc<Channel>>,
    pub material: SceneMotionMaterialTrack,
    /// 作者通道树的静态能力，读入时根据摆放类型获得。
    #[serde(skip)]
    pub supports_material: bool,
    pub collider: Option<SceneMotionCollider>,
}

impl SceneMotionTrack {
    pub fn curve(&self, path: &str) -> Option<&Channel> {
        self.curves.get(path).map(Arc::as_ref)
    }

    pub fn keyframe(path: &str, key: SceneMotionKey) -> Keyframe {
        Keyframe {
            time: key.time,
            value: if path == "rotation" { quat(key.value).to_array().to_vec() } else { key.value.to_vec() },
            in_tangent: Vec::new(), out_tangent: Vec::new(),
        }
    }

    pub fn linear_curve(path: &str, keys: &[SceneMotionKey]) -> Channel {
        Channel::transform(path, keys.iter().map(|&key| Self::keyframe(path, key)).collect())
    }

    /// 首次编辑普通直线时才生成标准通道；后续插值和手柄操作直接使用动画模型。
    pub fn edit_curve(&mut self, path: &'static str) -> Result<&mut Channel, String> {
        let keys = match path {
            "translation" => &self.position,
            "rotation" => &self.rotation,
            "scale" => &self.scale,
            _ => return Err("材质通道仅支持线性插值".into()),
        };
        if keys.is_empty() { return Err("请先插入关键帧".into()); }
        Ok(Arc::make_mut(self.curves.entry(path).or_insert_with(|| Arc::new(Self::linear_curve(path, keys)))))
    }

    pub fn insert_key(keys: &mut Vec<SceneMotionKey>, key: SceneMotionKey) {
        let index = keys.partition_point(|existing| existing.time < key.time);
        if let Some(existing) = keys.get_mut(index).filter(|existing| existing.time == key.time) {
            *existing = key;
        } else {
            keys.insert(index, key);
        }
    }

    pub fn is_empty(&self) -> bool {
        !self.has_transform_keys() && self.material.is_empty()
    }

    pub fn has_transform_keys(&self) -> bool {
        !(self.position.is_empty() && self.rotation.is_empty() && self.scale.is_empty())
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.placement_id.is_empty() || !self.duration_seconds.is_finite() || self.duration_seconds <= 0.0
            || [&self.position, &self.rotation, &self.scale].into_iter().any(|keys| {
                keys.iter().any(|key| !key.time.is_finite() || key.time < 0.0
                    || !Vec3::from_array(key.value).is_finite())
                    || keys.windows(2).any(|keys| keys[0].time >= keys[1].time)
            })
            || self.scale.iter().any(|key| key.value.into_iter().any(|value| !(0.001..=1_000.0).contains(&value)))
            || self.collider.is_some_and(|collider| {
                !Vec3::from_array(collider.center).is_finite()
                    || !(Vec3::from_array(collider.half_extents) * 2.0).is_finite()
                    || collider.half_extents.iter().any(|&half| half <= 0.0)
            })
        {
            return Err("动画关键帧或碰撞数据无效".into());
        }
        for channel in self.curves.values() { channel.validate()?; }
        self.material.validate()
    }

    pub fn sample(&self, time: f64, base_position: [f32; 3], base_rotation: [f32; 3], base_scale: [f32; 3])
        -> ([f32; 3], [f32; 3], [f32; 3])
    {
        let time = time as f32;
        let lerp = |path, keys: &[SceneMotionKey], base| {
            if let Some(channel) = self.curve(path) {
                return channel.sample(time).try_into().unwrap_or(base);
            }
            segment(keys, time).map_or(base, |(left, right, t)| {
                std::array::from_fn(|i| {
                    let start = f64::from(left[i]);
                    (start + (f64::from(right[i]) - start) * f64::from(t)) as f32
                })
            })
        };
        let rotation = if let Some(channel) = self.curve("rotation") {
            degrees(Quat::from_slice(&channel.sample(time)))
        } else {
            segment(&self.rotation, time).map_or(base_rotation, |(left, right, t)| {
                if t == 0.0 { left } else { degrees(quat(left).slerp(quat(right), t)) }
            })
        };
        (lerp("translation", &self.position, base_position), rotation, lerp("scale", &self.scale, base_scale))
    }
}

fn segment(keys: &[SceneMotionKey], time: f32) -> Option<([f32; 3], [f32; 3], f32)> {
    let first = keys.first()?;
    let upper = keys.partition_point(|key| key.time <= time);
    if upper == 0 { return Some((first.value, first.value, 0.0)); }
    let previous = keys[upper - 1];
    Some(keys.get(upper).map_or((previous.value, previous.value, 0.0), |next|
        (previous.value, next.value, (time - previous.time) / (next.time - previous.time))))
}

fn quat([x, y, z]: [f32; 3]) -> Quat {
    Quat::from_euler(EulerRot::XYZ, x.to_radians(), y.to_radians(), z.to_radians()).normalize()
}

fn degrees(rotation: Quat) -> [f32; 3] {
    let (x, y, z) = rotation.to_euler(EulerRot::XYZ);
    [x.to_degrees(), y.to_degrees(), z.to_degrees()]
}

pub mod keys;
pub mod timeline;
pub mod trigger;
mod document;
pub use document::SceneMotionDocument;
pub use document::SceneTreeClip;
pub use document::SceneMotionClipChange;

pub use document::{SceneClip, SceneMotionInput, valid_clip_text};

/// 原始片段的稳定指纹。目录只取原槽号，保存时按同一份身份核对经过重排的节点。
#[derive(Clone, PartialEq, Eq)]
pub struct EditableClip {
    pub source_index: usize,
    pub name: Option<Arc<str>>,
    pub owned: bool,
    pub samplers: [u8; 32],
    pub channels: Arc<[(Option<String>, [u8; 32])]>,
}

/// 时间轴改速、裁剪和读入统一按原通道投影，完整四元数与切线仍在曲线上。
pub fn project_channel(channel: &Channel) -> Vec<SceneMotionKey> {
    channel.keys.iter().filter_map(|key| {
        let value = if channel.path == "rotation" {
            degrees(Quat::from_array(key.value.as_slice().try_into().ok()?).normalize())
        } else { key.value.as_slice().try_into().ok()? };
        Some(SceneMotionKey { time: key.time, value })
    }).collect()
}

impl feathrise_editor_animation_model::assembly::SceneCurveTrack for SceneMotionTrack {
    fn channel(&self, path: &str) -> Option<&feathrise_editor_animation_model::data::Channel> {
        self.curve(path)
    }

    fn linear_neighbors(&self, path: &str, time: f32) -> Option<Channel> {
        let keys = keys::Channel::ALL.into_iter().find(|channel| channel.path() == path)?.keys(self);
        let i = keys.binary_search_by(|key| key.time.total_cmp(&time)).ok()?;
        Some(Self::linear_curve(path, &keys[i.saturating_sub(1)..(i+2).min(keys.len())]))
    }

    fn linear_rotation_key(&self, index: usize) -> Option<(f32, Vec3)> {
        self.rotation.get(index).map(|key| (key.time, Vec3::from_array(key.value)))
    }

    fn sample_xyz(&self, path: &str, time: f32) -> [f32; 3] {
        let (position, rotation, scale) = self.sample(f64::from(time), [0.; 3], [0.; 3], [1.; 3]);
        match path { "translation" => position, "rotation" => rotation, _ => scale }
    }
}
