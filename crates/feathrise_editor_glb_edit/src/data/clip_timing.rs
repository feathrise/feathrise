//! GLB 动作的结束帧、区间截取与秒制缩放。仅变速时缩放曲线和切线。

use super::types::*;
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
