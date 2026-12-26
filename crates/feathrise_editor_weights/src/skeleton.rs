//! 权重与动作共用骨架轮廓和分批显示，选骨只认领已完整发布的画面。

use super::{
    animation::{AnimationEditorState, AnimationPreviewRuntime, WeightBinding},
    preview::{self, WeightPreview},
    resources::{Session, WeightEditor},
    systems::{Gate, Target},
};
use feathrise_editor_scene_model::{sidebars::{EditorRightSidebarTab, SceneEditorSidebarState}, viewport::ViewportPointer};
use feathrise_editor_animation_model::gizmo::handles::MoveCamera;
use feathrise_editor_weights_model::host::{WeightHost, WeightStage};
use bevy::{
    camera::visibility::VisibilitySystems,
    ecs::change_detection::Tick,
    mesh::skinning::SkinnedMesh,
    prelude::*,
    tasks::{AsyncComputeTaskPool, Task, futures::check_ready},
    transform::{StaticTransformOptimizations, TransformSystems, components::TransformTreeChanged},
};
#[cfg(feature = "validation")]
use bevy::camera::visibility::RenderLayers;
use feathrise_editor_animation_model::{
    assembly::AnimationSystems,
    data::AnimationDocument,
    preview::{Pose, PoseDependency},
    skeleton::{BONE_COLOR, JOINT_COLOR, JointGlyph, PICK_PADDING_PX, SELECTED_COLOR,
        SkeletonBuffers, bone_color, fit_connected_joints, has_lines, triangle_distance_squared},
};
use feathrise_editor_core::constants::render_layers::SCENE_EDITOR_WEIGHT_SKELETON_LAYERS as LAYERS;
use feathrise_editor_glb_model::weights::{Joint, Tool, WeightDocument};
use std::{collections::VecDeque, sync::{Arc, atomic::{AtomicBool, Ordering}}};

// 和动画骨架共用单批上传规模；骨架总数没有固定上限。
const JOINTS_PER_BATCH: usize = 256;
const LOCK_BODY: [Vec2; 5] = [Vec2::new(-4.0, 0.0), Vec2::new(4.0, 0.0),
    Vec2::new(4.0, 6.0), Vec2::new(-4.0, 6.0), Vec2::new(-4.0, 0.0)];
const LOCK_SHACKLE: [Vec2; 6] = [Vec2::new(-2.5, 0.0), Vec2::new(-2.5, -2.5),
    Vec2::new(-1.2, -4.0), Vec2::new(1.2, -4.0), Vec2::new(2.5, -2.5), Vec2::new(2.5, 0.0)];

#[derive(Component, Default)]
struct WeightSkeleton;

#[derive(Clone)]
struct BoneFrame {
    root: Entity,
    visible_root: Entity,
    generation: u64,
    tab: u64,
    surface: usize,
    selected: usize,
    skin: Entity,
    skin_revision: Tick,
    tree_revision: Tick,
    hierarchy: Option<feathrise_editor_mesh_projection_model::instance_scan::WeightHierarchyTicket>,
    binding_revision: Option<u64>,
    root_world: Mat4,
    camera_entity: Entity,
    camera: MoveCamera,
    camera_origin: Vec3,
    camera_forward: Vec3,
    document: Arc<dyn WeightDocument>,
    /// 权重关节按目标模型节点编号，即使播放外部动作也只读取模型的集合。
    source: Arc<AnimationDocument>,
    locks: Arc<Vec<bool>>,
    pose: Option<Arc<Pose>>,
    embedded: bool,
}

impl BoneFrame {
    /// 校验和绘制始终读取同一处世界姿态，静置关节也要经过实例摆放变换。
    fn joint_origin(&self, joint: &Joint) -> Option<Vec3> {
        let local = match &self.pose {
            Some(pose) => pose.model_matrices(self.embedded)?.get(joint.node)?.transform_point3(Vec3::ZERO),
            None => joint.rest,
        };
        Some(self.root_world.transform_point3(local))
    }

    fn depth(&self, origin: Vec3) -> f32 {
        (origin - self.camera_origin).dot(self.camera_forward)
    }

    fn same(&self, other: &Self) -> bool {
        self.root == other.root && self.visible_root == other.visible_root
            && self.generation == other.generation && self.tab == other.tab
            && self.surface == other.surface && self.selected == other.selected
            && self.skin == other.skin && self.skin_revision == other.skin_revision
            && self.tree_revision == other.tree_revision && self.binding_revision == other.binding_revision
            && self.hierarchy == other.hierarchy
            && self.root_world == other.root_world
            && self.camera_entity == other.camera_entity && self.camera == other.camera
            && Arc::ptr_eq(&self.document, &other.document)
            && Arc::ptr_eq(&self.source, &other.source)
            && Arc::ptr_eq(&self.locks, &other.locks) && self.embedded == other.embedded
            && match (&self.pose, &other.pose) {
                (None, None) => true,
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                _ => false,
            }
    }

    fn current(&self, session: &Session, camera: MoveCamera, pose: Option<&Arc<Pose>>) -> bool {
        session.tool == Tool::Bone && self.visual_current(session, camera, pose)
    }

    fn visual_current(&self, session: &Session, camera: MoveCamera, pose: Option<&Arc<Pose>>) -> bool {
        session.show_skeleton && !session.stale
            && self.root == session.owner.root && self.generation == session.owner.generation
            && self.tab == session.key.tab && self.surface == session.surface
            && self.selected == session.joint && self.camera == camera
            && Arc::ptr_eq(&self.document, &session.doc)
            && Arc::ptr_eq(&self.source, &session.source)
            && Arc::ptr_eq(&self.locks, session.current_locks())
            && match (&self.pose, pose) {
                (None, None) => true,
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                _ => false,
            }
    }

    fn hierarchy_current(&self, preview: &WeightPreview,
        watch: Option<&feathrise_editor_mesh_projection_model::instance_scan::HierarchyWatch>) -> bool {
        self.hierarchy.is_some() && self.hierarchy == preview.hierarchy_ticket(watch)
    }

    /// 在传播结束后核对真实蒙皮与整棵关节树，拒绝采样期间移动或替换的画面。
    fn display_current(&self, readback: &BoneReadback) -> bool {
        readback.optimization.as_ref().is_some_and(|value| value.is_enabled())
            && readback.skins.get(self.skin).is_ok_and(|(_, skin, visibility)|
                visibility.get() && skin.last_changed() == self.skin_revision)
            && readback.trees.get(self.visible_root).is_ok_and(|(tree, world)|
                tree.last_changed() == self.tree_revision && world.to_matrix() == self.root_world)
    }
}

#[derive(bevy::ecs::system::SystemParam)]
struct BoneReadback<'w, 's> {
    skins: Query<'w, 's, (Entity, Ref<'static, SkinnedMesh>, &'static InheritedVisibility)>,
    trees: Query<'w, 's, (Ref<'static, TransformTreeChanged>, &'static GlobalTransform)>,
    joints: Query<'w, 's, &'static GlobalTransform>,
    optimization: Option<Res<'w, StaticTransformOptimizations>>,
    hierarchy: Option<Res<'w, feathrise_editor_mesh_projection_model::instance_scan::HierarchyWatch>>,
}

struct Prepared {
    frame: BoneFrame,
    glyphs: Arc<[Option<JointGlyph>]>,
    batches: VecDeque<[GizmoAsset; 2]>,
    staged: bool,
}

struct MappingProof {
    frame: BoneFrame,
    cursor: usize,
}

impl MappingProof {
    /// 按预算核对真实 SkinnedMesh 与同代节点映射，不能仅用关节数量认领画面。
    fn advance(&mut self, readback: &BoneReadback, static_node: impl Fn(usize) -> Option<Entity>,
        binding: Option<&WeightBinding>) -> Result<bool, ()> {
        let frame = &self.frame;
        let (_, skin, _) = readback.skins.get(frame.skin).map_err(|_| ())?;
        let joints = &frame.document.surface(frame.surface).skin.joints;
        if skin.last_changed() != frame.skin_revision || skin.joints.len() != joints.len() { return Err(()); }
        let bank = if frame.pose.is_some() {
            let binding = binding.filter(|binding| Some(binding.revision) == frame.binding_revision).ok_or(())?;
            Some(binding.banks.iter().position(|bank| bank.root == Some(frame.visible_root)).ok_or(())?)
        } else { None };
        let end = self.cursor.saturating_add(JOINTS_PER_BATCH).min(joints.len());
        for index in self.cursor..end {
            let joint = &joints[index];
            let actual = skin.joints[index];
            let mapped = if let Some(bank) = bank {
                binding.and_then(|binding| binding.model_node(bank, joint.node))
            } else {
                static_node(joint.node)
            };
            if mapped != Some(actual) { return Err(()); }
            let expected = frame.joint_origin(joint).ok_or(())?;
            if !readback.joints.get(actual).map_err(|_| ())?.translation().abs_diff_eq(expected, 0.0001) {
                return Err(());
            }
        }
        self.cursor = end;
        Ok(end == joints.len())
    }
}

struct Build {
    frame: BoneFrame,
    cancel: Arc<AtomicBool>,
    task: Task<Option<Prepared>>,
}

struct Pick {
    frame: BoneFrame,
    valid: bool,
    task: Task<Option<usize>>,
}

/// 后台制作整套轮廓，前后台层每帧只登记一批；拾取只使用已发布的完整结果。
#[derive(Resource, Default)]
pub struct BoneTargets {
    frame: Option<BoneFrame>,
    glyphs: Arc<[Option<JointGlyph>]>,
    buffers: SkeletonBuffers,
    build: Option<Build>,
    candidate: Option<Prepared>,
    proof: Option<MappingProof>,
    failed: Option<BoneFrame>,
    pick: Option<Pick>,
}

impl BoneTargets {
    fn clear(&mut self, commands: &mut Commands) {
        self.frame = None;
        self.invalidate_pick();
        self.proof = None;
        self.failed = None;
        if let Some(build) = &mut self.build {
            build.cancel.store(true, Ordering::Release);
            if let Some(result) = check_ready(&mut build.task) {
                self.build = None;
                AsyncComputeTaskPool::get().spawn(async move { drop(result); }).detach();
            }
        }
        if let Some(candidate) = self.candidate.take() {
            AsyncComputeTaskPool::get().spawn(async move { drop(candidate); }).detach();
        }
        self.buffers.clear(commands, LAYERS);
    }

    pub(super) fn picking(&self) -> bool { self.pick.is_some() }

    fn invalidate_pick(&mut self) {
        if let Some(pick) = &mut self.pick { pick.valid = false; }
    }

    fn reap_invalid_pick(&mut self) {
        // Task 正在运行时丢弃句柄并不保证同步中断；保留唯一槽直到后台确实结束。
        if self.pick.as_mut().is_some_and(|pick| !pick.valid && check_ready(&mut pick.task).is_some()) {
            self.pick = None;
        }
    }

    pub(super) fn request_pick(&mut self, session: &Session, camera: MoveCamera,
        pose: Option<&Arc<Pose>>, cursor: Vec2)
    {
        let Some(frame) = self.frame.as_ref().filter(|frame| frame.current(session, camera, pose)) else { return };
        if self.pick.is_some() || !cursor.is_finite() { return; }
        let frame = frame.clone();
        let worker_frame = frame.clone();
        let glyphs = self.glyphs.clone();
        let pixels = cursor * camera.size * camera.inverse_scale;
        let task = AsyncComputeTaskPool::get().spawn(async move {
            let joints = &worker_frame.document.surface(worker_frame.surface).skin.joints;
            pick_glyph(&glyphs, joints, &worker_frame, pixels)
        });
        self.pick = Some(Pick { frame, valid: true, task });
    }

    fn poll_pick(&mut self, current: impl FnOnce(&BoneFrame) -> bool) -> Option<(usize, usize)> {
        let pick = self.pick.as_mut()?;
        pick.valid &= current(&pick.frame);
        let result = check_ready(&mut pick.task)?;
        let pick = self.pick.take()?;
        (pick.valid && self.frame.as_ref().is_some_and(|front| front.same(&pick.frame)))
            .then_some(result).flatten().map(|joint| (pick.frame.surface, joint))
    }
}

fn pick_glyph(glyphs: &[Option<JointGlyph>], joints: &[Joint], frame: &BoneFrame, cursor: Vec2) -> Option<usize> {
    let order = |a: &(f32, f32, usize), b: &(f32, f32, usize)| {
        a.0.total_cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)).then_with(|| a.2.cmp(&b.2))
    };
    if let Some((_, _, joint)) = glyphs.iter().enumerate().filter_map(|(index, glyph)| {
        let glyph = (*glyph)?;
        let delta = (cursor - glyph.screen).abs();
        (delta.element_sum() <= glyph.radius + PICK_PADDING_PX)
            .then(|| (delta.length_squared(), frame.depth(glyph.origin), index))
    }).min_by(order) { return Some(joint); }
    joints.iter().enumerate().filter_map(|(index, joint)| {
        let parent = joint.parent?;
        let head = glyphs[parent]?;
        let tail = glyphs[index]?;
        let distance = triangle_distance_squared(cursor, head.screen_bone_to(tail)?);
        if distance > PICK_PADDING_PX.powi(2) { return None; }
        let axis = tail.screen - head.screen;
        let t = ((cursor - head.screen).dot(axis) / axis.length_squared()).clamp(0.0, 1.0);
        Some((distance, frame.depth(head.origin.lerp(tail.origin, t)), parent))
    }).min_by(order).map(|(_, _, joint)| joint)
}

fn build(frame: BoneFrame, cancel: &AtomicBool) -> Option<Prepared> {
    let joints = &frame.document.surface(frame.surface).skin.joints;
    let source = Some(frame.source.as_ref());
    let mut glyphs = Vec::with_capacity(joints.len());
    for (index, joint) in joints.iter().enumerate() {
        if index % JOINTS_PER_BATCH == 0 && cancel.load(Ordering::Acquire) { return None; }
        let point = frame.joint_origin(joint)?;
        if !point.is_finite() { return None; }
        glyphs.push(JointGlyph::project_bone(source, joint.node, *frame.camera, point, index == frame.selected));
    }
    for (index, joint) in joints.iter().enumerate() {
        if index % JOINTS_PER_BATCH == 0 && cancel.load(Ordering::Acquire) { return None; }
        if let Some(parent) = joint.parent {
            fit_connected_joints(&mut glyphs, parent, index, Some(frame.selected));
        }
    }
    let mut batches = VecDeque::new();
    for (batch, chunk) in joints.chunks(JOINTS_PER_BATCH).enumerate() {
        if cancel.load(Ordering::Acquire) { return None; }
        let mut lines = [GizmoAsset::default(), GizmoAsset::default()];
        for (offset, joint) in chunk.iter().enumerate() {
            let index = batch * JOINTS_PER_BATCH + offset;
            let Some(glyph) = glyphs[index] else { continue };
            let active = index == frame.selected;
            let color = if active { SELECTED_COLOR } else { bone_color(source, joint.node, JOINT_COLOR) };
            lines[usize::from(active)].linestrip(glyph.diamond(), color);
            // 锁图标仅表示修权锁；骨骼集合锁不改变权重保护区。
            if frame.locks[index] {
                let anchor = Vec2::new(glyph.radius + 6.0, -5.0);
                for pair in LOCK_BODY.windows(2).chain(LOCK_SHACKLE.windows(2)) {
                    lines[0].line(glyph.offset(anchor + pair[0]), glyph.offset(anchor + pair[1]), Color::srgb(1.0, 0.68, 0.18));
                }
            }
            if let Some(parent) = joint.parent
                && let Some(outline) = glyphs[parent].and_then(|head| head.bone_to(glyph))
            {
                let active = parent == frame.selected;
                let color = if active { SELECTED_COLOR } else { bone_color(source, joints[parent].node, BONE_COLOR) };
                lines[usize::from(active)].linestrip(outline, color);
            }
        }
        if lines.iter().any(has_lines) { batches.push_back(lines); }
    }
    Some(Prepared { frame, glyphs: glyphs.into(), batches, staged: false })
}

pub(super) fn install(app: &mut App) {
    app.init_resource::<BoneTargets>()
        .add_systems(Update, announce.before(AnimationSystems::Preview)
            .in_set(WeightStage::Skeleton)
            .in_set(feathrise_editor_core::SceneEditorSystemSet::Tasks))
        .add_systems(PostUpdate, poll_pick.after(super::systems::poll).before(preview::update)
            .after(TransformSystems::Propagate).after(VisibilitySystems::VisibilityPropagate))
        .add_systems(PostUpdate, draw.after(preview::update).after(TransformSystems::Propagate)
            .after(VisibilitySystems::VisibilityPropagate));
}

/// 迟到的命中必须先经过本帧变换、显隐传播，不能在 Update 沿用上一帧实体。
fn poll_pick(
    mut state: ResMut<WeightEditor>,
    target: Target,
    gate: Gate,
    editor: Res<WeightHost>,
    sidebar: Res<SceneEditorSidebarState>,
    animation: Option<Res<AnimationEditorState>>,
    motion: Option<Res<AnimationPreviewRuntime>>,
    binding: Option<Res<WeightBinding>>,
    pointer: ViewportPointer,
    readback: BoneReadback,
    preview: Res<WeightPreview>,
    mut targets: ResMut<BoneTargets>,
) {
    let result = targets.poll_pick(|frame| {
        let Some(session) = state.session.as_ref() else { return false };
        if state.busy() || sidebar.right != EditorRightSidebarTab::Weights || !gate.open(&editor)
            || !gate.source_available(&session.key) || !target.visible(session) || !target.projection_ready(session)
            || super::systems::source_conflict(animation.as_deref(), session) || !pointer.focused()
        { return false; }
        let Some(view) = pointer.frame(target.host()) else { return false };
        let moving = animation.as_deref().is_some_and(AnimationEditorState::weight_motion_active);
        let (root, pose, revision) = if moving {
            let (Some(animation), Some(motion), Some(binding)) =
                (animation.as_deref(), motion.as_deref(), binding.as_deref()) else { return false };
            if !target.pose_projection_ready(&session.source, binding) { return false; }
            let Some((_, root)) = motion.displayed_weight_frame(animation, binding, &session.key.path) else { return false };
            (root, motion.published_pose.as_ref(), Some(binding.revision))
        } else { (session.owner.root, None, None) };
        frame.hierarchy_current(&preview, readback.hierarchy.as_deref())
            && frame.visible_root == root && frame.binding_revision == revision && frame.camera_entity == view.camera_entity
            && frame.current(session, view.camera, pose) && frame.display_current(&readback)
    });
    if let Some((surface, joint)) = result { state.select_joint(surface, joint); }
}

/// 权重骨架附着在原动画发布屏障上；其他工具或没有可信候选时不能阻塞动画。
fn announce(
    target: Target,
    gate: Gate,
    editor: Res<WeightHost>,
    sidebar: Res<SceneEditorSidebarState>,
    state: Res<WeightEditor>,
    preview: Res<WeightPreview>,
    animation: Option<Res<AnimationEditorState>>,
    binding: Option<Res<WeightBinding>>,
    mut motion: Option<ResMut<AnimationPreviewRuntime>>,
    targets: Res<BoneTargets>,
    pointer: ViewportPointer,
    readback: BoneReadback,
) {
    let Some(motion) = motion.as_deref_mut() else { return };
    motion.dependent_skeleton = None;
    let dependency = (|| {
        if sidebar.right != EditorRightSidebarTab::Weights || !gate.open(&editor)
            || readback.optimization.as_ref().is_none_or(|value| !value.is_enabled()) || !motion.applying
        { return None; }
        let session = state.session.as_ref().filter(|session| session.show_skeleton && !session.stale && target.visible(session)
            && target.projection_ready(session) && !super::systems::source_conflict(animation.as_deref(), session))?;
        let (animation, binding) = (animation.as_deref()?, binding.as_deref()?);
        if !animation.weight_motion_active() || motion.binding_revision != binding.revision { return None; }
        if !target.pose_projection_ready(&session.source, binding) { return None; }
        let hierarchy = preview.hierarchy_ticket(readback.hierarchy.as_deref())?;
        let pose = motion.pose.as_ref()?.clone();
        if !animation.current().is_some_and(|current| pose.matches_session(current)) { return None; }
        let root = binding.banks[1 - motion.front].root?;
        // 没有完整图元目录时先让原动画运行，目录就绪后再启用共同发布。
        preview.pose_parts(&session.key, root)?;
        if !preview.surface_entities(&session.key, session.surface, root).any(|entity| readback.skins.contains(entity)) {
            return None;
        }
        let view = pointer.current_frame(target.host())?;
        let matches = |frame: &BoneFrame| {
            frame.hierarchy == Some(hierarchy) && frame.hierarchy_current(&preview, readback.hierarchy.as_deref())
                && frame.visible_root == root && frame.binding_revision == Some(binding.revision)
                && frame.camera_entity == view.camera_entity && frame.visual_current(session, view.camera, Some(&pose))
                && readback.skins.get(frame.skin).is_ok_and(|(_, skin, _)| skin.last_changed() == frame.skin_revision)
                && readback.trees.get(root).is_ok_and(|(tree, world)| tree.last_changed() == frame.tree_revision
                    && world.to_matrix() == frame.root_world)
        };
        // 发现真实映射不符后释放发布门，避免坏模型让时间轴永久停住。
        if targets.failed.as_ref().is_some_and(matches) { return None; }
        let ready = targets.candidate.as_ref().is_some_and(|candidate| candidate.staged && matches(&candidate.frame));
        Some(PoseDependency { pose: Arc::downgrade(&pose), binding_revision: binding.revision, root, ready })
    })();
    motion.dependent_skeleton = dependency;
}

fn draw(
    mut commands: Commands,
    target: Target,
    gate: Gate,
    editor: Res<WeightHost>,
    sidebar: Res<SceneEditorSidebarState>,
    state: Res<WeightEditor>,
    preview: Res<WeightPreview>,
    animation: Option<Res<AnimationEditorState>>,
    motion: Option<Res<AnimationPreviewRuntime>>,
    binding: Option<Res<WeightBinding>>,
    readback: BoneReadback,
    pointer: ViewportPointer,
    mut assets: Option<ResMut<Assets<GizmoAsset>>>,
    mut targets: ResMut<BoneTargets>,
) {
    targets.buffers.maintain(&mut commands);
    targets.reap_invalid_pick();
    let frames = (|| {
        if sidebar.right != EditorRightSidebarTab::Weights || !gate.open(&editor)
            || readback.optimization.as_ref().is_none_or(|value| !value.is_enabled()) { return None; }
        let session = state.session.as_ref().filter(|session| session.show_skeleton && !session.stale
            && target.visible(session) && target.matches(&session.key) && target.projection_ready(session)
            && !super::systems::source_conflict(animation.as_deref(), session))?;
        let hierarchy = preview.hierarchy_ticket(readback.hierarchy.as_deref())?;
        let view = pointer.frame(target.host())?;
        let make_frame = |visible_root, pose: Option<Arc<Pose>>, embedded, revision, visible: bool| {
            let (skin_entity, skin, _) = preview.surface_entities(&session.key, session.surface, visible_root)
                .filter_map(|entity| readback.skins.get(entity).ok())
                .find(|(_, skin, visibility)| (!visible || visibility.get())
                    && skin.joints.len() == session.doc.surface(session.surface).skin.joints.len())?;
            let (tree, root_world) = readback.trees.get(visible_root).ok()?;
            Some(BoneFrame { root: session.owner.root, visible_root, generation: session.owner.generation, tab: session.key.tab,
                surface: session.surface, selected: session.joint, skin: skin_entity, skin_revision: skin.last_changed(),
                tree_revision: tree.last_changed(), hierarchy: Some(hierarchy), binding_revision: revision, root_world: root_world.to_matrix(),
                camera_entity: view.camera_entity, camera: view.camera, camera_origin: view.transform.translation(),
                camera_forward: *view.transform.forward(), document: session.doc.clone(), source: session.source.clone(),
                locks: session.current_locks().clone(), pose, embedded })
        };
        let moving = animation.as_deref().is_some_and(AnimationEditorState::weight_motion_active);
        if !moving { return Some((make_frame(session.owner.root, None, false, None, true)?, None)); }
        let (animation, motion, binding) = (animation.as_deref()?, motion.as_deref()?, binding.as_deref()?);
        if !target.pose_projection_ready(&session.source, binding) { return None; }
        let (_, root) = motion.displayed_weight_frame(animation, binding, &session.key.path)?;
        let pose = motion.published_pose.as_ref()?;
        pose.model_matrices(binding.embedded())?;
        let shown = make_frame(root, Some(pose.clone()), binding.embedded(), Some(binding.revision), true)?;
        let upcoming = if motion.applying && motion.binding_revision == binding.revision {
            motion.pose.as_ref().filter(|pose| {
                let total = pose.model_local.as_ref().map_or(pose.local.len(), Vec::len);
                motion.cursor == total && pose.model_matrices(binding.embedded()).is_some()
                    && animation.current().is_some_and(|current| pose.matches_session(current))
            }).and_then(|pose| binding.banks[1 - motion.front].root.and_then(|root|
                make_frame(root, Some(pose.clone()), binding.embedded(), Some(binding.revision), false)))
        } else { None };
        Some((shown, upcoming))
    })();
    let Some((shown, upcoming)) = frames else { targets.clear(&mut commands); return; };
    // 模型在本帧发布隐藏 bank 后，已登记好的同姿态骨架在渲染前切到相同的层。
    if targets.candidate.as_ref().is_some_and(|candidate| candidate.staged && candidate.frame.same(&shown)) {
        let candidate = targets.candidate.take().expect("已核对完整候选");
        targets.buffers.publish(&mut commands, shown.camera_entity, LAYERS);
        targets.frame = Some(candidate.frame);
        targets.glyphs = candidate.glyphs;
        targets.invalidate_pick();
    }
    if targets.frame.as_ref().is_some_and(|frame| !frame.same(&shown)) {
        targets.frame = None;
        targets.invalidate_pick();
        targets.buffers.clear(&mut commands, LAYERS);
    }
    let front_ready = targets.frame.as_ref().is_some_and(|frame| frame.same(&shown));
    let wanted = if front_ready { upcoming.unwrap_or(shown) } else { shown };
    if targets.candidate.as_ref().is_some_and(|candidate| !candidate.frame.same(&wanted)) {
        targets.buffers.discard_candidate();
        if let Some(candidate) = targets.candidate.take() {
            AsyncComputeTaskPool::get().spawn(async move { drop(candidate); }).detach();
        }
    }
    if let Some(build) = &targets.build && !build.frame.same(&wanted) {
        build.cancel.store(true, Ordering::Release);
    }
    if let Some(build) = &mut targets.build && let Some(result) = check_ready(&mut build.task) {
        targets.build = None;
        if let Some(candidate) = result {
            if candidate.frame.same(&wanted) { targets.candidate = Some(candidate); }
            else { AsyncComputeTaskPool::get().spawn(async move { drop(candidate); }).detach(); }
        }
    }
    if let Some(mut candidate) = targets.candidate.take() {
        if !candidate.staged && let Some(assets) = assets.as_deref_mut() {
            candidate.staged = targets.buffers.stage::<WeightSkeleton>(
                &mut commands, assets, &mut candidate.batches, LAYERS);
        }
        if candidate.staged && candidate.frame.same(&wanted) && !front_ready {
            targets.buffers.publish(&mut commands, wanted.camera_entity, LAYERS);
            targets.frame = Some(candidate.frame);
            targets.glyphs = candidate.glyphs;
        } else { targets.candidate = Some(candidate); }
    }
    if targets.frame.as_ref().is_none_or(|frame| !frame.same(&wanted))
        && targets.build.is_none() && targets.candidate.is_none()
        && targets.failed.as_ref().is_none_or(|failed| !failed.same(&wanted))
    {
        if targets.proof.as_ref().is_none_or(|proof| !proof.frame.same(&wanted)) {
            targets.proof = Some(MappingProof { frame: wanted.clone(), cursor: 0 });
        }
        let result = targets.proof.as_mut().expect("已登记目标凭据")
            .advance(&readback, |node| target.preview.model.as_ref()
                .and_then(|model| model.scene_nodes.get(&node)).map(|node| node.entity), binding.as_deref());
        match result {
            Ok(true) => {
                targets.proof = None;
                let cancel = Arc::new(AtomicBool::new(false));
                let worker_cancel = cancel.clone();
                let frame = wanted.clone();
                let task = AsyncComputeTaskPool::get().spawn(async move { build(frame, &worker_cancel) });
                targets.build = Some(Build { frame: wanted, cancel, task });
            }
            Ok(false) => {}
            Err(()) => { targets.proof = None; targets.failed = Some(wanted); }
        }
    }
}

#[cfg(feature = "validation")]
pub fn draw_diagnostic(world: &World) -> serde_json::Value {
    let targets = world.resource::<BoneTargets>();
    let preview = world.resource::<WeightPreview>();
    let camera = targets.buffers.camera();
    let describe = |frame: &BoneFrame| serde_json::json!({
        "root": format!("{:?}", frame.visible_root), "skin": format!("{:?}", frame.skin),
        "surface": frame.surface, "joint": frame.selected, "pose": frame.pose.is_some()
    });
    serde_json::json!({
        "hierarchy": preview.hierarchy_current(world.get_resource()),
        "camera": format!("{camera:?}"),
        "layers": camera.and_then(|camera| world.get::<RenderLayers>(camera)).map(|layers| format!("{layers:?}")),
        "frame": targets.frame.as_ref().map(describe), "failed": targets.failed.as_ref().map(describe),
        "proof": targets.proof.as_ref().map(|proof| proof.cursor),
        "building": targets.build.is_some(), "staging": targets.candidate.is_some(),
        "render_visible": world.resource::<feathrise_editor_animation_model::media::AssetPreviewState>().render_visible
    })
}

#[cfg(feature = "validation")]
fn validation_targets(world: &World) -> Option<(&BoneTargets, &BoneFrame, &Session)> {
    let targets = world.get_resource::<BoneTargets>()?;
    let session = world.get_resource::<WeightEditor>()?.session.as_ref()?;
    let frame = targets.frame.as_ref()?;
    frame.current(session, frame.camera, frame.pose.as_ref()).then_some((targets, frame, session))
}

#[cfg(feature = "validation")]
pub fn joint_point(world: &World, joint: usize) -> Option<Vec2> {
    let (targets, frame, _) = validation_targets(world)?;
    let glyph = *targets.glyphs.get(joint)?;
    Some(glyph?.screen / (frame.camera.size * frame.camera.inverse_scale))
}

#[cfg(feature = "validation")]
pub fn bone_point(world: &World, child: usize) -> Option<Vec2> {
    let (targets, frame, session) = validation_targets(world)?;
    let parent = session.doc.surface(frame.surface).skin.joints.get(child)?.parent?;
    let [a, b, c] = targets.glyphs.get(parent)?.as_ref()?.screen_bone_to(*targets.glyphs.get(child)?.as_ref()?)?;
    Some((a + b + c) / (3.0 * frame.camera.size * frame.camera.inverse_scale))
}

#[cfg(feature = "validation")]
fn visible_assets(world: &World) -> Vec<(&Gizmo, &GizmoAsset)> {
    let Some(targets) = world.get_resource::<BoneTargets>() else { return Vec::new() };
    let Some(camera) = targets.buffers.camera() else { return Vec::new() };
    let Some(camera_layers) = world.get::<RenderLayers>(camera) else { return Vec::new() };
    let Some(assets) = world.get_resource::<Assets<GizmoAsset>>() else { return Vec::new() };
    world.iter_entities().filter_map(|entity| {
        if !entity.contains::<WeightSkeleton>() || !entity.get::<RenderLayers>()?.intersects(camera_layers) { return None; }
        let gizmo = entity.get::<Gizmo>()?;
        Some((gizmo, assets.get(&gizmo.handle)?))
    }).collect()
}

#[cfg(feature = "validation")]
pub fn submitted(world: &World) -> bool {
    visible_assets(world).iter().any(|(gizmo, asset)|
        gizmo.line_config.width == feathrise_editor_animation_model::skeleton::SELECTED_LINE_WIDTH && has_lines(asset))
}

#[cfg(feature = "validation")]
pub fn joint_markers(world: &World) -> usize {
    visible_assets(world).iter().map(|(_, asset)| asset.buffer().buffer().strip_positions
        .split(|point| !point.is_finite()).filter(|strip| strip.len() == 5).count()).sum()
}

#[cfg(feature = "validation")]
pub fn lock_markers(world: &World) -> usize {
    visible_assets(world).iter().map(|(_, asset)| asset.buffer().buffer().list_positions.len()
        / (2 * (LOCK_BODY.len() + LOCK_SHACKLE.len() - 2))).sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::system::{IntoSystem, System, SystemState};

    #[test]
    fn skeleton_draw_initializes_with_shared_viewport_queries() {
        let mut world = World::new();
        IntoSystem::into_system(draw).initialize(&mut world);
        IntoSystem::into_system(announce).initialize(&mut world);
        IntoSystem::into_system(poll_pick).initialize(&mut world);
    }

    fn test_frame(world: &mut World, session: &Session, motion: &AnimationPreviewRuntime,
        binding: &WeightBinding, mesh: Entity) -> BoneFrame {
        let root = session.owner.root;
        let camera_entity = world.spawn_empty().id();
        let transform = GlobalTransform::from(Transform::from_xyz(0.0, 0.0, 10.0));
        let camera = MoveCamera::from_projection(&Projection::default(), &transform, Vec2::splat(800.0), 1.0).unwrap();
        let skin_revision = world.entity(mesh).get_ref::<SkinnedMesh>().unwrap().last_changed();
        let tree_revision = world.entity(root).get_ref::<TransformTreeChanged>().unwrap().last_changed();
        BoneFrame { root, visible_root: root, generation: session.owner.generation, tab: session.key.tab,
            surface: session.surface, selected: session.joint, skin: mesh, skin_revision, tree_revision,
            hierarchy: None, binding_revision: Some(binding.revision), root_world: world.get::<GlobalTransform>(root).unwrap().to_matrix(),
            camera_entity, camera, camera_origin: transform.translation(), camera_forward: *transform.forward(),
            document: session.doc.clone(), source: session.source.clone(), locks: session.current_locks().clone(),
            pose: motion.published_pose.clone(), embedded: true }
    }

    #[test]
    fn bone_collection_solo_filters_model_joints_without_affecting_weight_lock() {
        use feathrise_editor_mesh_projection_model::test_glb::glb;
        use serde_json::json;
        let (mut world, session, motion, binding, _, mesh) = super::super::posed::tests::large_capture();
        let frame = test_frame(&mut world, &session, &motion, &binding, mesh);
        let joints = &frame.document.surface(frame.surface).skin.joints;
        let nodes: Vec<_> = joints.iter().map(|joint| json!({"translation":joint.rest.to_array()})).collect();
        let indices: Vec<_> = joints.iter().map(|joint| joint.node).collect();
        let bytes = glb(json!({
            "asset":{"version":"2.0"}, "scene":0, "scenes":[{"nodes":indices}], "nodes":nodes,
            "skins":[{"joints":indices}],
            "extras":{"feathriseBoneCollections":{"solo":0, "groups":[
                {"name":"Arm", "nodes":[1], "color":[35,140,90], "visible":true, "locked":true}
            ]}}
        }));
        let source = AnimationDocument::from_glb_bytes(frame.source.source_path(), bytes).unwrap();
        let solo = BoneFrame { source: Arc::new(source), ..frame.clone() };
        assert!(!frame.same(&solo));
        assert!(!solo.visual_current(&session, frame.camera, frame.pose.as_ref()));
        let prepared = build(solo, &AtomicBool::new(false)).unwrap();
        assert_eq!(prepared.glyphs.len(), joints.len());
        assert_eq!(prepared.glyphs.iter().flatten().count(), 1);
        let cursor = prepared.glyphs[1].unwrap().screen;
        assert_eq!(pick_glyph(&prepared.glyphs, joints, &prepared.frame, cursor), Some(1));
        assert_eq!(prepared.batches.len(), 1);
        let data = prepared.batches[0][0].buffer().buffer();
        assert!(data.strip_colors.contains(&LinearRgba::from(Color::srgb_u8(35, 140, 90))));
        assert!(data.list_positions.is_empty());
    }

    #[test]
    fn large_skeleton_checks_all_nodes_before_staging_and_rejects_new_camera_or_instance() {
        let (mut world, session, motion, mut binding, _, mesh) = super::super::posed::tests::large_capture();
        let root = session.owner.root;
        binding.banks[0].root = Some(root);
        let frame = test_frame(&mut world, &session, &motion, &binding, mesh);
        let mut system = SystemState::<BoneReadback>::new(&mut world);
        let readback = system.get(&world).unwrap();
        let mut proof = MappingProof { frame: frame.clone(), cursor: 0 };
        assert!(!proof.advance(&readback, |_| None, Some(&binding)).unwrap());
        assert_eq!(proof.cursor, JOINTS_PER_BATCH);
        assert!(proof.advance(&readback, |_| None, Some(&binding)).unwrap());
        let prepared = build(frame.clone(), &AtomicBool::new(false)).unwrap();
        assert!(prepared.batches.len() > 1, "300 关节必须跨批次完整登记");
        let world_from_model = Mat4::from_scale_rotation_translation(Vec3::new(0.5, 1.2, 2.0),
            Quat::from_rotation_y(0.45), Vec3::new(0.2, 0.3, -1.0));
        let rest = BoneFrame { root_world: world_from_model, pose: None, ..frame.clone() };
        let joint = &rest.document.surface(rest.surface).skin.joints[1];
        let expected = world_from_model.transform_point3(joint.rest);
        assert_eq!(rest.joint_origin(joint), Some(expected));
        let placed = build(rest, &AtomicBool::new(false)).unwrap();
        assert!(placed.glyphs[1].unwrap().origin.abs_diff_eq(expected, 0.0001));
        let mut moved_camera = frame.clone();
        moved_camera.camera_entity = Entity::PLACEHOLDER;
        assert!(!frame.same(&moved_camera));
        let mut changed_root = frame.clone();
        changed_root.visible_root = Entity::PLACEHOLDER;
        assert!(!frame.same(&changed_root));
        assert!(frame.display_current(&readback));
        drop(readback);
        // 后台拾取期间，本帧关节树传播变化必须撤销旧命中。
        world.increment_change_tick();
        world.get_mut::<TransformTreeChanged>(root).unwrap().set_changed();
        let readback = system.get(&world).unwrap();
        assert!(!frame.display_current(&readback));
        let mut refreshed = frame.clone();
        refreshed.tree_revision = readback.trees.get(root).unwrap().0.last_changed();
        assert!(refreshed.display_current(&readback));
        drop(readback);
        world.increment_change_tick();
        world.get_mut::<SkinnedMesh>(mesh).unwrap().joints.swap(0, 1);
        assert!(!refreshed.display_current(&system.get(&world).unwrap()));

        // 失效任务仍占唯一槽；真正结束后只回收结果，不能把过期命中交给新画面。
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        let task = AsyncComputeTaskPool::get_or_init(Default::default).spawn(async move { receiver.recv().ok() });
        let mut targets = BoneTargets { frame: Some(frame.clone()), pick: Some(Pick { frame, valid: true, task }), ..default() };
        assert!(targets.poll_pick(|_| false).is_none());
        assert!(targets.picking());
        sender.send(299).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while targets.picking() {
            assert!(targets.poll_pick(|_| true).is_none());
            assert!(std::time::Instant::now() < deadline, "失效拾取任务未完成");
            std::thread::yield_now();
        }
    }

    #[test]
    fn bone_pick_rejects_reparented_ancestor_even_after_a_new_watch_is_ready() {
        use feathrise_editor_mesh_projection_model::instance_scan::{begin_weight_hierarchy_watch, end_weight_hierarchy_watch,
            HierarchyWatch};
        use feathrise_editor_mesh_projection::test_glb::install_hierarchy_watch;

        let (mut world, session, motion, binding, _, mesh) = super::super::posed::tests::large_capture();
        let root = session.owner.root;
        let node = world.spawn(ChildOf(root)).id();
        world.entity_mut(mesh).insert(ChildOf(node));
        install_hierarchy_watch(&mut world);
        let ticket = begin_weight_hierarchy_watch(&mut world).unwrap();
        {
            let mut watch = world.resource_mut::<HierarchyWatch>();
            for entity in [root, node, mesh] { assert!(watch.watch_weight_ancestor(ticket, entity)); }
            assert!(watch.watch_weight_primitive(ticket, mesh));
        }
        let mut preview = WeightPreview::with_test_hierarchy(ticket);
        let mut frame = test_frame(&mut world, &session, &motion, &binding, mesh);
        frame.hierarchy = Some(ticket);
        assert!(frame.hierarchy_current(&preview, world.get_resource::<HierarchyWatch>()));
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        let task = AsyncComputeTaskPool::get_or_init(Default::default).spawn(async move { receiver.recv().ok() });
        let mut targets = BoneTargets { frame: Some(frame.clone()), pick: Some(Pick { frame: frame.clone(), valid: true, task }), ..default() };
        assert!(targets.poll_pick(|frame| frame.hierarchy_current(&preview, world.get_resource::<HierarchyWatch>())).is_none());

        let other = world.spawn_empty().id();
        world.entity_mut(node).insert(ChildOf(other));
        assert!(!frame.hierarchy_current(&preview, world.get_resource::<HierarchyWatch>()));
        assert!(targets.poll_pick(|frame| frame.hierarchy_current(&preview, world.get_resource::<HierarchyWatch>())).is_none());
        assert!(end_weight_hierarchy_watch(&mut world, ticket));
        let next = begin_weight_hierarchy_watch(&mut world).unwrap();
        preview = WeightPreview::with_test_hierarchy(next);
        assert!(!frame.hierarchy_current(&preview, world.get_resource::<HierarchyWatch>()), "新票据不能认领旧拾取");
        sender.send(1).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while targets.picking() {
            assert!(targets.poll_pick(|frame| frame.hierarchy_current(&preview, world.get_resource::<HierarchyWatch>())).is_none());
            assert!(std::time::Instant::now() < deadline, "已取消的骨骼拾取未结束");
            std::thread::yield_now();
        }
        assert!(end_weight_hierarchy_watch(&mut world, next));
    }
}
