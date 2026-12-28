//! 动画文档后台采样 TRS，模型和骨架复用当前工作台的相机。
//!
//! 纯动作的轮廓与姿态在同一后台任务准备。模型仍使用原双容器，
//! 候选模型与相同时间的骨架完成后才共同发布。

use feathrise_editor_animation_model::{assembly::AnimationSystems, host::AnimationHost, media::*};
pub(super) use feathrise_editor_animation_model::preview::*;
use super::{
    data::{AnimationDocument, Channel, Node},
    resources::{AnimationEditorState, BindingState},
    skeleton::{self, SkeletonPresentation},
    types::PoseDraft,
};
use feathrise_editor_core::SceneEditorSystemSet;
use bevy::asset::{DependencyLoadState, LoadState, RecursiveDependencyLoadState};
use bevy::{
    mesh::morph::MorphWeights,
    prelude::*,
    tasks::{AsyncComputeTaskPool, futures::check_ready},
};
use std::{collections::HashMap, sync::Arc};
#[cfg(any(test, feature = "validation"))]
use std::path::PathBuf;
#[cfg(test)]
use std::path::Path;

pub(crate) mod material;

const NODES_PER_FRAME: usize = 64;

#[cfg(test)]
pub(super) fn for_input_tests(document: Arc<AnimationDocument>) -> PreviewRuntime {
    for_input_tests_at(document, 0, 0.0, None)
}
#[cfg(test)]
pub(super) fn for_input_tests_at(
    document: Arc<AnimationDocument>, clip: usize, time: f32, draft: Option<PoseDraft>,
) -> PreviewRuntime {
    PreviewRuntime {
        published_pose: Some(Arc::new(prepare_pose_draft(document, clip, time, draft))),
        ..default()
    }
}

pub(super) fn install(app: &mut App) {
    app.init_resource::<PreviewRuntime>().add_systems(
        Update,
        drive
            .in_set(AnimationSystems::Preview)
            .in_set(SceneEditorSystemSet::Tasks),
    );
}

/// 试播与旧动作共用目标文档和播放头。确认导入必须看见本批曲线的实际发布帧，求解失败的回退姿势不能确认。
pub(super) fn check_clip_import_preview(
    editor: &AnimationEditorState, preview: &AssetPreviewState,
    runtime: Option<&PreviewRuntime>, binding: Option<&BindingState>,
) -> Result<(), String> {
    let waiting = "请等待当前导入动作的试播画面就绪";
    let trial = editor.trial_draft().filter(|draft| draft.import.is_some())
        .and_then(|draft| draft.preview.as_ref()).ok_or("导入方案已变化，请重新试播")?;
    let runtime = runtime.filter(|r| r.document_ready(editor, preview)
        && r.identity.as_ref().is_some_and(|id| id.revision == editor.source_revision())).ok_or(waiting)?;
    // Scene0 尚在分帧扫描时网格数也为零，不能把正在加载的蒙皮角色当成纯骨架确认。
    let model = preview.model.as_ref().filter(|m| m.scene_ready && preview.bounds_scan.is_none()).ok_or(waiting)?;
    let pose = runtime.published_pose.as_ref().filter(|pose| {
        std::ptr::eq(pose.rig.trial_clip.as_ptr(), Arc::as_ptr(&trial.snapshot.clip))
            && editor.current().is_some_and(|session| pose.matches_session(session))
            && (editor.playing || pose.time == editor.position())
    }).ok_or(waiting)?;
    if let Some(error) = &pose.rig.error {
        return Err(format!("导入试播的约束求解失败：{error}"));
    }
    // 纯骨架可能先完成采样，等画布打开后才分帧发布骨线。两种目标都必须收到实际发布回执。
    let shown = if model.scene_mesh_count == 0 {
        runtime.published_skeleton_view.is_some()
    } else {
        binding.is_some_and(|b| runtime.binding_revision == b.revision && runtime.model_pose_published(editor, preview, b))
    };
    if !shown {
        return Err(waiting.into());
    }
    Ok(())
}

#[cfg(feature = "validation")]
pub struct RigAnimationProbe {
    pub model_path: String,
    pub source: PathBuf,
    pub clip_index: usize,
    pub clip_name: String,
    pub time: f32,
    pub root: Entity,
    pub joints: Vec<(String, Quat)>,
}

/// 读取真实已发布模型容器的骨骼变换；测试不能用待应用的后台姿态代替实际蒙皮。
#[cfg(feature = "validation")]
pub fn rig_animation_probe(world: &World) -> Option<RigAnimationProbe> {
    let editor = world.get_resource::<AnimationEditorState>()?;
    let runtime = world.get_resource::<PreviewRuntime>()?;
    let binding = world.get_resource::<super::binding::BindingState>()?;
    let identity = binding.identity.as_ref()?;
    let session = editor.current()?;
    let pose = runtime.published_pose.as_ref()?;
    if !editor.visible() || !binding.active || !binding.ready() || !identity.retarget
        || !world.get_resource::<AssetPreviewState>()?.render_visible
        || editor.source() != Some(identity.source.as_path())
        || editor.source_revision != identity.revision
        || editor.model_binding_revision != identity.request
        || editor.preview_model_path() != Some(identity.model.as_str())
        || pose.model_local.is_none()
        || !pose.matches_session(session)
    {
        return None;
    }
    let bank = &binding.banks[runtime.front];
    let root = bank.root?;
    if world.get::<Visibility>(root) != Some(&Visibility::Inherited) {
        return None;
    }
    let mut joints = binding.mapping.as_ref()?.names.iter().map(|(name, source)| {
        let entity = bank.nodes.get(source)?;
        let rotation = world.get::<Transform>(*entity)?.rotation;
        Some((name.clone(), rotation))
    }).collect::<Option<Vec<_>>>()?;
    joints.sort_by(|a, b| a.0.cmp(&b.0));
    Some(RigAnimationProbe {
        model_path: identity.model.clone(),
        source: identity.source.clone(),
        clip_index: session.clip,
        clip_name: session.document.clips[session.clip].name.clone(),
        time: pose.time,
        root,
        joints,
    })
}

#[cfg(feature = "validation")]
pub fn rig_animation_diagnostic(world: &World) -> Option<&str> {
    let editor = world.get_resource::<AnimationEditorState>()?;
    Some(if editor.model_status.is_empty() { &editor.status } else { &editor.model_status })
}

use super::data::world_matrices_under;
pub(super) use super::data::{sample_channel, sampled_local};

pub(super) fn sampled_pose(nodes: &[Node], channels: &[Channel], time: f32, draft: Option<&PoseDraft>) -> Vec<Transform> {
    let mut local = sampled_local(nodes, channels, time);
    if let Some(draft) = draft {
        // 临时姿势在计算世界矩阵或存入姿势库前整体采用。
        for (node, pose) in draft.iter() {
            if let Some(local) = local.get_mut(node) { *local = pose.transform; }
        }
    }
    local
}

/// 作者节点无需按父子顺序排列；显式栈避免深骨架递归导致后台线程栈溢出。
pub(super) fn world_matrices(nodes: &[Node], local: &[Transform]) -> Vec<Mat4> {
    world_matrices_under(nodes, local, Mat4::IDENTITY)
}


#[cfg(test)]
fn prepare_pose(document: Arc<AnimationDocument>, clip: usize, time: f32) -> Pose {
    prepare_pose_draft(document, clip, time, None)
}
#[cfg(test)]
fn prepare_pose_draft(document: Arc<AnimationDocument>, clip: usize, time: f32, draft: Option<PoseDraft>) -> Pose {
    prepare_placed_pose(document, clip, time, draft, Mat4::IDENTITY, None, None)
}

/// 原地适配和直接粘贴使用目标文件约束。只有明确烘焙过的动作及组合试播才跳过重复求解。
struct Trial {
    clip: Arc<super::data::Clip>,
    solve: bool,
}

impl Trial {
    fn from_snapshot(snapshot: &super::data::ClipSnapshot, importing: bool) -> Self {
        Self { clip: snapshot.clip.clone(), solve: importing && !snapshot.is_baked() }
    }
}

fn prepare_placed_pose(
    document: Arc<AnimationDocument>,
    clip: usize,
    time: f32,
    draft: Option<PoseDraft>,
    root: Mat4,
    previous: Option<&Pose>,
    trial: Option<&Trial>,
) -> Pose {
    let mix = trial.map(|trial| &trial.clip);
    let channels = mix.map(Arc::as_ref).or_else(|| document.clips.get(clip))
        .map_or(&[][..], |clip| clip.channels.as_slice());
    let mut local = sampled_pose(&document.nodes, channels, time, draft.as_ref());
    let mut rig = RigFrame {
        root, mix: mix.is_some(), trial_clip: mix.map(Arc::downgrade).unwrap_or_default(),
        controllers: document.rig().controllers.iter().copied().collect(), ..default()
    };
    if !document.rig().constraints.is_empty() && trial.map_or_else(|| !document.rig_is_baked(clip), |trial| trial.solve) {
        use feathrise_editor_animation_model::rig::{Clock, solve_with_clock};
        // 同一目标上可以连续试播不同来源，不能沿用另一份临时曲线或原片段的弹簧速度。
        let previous = previous.filter(|p| p.rig.trial_clip.ptr_eq(&rig.trial_clip) && p.clip == clip && time >= p.time && p.rig.error.is_none()
            && p.draft.is_none() && draft.is_none() && std::ptr::eq(p.document.as_ptr(), Arc::as_ptr(&document)));
        if let Some(p) = previous { rig.dynamics = p.rig.dynamics.clone(); }
        let clock = match previous {
            None => Clock::Reset,
            Some(p) if time == p.time => Clock::Paused,
            Some(p) => Clock::Advance(time - p.time),
        };
        // 求解器失败时整组回退到原动作，骨架和蒙皮始终使用同一个局部姿态。
        rig.error = solve_with_clock(
            &document, &document.rig().constraints, &mut local, &mut rig.dynamics, clock, None).err();
    }
    // 先采用节点默认权重。切换到不含形态键轨道的动作时，两份预览容器都能恢复默认值。
    let mut morph_weights: HashMap<_, _> = (0..document.nodes.len()).filter_map(|node|
        document.morph_weights(node).map(|weights| (node, weights.to_vec()))).collect();
    for channel in channels.iter().filter(|channel| channel.path == "weights") {
        if let Some(weights) = morph_weights.get_mut(&channel.node) { *weights = channel.sample(time); }
    }
    // 摆放只影响视口世界矩阵。插帧和保存继续使用源 GLB 自己的局部姿态。
    let matrices = world_matrices_under(&document.nodes, &local, root);
    let mut minimum = Vec3::splat(f32::INFINITY);
    let mut maximum = Vec3::splat(f32::NEG_INFINITY);
    for matrix in &matrices {
        let position = matrix.transform_point3(Vec3::ZERO);
        if position.is_finite() {
            minimum = minimum.min(position);
            maximum = maximum.max(position);
        }
    }
    if !minimum.is_finite() || !maximum.is_finite() {
        minimum = Vec3::splat(-0.5);
        maximum = Vec3::splat(0.5);
    }
    let skeleton = document.animation_preview_topology(channels);
    // 保留原取景留白，轮廓本身改为相机投影的固定像素尺寸。
    let padding = Vec3::splat(((maximum - minimum).max_element() * 0.03).max(0.02));
    Pose {
        rig,
        document: Arc::downgrade(&document),
        clip,
        draft,
        time,
        local,
        morph_weights,
        materials: material::sample(channels, time),
        model_local: None,
        world: matrices,
        model_world: None,
        skeleton,
        bounds: AssetPreviewModelBounds {
            minimum: minimum - padding,
            maximum: maximum + padding,
        },
    }
}

/// 复用目标的采样时间、场景摆放与姿势任务。原始动作已经烘焙过约束时复用同一烘焙结果。
fn attach_reference(pose: &mut Pose, source: Arc<AnimationDocument>,
    comparison: &feathrise_editor_animation_model::retarget::contact::Comparison)
{
    let baked = comparison.baked_source.as_ref().map(|clip| Trial { clip: clip.clone(), solve: false });
    let reference = prepare_placed_pose(source, comparison.source_position, pose.time, None,
        pose.rig.root * comparison.aligned_from_source, None, baked.as_ref());
    pose.rig.reference_spacing = comparison.spacing * pose.rig.root.transform_vector3(Vec3::Y).length();
    pose.rig.reference = Some(Box::new(reference));
    // 播放头可落在两个烘焙点之间。新增驱动轨共用同一组秒值，按最近采样标记所有不可达末端。
    let misses = &comparison.report.misses;
    if misses.is_empty() { return; }
    let Some(track) = comparison.corrected.channels.last() else { return; };
    let keys = &track.keys;
    let right = keys.partition_point(|key| key.time < pose.time);
    let Some(sample) = keys[right.saturating_sub(1)..(right + 1).min(keys.len())].iter()
        .min_by(|a,b| (a.time - pose.time).abs().total_cmp(&(b.time - pose.time).abs())) else { return; };
    let first = misses.partition_point(|miss| miss.time < sample.time);
    pose.rig.missed.extend(misses[first..].iter().take_while(|miss| miss.time == sample.time).map(|miss| miss.node));
}

fn retire(runtime: &mut PreviewRuntime) {
    if let Some(old) = runtime.published_pose.take() {
        runtime.retired.poses.push(old);
    }
    runtime.complete = false;
    runtime.applying = false;
    runtime.cursor = 0;
    runtime.front = 0;
    runtime.published_bounds = None;
    runtime.applied = None;
    runtime.discard_candidate_skeleton();
    if let Some(pose) = runtime.pose.take() {
        runtime.retired.poses.push(pose);
    }
}

/// 根或依赖失败时立即撤下旧画面；恢复后仍须把当前候选完整写完才能重新显示。
fn hide_failed_source(runtime: &mut PreviewRuntime) {
    runtime.complete = false;
    runtime.cursor = 0;
    // 文档已换代并撤销的候选不能因源恢复而重新显示，必须等唯一worker返回有效结果。
    runtime.applying = runtime.pose.is_some() && runtime.applied.is_some();
}

fn clear_skeleton(runtime: &mut PreviewRuntime, skeleton: &mut SkeletonPresentation, commands: &mut Commands) {
    runtime.discard_candidate_skeleton();
    runtime.published_skeleton_view = None;
    skeleton.clear(commands);
}

fn set_native_scene_hidden(
    runtime: &mut PreviewRuntime,
    preview: &AssetPreviewState,
    hidden: bool,
    commands: &mut Commands,
) {
    if hidden {
        if let Some(root) = preview.scene_root() && runtime.in_place_hidden_scene != Some(root) {
            commands.entity(root).try_insert(Visibility::Hidden);
            runtime.in_place_hidden_scene = Some(root);
        }
    } else if let Some(root) = runtime.in_place_hidden_scene.take()
        && preview.scene_root() == Some(root)
        && preview.model.as_ref().is_some_and(|model| model.target == AssetPreviewModelTarget::Scene0)
        && matches!(preview.content, AssetPreviewContent::Model { phase: AssetPreviewPhase::Ready, .. })
    {
        commands.entity(root).try_insert(Visibility::Inherited);
    }
}

fn publish_bound_scene(
    runtime: &mut PreviewRuntime,
    binding: &mut BindingState,
    preview: &AssetPreviewState,
    in_place: bool,
    commands: &mut Commands,
) {
    binding.publish(commands, runtime.front);
    if in_place {
        set_native_scene_hidden(runtime, preview, true, commands);
    }
}

fn apply_bound_pose(
    binding: &super::binding::BindingState,
    bank: usize,
    pose: &Pose,
    cursor: usize,
    transforms: &mut Query<(&mut Transform, Option<&mut MorphWeights>)>,
) -> usize {
    let embedded = binding.embedded();
    let mut write_joint = |index, value| {
        if let Some(entity) = binding.node(bank, index)
            && let Ok((mut transform, weights)) = transforms.get_mut(entity)
        {
            if *transform != value { *transform = value; }
            if embedded && let Some(mut weights) = weights {
                // 新目标随保存后的网格热加载生效。原目标仍按原顺序预览，撤销后多出的权重归零。
                let sample = pose.morph_weights.get(&index).map_or(&[][..], Vec::as_slice);
                let loaded = weights.weights();
                let count = loaded.len().min(sample.len());
                if loaded[..count] != sample[..count]
                    || loaded[count..].iter().any(|&weight| weight != 0.0)
                {
                    let loaded = weights.weights_mut();
                    loaded[..count].copy_from_slice(&sample[..count]);
                    loaded[count..].fill(0.0);
                }
            }
        }
    };
    let end = cursor + NODES_PER_FRAME;
    if let Some(joints) = &pose.model_local {
        // 源模型的辅助节点及目标缺少的指骨不占写入预算，源节点索引也可超出当前预算。
        let end = end.min(joints.len());
        for joint in joints.iter().take(end).skip(cursor) {
            write_joint(joint.source, joint.local);
        }
        return end;
    }
    let end = end.min(pose.local.len());
    if binding.mapping.as_ref().is_some_and(|mapping| mapping.retarget.is_none()) {
        for (source, &value) in pose.local.iter().enumerate().take(end).skip(cursor) {
            write_joint(source, value);
        }
    }
    end
}

fn publish_pose(runtime: &mut PreviewRuntime, bank: usize) {
    let pose = runtime.pose.as_ref().expect("候选来自完整后台姿态");
    if let Some(previous) = runtime.published_pose.replace(pose.clone()) {
        runtime.retired.poses.push(previous);
    }
    runtime.front = bank;
    runtime.complete = true;
    runtime.applying = false;
    runtime.published_bounds.get_or_insert(pose.bounds);
}

/// 在同一个后台姿态任务中合成目标完整层级，保留没有动画轨道的目标基准节点。
pub(super) fn apply_retarget(
    pose: &mut Pose,
    rig: &feathrise_editor_animation_model::retarget::RigRetarget,
) -> Result<(), String> {
    let sampled = rig.mapping.sample(&pose.local)?;
    let target = &rig.mapping.target;
    let mut local = target.local().to_vec();
    for joint in &sampled {
        // 模型矩阵按目标索引，手柄和双缓冲容器按来源索引。不能假定两份 GLB 的数组顺序相同。
        local[joint.target] = joint.local;
    }
    pose.model_world = Some(target.world_for(&local)?);
    pose.model_local = Some(sampled);
    Ok(())
}

/// 模型候选仍按原预算写入隐藏容器，整副姿态完成才更新公开容器索引。
fn apply_model_candidate(
    runtime: &mut PreviewRuntime,
    binding: &BindingState,
    transforms: &mut Query<(&mut Transform, Option<&mut MorphWeights>)>,
    skeleton_ready: bool,
) -> bool {
    let bank = 1 - runtime.front;
    let pose = runtime.pose.as_ref().expect("已就绪的候选姿态");
    let total = pose.model_local.as_ref().map_or(pose.local.len(), Vec::len);
    runtime.cursor = apply_bound_pose(binding, bank, pose, runtime.cursor, transforms);
    if runtime.cursor != total || !skeleton_ready {
        return false;
    }
    publish_pose(runtime, bank);
    true
}

pub(super) fn drive(
    mut commands: Commands,
    mut editor: ResMut<AnimationEditorState>,
    mut preview: ResMut<AssetPreviewState>,
    mut runtime: ResMut<PreviewRuntime>,
    host: Option<Res<AnimationHost>>,
    assets: Res<AssetServer>,
    mut transforms: Query<(&mut Transform, Option<&mut MorphWeights>)>,
    mut binding: Option<ResMut<BindingState>>,
    workspace: Option<Res<feathrise_editor_animation_model::media::AssetPreviewWorkspace>>,
    mut skeleton: SkeletonPresentation,
    mut materials: material::MaterialStage,
) {
    skeleton.maintain(&mut commands);
    let project_motion = editor.in_place_rig_preview();
    let embedded = binding.as_ref().is_some_and(|binding| binding.embedded());
    let in_place = project_motion || embedded;
    let target = workspace.as_ref().and_then(|media| media.scene_animation.as_ref())
        .filter(|target| preview.selected_tab == Some(target.id));
    let in_place_ready = in_place && preview.model_document_visible()
        && matches!(preview.content, AssetPreviewContent::Model { phase: AssetPreviewPhase::Ready, .. })
        && binding.as_ref().is_some_and(|binding| binding.ready() && (embedded ||
            binding.mapping.as_ref().and_then(|mapping| mapping.retarget.as_ref())
                .is_some_and(|rig| rig.supports(editor.active_clip()))));
    let requested = editor.preview_requested(&preview);
    let eligible = requested && (!in_place || in_place_ready);
    let embedded_motion = embedded && eligible;
    if editor.embedded_motion != embedded_motion {
        editor.embedded_motion = embedded_motion;
    }
    let geometry_rest = host.as_ref().is_some_and(|host| host.geometry_owns_viewport);
    let root = target.map_or(Mat4::IDENTITY, |target| target.world);
    let onion = editor.current().filter(|s| editor.editable() && s.onion_frames > 0 && editor.fps > 0)
        .map(|s| OnionSkin { seconds: s.onion_frames as f32 / editor.fps as f32, root });
    let view = (eligible && !geometry_rest && !editor.retargeting())
        .then(|| skeleton.view(&preview, editor.current().and_then(|session| session.selected_node), onion))
        .flatten();
    let motion = editor.trial_draft().and_then(|draft| draft.preview.as_ref()).and_then(|trial| {
        let published = runtime.published_pose.as_ref()?;
        if !std::ptr::eq(published.rig.trial_clip.as_ptr(), Arc::as_ptr(&trial.snapshot.clip)) { return None; }
        trial.motion.as_deref()
    });
    skeleton.motion_path(&mut commands, &editor, &runtime, view, root, motion);
    if view.is_none() {
        clear_skeleton(&mut runtime, &mut skeleton, &mut commands);
    }
    if requested && (geometry_rest || in_place_ready && editor.weight_rest_active()) {
        // 形态和权重工具共用原生静置网格，保留动作容器以便退出后恢复。
        if let Some(binding) = binding.as_mut().filter(|binding| binding.active) {
            binding.hide(&mut commands);
        }
        set_native_scene_hidden(&mut runtime, &preview, false, &mut commands);
        return;
    }
    if let Some(binding) = binding.as_mut().filter(|binding| binding.active)
        && (!eligible || in_place && runtime.published_pose.as_ref().is_none_or(|pose|
            !editor.current().is_some_and(|session| pose.matches_session(session))))
    {
        binding.hide(&mut commands);
        clear_skeleton(&mut runtime, &mut skeleton, &mut commands);
    }
    if binding.as_ref().is_none_or(|binding| !binding.active) {
        set_native_scene_hidden(&mut runtime, &preview, false, &mut commands);
    }
    let binding_revision = binding.as_ref().map_or(0, |b| b.revision);
    if runtime.binding_revision != binding_revision {
        runtime.binding_revision = binding_revision;
        runtime.applied = None;
        runtime.applying = false;
        runtime.cursor = 0;
        clear_skeleton(&mut runtime, &mut skeleton, &mut commands);
    }
    let wanted = eligible.then(|| editor.source().zip(preview.scene_root())).flatten()
        .map(|(path, scene)| SourceIdentity {
            path: path.to_owned(),
            revision: editor.source_revision(),
            scene,
        });
    if runtime.identity != wanted {
        retire(&mut runtime);
        clear_skeleton(&mut runtime, &mut skeleton, &mut commands);
        runtime.identity = wanted.clone();
    }

    let request = (editor.revision(), editor.active_clip(), pose_request_time(&editor));
    if in_place_ready && !editor.playing && !runtime.applying && runtime.complete
        && runtime.applied.is_some_and(|previous| previous != request)
        && runtime.published_pose.as_ref().is_some_and(|pose| pose.can_start_edit(&editor))
    {
        // 修权交接会换输入权限，已发布的同一文档、片段、时间和临时姿势可直接复用原容器。
        // 绑定或文档换代时上方已撤销 applied，不能在新模型上复用旧姿态。
        runtime.applied = Some(request);
    }
    // 播放时保留上一完整姿态；暂停定位只接受播放头指定结果。
    let accepts = |(revision, clip, time)| {
        revision == request.0 && clip == request.1
            && (time == request.2 || editor.playing || editor.current().is_some_and(|s| s.pose.is_some()))
    };
    if runtime.applying && runtime.applied.is_none_or(|candidate| !accepts(candidate)) {
        runtime.applying = false;
        runtime.applied = None;
        runtime.cursor = 0;
        runtime.discard_candidate_skeleton();
        skeleton.discard_candidate();
    }
    if !runtime.applying
        && let Some(result) = runtime.pending.as_mut().and_then(|pending| check_ready(&mut pending.task))
    {
        let pending = runtime.pending.take().expect("刚完成的唯一姿态任务");
        let current = wanted == pending.identity && pending.binding_revision == binding_revision
            && accepts((pending.revision, pending.clip, pending.time));
        let prepared = match result {
            Ok(prepared) => prepared,
            Err(error) => {
                // 只让归属仍有效的任务报告失败，旧任务既不能撤下新角色，也不能覆盖新的状态提示。
                if current && let Some(binding) = binding.as_mut() {
                    binding.failed = true;
                    binding.hide(&mut commands);
                    binding.revision = binding.revision.wrapping_add(1);
                    editor.model_status = format!("动作重定向失败：{error}");
                    set_native_scene_hidden(&mut runtime, &preview, false, &mut commands);
                }
                return;
            }
        };
        if let Some(mut prepared) = prepared {
            if current {
                if pending.view_only {
                    if runtime.complete
                        && runtime.published_pose.as_ref().is_some_and(|pose| Arc::ptr_eq(pose, &prepared.pose))
                        && let Some(frame) = prepared.skeleton.as_ref()
                        && view.is_some_and(|view| view.same_overlay(frame.view))
                    {
                        skeleton.discard_candidate();
                        runtime.discard_candidate_skeleton();
                        runtime.candidate_skeleton = prepared.skeleton.take();
                    }
                } else {
                    if let Some(error) = &prepared.pose.rig.error {
                        editor.status = format!("约束求解失败，显示原动作：{error}");
                    }
                    if let Some(previous) = runtime.pose.replace(prepared.pose) {
                        runtime.retired.poses.push(previous);
                    }
                    skeleton.discard_candidate();
                    runtime.discard_candidate_skeleton();
                    runtime.candidate_skeleton = prepared.skeleton.take();
                    runtime.applied = Some((pending.revision, pending.clip, pending.time));
                    runtime.applying = true;
                    runtime.cursor = 0;
                }
            } else {
                runtime.retired.poses.push(prepared.pose);
            }
            runtime.retired.skeletons.extend(prepared.skeleton);
        }
    }
    if runtime.pending.is_none() {
        let snapshot = wanted.as_ref()
            .filter(|_| runtime.applied != Some(request))
            .and_then(|_| editor.document_snapshot());
        let published = (snapshot.is_none() && !runtime.applying && runtime.complete
            && runtime.candidate_skeleton.is_none()
            && view.is_some_and(|view| skeleton.needs_view(view)))
            .then(|| runtime.published_pose.clone()).flatten();
        if snapshot.is_some() || published.is_some() || runtime.retired.occupied() {
            // 相机变化只重投已发布姿态。新的播放帧与骨架复用同一工作槽和输入快照。
            let retired = std::mem::take(&mut runtime.retired);
            let clip = editor.active_clip();
            let position = editor.position();
            let draft = super::quality::repair::draft(&editor)
                .or_else(|| editor.current()?.pose.as_ref()).cloned();
            let mix = editor.trial_draft().and_then(|draft| {
                let snapshot = &draft.preview.as_ref()?.snapshot;
                Some(Trial::from_snapshot(snapshot, draft.import.is_some()))
            });
            let reference = editor.trial_draft().and_then(|draft| {
                let source = &draft.motion.as_ref()?.source;
                let comparison = draft.preview.as_ref()?.motion.as_ref()?.comparison.as_ref()?;
                Some((editor.sessions.get(source)?.document.clone(), comparison.clone()))
            });
            let retarget = binding.as_ref().filter(|binding| mix.is_none() && binding.ready())
                .and_then(|binding| binding.mapping.as_ref()?.retarget.as_ref())
                .filter(|rig| rig.supports(clip)).cloned();
            // 同一播放头位置的重采样保留速度。暂停拖动到另一时刻时显式断开历史。
            let previous = runtime.published_pose.as_ref().filter(|p| editor.playing || p.time == position).cloned();
            runtime.pending = Some(PendingPose {
                identity: wanted.clone(),
                revision: request.0,
                binding_revision,
                clip: request.1,
                time: request.2,
                view_only: published.is_some(),
                task: AsyncComputeTaskPool::get().spawn(async move {
                    drop(retired);
                    let pose = if let Some(pose) = published {
                        pose
                    } else if let Some(document) = snapshot {
                        let mut pose = prepare_placed_pose(document, clip, position, draft, root, previous.as_deref(), mix.as_ref());
                        if let Some((source, comparison)) = reference {
                            attach_reference(&mut pose, source, &comparison);
                        } else if let Some(rig) = retarget {
                            apply_retarget(&mut pose, &rig)?;
                        }
                        Arc::new(pose)
                    } else {
                        return Ok(None);
                    };
                    let skeleton = view.map(|view| skeleton::build(&pose, view));
                    Ok(Some(PreparedPose { pose, skeleton }))
                }),
            });
        }
    }
    if wanted.is_none() {
        return;
    }
    let Some(source) = preview.model.as_ref().map(|model| model.catalog.gltf.id()) else {
        return;
    };
    // 失败的依赖必须撤下已发布的骨架和模型。缓存中有旧 GLTF 也不能冒充就绪。
    let failed = matches!(assets.load_state(source), LoadState::Failed(_))
        || matches!(assets.dependency_load_state(source), DependencyLoadState::Failed(_))
        || matches!(assets.recursive_dependency_load_state(source), RecursiveDependencyLoadState::Failed(_));
    if failed {
        if let Some(binding) = binding.as_mut() {
            binding.hide(&mut commands);
        }
        clear_skeleton(&mut runtime, &mut skeleton, &mut commands);
        hide_failed_source(&mut runtime);
        set_native_scene_hidden(&mut runtime, &preview, false, &mut commands);
        return;
    }
    if !assets.is_loaded_with_dependencies(source) || runtime.pose.is_none() {
        return;
    }

    if let Some(binding) = binding.as_mut().filter(|b| b.ready() && !b.active)
        && !runtime.applying && runtime.applied == Some(request)
        && runtime.published_pose.as_ref().is_some_and(|pose|
            editor.current().is_some_and(|session| pose.matches_session(session)))
    {
        // 退出静置时沿用完整姿态；内嵌和手动绑定共用原来的显示容器。
        publish_bound_scene(&mut runtime, binding, &preview, in_place, &mut commands);
    }
    if runtime.candidate_skeleton.as_ref().is_some_and(|frame|
        !view.is_some_and(|view| view.same_overlay(frame.view)))
    {
        runtime.discard_candidate_skeleton();
        skeleton.discard_candidate();
    }
    let skeleton_ready = runtime.candidate_skeleton.as_mut()
        .is_none_or(|frame| skeleton.stage(&mut commands, frame));
    // 附加权重骨架沿用模型候选的发布门；不是同一姿态或绑定代的旧回执不能阻挡新模型。
    let skeleton_ready = skeleton_ready && binding.as_deref().is_none_or(|binding|
        runtime.dependent_skeleton_ready(binding));
    let publishes_pose = runtime.applying;
    if publishes_pose {
        let model = binding.as_mut().filter(|b| b.ready() && (b.mapping.as_ref()
            .is_some_and(|mapping| mapping.retarget.is_none())
            || runtime.pose.as_ref().is_some_and(|pose| pose.model_local.is_some())));
        if let Some(binding) = model {
            let material_ready = materials.stage(binding, 1 - runtime.front, runtime.pose.as_ref().unwrap(), &mut commands);
            if !apply_model_candidate(&mut runtime, binding, &mut transforms, skeleton_ready && material_ready) {
                return;
            }
            publish_bound_scene(&mut runtime, binding, &preview, in_place, &mut commands);
        } else if !in_place && skeleton_ready {
            if let Some(binding) = binding.as_mut().filter(|binding| binding.active) {
                binding.hide(&mut commands);
            }
            let bank = 1 - runtime.front;
            publish_pose(&mut runtime, bank);
        } else {
            return;
        }
    } else if !skeleton_ready {
        return;
    }
    let highlighted = runtime.candidate_skeleton.as_ref().and_then(|frame| frame.highlighted);
    if let Some(frame) = runtime.candidate_skeleton.take() {
        skeleton.publish(&mut commands, frame.view);
        runtime.published_skeleton_view = Some(frame.view);
    } else if publishes_pose {
        clear_skeleton(&mut runtime, &mut skeleton, &mut commands);
    }
    // 只认本次选中骨的真实高亮或已映射的模型节点，后台姿势就绪本身不能开启确认。
    if editor.quality_preview.as_ref().is_some_and(|p| !p.published)
        && preview.model_document_visible() && runtime.complete && runtime.applied == Some(request)
        && let Some(pose) = runtime.published_pose.as_deref()
        && let Some(node) = editor.current().and_then(|s| s.selected_node)
        && (highlighted == Some(node) || binding.as_deref().is_some_and(|b|
            b.ready() && b.active && b.node(runtime.front, node).is_some_and(|e| transforms.contains(e))))
    {
        super::quality::repair::published(&mut editor, pose);
    }
    if in_place || !runtime.complete {
        return;
    }
    let bounds = runtime.published_bounds.unwrap();
    if let Some(binding) = binding.as_ref()
        && preview.model.as_ref().is_some_and(|model| model.scene_mesh_count > 0
            && model.target == AssetPreviewModelTarget::Scene0)
    {
        set_native_scene_hidden(&mut runtime, &preview, binding.active, &mut commands);
    }
    if preview.bounds_scan.is_none() {
        let rig_bounds = binding.as_ref().filter(|binding| binding.active)
            .and_then(|binding| binding.mapping.as_ref()?.retarget.as_ref())
            .map(|rig| rig.bounds);
        let using_retarget_bounds = rig_bounds.is_some();
        if preview.model_bounds.is_none() || runtime.using_retarget_bounds != using_retarget_bounds {
            preview.model_bounds = Some(rig_bounds.unwrap_or_else(|| {
                preview.model.as_ref().and_then(|model| model.scene_bounds).unwrap_or(bounds)
            }));
            runtime.using_retarget_bounds = using_retarget_bounds;
        }
        if preview.model.as_ref().is_some_and(|model| !model.scene_ready || model.scene_bounds.is_none())
            && let Some(model) = preview.model.as_mut()
        {
            model.scene_ready = true;
            model.scene_bounds.get_or_insert(bounds);
        }
        let real_meshes = preview.model.as_ref().map_or(0, |model| model.scene_mesh_count);
        let preserve_reveal = real_meshes > 0 && matches!(preview.content, AssetPreviewContent::Model {
            phase: AssetPreviewPhase::RevealPending, ..
        });
        if !preserve_reveal {
            if matches!(preview.content, AssetPreviewContent::Model { phase, .. } if phase != AssetPreviewPhase::Ready)
                && let AssetPreviewContent::Model { phase, .. } = &mut preview.content
            {
                *phase = AssetPreviewPhase::Ready;
            }
            let status = if using_retarget_bounds {
                "已绑骨角色 · 外部 GLB 动作预览"
            } else if binding.as_ref().is_some_and(|binding| binding.active) {
                "角色动画预览"
            } else {
                "动画预览 · 点击关节或骨段选骨"
            };
            if preview.status != status {
                preview.status = status.into();
            }
        }
    }
}

#[test]
fn import_confirmation_requires_the_published_trial_and_current_model() {
    use crate::{
        composition::{clip_import_plan, prepare_clip_preview},
        data::{ContentKind, ContentSpan}, kinematics_tests::legs, mix,
        resources::{Session, TransferFile, TransferWork},
    };
    use feathrise_editor_animation_model::host::AnimationProjectIdentity;
    let path = PathBuf::from("assets/target.glb");
    let mut editor = AnimationEditorState { active: Some(path.clone()), visible: true, ..default() };
    editor.sessions.insert(path.clone(), Session::new(legs()));
    let target = editor.document_snapshot().unwrap();
    let source = legs();
    let transfer = Arc::new(TransferWork {
        project: AnimationProjectIdentity { asset_root: "assets".into(), context: Some(7) },
        target: TransferFile::capture(2, &path, editor.current().unwrap()), live_source: None,
        model: (Some(Entity::PLACEHOLDER), Some(1)), cancel: Arc::default(),
    });
    let rows = [ContentSpan { kind: ContentKind::Animation, first: 0, last: 0 }];
    let owner = Arc::new(());
    let ticket = Arc::downgrade(&owner);
    let plan = clip_import_plan(&target, &source, &rows, false, &ticket, transfer.cancel.clone()).unwrap();
    let trial = prepare_clip_preview(&target, &source, &rows, &plan, 0, &ticket).unwrap();
    let sample = Trial::from_snapshot(&trial.snapshot, true);
    mix::publish_clip_preview(&mut editor, trial, transfer);
    editor.playing = false;
    let root = Entity::PLACEHOLDER;
    let mut view = AssetPreviewState {
        model: Some(AssetPreviewModelSession::new(1, default())), render_visible: true,
        content: AssetPreviewContent::Model { handle: default(), root, phase: AssetPreviewPhase::Ready },
        selected_tab: Some(2), selected_path: Some("target.glb".into()), ..default()
    };
    let mut runtime = PreviewRuntime {
        identity: Some(SourceIdentity { path, revision: editor.source_revision(), scene: root }), ..default()
    };
    let pose = |trial| prepare_placed_pose(target.clone(), 0, 0., None, Mat4::IDENTITY, None, Some(trial));
    let check = |editor: &AnimationEditorState, view: &AssetPreviewState, runtime: &PreviewRuntime|
        check_clip_import_preview(editor, view, Some(runtime), None);
    runtime.pose = Some(Arc::new(pose(&sample)));
    assert!(check(&editor, &view, &runtime).is_err());
    publish_pose(&mut runtime, 1);
    assert!(check(&editor, &view, &runtime).is_err());
    view.model.as_mut().unwrap().scene_ready = true;
    assert!(check(&editor, &view, &runtime).is_err());
    let camera = feathrise_editor_animation_model::gizmo::GizmoCamera::from_projection(
        &Projection::default(), &GlobalTransform::IDENTITY, Vec2::splat(400.), 1.).unwrap();
    runtime.published_skeleton_view = Some(SkeletonView { camera, selected: None, onion: None });
    check(&editor, &view, &runtime).unwrap();
    view.model.as_mut().unwrap().scene_mesh_count = 1;
    assert!(check(&editor, &view, &runtime).is_err());
    view.model.as_mut().unwrap().scene_mesh_count = 0;
    editor.seek(0.5);
    assert!(check(&editor, &view, &runtime).is_err());
    editor.seek(0.);
    let old = Trial { clip: Arc::new((*sample.clip).clone()), solve: true };
    runtime.pose = Some(Arc::new(pose(&old)));
    publish_pose(&mut runtime, 0);
    assert!(check(&editor, &view, &runtime).is_err());
    let mut failed = pose(&sample);
    failed.rig.error = Some("测试约束失败".into());
    runtime.pose = Some(Arc::new(failed));
    publish_pose(&mut runtime, 1);
    assert!(check(&editor, &view, &runtime).unwrap_err().contains("测试约束失败"));
}

#[test]
fn import_preview_and_reopened_clip_solve_only_unbaked_target_constraints() {
    use crate::{
        composition::{clip_import_plan, import_with_plan, prepare_clip_preview},
        data::{ContentKind, ContentSpan, RigConstraint, RigEdit, RigKind},
        kinematics_tests::legs, resources::Edit, types::ClipImportAction,
    };
    let target = Arc::new(legs().edit_structure(|draft| draft.edit_rig(RigEdit::Add(RigConstraint {
        node: 3, target: 6, weight: 0.5, enabled: true,
        kind: RigKind::Copy { translation: true, rotation: false, scale: false },
    })).map(drop)).unwrap());
    // 同一条半权重约束若漏算或重复求解，左脚最终位置都会不同。
    let mut source = AnimationDocument::from_glb_bytes(Path::new("source.glb"), target.encode().unwrap()).unwrap();
    let snapshot = source.bake_rig(0, 30., &std::sync::atomic::AtomicBool::new(false)).unwrap();
    Edit::ClipSlot { position: 1, snapshot, insert_forward: true }.apply(&mut source, true).unwrap();
    let rows = [ContentSpan { kind: ContentKind::Animation, first: 0, last: 1 }];
    let owner = Arc::new(());
    let ticket = Arc::downgrade(&owner);
    let expected = prepare_pose(target.clone(), 0, 0.5).world[3];
    for replace in [0, 1] {
        let mut plan = clip_import_plan(&target, &source, &rows, false, &ticket, Arc::default()).unwrap();
        plan.rows[replace].action = ClipImportAction::Replace(0);
        for row in [0, 1] {
            let trial = prepare_clip_preview(&target, &source, &rows, &plan, row, &ticket).unwrap();
            assert_eq!(trial.snapshot.is_baked(), row == 1);
            let sample = Trial::from_snapshot(&trial.snapshot, true);
            let shown = prepare_placed_pose(target.clone(), 0, 0.5, None, Mat4::IDENTITY, None, Some(&sample));
            assert!(shown.rig.error.is_none() && shown.world[3].abs_diff_eq(expected, 1e-5));
            let edit = import_with_plan(&target, &source, &rows, false, &ticket, Some(&plan), Some(&trial.edit)).unwrap();
            let mut destination = (*target).clone();
            edit.apply(&mut destination, true).unwrap();
            let saved = AnimationDocument::from_glb_bytes(Path::new("saved.glb"), destination.encode().unwrap()).unwrap();
            let slot = usize::from(row != replace);
            assert_eq!(saved.rig_is_baked(slot), row == 1);
            assert!(prepare_pose(Arc::new(saved), slot, 0.5).world[3].abs_diff_eq(expected, 1e-5));
            edit.replay(&mut destination, false).unwrap();
            assert_eq!(destination.clips, target.clips);
            assert!(!destination.rig_is_baked(0));
            edit.replay(&mut destination, true).unwrap();
            assert_eq!(destination.rig_is_baked(slot), row == 1);
        }
    }
}

#[test]
fn contact_reference_uses_same_second_placement_and_frozen_source() {
    use feathrise_editor_animation_model::retarget::contact::{Comparison, ContactReport, Miss};
    let source = Arc::new(super::data::tests::test_document());
    let mut frozen = source.clips[0].clone();
    frozen.channels.retain(|c| c.path == "translation");
    let track = frozen.channels.last_mut().unwrap();
    let node = track.node;
    track.insert_key(0.375, vec![1., 2., 3.]).unwrap();
    let snapshot = Arc::new(frozen);
    let comparison = Comparison {
        source_position: 0, baked_source: Some(snapshot.clone()),
        aligned_from_source: Mat4::from_translation(Vec3::X), spacing: 2., corrected: snapshot,
        report: ContactReport { misses: vec![Miss {
            node, time: 0.375, part: "主手", residual: 0.04, clamped: true, limited: false,
        }], ..default() },
    };
    let root = Mat4::from_rotation_y(0.4);
    let mut pose = prepare_placed_pose(source.clone(), 0, 0.375, None, root, None, None);
    attach_reference(&mut pose, source.clone(), &comparison);
    let reference = pose.rig.reference.as_ref().unwrap();
    assert_eq!(pose.time, reference.time);
    assert_eq!(reference.rig.root, root * comparison.aligned_from_source);
    assert_eq!(reference.local[node].translation, Vec3::new(1., 2., 3.));
    assert_ne!(pose.local[node].translation, reference.local[node].translation);
    assert_eq!(pose.rig.missed, [node]);
}

#[test]
fn scene_placement_transforms_visible_joints_without_changing_keyframe_values() {
    let document = Arc::new(super::data::tests::test_document());
    let file = prepare_pose(document.clone(), 0, 0.25);
    let root = Mat4::from_scale_rotation_translation(Vec3::new(2., 3., 0.8),
        Quat::from_rotation_y(0.4), Vec3::new(6., 3., -4.));
    let scene = prepare_placed_pose(document, 0, 0.25, None, root, None, None);
    assert_eq!(file.local, scene.local);
    assert!(!file.world.is_empty());
    for (local, placed) in file.world.iter().zip(&scene.world) {
        assert!(placed.abs_diff_eq(root * *local, 1e-5));
    }
}

#[cfg(test)]
#[path = "preview_tests.rs"]
mod tests;
