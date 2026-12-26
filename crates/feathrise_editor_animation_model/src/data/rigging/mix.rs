//! 组合当前 GLB 内的动作。预览和确认共用同一份后台烘焙结果，源片段不参与写入。
use super::{AnimationDocument, bake::check_cancel};
use crate::data::{AnimationEventMarker, Channel, Clip, ClipSnapshot, Keyframe, validate_events};
use bevy::prelude::Quat;
use std::{collections::{BTreeMap, HashMap}, sync::{Arc, atomic::AtomicBool}};

/// 秒数分属两个时钟：start、duration、淡入淡出在组合上，in_point、out_point 在原片段上。
#[derive(Clone, Copy, Debug)]
pub struct MixLayer {
    pub clip_id: usize,
    pub start: f32,
    pub duration: f32,
    pub in_point: f32,
    pub out_point: f32,
    pub speed: f32,
    pub fade_in: f32,
    pub fade_out: f32,
    pub weight: f32,
    pub looping: bool,
    /// 限制到根骨骼及其全部后代；反选可让两层恰好覆盖不同的半身。
    pub root: Option<usize>,
    pub inverted: bool,
}

impl MixLayer {
    pub fn new(clip_id: usize, seconds: f32) -> Self {
        Self { clip_id, start: 0., duration: if seconds > 0. { seconds } else { 1. },
            in_point: 0., out_point: seconds, speed: 1., fade_in: 0., fade_out: 0.,
            weight: 1., looping: false, root: None, inverted: false }
    }

    pub fn end(self) -> f32 { self.start + self.duration }

    fn validate(self, doc: &AnimationDocument) -> Result<usize, String> {
        let position = doc.clip_position(self.clip_id).ok_or("组合中的动作已变化")?;
        let seconds = doc.clip_duration(&doc.clips[position]);
        if ![self.start, self.duration, self.end(), self.speed, self.in_point, self.out_point,
            self.fade_in, self.fade_out, self.weight].iter().all(|v| v.is_finite() && *v >= 0.)
            || self.end() <= self.start || self.speed == 0. || self.weight > 1.
            || self.fade_in + self.fade_out > self.duration
        {
            return Err("时长和速度须为正，权重在 0 到 1 之间，淡入与淡出总长不能超过本层时长".into());
        }
        if self.out_point > seconds || self.in_point > self.out_point
            || (seconds > 0. && self.in_point == self.out_point)
        {
            return Err(format!("裁剪起止须在原动作的 0 至 {seconds} 秒内，起点须早于终点"));
        }
        if self.root.is_some_and(|root| root >= doc.nodes.len()) { return Err("遮罩根骨骼已变化".into()); }
        Ok(position)
    }

    fn period(self) -> f64 {
        (f64::from(self.out_point) - f64::from(self.in_point)) / f64::from(self.speed)
    }

    fn cycles(self) -> Result<impl Iterator<Item=f64>, String> {
        let period = self.period();
        let count = if self.looping && period > 0. { (f64::from(self.duration) / period).ceil() } else { 1. };
        if count > f64::from(u32::MAX) { return Err("循环采样数超出 glTF 访问器范围".into()); }
        Ok((0..count as u32).map(move |i| f64::from(self.start) + f64::from(i) * period)
            .take_while(move |&origin| (origin as f32) < self.end()))
    }

    fn map(self, origin: f64, offset: f64) -> f32 {
        (origin + offset / f64::from(self.speed)) as f32
    }

    /// 源片段播完后，非循环层停留在出点。循环层的最终整圈保留末姿势。
    fn sample(self, source: &Channel, time: f32, end: f32) -> Option<(f32, f32)> {
        if time < self.start || time > self.end() || (time == self.end() && time < end) { return None; }
        let elapsed = time - self.start;
        let mut weight = self.weight;
        if self.fade_in > 0. { weight *= (elapsed / self.fade_in).min(1.); }
        if self.fade_out > 0. { weight *= ((self.end() - time) / self.fade_out).min(1.); }
        if weight == 0. { return None; }
        let period = self.period();
        let start = f64::from(self.start);
        let offset = f64::from(time) - start;
        let (origin, local) = if self.looping && period > 0. {
            let cycle = (offset / period).round();
            if (start + cycle * period) as f32 == time {
                if time == self.end() { (start + (cycle - 1.) * period, period) }
                else { (start + cycle * period, 0.) }
            } else { (start + (offset / period).floor() * period, offset % period) }
        } else { (start, offset.min(period)) };
        // STEP 必须用和 add_times 相同的正向映射判定跳变。比如 3.37f32 - 3 小于 0.37f32，
        // 直接反算会错取上一帧，直到下个烘焙采样点才跳变，期间还会出现原动作没有的斜坡。
        let at = if source.interpolation == "STEP" {
            let next = source.keys.partition_point(|k| k.time <= self.out_point &&
                self.map(origin, f64::from(k.time) - f64::from(self.in_point)) <= time);
            source.keys[next.saturating_sub(1)].time
        } else { (f64::from(self.in_point) + local * f64::from(self.speed)) as f32 };
        Some((at, weight))
    }

    /// 只为本属性映射帧间原键。首尾断点相邻补一键，防止阶梯或切段被线性插值提前。
    fn add_times(self, channel: &Channel, duration: f32, times: &mut Vec<f32>,
        cancel: &AtomicBool) -> Result<(), String> {
        times.extend([self.start, self.start + self.fade_in, self.end() - self.fade_out, self.end()]);
        if self.start > 0. && self.fade_in == 0. { times.push(self.start.next_down()); }
        if self.end() < duration && self.fade_out == 0. { times.push(self.end().next_down()); }
        let first = channel.keys.partition_point(|k| k.time < self.in_point);
        for origin in self.cycles()? {
            check_cancel(cancel)?;
            let begin = origin as f32;
            if begin > self.start { times.extend([begin.next_down(), begin]); }
            times.push(((origin + self.period()) as f32).min(self.end()));
            for (index, key) in channel.keys[first..].iter().enumerate() {
                if index % 1024 == 0 { check_cancel(cancel)?; }
                let t = self.map(origin, f64::from(key.time) - f64::from(self.in_point));
                if key.time > self.out_point || t > self.end() { break; }
                times.push(t);
                if channel.interpolation == "STEP" && t > begin { times.push(t.next_down()); }
            }
        }
        Ok(())
    }

    fn add_events(self, clip: &Clip, events: &mut Vec<AnimationEventMarker>, cancel: &AtomicBool) -> Result<(), String> {
        let trimmed = clip.trimmed_events(self.in_point, self.out_point);
        if trimmed.is_empty() { return Ok(()); }
        for origin in self.cycles()? {
            check_cancel(cancel)?;
            for event in trimmed.iter() {
                check_cancel(cancel)?;
                let start = self.map(origin, f64::from(event.start));
                let end = event.end.map(|v| self.map(origin, f64::from(v)).min(self.end()));
                if start <= self.end() && end.is_none_or(|v| v > start) {
                    events.push(AnimationEventMarker { start, end, ..event.clone() });
                }
            }
        }
        Ok(())
    }
}

impl AnimationDocument {
    /// 在原文档工作槽执行。先按源时间烘焙约束，再裁剪、变速和分层，避免重复播放改变弹簧的积分步长。
    pub fn bake_mix(&self, layers: &[MixLayer], fps: f32, cancel: &AtomicBool) -> Result<ClipSnapshot, String> {
        check_cancel(cancel)?;
        if self.read_only { return Err("仅可在可写 GLB 中组合动作".into()); }
        let mut sources = HashMap::new();
        let solve = self.rig().constraints.iter().any(|c| c.enabled && c.weight > 0.);
        for &layer in layers {
            check_cancel(cancel)?;
            let position = layer.validate(self)?;
            if sources.contains_key(&layer.clip_id) { continue; }
            self.check_complete_channels(&self.clips[position])?;
            let baked = if solve && !self.rig_is_baked(position) {
                Some(self.bake_rig(position, fps, cancel)?.clip)
            } else { None };
            sources.insert(layer.clip_id, (position, baked));
        }
        let first = layers.first().ok_or("请添加要组合的动作")?;
        let base = &self.clips[sources[&first.clip_id].0];
        let duration = layers.iter().map(|l| l.end()).fold(0., f32::max);
        let frames = base.bake_times(0., duration, f64::from(fps), |_| false, cancel)?;
        let mut events = Vec::new();
        // 只覆盖本层有键的属性。上身的旋转不会覆盖下层位移；材质行放在标准通道之后。
        let mut tracks = BTreeMap::new();
        for &layer in layers.iter().filter(|l| l.weight > 0.) {
            let (position, baked) = &sources[&layer.clip_id];
            let clip = baked.as_deref().unwrap_or(&self.clips[*position]);
            let mask = layer.root.map(|root| crate::data::structure::subtree_indices(&self.source.json, root)).transpose()?;
            let mut matched = false;
            for c in &clip.channels {
                check_cancel(cancel)?;
                if c.keys.is_empty() || mask.as_ref().is_some_and(|m| m.contains(&c.node) == layer.inverted) { continue; }
                if !c.is_material() && !self.can_animate_node(c.node) { return Err("组合动作包含不可写的节点".into()); }
                matched = true;
                tracks.entry((c.is_material(), c.node, c.path.as_str())).or_insert_with(Vec::new).push((layer, c));
            }
            if !matched { return Err(format!("「{}」在当前遮罩内没有动画通道", clip.name)); }
            layer.add_events(clip, &mut events, cancel)?;
        }
        if !tracks.keys().any(|(material, _, _)| !*material) {
            return Err("至少需要一个带变换或形态键的有效动作层".into());
        }
        validate_events(&events, duration)?;
        events.sort_by(|a, b| a.start.partial_cmp(&b.start).unwrap());
        let mut clip = Clip { source_index: self.next_clip_index(), name: self.unique_clip_name(&format!("{}-组合", base.name)),
            channels: Vec::new(), events: events.into() };
        let mut times = Vec::new();
        for ((_, node, path), inputs) in tracks {
            // 每个属性独立加入本层边界和原始帧间键，避免把无关骨骼的所有时刻复制到每条输出曲线。
            times.clone_from(&frames);
            for &(layer, source) in &inputs { layer.add_times(source, duration, &mut times, cancel)?; }
            times.retain(|&t| t >= 0. && t <= duration);
            times.sort_unstable_by(f32::total_cmp);
            times.dedup();
            let mut channel = Channel { node, node_name: self.nodes[node].name.clone(), ..Channel::transform(path, Vec::new()) };
            let original = &self.nodes[node];
            let rest = match path {
                "translation" => original.translation.to_vec(),
                "scale" => original.scale.to_vec(),
                "rotation" => original.rest_transform().rotation.to_array().to_vec(),
                "weights" => self.morph_weights(node).ok_or("组合动作缺少形态键")?.to_vec(),
                _ if channel.is_material() => self.channel_value(&channel, 0.),
                _ => return Err("组合中含不支持的通道".into()),
            };
            channel.keys.try_reserve_exact(times.len()).map_err(|_| "没有足够内存准备组合关键帧")?;
            for &time in &times {
                check_cancel(cancel)?;
                let mut value = rest.clone();
                for &(layer, source) in &inputs {
                    let Some((local, alpha)) = layer.sample(source, time, duration) else { continue; };
                    let upper = source.sample(local);
                    if value.len() != upper.len() { return Err("组合通道维数不一致".into()); }
                    // 完全覆盖直接取上层，避免大幅位移相减时吞掉较小的目标值。
                    if alpha == 1. {
                        value = upper;
                    } else if path == "rotation" {
                        let q = Quat::from_slice(&value).slerp(Quat::from_slice(&upper), alpha).normalize();
                        value.copy_from_slice(&q.to_array());
                    } else {
                        for (a, b) in value.iter_mut().zip(upper) {
                            *a = (f64::from(*a) * (1. - f64::from(alpha)) + f64::from(b) * f64::from(alpha)) as f32;
                        }
                    }
                }
                if path == "rotation" && channel.keys.last().is_some_and(|prev|
                    Quat::from_slice(&prev.value).dot(Quat::from_slice(&value)) < 0.) {
                    for v in &mut value { *v = -*v; }
                }
                channel.keys.push(Keyframe { time, value, in_tangent: Vec::new(), out_tangent: Vec::new() });
            }
            if channel.is_material() {
                // 与材质轨读取器一致，extras 中的轨道不分配 glTF 通道序号。
                channel.validate()?;
                clip.channels.push(channel);
            } else {
                clip.push_existing_channel(channel)?;
            }
        }
        ClipSnapshot { clip: Arc::new(clip), duration: None, retained: None, preserved_channels: 0 }.mark_baked()
    }
}
