//! 取样不运行 Yarn 或任务。镜头借用中央离屏相机，物件按当前场景的稳定摆放索引查找；离开试播归还姿态。
use super::{view::Subtitle, *};
use crate::{
    authoring::EditorAuthoringSession, resources::SceneEditorViewportState,
    ui::{
        gltf_browser::EditorGltfBrowserState, placement_instances::PlacementInstanceIndex,
        scene_motion::preview::Roots,
    },
};
use feathrise_cinematic::{CameraPose, Pose};
use feathrise_scene::SceneMotionMaterialOverrides;
mod objects;
/// 宿主只得到已校验文档的不可变原字节与当前时刻，嵌入工程按协议呈现真实游戏演员。
#[derive(Resource, Default)]
pub struct CinematicPreview {
    pub active: Option<CinematicPreviewFrame>,
    pub(crate) scene_overridden: bool,
}
pub struct CinematicPreviewFrame {
    pub bytes: Arc<Vec<u8>>,
    pub id: String,
    pub time: f32,
    pub playing: bool,
}
pub(super) fn install(app: &mut App) {
    app.init_resource::<CinematicPreview>()
        .init_resource::<Preview>()
        .add_systems(
            Update,
            apply
                .after(super::sync)
                .after(crate::viewport::sync_editor_viewport_camera)
                .in_set(crate::SceneEditorSystemSet::Presentation),
        );
}
struct TargetPose {
    target: String,
    instance: Option<String>,
    pose: Pose,
}
struct SceneAnimationAt {
    track: usize,
    elapsed: f64,
    activated_at: f32,
}
struct Picture {
    time: f32,
    camera: Option<CameraPose>,
    objects: Vec<TargetPose>,
    animations: Vec<SceneAnimationAt>,
    subtitle: String,
}
#[derive(Resource, Default)]
pub(crate) struct Preview {
    work: Option<(Arc<Timeline>, Task<Picture>)>,
    frame: Option<(Arc<Timeline>, Arc<Picture>)>,
    camera: Option<(Entity, Transform, Projection)>,
    objects: objects::ObjectPreview,
}
fn as_transform(p: Pose) -> Transform {
    Transform {
        translation: p.translation.into(),
        rotation: Quat::from_array(p.rotation).normalize(),
        scale: p.scale.into(),
    }
}
/// 试播与分镜沿用同一机位定义，包含单位化旋转和以度存储的垂直视角。
pub(super) fn apply_camera(cam: CameraPose, transform: &mut Transform, projection: &mut Projection) {
    *transform = as_transform(cam.pose);
    let mut perspective = match &*projection {
        Projection::Perspective(p) => p.clone(),
        _ => default(),
    };
    perspective.fov = cam.fov_y_degrees.to_radians();
    *projection = Projection::Perspective(perspective);
}
fn prepare(t: &Timeline, time: f32) -> Picture {
    let sample = t.film.sample(time);
    let objects = sample
        .objects
        .into_iter()
        .filter_map(|s| {
            Some(TargetPose {
                target: s.target.to_owned(),
                instance: s.instance.map(str::to_string),
                pose: s.pose?,
            })
        })
        .collect();
    let mut animations: Vec<_> = t.scene_animation.iter().enumerate().filter_map(|(track, animation)| {
        let sample = animation.sample(time)?;
        Some(SceneAnimationAt { track, elapsed: f64::from(sample.seconds), activated_at: sample.activated_at })
    }).collect();
    // 同一物件有多个片段时，最近启动或继续的片段优先。同刻以声明顺序决胜。
    animations.sort_unstable_by(|a, b| {
        b.activated_at.total_cmp(&a.activated_at).then_with(|| b.track.cmp(&a.track))
    });
    let subtitle = sample
        .dialogue
        .iter()
        .filter_map(|d| {
            d.text
                .clone()
                .or_else(|| d.yarn.as_ref().map(|n| format!("Yarn · {n}")))
        })
        .collect::<Vec<_>>()
        .join("\n");
    Picture {
        time,
        camera: sample.camera,
        objects,
        animations,
        subtitle,
    }
}
pub(crate) fn apply(
    s: Res<Studio>,
    docs: Res<DocumentState>,
    mut public: ResMut<CinematicPreview>,
    mut state: ResMut<Preview>,
    editor: Res<crate::resources::SceneEditorState>,
    session: Option<Res<EditorAuthoringSession>>,
    browser: Option<Res<EditorGltfBrowserState>>,
    idx: Option<Res<PlacementInstanceIndex>>,
    vp: Option<Res<SceneEditorViewportState>>,
    mut cameras: Query<
        (&mut Transform, &mut Projection),
        With<crate::components::SceneEditorCamera>,
    >,
    mut roots: Roots,
    mut materials: SceneMotionMaterialOverrides,
    mut subtitle: Query<(&mut Text, &mut Visibility), With<Subtitle>>,
) {
    let timeline = if editor.open && !editor.close_requested && !editor.scene_transition_in_progress
        && editor.pending_scene_transition.is_none() && (s.sampling || s.previewing)
        && active(&docs).as_ref() == s.key.as_ref()
    {
        s.timeline.as_ref()
    } else {
        None
    };
    if let Some((t, job)) = state.work.as_mut()
        && let Some(p) = check_ready(job)
    {
        // 从头播放时，构图期间排队的后段采样不能覆盖开头。
        let current = timeline.is_some_and(|a| Arc::ptr_eq(a, t))
            && (p.time == s.cursor || s.playing && p.time < s.cursor);
        let (t, _) = state.work.take().unwrap();
        if current {
            state.frame = Some((t, Arc::new(p)));
        }
    }
    // 工程 3D 仅接收显式试播；自由构图在作者视口取样，保持原观察相机。
    if let Some(t) = timeline.filter(|_| s.previewing) {
        if public.active.as_ref().is_none_or(|p| {
            !Arc::ptr_eq(&p.bytes, &t.bytes) || p.time != s.cursor || p.playing != s.playing
        }) {
            public.active = Some(CinematicPreviewFrame {
                bytes: t.bytes.clone(),
                id: t.film.id.clone(),
                time: s.cursor,
                playing: s.playing,
            });
        }
    } else {
        public.active.take();
    }
    if let Some(t) = timeline {
        let ready = state
            .frame
            .as_ref()
            .is_some_and(|(a, p)| Arc::ptr_eq(a, t) && p.time == s.cursor);
        if !ready && state.work.is_none() {
            let t = t.clone();
            let time = s.cursor;
            let input = t.clone();
            state.work = Some((
                t,
                AsyncComputeTaskPool::get().spawn(async move { prepare(&input, time) }),
            ));
        }
    } else {
        state.frame.take();
    }
    // 已切出文档、向首键之前定位或原目标被替换时，只归还本预览写入的分量。
    let current = state
        .frame
        .take()
        .filter(|(t, p)| timeline.is_some_and(|a| Arc::ptr_eq(a, t))
            && (!s.playing || p.time <= s.cursor));
    let cam = current.as_ref().filter(|_| s.previewing).and_then(|(_, p)| p.camera);
    if let Some((cam_id, source, projection)) = state.camera.take() {
        if let Ok((mut transform, mut p)) = cameras.get_mut(cam_id) {
            *transform = source;
            *p = projection;
        }
    }
    if let (Some(cam), Some(v)) = (cam, vp)
        && let Ok((mut transform, mut projection)) = cameras.get_mut(v.camera)
    {
        state.camera = Some((v.camera, *transform, projection.clone()));
        apply_camera(cam, &mut transform, &mut projection);
    }
    let scene = session.as_deref().zip(idx.as_deref()).map(|(session, index)| objects::Scene {
        session, index, browser: browser.as_deref(),
    });
    state
        .objects
        .apply(current.as_ref(), scene, &mut roots, &mut materials);
    public.scene_overridden = state.objects.has_overrides();
    let value = current.as_ref().map_or("", |(_, p)| p.subtitle.as_str());
    for (mut text, mut visibility) in &mut subtitle {
        if text.as_str() != value {
            **text = value.into();
        }
        // 原场景一直持有字幕层，空字幕时隐藏背景，避免平时编辑出现残留色块。
        let visible = if value.is_empty() { Visibility::Hidden } else { Visibility::Inherited };
        visibility.set_if_neq(visible);
    }
    state.frame = current;
}
