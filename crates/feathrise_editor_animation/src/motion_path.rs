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
use feathrise_editor_animation_model::{rig, skeleton::{SELECTED_LINE_WIDTH, spawn_skeleton_lines}};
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
                || !s.document.bone_visible(node)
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

/// 无约束时只采样父链。受控关节还要计入目标和极向的帧间键，其他物体的键不能影响弹簧积分。
fn build(document: &AnimationDocument, source: Source, cancel: &AtomicBool) -> Option<GizmoAsset> {
    let clip = document.clips.get(source.clip)?;
    let duration = document.clip_duration(clip);
    let constraints = &document.rig().constraints;
    let inputs = if !document.rig_is_baked(source.clip) && constraints.iter().any(|c| c.enabled && c.weight > 0.) {
        Some(rig::dependencies_with_colliders(
            &document.nodes, constraints, &document.rig().colliders, Some(source.node),
        ).ok()?)
    } else { None };
    let mut chain = Vec::new();
    let mut slots = HashMap::new();
    let mut node = Some(source.node);
    while let Some(i) = node {
        let current = document.nodes.get(i)?;
        if slots.insert(i, chain.len()).is_some() {
            return None;
        }
        chain.push((i, current.rest_transform(), Vec::<&Channel>::new()));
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
        if let Some(inputs) = &inputs {
            if !inputs.contains(&channel.node) { continue; }
        } else if let Some(&slot) = slots.get(&channel.node) {
            chain[slot].2.push(channel);
        } else { continue; }
        times.extend(channel.keys.iter().map(|k| k.time));
    }
    times.sort_unstable_by(f32::total_cmp);
    times.dedup();
    let mut points = Vec::new();
    let mut last_pixel = None;
    let mut dynamics = Default::default();
    let mut previous = 0.;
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
        let solved = if inputs.is_some() {
            let mut local = super::preview::sampled_local(&document.nodes, &clip.channels, time);
            rig::solve(document, constraints, &mut local, &mut dynamics, time - previous).ok()?;
            previous = time;
            Some(local)
        } else { None };
        let mut world = source.root;
        for (node, rest, channels) in chain.iter().rev() {
            let local = if let Some(pose) = &solved { pose[*node] } else {
                let mut local = *rest;
                for channel in channels { sample_channel(&mut local, channel, time); }
                local
            };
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
fn bone_collection_retires_hidden_motion_path_while_solo_member_keeps_it() {
    use super::{data::{BoneCollectionEdit::SetSolo, tests::with_bone_group},
        kinematics_tests::legs, preview::for_input_tests, resources::Session};
    use feathrise_editor_animation_model::gizmo::GizmoCamera;
    let doc = with_bone_group(&legs(), &[3], SetSolo { index: 0, solo: true });
    let path = doc.source_path().to_owned();
    let mut editor = AnimationEditorState { active: Some(path.clone()), visible: true, ..default() };
    editor.sessions.insert(path, Session::new(doc));
    assert!(editor.select_current_clip() && editor.enter_animation_edit());
    editor.current_mut().unwrap().show_motion_path = true;
    let doc = editor.document_snapshot().unwrap();
    let mut runtime = for_input_tests(doc.clone());
    runtime.complete = true;
    let camera = GizmoCamera::from_projection(&Projection::default(), &GlobalTransform::IDENTITY,
        Vec2::splat(400.), 1.).unwrap();
    let root = Mat4::IDENTITY;
    let mut world = World::new();
    for node in [3, 6] {
        editor.current_mut().unwrap().selected_node = Some(node);
        let view = SkeletonView { camera, selected: Some(node), onion: None };
        runtime.published_skeleton_view = Some(view);
        let source = Source { node, clip: 0, fps: editor.fps, root, resolution: 400 };
        let entity = world.spawn(MotionPath).id();
        let mut display = Display { shown: Some((source, Arc::downgrade(&doc), entity)), ..default() };
        display.update(&mut world.commands(), &mut Assets::default(), &editor, &runtime, Some(view), root);
        world.flush();
        assert_eq!(world.get::<MotionPath>(entity).is_some(), node == 3);
        assert!(display.job.is_none());
    }
}

#[cfg(test)]
#[test]
fn constrained_path_includes_target_keys_and_matches_the_baked_pose_under_the_same_root() {
    use super::{data::{RigEdit, RigConstraint, RigKind}, kinematics_tests::legs, preview::for_input_tests_at};
    let cancel = AtomicBool::new(false);
    let mut doc = legs().edit_structure(|draft| draft.edit_rig(RigEdit::Add(RigConstraint {
        node:3, target:6, weight:0.5, enabled:true,
        kind:RigKind::Copy { translation:true, rotation:false, scale:false },
    })).map(drop)).unwrap();
    // 目标在右腿，左脚的父链上没有这一帧的键。只检查受控骨祖先会漏掉折点。
    let time = 0.413;
    let track = doc.clips[0].channels.iter_mut().find(|c| c.node == 6 && c.path == "translation").unwrap();
    track.insert_key(time, vec![1., -0.5, 0.3]).unwrap();
    let copy = doc.bake_rig(0, 30., &cancel).unwrap();
    super::resources::Edit::ClipSlot { position:1, snapshot:copy, insert_forward:true }
        .apply(&mut doc, true).unwrap();
    let doc = Arc::new(doc);
    let sample = |clip| for_input_tests_at(doc.clone(), clip, time, None).published_pose.unwrap();
    let (original, baked) = (sample(0), sample(1));
    let left = original.world[3];
    assert!(original.rig.error.is_none() && left.abs_diff_eq(baked.world[3], 1e-5));
    let root = Mat4::from_translation(Vec3::new(1., 4., 3.));
    let source = Source { node:3, clip:0, fps:30, root, resolution:1024 };
    let path = build(&doc, source, &cancel).unwrap();
    let expected = (root * left).transform_point3(Vec3::ZERO);
    assert!(path.buffer().buffer().strip_positions.iter().any(|p| p.abs_diff_eq(expected, 1e-5)));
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
