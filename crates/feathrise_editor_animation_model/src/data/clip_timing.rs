//! GLB 动作的结束帧、区间截取与秒制缩放。仅变速时缩放曲线和切线。

mod rotation;
use super::{curves::hermite, types::*};
use serde_json::{Value, json};
use std::sync::Arc;

const DURATION: &str = "feathrise_duration";
const INVALID_EXTRAS: &str = "片段 extras 不是对象，无法保留原数据并写入结束帧";

/// 撤销保存过的结束帧时区分原本没有 extras 和已有的空对象。
#[derive(Clone, Debug)]
pub(super) struct DurationField {
    value: Option<Value>,
    remove_empty: bool,
}

impl DurationField {
    fn seconds(duration: f32) -> Self {
        Self { value: Some(json!(duration)), remove_empty: false }
    }
}

#[derive(Clone)]
pub struct ClipDurationChange {
    pub before: f32,
    pub after: f32,
    pub rescale: bool,
    previous: Option<DurationField>,
    // 区间变速的撤销直接用原始秒值，避免多次往返缩放积累舍入误差。
    events: Option<(Arc<[super::AnimationEventMarker]>, Arc<[super::AnimationEventMarker]>)>,
}

impl ClipDurationChange {

    pub(crate) fn apply_duration(&self, doc: &mut AnimationDocument, id: usize, forward: bool) {
        if let Some((before, after)) = &self.events && let Some(position) = doc.clip_position(id) {
            doc.clips[position].events = if forward { after.clone() } else { before.clone() };
        }
        if let Some(previous) = &self.previous {
            let field = if forward { DurationField::seconds(self.after) } else { previous.clone() };
            doc.clip_durations.insert(id, field);
        }
    }
}

impl AnimationDocument {
    pub(super) fn write_clip_duration(&self, id: usize, animation: &mut Value) -> Result<bool, String> {
        let Some(field) = self.clip_durations.get(&id) else { return Ok(false); };
        if animation.get("extras").is_none() {
            if field.value.is_none() { return Ok(false); }
            animation["extras"] = json!({});
        }
        let extras = animation["extras"].as_object_mut().ok_or(INVALID_EXTRAS)?;
        if extras.get(DURATION) == field.value.as_ref() { return Ok(false); }
        if let Some(value) = &field.value {
            extras.insert(DURATION.into(), value.clone());
        } else {
            extras.remove(DURATION);
            if field.remove_empty && extras.is_empty() {
                animation.as_object_mut().expect("片段已有 extras").remove("extras");
            }
        }
        Ok(true)
    }

    fn duration_field(&self, id: usize) -> Option<&Value> {
        match self.clip_durations.get(&id) {
            Some(field) => field.value.as_ref(),
            None => self.original_clip(id)?.1.get("extras")?.get(DURATION),
        }
    }

    /// 普通片段未显式设过结束帧时，缩放和裁剪仍以末键为准，不增写额外元数据。
    fn explicit_duration(&self, id: usize) -> bool {
        self.duration_field(id).is_some() || self.original_clip(id)
            .is_some_and(|(_, clip)| clip["extras"]["feathrise_scene_animation"].as_bool() == Some(true))
    }

    pub fn clip_duration(&self, clip: &Clip) -> f32 {
        let hold = self.duration_field(clip.source_index)
            .and_then(Value::as_f64)
            .map(|n| n as f32)
            .filter(|n| n.is_finite())
            .unwrap_or(0.0);
        clip.duration().max(hold)
    }

    pub fn duration_change(&self, clip: &Clip, after: f32) -> Result<ClipDurationChange, String> {
        self.change_duration(clip, after, true)
    }

    pub fn end_change(&self, clip: &Clip, after: f32) -> Result<ClipDurationChange, String> {
        self.change_duration(clip, after, false)
    }

    fn change_duration(&self, clip: &Clip, after: f32, rescale: bool) -> Result<ClipDurationChange, String> {
        if self.read_only {
            return Err("仅可调整独立 GLB 的动作".into());
        }
        self.check_complete_channels(clip)?;
        let before = self.clip_duration(clip);
        if !after.is_finite() || after <= 0.0 || rescale && before <= 0.0 {
            return Err("目标时长必须是正数，零时长片段无法变速".into());
        }
        if !rescale && after < clip.duration() {
            return Err("片段结束帧需包含最后一个关键帧".into());
        }
        if before == after {
            return Err("目标时长与当前时长相同".into());
        }
        let id = clip.source_index;
        let previous = if rescale && !self.explicit_duration(id) {
            None
        } else {
            let extras = self.original_clip(id).and_then(|(_, clip)| clip.get("extras"));
            if extras.is_some_and(|value| !value.is_object()) { return Err(INVALID_EXTRAS.into()); }
            Some(self.clip_durations.get(&id).cloned().unwrap_or_else(|| DurationField {
                value: extras.and_then(|e| e.get(DURATION)).cloned(),
                remove_empty: extras.is_none(),
            }))
        };
        let events = if rescale && !clip.events.is_empty() {
            Some((clip.events.clone(), clip.scaled_events(before, after)?))
        } else {
            super::validate_events(&clip.events, after)?;
            None
        };
        Ok(ClipDurationChange { before, after, rescale, previous, events })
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
        Arc::make_mut(&mut copy.clip).events = clip.trimmed_events(start, end);
        for channel in &mut Arc::make_mut(&mut copy.clip).channels {
            if channel.keys.is_empty() { continue; }
            channel.keys = channel.trimmed_keys(start, end)?;
            channel.validate()?;
        }
        if self.explicit_duration(clip.source_index) {
            copy.duration = Some(DurationField::seconds(end - start));
        }
        Ok(copy)
    }
}

impl Channel {
    /// 跨文件转为独立 GLB 动作时，用标准关键帧保留片尾停顿，避免丢失停顿期间的通知。
    pub fn hold_until(&mut self, duration: f32) {
        if let Some(last) = self.keys.last_mut().filter(|key| key.time < duration) {
            last.out_tangent.fill(0.);
            let mut hold = last.clone();
            hold.in_tangent.fill(0.);
            hold.time = duration;
            self.keys.push(hold);
        }
    }

    /// 变速和裁剪都在后台草稿执行，场景与模型共享边界采样和每秒切线换算。
    pub fn scale_times(&mut self, from: f32, to: f32) -> Result<(), String> {
        if !from.is_finite() || !to.is_finite() || from <= 0. || to <= 0. {
            return Err("变速前后的时长需要是大于零的有限数".into());
        }
        let scale = f64::from(to) / f64::from(from);
        for key in &mut self.keys {
            key.time = (f64::from(key.time) * scale) as f32;
            key.retime_tangents(scale)?;
        }
        Ok(())
    }

    pub fn trimmed_keys(&self, start: f32, end: f32) -> Result<Vec<Keyframe>, String> {
        if !start.is_finite() || !end.is_finite() || start < 0. || end <= start {
            return Err("裁剪起点须早于终点".into());
        }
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
