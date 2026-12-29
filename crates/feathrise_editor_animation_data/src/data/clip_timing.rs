//! 通道裁剪、事件变速和烘焙时间点共享片段的局部秒值。显式结束帧由文档读取和保存。

mod rotation;

use super::{AnimationEventMarker, Channel, Clip, Keyframe, PoseProperty, curves::hermite, validate_events};
use std::sync::{Arc, atomic::{AtomicBool, Ordering}};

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

impl Clip {
    pub fn scaled_events(&self, from: f32, to: f32) -> Result<Arc<[AnimationEventMarker]>, String> {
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
    pub fn trimmed_events(&self, start: f32, end: f32) -> Arc<[AnimationEventMarker]> {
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

pub fn check_bake_cancel(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Relaxed) { Err("已取消动作烘焙".into()) } else { Ok(()) }
}

impl Clip {
    /// 约束烘焙和区间锁脚共用精确端点、整帧及相关 TRS 原键，避免截断帧间停顿。
    pub fn bake_times(&self, start: f32, end: f32, fps: f64, include: impl Fn(usize) -> bool,
        cancel: &AtomicBool) -> Result<Vec<f32>, String> {
        check_bake_cancel(cancel)?;
        if !fps.is_finite() || fps <= 0. { return Err("烘焙帧率必须是有限正数".into()); }
        if !start.is_finite() || !end.is_finite() || start < 0. || start > end {
            return Err("烘焙的起止时间无效".into());
        }
        let first = (f64::from(start) * fps).ceil();
        let last = (f64::from(end) * fps).floor();
        if last - first >= f64::from(u32::MAX) || last >= usize::MAX as f64 {
            return Err("烘焙采样数超出 glTF 访问器范围".into());
        }
        let mut times = vec![start, end];
        times.try_reserve_exact((last as usize).saturating_sub(first as usize).saturating_add(1))
            .map_err(|_| "可用内存不足，无法准备烘焙时间轴")?;
        for frame in first as usize..=last as usize {
            check_bake_cancel(cancel)?;
            times.push((frame as f64 / fps) as f32);
        }
        for channel in self.standard_channels() {
            if include(channel.node) && PoseProperty::from_path(&channel.path).is_some() {
                times.extend(channel.keys.iter().map(|k| k.time).filter(|&t| t > start && t < end));
            }
        }
        times.sort_unstable_by(f32::total_cmp);
        times.dedup();
        Ok(times)
    }
}
