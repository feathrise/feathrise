//! 用原始键序列确定多圈旋转的欧拉分支。平移、缩放视区或改变显示密度都不改变转数。
use super::{SceneCurveTrack, Source, Target, plot};
use bevy::{prelude::*, tasks::{AsyncComputeTaskPool, Task, futures::check_ready}};
use feathrise_editor_animation_model::data::{AnimationDocument, Channel};
use std::sync::{Arc, Weak, atomic::{AtomicBool, Ordering}};

/// 只缓存当前旋转轨，固定对照时额外共享其索引；每键一个秒值和三个角度。
pub(super) type Guide = Arc<[(f32, Vec3)]>;

#[derive(Clone)]
pub(super) struct Binding {
    pub(super) target: Target,
    pub(super) document: Weak<AnimationDocument>,
    pub(super) scene: Option<Weak<dyn SceneCurveTrack>>,
}

impl Binding {
    pub(super) fn new(target: Target, document: Option<&Arc<AnimationDocument>>, scene: Option<&Arc<dyn SceneCurveTrack>>) -> Self {
        Self { target, document: document.map(Arc::downgrade).unwrap_or_default(), scene: scene.map(Arc::downgrade) }
    }

    pub(super) fn matches(&self, other: &Self) -> bool {
        self.target.source == other.target.source && self.target.clip == other.target.clip
            && self.target.channel == other.target.channel && match self.target.source {
                Source::Glb(_) => self.document.ptr_eq(&other.document),
                Source::Scene => self.target.revision == other.target.revision
                    && self.scene.as_ref().zip(other.scene.as_ref()).is_some_and(|(a,b)| a.ptr_eq(b)),
            }
    }

    fn prepare(&self, cancel: &AtomicBool) -> Option<Guide> {
        let scene = self.scene.as_ref().and_then(Weak::upgrade);
        let document = if scene.is_none() { self.document.upgrade() } else { None };
        let channel = if let Some(scene) = &scene { scene.channel("rotation") }
            else { document.as_ref()?.clips.get(self.target.clip)?.channels.get(self.target.channel) };
        if let Some(channel) = channel { return build_channel(channel, cancel); }
        let scene = scene?;
        build((0..).map_while(|index| scene.linear_rotation_key(index)), cancel)
    }
}

pub(super) fn build_channel(channel: &Channel, cancel: &AtomicBool) -> Option<Guide> {
    build(channel.keys.iter().map(|key| (key.time, plot::angles(Quat::from_slice(&key.value).normalize()))), cancel)
}

fn build(keys: impl Iterator<Item = (f32, Vec3)>, cancel: &AtomicBool) -> Option<Guide> {
    let mut result = Vec::with_capacity(keys.size_hint().0);
    for (time, mut angles) in keys {
        if cancel.load(Ordering::Relaxed) { return None; }
        if let Some(&(previous, anchor)) = result.last() {
            if time <= previous { return None; }
            angles = plot::nearest(angles, anchor);
        }
        result.push((time, angles));
    }
    Some(result.into())
}

pub(super) fn continuous(guide: &[(f32, Vec3)], time: f32, raw: Vec3) -> Vec3 {
    let next = guide.partition_point(|k| k.0 <= time);
    let Some(&(t, a)) = guide.get(next.saturating_sub(1)) else { return raw; };
    let reference = if next > 0 && let Some(&(end, b)) = guide.get(next) {
        a.lerp(b, (time-t) / (end-t))
    } else { a };
    plot::nearest(raw, reference)
}

#[derive(Default)]
pub(super) struct Cache {
    binding: Option<Binding>,
    task: Option<(Arc<AtomicBool>, Task<Option<Guide>>)>,
    pub(super) ready: Option<Guide>,
}

impl Cache {
    /// 换轨或失焦先作废旧索引，直至后台任务实际退出才归还唯一计算槽。
    pub(super) fn update(&mut self, wanted: Option<Binding>) -> bool {
        let same = self.binding.as_ref().zip(wanted.as_ref()).is_some_and(|(a,b)| a.matches(b));
        if !same { self.ready = None; }
        if let Some((cancel, task)) = &mut self.task {
            if !same { cancel.store(true, Ordering::Relaxed); }
            let Some(result) = check_ready(task) else { return wanted.is_none(); };
            if same && !cancel.load(Ordering::Relaxed) { self.ready = result; }
            self.task = None;
        }
        let Some(wanted) = wanted else { self.binding = None; return true; };
        if self.ready.is_some() { return true; }
        self.binding = Some(wanted.clone());
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        self.task = Some((cancel, AsyncComputeTaskPool::get().spawn(async move { wanted.prepare(&flag) })));
        false
    }
}
