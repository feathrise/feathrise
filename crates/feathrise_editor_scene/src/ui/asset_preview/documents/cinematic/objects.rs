//! 编辑器本地场景只按已登记的摆放 ID 更新。应用和恢复均摊到帧；快速拖帧只保留一个正处理的样本。
use super::{CinematicPreview, EditorAuthoringSession, EditorGltfBrowserState};
use bevy::prelude::*;
use crate::ui::{
    placement_instances::PlacementInstanceIndex,
    scene_motion::{placement_record, preview::{self, PreviewPose, Roots}},
};
use feathrise_editor_documents_model::session::cinematic::SceneSample;
use feathrise_scene::SceneMotionMaterialOverrides;
use std::sync::Arc;
use feathrise_scene_content::SceneId;
use std::{collections::HashSet, time::{Duration, Instant}};

#[derive(Clone, Copy)]
struct Scene<'a> {
    session: &'a EditorAuthoringSession,
    index: &'a PlacementInstanceIndex,
    browser: Option<&'a EditorGltfBrowserState>,
}

struct Pass {
    picture: Arc<SceneSample>,
    animation: usize,
    track: usize,
    object: usize,
    animated: HashSet<Entity>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Source {
    film: usize,
    roots: u64,
    placements: u64,
    motion: Option<usize>,
}

const BUDGET: Duration = Duration::from_micros(500);

#[derive(Default)]
pub(super) struct ObjectPreview {
    key: Option<(Source, u32)>,
    scene: Option<SceneId>,
    pass: Option<Pass>,
    previous: Vec<PreviewPose>,
    applied: Vec<PreviewPose>,
}

pub(super) fn apply(
    session: Option<Res<EditorAuthoringSession>>,
    browser: Option<Res<EditorGltfBrowserState>>,
    index: Option<Res<PlacementInstanceIndex>>,
    mut public: ResMut<CinematicPreview>,
    mut state: Local<ObjectPreview>,
    mut roots: Roots,
    mut materials: SceneMotionMaterialOverrides,
) {
    let scene = session.as_deref().zip(index.as_deref()).map(|(session, index)| Scene {
        session, index, browser: browser.as_deref(),
    });
    state.apply(public.sample.as_ref(), scene, &mut roots, &mut materials);
    public.scene_overridden = !state.previous.is_empty() || !state.applied.is_empty();
}

impl ObjectPreview {
    fn apply(
        &mut self,
        frame: Option<&Arc<SceneSample>>,
        scene: Option<Scene<'_>>,
        roots: &mut Roots,
        materials: &mut SceneMotionMaterialOverrides,
    ) {
        let draft = scene.and_then(|scene| scene.session.draft.as_ref());
        let scene_id = draft.map(|draft| &draft.scene_id);
        let desired = frame.zip(scene).zip(draft);
        let identity = desired.map(|((pic, scene), draft)| {
            let source = Source {
                film: Arc::as_ptr(&pic.film) as usize,
                roots: scene.index.membership_revision(),
                placements: scene.session.placement_structure_revision,
                motion: draft.motion.main_file().map(|file| Arc::as_ptr(file) as usize),
            };
            (source, pic.time.to_bits())
        });
        let interrupted =
            identity.map(|k| k.0) != self.key.map(|k| k.0) || scene_id != self.scene.as_ref();
        if interrupted {
            self.pass = None;
        }
        let started = Instant::now();
        // 仅恢复本预览最后写入的姿态，避免覆盖在外部流程中已换身份或已移动的对象。
        while let Some(o) = self
            .previous
            .pop()
            .or_else(|| interrupted.then(|| self.applied.pop()).flatten())
        {
            o.restore(roots, materials);
            if started.elapsed() >= BUDGET {
                return;
            }
        }
        if self.pass.is_none() && (self.key != identity || interrupted) {
            self.key = identity;
            self.scene = scene_id.cloned();
            std::mem::swap(&mut self.previous, &mut self.applied);
            self.pass = desired.map(|((picture, _), _)| Pass {
                picture: picture.clone(), animation: 0, track: 0, object: 0, animated: HashSet::new(),
            });
            if !self.previous.is_empty() {
                return;
            }
        }
        let (Some(pass), Some(((frame, scene), draft))) = (&mut self.pass, desired) else {
            return;
        };
        let id = &draft.scene_id;
        if let Some(browser) = scene.browser {
            while let Some(at) = pass.picture.animations.get(pass.animation) {
                let track = &frame.film.scene_animations[at.track];
                if track.instance.is_none()
                    && let Some((timing, tracks)) = draft.motion.cinematic_clip(&track.clip_id)
                {
                    let seconds = timing.playback.time(at.elapsed, timing.duration_seconds);
                    while let Some(track) = tracks.get(pass.track) {
                        pass.track += 1;
                        if let Some(record) = placement_record(browser, scene.session, &track.placement_id)
                            && let Some(root) = preview::root_for(record, id, scene.session, scene.index, roots)
                            && !pass.animated.contains(&root)
                        {
                            let pose = preview::sample(Some(track), seconds, record);
                            if let Some(applied) = preview::publish_animation(record, pose, root, None, roots, materials) {
                                pass.animated.insert(root);
                                self.applied.push(applied);
                            }
                        }
                        if started.elapsed() >= BUDGET { return; }
                    }
                }
                pass.animation += 1;
                pass.track = 0;
                if started.elapsed() >= BUDGET { return; }
            }
        }
        // 显式物件轨的姿势盖在场景动画之上。归还时逆序撤去两层，材质仍由片段驱动。
        while let Some(o) = pass.picture.objects.get(pass.object) {
            pass.object += 1;
            if o.instance
                .as_deref()
                .is_none_or(|instance| instance == id.as_str())
            {
                for &entity in scene.index.roots_for(id, &o.target) {
                    if roots.placements.is_active(entity, id, &o.target)
                        && let Ok((transform, parent, _)) = roots.poses.get_mut(entity)
                    {
                        self.applied.push(PreviewPose::absolute(entity, transform, parent, o.transform));
                    }
                }
            }
            if started.elapsed() >= BUDGET {
                return;
            }
        }
        self.pass = None;
    }
}
