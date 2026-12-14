//! 运动轨迹只随片段、曲线、实例和选骨变化。相机和播放头移动时复用世界坐标线带。

use super::{
    data::{AnimationDocument, Channel},
    preview::{PreviewRuntime, SkeletonView, sample_channel},
    resources::AnimationEditorState,
    types::PoseProperty,
};
use bevy::{
    camera::visibility::RenderLayers,
    prelude::*,
    tasks::{AsyncComputeTaskPool, Task, futures::check_ready},
};
use feathrise_editor_animation_model::skeleton::{SELECTED_LINE_WIDTH, spawn_skeleton_lines};
use feathrise_editor_core::constants::render_layers::SCENE_EDITOR_ANIMATION_SKELETON_LAYERS;
use std::{
    collections::HashMap,
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(Component)]
pub(super) struct MotionPath;

#[derive(Clone, Copy, PartialEq)]
struct Source {
    node: usize,
    clip: usize,
    fps: u32,
    root: Mat4,
    resolution: usize,
}

struct Job {
    source: Source,
    document: Weak<AnimationDocument>,
    cancel: Arc<AtomicBool>,
    task: Task<Option<GizmoAsset>>,
}

#[derive(Default)]
pub(super) struct Display {
    job: Option<Job>,
    shown: Option<(Source, Weak<AnimationDocument>, Entity)>,
}

impl Display {
    pub fn update(
        &mut self,
        commands: &mut Commands,
        assets: &mut Assets<GizmoAsset>,
        state: &AnimationEditorState,
        runtime: &PreviewRuntime,
        view: Option<SkeletonView>,
        root: Mat4,
    ) {
        let requested = view.and_then(|view| {
            let s = state.current()?;
            let node = view.selected?;
            if !s.show_motion_path
                || !state.editable()
                || !runtime.complete
                || runtime.published_skeleton_view?.selected != Some(node)
                || !runtime.published_pose.as_ref()?.matches_session(s)
            {
                return None;
            }
            // 一个画布像素一个时间样本，上限沿用骨架每批 256 个关节、每关节两圈五点的上传量。
            let resolution = (view.camera.size.x.ceil() as usize)
                .clamp(1, super::skeleton::JOINTS_PER_BATCH * 10);
            Some((
                Source {
                    node,
                    clip: s.clip,
                    fps: state.fps,
                    root,
                    resolution,
                },
                &s.document,
            ))
        });
        let matches = |source: Source, document: &Weak<AnimationDocument>| {
            requested.is_some_and(|(wanted, doc)| {
                wanted == source && std::ptr::eq(document.as_ptr(), Arc::as_ptr(doc))
            })
        };
        if let Some((source, doc, entity)) = &self.shown {
            if matches(*source, doc) && commands.get_entity(*entity).is_ok() {
                return;
            }
            commands.entity(*entity).try_despawn();
            self.shown = None;
        }
        if let Some(job) = &mut self.job {
            let valid = matches(job.source, &job.document);
            if !valid {
                job.cancel.store(true, Ordering::Relaxed);
            }
            let Some(result) = check_ready(&mut job.task) else {
                return;
            };
            let job = self.job.take().unwrap();
            if valid && let Some(lines) = result {
                // 两套骨架层轮换显示，静态轨迹随原相机一起切换，关节本身继续标记当前帧。
                let entity = spawn_skeleton_lines(
                    commands,
                    MotionPath,
                    assets.add(lines),
                    RenderLayers::from_layers(&SCENE_EDITOR_ANIMATION_SKELETON_LAYERS),
                    SELECTED_LINE_WIDTH,
                );
                self.shown = Some((job.source, job.document, entity));
                return;
            }
        }
        if let Some((source, document)) = requested {
            let document = document.clone();
            let cancel = Arc::new(AtomicBool::new(false));
            self.job = Some(Job {
                source,
                document: Arc::downgrade(&document),
                cancel: cancel.clone(),
                task: AsyncComputeTaskPool::get()
                    .spawn(async move { build(&document, source, &cancel) }),
            });
        }
    }
}

/// 只采样关节至根之间的 TRS。非整帧祖先键也参与折线，密集区按时间像素合并显示。
fn build(document: &AnimationDocument, source: Source, cancel: &AtomicBool) -> Option<GizmoAsset> {
    let clip = document.clips.get(source.clip)?;
    let duration = document.clip_duration(clip);
    let mut chain = Vec::new();
    let mut slots = HashMap::new();
    let mut node = Some(source.node);
    while let Some(i) = node {
        let current = document.nodes.get(i)?;
        if slots.insert(i, chain.len()).is_some() {
            return None;
        }
        chain.push((current.rest_transform(), Vec::<&Channel>::new()));
        node = current.parent;
    }
    let count = ((duration * source.fps as f32).ceil() as usize).clamp(1, source.resolution);
    let mut times: Vec<_> = (0..=count)
        .map(|frame| duration * (frame as f32 / count as f32))
        .collect();
    for channel in &clip.channels {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        if PoseProperty::from_path(&channel.path).is_none() {
            continue;
        }
        if let Some(&slot) = slots.get(&channel.node) {
            chain[slot].1.push(channel);
            times.extend(channel.keys.iter().map(|k| k.time));
        }
    }
    times.sort_unstable_by(f32::total_cmp);
    times.dedup();
    let mut points = Vec::new();
    let mut last_pixel = None;
    for time in times {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let t = if duration > 0. { time / duration } else { 0. };
        let pixel = (t * source.resolution as f32) as usize;
        if last_pixel == Some(pixel) && time < duration {
            continue;
        }
        last_pixel = Some(pixel);
        let mut world = source.root;
        for (rest, channels) in chain.iter().rev() {
            let mut local = *rest;
            for channel in channels {
                sample_channel(&mut local, channel, time);
            }
            world *= local.to_matrix();
        }
        let position = world.transform_point3(Vec3::ZERO);
        if !position.is_finite() {
            return None;
        }
        let color = Color::srgb(0.12 + 0.88 * t, 0.56 - 0.18 * t, 1. - 0.95 * t);
        points.push((position, color));
    }
    let mut lines = GizmoAsset::default();
    lines.linestrip_gradient(points);
    Some(lines)
}

#[cfg(test)]
#[test]
fn motion_path_follows_ancestors_subframe_keys_instance_and_curve_changes() {
    use crate::{
        kinematics_tests::legs,
        preview::{sampled_local, world_matrices},
    };
    let mut document = legs();
    let root = Mat4::from_rotation_translation(Quat::from_rotation_y(0.7), Vec3::new(4., 5., 6.));
    let source = Source {
        clip: 0,
        node: 3,
        fps: 30,
        root,
        resolution: 1024,
    };
    let cancel = AtomicBool::new(false);
    let points = |doc: &AnimationDocument| {
        let asset = build(doc, source, &cancel).unwrap();
        let buffer = asset.buffer().buffer();
        buffer
            .strip_positions
            .iter()
            .copied()
            .filter(|v| v.is_finite())
            .collect::<Vec<_>>()
    };
    let before = points(&document);
    for time in [0., 0.37, 1.] {
        let local = sampled_local(&document.nodes, &document.clips[0].channels, time);
        let world = root * world_matrices(&document.nodes, &local)[source.node];
        assert!(
            before
                .iter()
                .any(|p| p.abs_diff_eq(world.transform_point3(Vec3::ZERO), 1e-5))
        );
    }
    let hips = document.clips[0]
        .channels
        .iter_mut()
        .find(|c| c.node == 0 && c.path == "translation")
        .unwrap();
    hips.insert_key(1., vec![2., 2., 0.]).unwrap();
    assert_ne!(points(&document).last(), before.last());
    cancel.store(true, Ordering::Relaxed);
    assert!(build(&document, source, &cancel).is_none());
}
