//! 整段 GLB 动作的区间截取与秒制缩放。曲线、切线和场景运行时长在同一后台事务采用。

mod rotation;
use super::{curves::hermite, types::*};
use serde_json::{Value, json};
use std::sync::Arc;

const SCENE_DURATION: &str = "feathrise_duration";

#[derive(Clone)]
pub struct ClipDurationChange {
    pub before: f32,
    pub after: f32,
    /// 场景片段可另存比最末关键帧更长的时间；撤销时按原 JSON 值（或缺省）还原。
    scene_field: Option<Option<Value>>,
}

impl ClipDurationChange {
    pub fn scale_keys(&self, keys: &mut [Keyframe]) -> Result<(), String> {
        let scale = f64::from(self.after) / f64::from(self.before);
        for key in keys {
            key.time = (f64::from(key.time) * scale) as f32;
            // glTF 切线是每秒导数。拉长时间会降低斜率，暂存于 LINEAR 轨的旧切线也随之换算。
            for slope in key.in_tangent.iter_mut().chain(&mut key.out_tangent) {
                *slope = (f64::from(*slope) / scale) as f32;
                if !slope.is_finite() {
                    return Err("缩放后的切线超出了 GLB 浮点数范围".into());
                }
            }
        }
        Ok(())
    }

    pub(crate) fn apply_scene_duration(
        &self,
        doc: &mut AnimationDocument,
        id: usize,
        forward: bool,
    ) {
        if let Some(previous) = &self.scene_field {
            let value = if forward {
                Some(json!(self.after))
            } else {
                previous.clone()
            };
            doc.scene_durations.insert(id, value);
        }
    }
}

pub(super) fn write_scene_duration(animation: &mut Value, duration: Option<&Value>) -> bool {
    let Some(extras) = animation.get_mut("extras").and_then(Value::as_object_mut) else {
        return false;
    };
    if extras.get(SCENE_DURATION) == duration {
        return false;
    }
    if let Some(value) = duration {
        extras.insert(SCENE_DURATION.into(), value.clone());
    } else {
        extras.remove(SCENE_DURATION);
    }
    true
}

impl AnimationDocument {
    fn scene_duration_field(&self, id: usize) -> Option<Option<&Value>> {
        let extras = self.original_clip(id)?.1.get("extras")?;
        (extras["feathrise_scene_animation"].as_bool() == Some(true)).then(|| {
            self.scene_durations
                .get(&id)
                .map_or_else(|| extras.get(SCENE_DURATION), Option::as_ref)
        })
    }

    pub(crate) fn clip_duration(&self, clip: &Clip) -> f32 {
        let hold = self
            .scene_duration_field(clip.source_index)
            .flatten()
            .and_then(Value::as_f64)
            .map(|n| n as f32)
            .filter(|n| n.is_finite())
            .unwrap_or(0.0);
        clip.duration().max(hold)
    }

    pub fn duration_change(&self, clip: &Clip, after: f32) -> Result<ClipDurationChange, String> {
        if self.read_only {
            return Err("仅可调整独立 GLB 的动作".into());
        }
        self.check_complete_channels(clip)?;
        let before = self.clip_duration(clip);
        if !after.is_finite() || before <= 0.0 || after <= 0.0 {
            return Err("原时长和目标时长均须为大于零的有限秒数".into());
        }
        if before == after {
            return Err("目标时长与当前时长相同".into());
        }
        Ok(ClipDurationChange {
            before,
            after,
            scene_field: self
                .scene_duration_field(clip.source_index)
                .map(|value| value.cloned()),
        })
    }

    pub fn trim_clip(&self, position: usize, start: f32, end: f32) -> Result<ClipSnapshot, String> {
        let clip = self.clips.get(position).ok_or("动作已改变")?;
        self.check_complete_channels(clip)?;
        if !start.is_finite()
            || !end.is_finite()
            || start < 0.0
            || end <= start
            || end > self.clip_duration(clip)
        {
            return Err("裁剪范围须在动作时间内，且结束时间大于开始时间".into());
        }
        let mut copy = self.copy_clip(position, "-裁剪")?;
        for channel in &mut Arc::make_mut(&mut copy.clip).channels {
            channel.keys = channel.trimmed_keys(start, end)?;
            channel.validate()?;
        }
        if self.scene_duration_field(clip.source_index).is_some()
            && let Some(retained) = &mut copy.retained
        {
            write_scene_duration(
                &mut Arc::make_mut(retained).animation,
                Some(&json!(end - start)),
            );
        }
        Ok(copy)
    }
}

impl Channel {
    fn trimmed_keys(&self, start: f32, end: f32) -> Result<Vec<Keyframe>, String> {
        let (first_key, last_key) = self
            .keys
            .first()
            .zip(self.keys.last())
            .ok_or("无法裁剪空动画通道")?;
        let lo = self.keys.partition_point(|k| k.time <= start);
        let hi = self.keys.partition_point(|k| k.time < end);
        let first = self.boundary_key(start);
        let last = self.boundary_key(end);
        let cubic = self.interpolation == "CUBICSPLINE";
        let cut_at_start = lo > 0 && lo < self.keys.len() && self.keys[lo - 1].time != start;
        let cut_at_end = hi > 0 && hi < self.keys.len() && self.keys[hi].time != end;
        let mut keys = Vec::with_capacity(hi - lo + 2);
        keys.push(first.clone());
        let mut previous = &first;
        for next in self.keys[lo..hi].iter().chain([&last]) {
            if cubic
                && self.path == "rotation"
                && ((previous.time == start && cut_at_start) || (next.time == end && cut_at_end))
            {
                rotation::append_cut(self, previous, next, &mut keys)?;
            } else {
                let mut right = next.clone();
                if cubic && (right.time <= first_key.time || previous.time >= last_key.time) {
                    // 原轨道在首键前和末键后保持静止。补边界键时也清掉原端点朝向静止区的一侧切线。
                    keys.last_mut().unwrap().out_tangent.fill(0.0);
                    right.in_tangent.fill(0.0);
                }
                keys.push(right);
            }
            previous = next;
        }
        for key in &mut keys {
            key.time -= start;
        }
        Ok(keys)
    }

    /// 三次曲线在切点保留原 Hermite 值和每秒导数。旋转的原始齐次值用于下方单位四元数拟合。
    fn boundary_key(&self, time: f32) -> Keyframe {
        let i = self.keys.partition_point(|key| key.time < time);
        if let Some(key) = self.keys.get(i).filter(|key| key.time == time) {
            return key.clone();
        }
        let cubic = self.interpolation == "CUBICSPLINE";
        let (value, tangent) = if cubic && i > 0 && i < self.keys.len() {
            let (a, b) = (&self.keys[i - 1], &self.keys[i]);
            let dt = b.time - a.time;
            let at = (time - a.time) / dt;
            (hermite(a, b, at, dt, false), hermite(a, b, at, dt, true))
        } else {
            (
                self.sample(time),
                if cubic {
                    vec![0.0; self.dimensions()]
                } else {
                    Vec::new()
                },
            )
        };
        Keyframe {
            time,
            value,
            in_tangent: tangent.clone(),
            out_tangent: tangent,
        }
    }
}
