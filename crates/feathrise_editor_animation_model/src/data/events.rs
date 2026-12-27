//! GLB 动画通知的作者数据。读写与播放共用 SDK 校验，时间一律是片段的局部秒数。

use super::{AnimationDocument, AnimationEventMarker, Clip, validate_events};
use feathrise_scene_content::animation_events::{EVENT_KEY, read_events};
use serde_json::{Value, json};
use std::sync::Arc;

impl AnimationDocument {
    pub(super) fn read_event_tracks(&mut self) -> Result<(), String> {
        // 动画时长要等材质轨和结束帧都读完。只在第一次解码时建立快照。
        for i in 0..self.clips.len() {
            let clip = &self.clips[i];
            let raw = &self.source.json["animations"][i];
            if raw["extras"].get(EVENT_KEY).is_none() { continue; }
            let events = match read_events(raw, self.clip_duration(clip)) {
                Ok(events) => events,
                Err(error) => {
                    self.warnings.push(format!("「{}」动画事件只读保留：{error}", clip.name));
                    continue;
                }
            };
            self.clips[i].events = events.into();
            let baseline = Arc::get_mut(&mut self.source).and_then(|source| Arc::get_mut(&mut source.original_clips))
                .ok_or("动画事件基线已被占用")?;
            baseline[i].events = self.clips[i].events.clone();
        }
        Ok(())
    }

    /// 解析失败的原轨仍随 JSON 保存，不能用一条空轨覆盖，也不能在整段变速或跨模型复制时丢弃。
    pub(super) fn check_event_track(&self, clip: &Clip) -> Result<(), String> {
        if let Some((original, raw)) = self.original_clip(clip.source_index)
            && original.events.is_empty()
            && let Some(events) = raw["extras"].get(EVENT_KEY)
            && events.as_array().is_none_or(|items| !items.is_empty())
        {
            return Err(format!("「{}」原动画事件无效，请先修复此片段的事件数据", clip.name));
        }
        Ok(())
    }

    pub(super) fn write_events(
        &self, clip: &Clip, original: &[AnimationEventMarker], animation: &mut Value,
    ) -> Result<bool, String> {
        validate_events(&clip.events, self.clip_duration(clip))?;
        if clip.events.as_ref() == original { return Ok(false); }
        if animation.get("extras").is_none() { animation["extras"] = json!({}); }
        let extras = animation["extras"].as_object_mut().ok_or("动画 extras 不是对象，无法保留原数据并写入事件")?;
        if clip.events.is_empty() {
            extras.remove(EVENT_KEY);
            if extras.is_empty() { animation.as_object_mut().unwrap().remove("extras"); }
        } else {
            extras.insert(EVENT_KEY.into(), serde_json::to_value(clip.events.as_ref()).map_err(|e| e.to_string())?);
        }
        Ok(true)
    }

    /// 只在后台复制这一条事件轨。用稳定片段和原值校验槽位，撤销删除时仍插回原序号。
    pub(crate) fn edit_event(
        &mut self, position: usize, id: usize, index: usize,
        before: Option<&AnimationEventMarker>, after: Option<&AnimationEventMarker>,
    ) -> Result<(), String> {
        if self.read_only { return Err("只读动画无法编辑事件".into()); }
        let clip = self.clips.get(position).filter(|c| c.source_index == id).ok_or("动画片段已改变")?;
        self.check_event_track(clip)?;
        if self.original_clip(id).and_then(|(_, raw)| raw.get("extras")).is_some_and(|v| !v.is_object()) {
            return Err("动画 extras 不是对象，无法保留原数据并编辑事件".into());
        }
        if index > clip.events.len() || before.is_some() && clip.events.get(index) != before {
            return Err("动画事件已经改变，请重新选择".into());
        }
        if before == after { return Err("动画事件没有改变".into()); }
        let mut events = clip.events.to_vec();
        events.splice(index..index + usize::from(before.is_some()), after.cloned());
        validate_events(&events, self.clip_duration(clip))?;
        self.clips[position].events = events.into();
        Ok(())
    }
}

impl Clip {
    pub(super) fn scaled_events(&self, from: f32, to: f32) -> Result<Arc<[AnimationEventMarker]>, String> {
        let ratio = f64::from(to) / f64::from(from);
        let scale = |time| (f64::from(time) * ratio) as f32;
        let mut events = self.events.to_vec();
        for event in &mut events {
            event.start = scale(event.start);
            event.end = event.end.map(scale);
        }
        validate_events(&events, to)?;
        Ok(events.into())
    }

    /// 点通知保留两个边界。持续通知取交集，只有接触边界时不能变成新的单点事件。
    pub(super) fn trimmed_events(&self, start: f32, end: f32) -> Arc<[AnimationEventMarker]> {
        self.events.iter().filter_map(|event| {
            let stop = match event.end {
                Some(t) if t > start && event.start < end => Some(t.min(end) - start),
                None if (start..=end).contains(&event.start) => None,
                _ => return None,
            };
            Some(AnimationEventMarker { start: (event.start - start).max(0.), end: stop, ..event.clone() })
        }).collect()
    }
}
