//! 从空 GLB 的真实树根进入基础人形表单，验证文件历史、正式保存、自动绑骨和重开。
use super::super::project_browser_validation::embedded_frame;
use super::super::{
    AnimationEditorState,
    humanoid::{Action, Field},
};
use super::*;
use crate::{
    standalone::validation_fixture::key_state,
    ui::{
        file_manager_validation::right_click,
        scene_context_menu::{SceneMenuAction, visible_action_for_validation},
    },
};
use bevy::input::keyboard::Key;
use feathrise_editor_animation::workflow_validation::{AnimationCommand, original_button};
use feathrise_editor_animation::{AnimationAction, AnimationButton};
use feathrise_editor_animation_model::{data::AnimationDocument, motion::MotionKind};
use feathrise_editor_animation_model::{
    data::{ContentItem, ContentKind},
    request::{GlbTreeRow, OpenTreeClip},
};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Step {
    Root,
    New,
    Choose,
    Focus(usize),
    Type(usize, Entity),
    Switch,
    RunTab,
    Edit,
    Timeline,
    Panel,
    Create,
    Draft,
    Undo,
    Empty,
    Redo,
    Save,
    Saved,
    Clip(usize),
    Open(usize),
    Play(usize),
    Moving(usize),
    Picture(usize),
    WalkStart,
    Close,
    Rest,
}

const IDLE_SECONDS: f32 = 2.8;
const CADENCE: f32 = 108.;
const DIMENSIONS: [f32; 6] = [1.82, 0.43, 0.81, 7.65, 0.72, 0.84];

pub(super) fn advance(
    world: &mut World,
    run: &mut Run,
    window: Entity,
    step: Step,
) -> Result<Option<Phase>, String> {
    use Step::*;
    // 同一工程先造人形，绑骨副本打开后再从其树根新建动作。
    let motions = run.motions && run.tabs.is_some();
    let file = if motions { OUTPUT } else { SOURCE };
    let path = world.resource::<DocumentState>().asset_root().join(file);
    let animation = world.resource::<AnimationEditorState>();
    let Some(session) = animation.sessions.get(&path) else {
        return Ok(None);
    };
    let ready = !animation.busy() && animation.author_path() == Some(path.as_path());
    let created = ready
        && session.cursor == 1
        && session.dirty()
        && if motions {
            session.document.clips.len() == 3
        } else {
            session.document.has_structure_draft()
        };
    let empty =
        ready && session.cursor == 0 && !session.dirty() && session.document.clips.is_empty();
    let selected = session.timeline_open && session.clip == 0 && animation.can_edit_selected();
    let editing = animation.editing_animation();
    let saved = ready
        && !session.dirty()
        && animation
            .project_save_receipt
            .as_ref()
            .is_some_and(|(source, result)| source == &path && result.is_ok());
    let shortcut = |world: &mut World, redo: bool, state: ButtonState| {
        let (code, text) = if redo {
            (KeyCode::KeyY, "y")
        } else {
            (KeyCode::KeyZ, "z")
        };
        if state == ButtonState::Pressed {
            key_state(world, window, KeyCode::ControlLeft, Key::Control, state);
        }
        key_state(world, window, code, Key::Character(text.into()), state);
        if state == ButtonState::Released {
            key_state(world, window, KeyCode::ControlLeft, Key::Control, state);
        }
    };
    let source_changed = session.source_changed;
    let current = session.clip;
    let playing = animation.playing;
    let timeline = animation.timeline_shown();
    capture_waiting(world, run, "humanoid-wait.png");
    let next = match step {
        Root if ready && !source_changed => {
            let Some(row) = gltf_tree::validation_root(world) else {
                return Ok(None);
            };
            let position = world
                .get::<UiGlobalTransform>(row)
                .ok_or("空 GLB 缺少树根坐标")?
                .translation
                .as_dvec2();
            if !right_click(world, &mut run.pointer, window, position) {
                return Ok(None);
            }
            New
        }
        New => {
            let Some(button) = visible_action_for_validation(world, SceneMenuAction::NewGlbContent)
            else {
                return Ok(None);
            };
            let point = world
                .get::<UiGlobalTransform>(button)
                .ok_or("新建菜单没有坐标")?
                .translation
                .as_dvec2();
            move_cursor(world, window, point);
            Choose
        }
        Choose => {
            let action = if motions {
                SceneMenuAction::NewMotions
            } else {
                SceneMenuAction::NewHumanoid
            };
            let button = visible_action_for_validation(world, action);
            if !click_entity(world, run, window, button) {
                return Ok(None);
            }
            Focus(if motions { 2 } else { 0 })
        }
        Focus(i) => {
            let Some(field) = world
                .query::<(Entity, &Field)>()
                .iter(world)
                .find_map(|(id, f)| (f.0 == i).then_some(id))
            else {
                return Ok(None);
            };
            let point = world
                .get::<UiGlobalTransform>(field)
                .ok_or("人形参数框没有窗口坐标")?
                .translation
                .as_dvec2();
            if !crate::ui::file_manager_validation::pointer_click(
                world,
                &mut run.pointer,
                window,
                point,
                MouseButton::Left,
            ) {
                return Ok(None);
            }
            Type(i, field)
        }
        Type(i, field)
            if crate::standalone::validation_fixture::type_numeric(
                world,
                Some(field),
                &if motions {
                    if i == 2 { IDLE_SECONDS } else { CADENCE }
                } else {
                    DIMENSIONS[i]
                }
                .to_string(),
            )? =>
        {
            if motions && i == 1 {
                RunTab
            } else if motions || i + 1 == DIMENSIONS.len() {
                Switch
            } else {
                Focus(i + 1)
            }
        }
        Switch
            if motions
                && click_matching(world, run, window, |a: &Action| {
                    *a == Action::Select(MotionKind::Walk)
                }) =>
        {
            Focus(1)
        }
        Switch
            if !motions && click_matching(world, run, window, |a: &Action| *a == Action::Pose) =>
        {
            Panel
        }
        RunTab
            if click_matching(world, run, window, |a: &Action| {
                *a == Action::Select(MotionKind::Run)
            }) =>
        {
            Panel
        }
        Panel
            if capture(
                world,
                run,
                if motions {
                    "motion-form.png"
                } else {
                    "humanoid-form.png"
                },
                None,
            )? =>
        {
            Create
        }
        Create
            if click_matching(world, run, window, |a: &Action| {
                *a == if motions { Action::All } else { Action::Create }
            }) =>
        {
            if motions {
                Edit
            } else {
                Draft
            }
        }
        Edit if created
            && selected
            && !editing
            && click_matching(world, run, window, |b: &AnimationButton| {
                b.action == AnimationAction::ToggleEditing
            }) =>
        {
            Timeline
        }
        Timeline
            if editing
                && embedded_frame(world, &run.assets, OUTPUT).is_some()
                && capture(world, run, "motion-timeline.png", None)? =>
        {
            Draft
        }
        Draft if created && gltf_tree::validation_tree_settled(world, &path) => {
            shortcut(world, false, ButtonState::Pressed);
            Undo
        }
        Undo => {
            shortcut(world, false, ButtonState::Released);
            Empty
        }
        Empty if empty => {
            shortcut(world, true, ButtonState::Pressed);
            Redo
        }
        Redo => {
            shortcut(world, true, ButtonState::Released);
            Save
        }
        Save if created
            && gltf_tree::validation_tree_settled(world, &path)
            && click_matching(world, run, window, |b: &SceneEditorActionButton| {
                b.0 == EditorAction::Save
            }) =>
        {
            Saved
        }
        // 存盘回执先于文件通知与画面切换。退出前还要核对当前保存版本已在原视口完整显示。
        Saved
            if saved
                && !source_changed
                && (!motions
                    || embedded_frame(world, &run.assets, OUTPUT).is_some()
                        && capture(world, run, "motion-saved.png", None)?) =>
        {
            return Ok(Some(if motions && run.collections {
                // 保存已回读的同一版本用作集合专项基线，不能拿生成前的空骨架比对。
                let animation = world.resource::<AnimationEditorState>();
                let saved = animation.sessions.get(&path).ok_or("缺少动作保存后的角色会话")?;
                run.collection_input = Some(saved.document.disk_bytes().clone());
                Phase::Generate(Close)
            } else if motions {
                Phase::FinishCharacter
            } else {
                Phase::GltfSkyView
            }));
        }
        // 独立进程通过树行和原播放控件逐段验证真实蒙皮，磁盘中有曲线并不能证明画面已切换。
        Clip(i)
            if ready
                && !source_changed
                && click_matching(world, run, window, |row: &GlbTreeRow| {
                    row.path == path
                        && row.item
                            == (ContentItem {
                                kind: ContentKind::Animation,
                                id: i,
                            })
                }) =>
        {
            Open(i)
        }
        Open(i) if click_matching(world, run, window, |_: &OpenTreeClip| true) => Play(i),
        Play(i) if ready && current == i => {
            let button = original_button(world, AnimationCommand::TogglePlayback);
            if !playing && !click_entity(world, run, window, button) {
                return Ok(None);
            }
            Moving(i)
        }
        Moving(i) if current == i && playing => {
            let Some(frame) = frame(world, &run.assets) else {
                return Ok(None);
            };
            let Some((sample, changed)) = moving_pose(&mut run.sample, frame) else {
                return Ok(None);
            };
            let proof = run.motion.get_or_insert_with(|| json!({}));
            proof[&sample.clip_name] = json!({"time":sample.time,"changed_joints":changed});
            Picture(i)
        }
        Picture(i)
            if current == i
                && capture(
                    world,
                    run,
                    ["motion-idle.png", "motion-walk.png", "motion-run.png"][i],
                    None,
                )? =>
        {
            if i + 1 == MotionKind::ALL.len() {
                return Ok(Some(Phase::FinishCharacter));
            }
            if i == 1 { WalkStart } else { Clip(i + 1) }
        }
        WalkStart => {
            let button = original_button(world, AnimationCommand::FirstFrame);
            if !click_entity(world, run, window, button) { return Ok(None); }
            Close
        }
        Close if !run.reopen || (!playing && frame(world, &run.assets).is_some_and(|f| f.clip_index == 1 && f.time == 0.)
            && capture(world, run, "motion-walk-zero.png", None)?) =>
        {
            let button = original_button(world, AnimationCommand::CloseTimeline);
            if !click_entity(world, run, window, button) { return Ok(None); }
            Rest
        }
        Rest if ready && !timeline && !run.reopen => return Ok(Some(Phase::GltfSkyView)),
        Rest if ready && !timeline && native_rest_visible(world) == Some(true)
            && capture(world, run, "motion-rest.png", None)? => Clip(2),
        _ => return Ok(None),
    };
    Ok(Some(Phase::Generate(next)))
}

/// 关闭 Walk 后逐个核对实际可见的原生关节，不能只验证时间轴收起或播放已暂停。
fn native_rest_visible(world: &World) -> Option<bool> {
    use feathrise_editor_animation_model::{preview::PreviewRuntime, resources::BindingState};
    let runtime = world.resource::<PreviewRuntime>();
    if world.resource::<BindingState>().active || runtime.in_place_hidden_scene.is_some()
        || runtime.published_pose.is_some() { return Some(false); }
    let doc = &world.resource::<AnimationEditorState>().current()?.document;
    let model = world.resource::<AssetPreviewState>().model.as_ref()?;
    for track in &doc.clips.get(1)?.channels {
        let entity = model.scene_nodes.get(&track.node)?.entity;
        let actual = world.get::<Transform>(entity)?;
        let rest = doc.nodes.get(track.node)?.rest_transform();
        if !world.get::<InheritedVisibility>(entity)?.get()
            || actual.rotation.dot(rest.rotation).abs() < 0.99999
            || !actual.translation.abs_diff_eq(rest.translation, 1e-5)
        { return Some(false); }
    }
    Some(true)
}

fn frame(world: &World, assets: &Path) -> Option<RigAnimationProbe> {
    let (binding, front, pose, root) = embedded_frame(world, assets, OUTPUT)?;
    let session = world.resource::<AnimationEditorState>().current()?;
    let clip = session.document.clips.get(pose.clip)?;
    let joints = clip
        .channels
        .iter()
        .filter(|track| track.path == "rotation")
        .map(|track| {
            let entity = binding.node(front, track.node)?;
            let rotation = world.get::<Transform>(entity)?.rotation;
            if !world.get::<InheritedVisibility>(entity)?.get()
                || rotation.dot(pose.local.get(track.node)?.rotation).abs() < 0.99999
            {
                return None;
            }
            Some((track.node_name.clone(), rotation))
        })
        .collect::<Option<_>>()?;
    Some(RigAnimationProbe {
        model_path: OUTPUT.into(),
        source: assets.join(OUTPUT),
        clip_index: pose.clip,
        clip_name: clip.name.clone(),
        time: pose.time,
        root,
        joints,
    })
}

pub(super) fn verify(
    assets: &Path,
    expected: Option<Arc<AnimationDocument>>,
) -> Result<Value, String> {
    let mut proof =
        json!({"passed":true, "character":OUTPUT, "binding_backend":"native", "model_sha256":hash(assets,OUTPUT)?});
    for (path, skinned) in [(SOURCE, false), (OUTPUT, true)] {
        let glb = bevy::gltf::gltf::Gltf::open(assets.join(path)).map_err(|e| e.to_string())?;
        let node = glb
            .nodes()
            .find(|n| n.mesh().is_some() && n.skin().is_some() == skinned)
            .ok_or("基础人形缺少实际网格节点")?;
        let mesh = node.mesh().unwrap();
        // 按面分材质后，鞋、腰环和指尖可来自不同图元。先逐图元核对面角属性，再量整个人形。
        let mut vertices = Vec::new();
        for part in mesh.primitives() {
            let read = part.reader(|_| glb.blob.as_deref());
            let points = read.read_positions().ok_or("人形缺少顶点")?;
            let count = points.len();
            if read.read_normals().is_none_or(|n| n.len() != count)
                || read.read_tex_coords(0).is_none_or(|uv| uv.into_f32().len() != count)
                || skinned && (read.read_weights(0).is_none_or(|w| w.into_f32().len() != count)
                    || read.read_joints(0).is_none_or(|j| j.into_u16().len() != count))
            {
                return Err(format!("人形图元 {} 的法线、UV 或蒙皮不完整", part.index()));
            }
            vertices.extend(points);
        }
        let tip = vertices
            .iter()
            .max_by(|a, b| a[0].total_cmp(&b[0]))
            .ok_or("人形顶点为空")?;
        // 从落盘坐标独立核对六项输入。腰环取髋顶至腋下 41% 高处的精确点列。
        let [height, shoulders, waist, heads, arm, leg] = DIMENSIONS;
        let shoulder = height * (0.945 - 1. / heads);
        let expected_x = shoulders * 0.5 + arm * 38_f32.to_radians().cos();
        let expected_y = shoulder - arm * 38_f32.to_radians().sin();
        let top = vertices.iter().map(|p| p[1]).fold(0., f32::max);
        let inseam = vertices
            .iter()
            // Blender 对坐标轴做过浮点变换，正中缝可能有亚微米级偏移。
            .filter(|p| p[0].abs() < 1e-5)
            .map(|p| p[1])
            .fold(top, f32::min);
        let pelvis = leg + 0.034 * height;
        let waist_y = pelvis + 0.41 * (shoulder - 0.054 * height - pelvis);
        let mut ring: Vec<_> = vertices
            .iter()
            .filter(|p| p[0] >= -1e-5 && (p[1] - waist_y).abs() < 1e-5)
            .map(|p| Vec3::from_array(*p))
            .collect();
        ring.sort_by(|a, b| a.z.total_cmp(&b.z));
        let girth = 2. * ring.windows(2).map(|w| w[0].distance(w[1])).sum::<f32>();
        if !skinned && node.name() != Some("基础人形")
            || (tip[1] - expected_y).abs() > 1e-4
            || (tip[0] - expected_x).abs() > 1e-4
            || (top - height).abs() > 1e-4
            || (inseam - leg).abs() > 1e-4
            || (girth - waist).abs() > 1e-4
        {
            return Err(format!(
                "尺寸、姿势或网格属性错误，身高 {top}、腿长 {inseam}、腰围 {girth}、指尖 {tip:?}"
            ));
        }
        let joints = node.skin().map_or(0, |skin| skin.joints().len());
        if let Some(skin) = node.skin() {
            use feathrise_scene_content::{humanoid as joints_api, sockets};
            let mut names = std::collections::HashMap::new();
            for joint in skin.joints() {
                let name = joint.name().ok_or("内置人形缺少关节名")?;
                joints_api::validate(name)?;
                names.insert(name, joint.index());
            }
            if joints != 65 || names.len() != joints || !names.contains_key("Hips") || !names.contains_key("Spine") {
                return Err("内置人形应有 65 个名称唯一且不带前缀的关节".into());
            }
            // 从本次落盘的实际节点读取语义。未制作显式挂点时，新旧手骨配置均应落到同一个蒙皮节点。
            let mut body = joints_api::Bindings::default();
            for n in glb.nodes() {
                let role = n.extras().as_ref().map(|raw| joints_api::parse_extras(raw.get())).transpose()?.flatten();
                body.insert(n.index(), n.name().unwrap_or_default(), role.as_deref());
            }
            for (hand, socket) in [("LeftHand", sockets::LEFT_HAND), ("RightHand", sockets::RIGHT_HAND)] {
                let index = *names.get(hand).ok_or("内置人形缺少手骨")?;
                for target in [hand, socket, &format!("mixamorig:{hand}")] {
                    if sockets::resolve(target, &body) != Some((index, false)) {
                        return Err(format!("挂点 {target} 没有解析到关节 {index}"));
                    }
                }
                proof["hands"][hand] = json!(index);
            }
        }
        proof[path] = json!({"vertices":vertices.len(),"joints":joints,"tip":tip,"pose":"A","height":top,"leg":inseam,"waist":girth});
    }
    if let Some(expected) = expected {
        let saved = AnimationDocument::load(&assets.join(OUTPUT))?;
        let clips = character_motion::verify_clips(&expected, &saved)?;
        let seconds = [IDLE_SECONDS, 120. / CADENCE, 120. / 180.];
        if saved.clips.len() != 3
            || MotionKind::ALL.iter().enumerate().any(|(index, kind)| {
                let clip = &saved.clips[index];
                clip.name != kind.name() || (clip.duration() - seconds[index]).abs() > 1e-5
            })
        {
            return Err("切换分页后生成的动作名称、周期或步频不符".into());
        }
        proof["clips"] = json!(clips);
    }
    Ok(proof)
}
