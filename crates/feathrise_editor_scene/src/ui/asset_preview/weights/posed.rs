//! 从已显示的动作容器分批采集关节矩阵，后台按真实变形拾取原图元顶点。

#[cfg(test)]
#[path = "posed_chunks_tests.rs"]
mod chunk_tests;

use feathrise_editor_core::view_projection::ViewProjection;
use feathrise_editor_glb_model::weights::{Brush, FrozenSkinPose, Geometry, PoseSample, Selection};
use feathrise_editor_animation_model::preview::Pose;
use super::{
    super::{
        animation::{AnimationEditorState, AnimationPreviewRuntime, WeightBinding, WeightFrame},
        view_math::AssetPreviewView,
    },
    preview::WeightPreview,
    resources::{Reason, Session, WeightEditor},
    restore::SurfaceChunks,
    systems::{Target, queue_pose, retire},
};
use crate::ui::sidebars::{EditorRightSidebarTab, SceneEditorSidebarState};
use super::super::tree_eyes::AssetTreeEyes;
use bevy::{
    ecs::change_detection::Tick,
    mesh::skinning::{SkinnedMesh, SkinnedMeshInverseBindposes},
    prelude::*,
    transform::{StaticTransformOptimizations, components::TransformTreeChanged},
};
use std::{
    collections::BTreeMap,
    sync::{Arc, Weak},
};

// 采集只读当前显示容器。关节和刚性实例合计共享一个逐帧预算。
const MATRICES_PER_FRAME: usize = 256;

#[derive(Clone, Copy)]
pub(super) struct Bookmark {
    pub frame: WeightFrame,
    pub view: AssetPreviewView,
}

#[derive(Clone)]
pub(super) struct Gesture {
    pub bookmark: Bookmark,
    pub root: Entity,
    /// 弱身份不延长大型姿态数组的寿命，退役仍由动画后台回收。
    pub pose: Weak<Pose>,
    proof: Option<FrameProof>,
}

impl Gesture {
    pub(super) fn new(bookmark: Bookmark, root: Entity, pose: Weak<Pose>) -> Self {
        Self { bookmark, root, pose, proof: None }
    }

    /// 帧号相同也可能已发布了另一份姿态；完整比对容器和实际发布的姿态身份。
    pub fn current(&self, animation: &AnimationEditorState, motion: &AnimationPreviewRuntime,
        binding: &WeightBinding, path: &str) -> bool
    {
        motion.weight_pose_matches(animation, binding, path, self.bookmark.frame, self.root, &self.pose)
    }
}

pub(super) enum Captured {
    Problem(Selection),
    Paint { view: ViewProjection, dabs: Vec<Vec2>, brush: Brush },
}

impl Captured {
    fn visible(&self) -> bool {
        match self { Self::Problem(query) => query.visible, Self::Paint { brush, .. } => brush.visible_only }
    }
}

pub(super) enum Sampling {
    Motion(Capture),
    Rest(Rest),
}

pub(super) struct Rest {
    action: Captured,
    root: Entity,
    surface: usize,
    revision: u64,
    epoch: Option<u64>,
    next: usize,
    geometry: SurfaceChunks<PoseSample>,
    evidence: super::morph::Evidence,
}

impl Sampling {
    pub fn rest(session: &Session, action: Captured) -> Self {
        Self::Rest(Rest { action, root: session.owner.root, surface: session.surface,
            revision: session.weights_revision(), epoch: None, next: 0, geometry: Default::default(), evidence: default() })
    }

    pub fn evidence(&self) -> &super::morph::Evidence {
        match self { Self::Motion(m) => &m.evidence, Self::Rest(r) => &r.evidence }
    }
}

pub(super) struct Capture {
    evidence: super::morph::Evidence,
    gesture: Gesture,
    action: Captured,
    next: usize,
    epoch: Option<u64>,
    stamp: Option<FrameStamp>,
    pending: Option<PendingSkin>,
    selected: Option<SkinStamp>,
    skins: BTreeMap<usize, CapturedSkin>,
    geometry: SurfaceChunks<PoseSample>,
}

#[derive(Clone, Copy, PartialEq)]
struct FrameStamp {
    tree: Tick,
    inverse_assets: Tick,
    binding: u64,
    visibility: u64,
    root_world: Mat4,
}

#[derive(Clone, Copy)]
struct SkinStamp {
    entity: Entity,
    revision: Tick,
    inverse: AssetId<SkinnedMeshInverseBindposes>,
    visibility: Option<(Tick, bool)>,
}

#[derive(Clone, Copy)]
struct FrameProof {
    frame: FrameStamp,
    selected: SkinStamp,
}

struct CapturedSkin {
    inverse: AssetId<SkinnedMeshInverseBindposes>,
    pose: Arc<FrozenSkinPose>,
}

struct PendingSkin {
    morph_weights: Option<Arc<[f32]>>,
    entity: Entity,
    surface: usize,
    revision: Tick,
    inverse: AssetId<SkinnedMeshInverseBindposes>,
    visibility: Option<(Tick, bool)>,
    cursor: usize,
}

impl Capture {
    pub fn new(gesture: Gesture, selection: Selection) -> Self {
        Self {
            evidence: default(),
            gesture,
            action: Captured::Problem(selection),
            next: 0,
            epoch: None,
            stamp: None,
            pending: None,
            selected: None,
            skins: BTreeMap::new(),
            geometry: SurfaceChunks::default(),
        }
    }

    pub fn paint(gesture: Gesture, view: ViewProjection, dabs: Vec<Vec2>, brush: Brush) -> Self {
        Self {
            evidence: default(),
            gesture, action: Captured::Paint { view, dabs, brush }, next: 0, epoch: None,
            stamp: None, pending: None, selected: None, skins: BTreeMap::new(), geometry: SurfaceChunks::default(),
        }
    }
}

#[derive(bevy::ecs::system::SystemParam)]
pub(super) struct Readback<'w, 's> {
    sampler: super::morph::Sampler<'w, 's>,
    transforms: Query<
        'w,
        's,
        (
            &'static GlobalTransform,
            Option<Ref<'static, SkinnedMesh>>,
            Option<Ref<'static, InheritedVisibility>>,
        ),
    >,
    trees: Query<'w, 's, (Ref<'static, TransformTreeChanged>, &'static GlobalTransform)>,
    optimization: Option<Res<'w, StaticTransformOptimizations>>,
    inverse_binds: Option<Res<'w, Assets<SkinnedMeshInverseBindposes>>>,
    eyes: Option<Res<'w, AssetTreeEyes>>,
    hierarchy: Option<Res<'w, crate::ui::mesh_projection::instance_scan::HierarchyWatch>>,
}

impl Readback<'_, '_> {
    pub(super) fn hierarchy_current(&self, draw: &WeightPreview) -> bool {
        draw.hierarchy_current(self.hierarchy.as_deref())
    }
    fn stamp(&self, root: Entity, binding: &WeightBinding) -> Option<FrameStamp> {
        if self.optimization.as_ref().is_none_or(|value| !value.is_enabled()) { return None; }
        let (tree, root_world) = self.trees.get(root).ok()?;
        Some(FrameStamp { tree: tree.last_changed(), inverse_assets: self.inverse_binds.as_ref()?.last_changed(),
            binding: binding.revision, visibility: self.eyes.as_ref()?.visibility_stamp()?, root_world: root_world.to_matrix() })
    }

    /// 任务回执只能采用仍在显示的容器、逆绑定及目标图元；检查发生在变换和显隐传播之后。
    pub(super) fn current(&self, gesture: &Gesture, binding: &WeightBinding) -> bool {
        let Some(proof) = gesture.proof else { return false };
        if self.stamp(gesture.root, binding) != Some(proof.frame) { return false; }
        let Ok((_, Some(skin), visibility)) = self.transforms.get(proof.selected.entity) else { return false };
        skin.last_changed() == proof.selected.revision && skin.inverse_bindposes.id() == proof.selected.inverse
            && visibility.map(|visibility| (visibility.last_changed(), visibility.get())) == proof.selected.visibility
    }

    /// 静置使用解码时共享的关节矩阵。场景中的刚性附件转回与画笔投影相同的模型空间。
    fn advance_rest(&self, rest: &mut Rest, session: &Session, target: &Target, draw: &WeightPreview)
        -> Result<bool, String>
    {
        if !self.hierarchy_current(draw) || session.owner.root != rest.root || session.surface != rest.surface
            || session.weights_revision() != rest.revision || !target.projection_ready(session) || session.stale {
            return Err("调权模型已切换".into());
        }
        let (epoch, parts) = draw.pose_parts(&session.key, rest.root).ok_or("模型图元尚未显示，请稍后重试")?;
        if rest.epoch.replace(epoch).is_some_and(|old| old != epoch) { return Err("模型已重新加载".into()); }
        if !self.sampler.confirmed(&mut rest.evidence)? { return Ok(false); }
        let end = (rest.next + MATRICES_PER_FRAME).min(parts.len());
        let model_from_world = target.world_from_model().inverse();
        for &(entity, part) in &parts[rest.next..end] {
            if !rest.action.visible() && part != Geometry::Skin(rest.surface) { continue; }
            let (global, _, visible) = self.transforms.get(entity).map_err(|_| "模型已经换代")?;
            if visible.is_some_and(|v| !v.get()) { continue; }
            let morph = session.doc.has_position_morph(part)
                .then(|| self.sampler.sample(&mut rest.evidence, entity)).transpose()?;
            let sample = match part {
                Geometry::Skin(surface) => {
                    let matrices = session.doc.rest_matrices(surface).ok_or("缺少静置蒙皮矩阵")?;
                    let draft = &session.drafts[surface];
                    let weights = if session.original { &draft.original } else { &draft.weights }.clone();
                    match morph {
                        Some(morph_weights) => PoseSample::SkinMorph { surface, matrices, weights, morph_weights },
                        None => PoseSample::Skin { surface, matrices, weights },
                    }
                }
                Geometry::Rigid(surface) => rigid_sample(surface, model_from_world * global.to_matrix(), morph),
            };
            rest.geometry.try_push(sample, MATRICES_PER_FRAME)?;
        }
        rest.next = end;
        Ok(self.sampler.confirmed(&mut rest.evidence)? && end == parts.len())
    }

    fn advance(
        &self,
        capture: &mut Capture,
        parts: &[(Entity, Geometry)],
        session: &Session,
        motion: &AnimationPreviewRuntime,
        binding: &WeightBinding,
    ) -> Result<bool, String> {
        if self.eyes.as_ref().is_some_and(|eyes| eyes.visibility_stamp().is_none()) {
            return if capture.stamp.is_some() { Err("模型显隐正在变化，请重新操作".into()) } else { Ok(false) };
        }
        // Bevy 的静态变换优化把后代变换变更汇总到根；关闭优化时不能伪造跨帧凭据。
        let stamp = self.stamp(capture.gesture.root, binding).ok_or("当前显示容器缺少变换版本凭据")?;
        let inverse_assets = self.inverse_binds.as_ref().ok_or("动作网格缺少逆绑定矩阵")?;
        if capture.stamp.replace(stamp).is_some_and(|previous| previous != stamp) {
            return Err("动作容器或逆绑定已变化，请重新操作".into());
        }
        let pose = motion.published_pose.as_ref().filter(|pose|
            std::ptr::eq(Arc::as_ptr(pose), capture.gesture.pose.as_ptr()))
            .ok_or("动作姿态已换代")?;
        let mut budget = MATRICES_PER_FRAME;
        while budget > 0 {
            if let Some(mut pending) = capture.pending.take() {
                let (_, skin, visibility) = self.transforms.get(pending.entity).map_err(|_| "动作网格已换代")?;
                let skin = skin.ok_or("动作网格缺少蒙皮组件")?;
                if skin.last_changed() != pending.revision || skin.inverse_bindposes.id() != pending.inverse
                    || visibility.as_ref().map(|visibility| (visibility.last_changed(), visibility.get())) != pending.visibility
                {
                    return Err("动作蒙皮或显隐已变化，请重新操作".into());
                }
                let source = session.doc.surface(pending.surface);
                let inverse = inverse_assets.get(&skin.inverse_bindposes).ok_or("动作网格缺少逆绑定矩阵")?;
                if skin.joints.is_empty() || skin.joints.len() != source.skin.joints.len() || inverse.len() != skin.joints.len()
                    || source.skin.inverse_bindposes.len() != skin.joints.len()
                {
                    return Err("动作容器关节与原蒙皮不匹配".into());
                }
                let end = pending.cursor.saturating_add(budget).min(skin.joints.len());
                for index in pending.cursor..end {
                    let joint = &source.skin.joints[index];
                    let entity = skin.joints[index];
                    if binding.model_node(motion.front, joint.node) != Some(entity)
                        || inverse[index] != source.skin.inverse_bindposes[index]
                    {
                        return Err("动作容器关节或逆绑定与原蒙皮不匹配".into());
                    }
                    let actual = self.transforms.get(entity).map_err(|_| "动作关节已换代")?.0.to_matrix();
                    let expected = stamp.root_world * *pose.model_matrices(binding.embedded())
                        .and_then(|world| world.get(joint.node)).ok_or("动作目标姿态缺少关节")?;
                    if !actual.abs_diff_eq(expected, 0.0001) {
                        return Err("动作关节与已显示姿态不一致".into());
                    }
                }
                budget -= end - pending.cursor;
                pending.cursor = end;
                if end != skin.joints.len() {
                    capture.pending = Some(pending);
                    return Ok(false);
                }
                let frozen = if let Some(cached) = capture.skins.get(&source.skin.index) { cached.pose.clone() } else {
                    // 实体姿态已逐批比对同一不可变 Pose；大矩阵数组交给原调权任务在后台生成。
                    let frozen = Arc::new(FrozenSkinPose { pose: capture.gesture.pose.clone(),
                        skin: Arc::downgrade(&source.skin), root_world: stamp.root_world, embedded: binding.embedded() });
                    capture.skins.insert(source.skin.index, CapturedSkin { inverse: pending.inverse, pose: frozen.clone() });
                    frozen
                };
                let weights = if session.original { session.drafts[pending.surface].original.clone() }
                    else { session.drafts[pending.surface].weights.clone() };
                if pending.surface == session.surface {
                    let selected = SkinStamp { entity: pending.entity, revision: pending.revision, inverse: pending.inverse,
                        visibility: pending.visibility };
                    if capture.selected.replace(selected).is_some() {
                        return Err("动作容器复用了当前蒙皮图元".into());
                    }
                }
                capture.geometry.try_push(PoseSample::FrozenSkin {
                    surface: pending.surface, pose: frozen, weights, morph_weights: pending.morph_weights,
                }, MATRICES_PER_FRAME)?;
                capture.next += 1;
                continue;
            }
            let Some(&(entity, geometry)) = parts.get(capture.next) else {
                return Ok(true);
            };
            let relevant = capture.action.visible() || geometry == Geometry::Skin(session.surface);
            if relevant {
                let (world, skin, visibility) =
                    self.transforms.get(entity).map_err(|_| "动作网格已换代")?;
                if visibility.as_ref().is_none_or(|visibility| visibility.get()) {
                    let morph_weights = session.doc.has_position_morph(geometry)
                        .then(|| self.sampler.sample(&mut capture.evidence, entity)).transpose()?;
                    match geometry {
                        Geometry::Skin(surface) => {
                            let source = session.doc.surface(surface);
                            let skin = skin.ok_or("动作网格缺少蒙皮组件")?;
                            let cached = capture.skins.get(&source.skin.index);
                            if cached.is_some_and(|cached| cached.inverse != skin.inverse_bindposes.id()) {
                                return Err("动作容器中的同一蒙皮绑定不一致".into());
                            }
                            // 每帧只核对一批真实关节；整套完成前不发布或启动编辑任务。
                            capture.pending = Some(PendingSkin { entity, surface, morph_weights, revision: skin.last_changed(),
                                inverse: skin.inverse_bindposes.id(), cursor: 0,
                                visibility: visibility.as_ref().map(|visibility| (visibility.last_changed(), visibility.get())) });
                            continue;
                        }
                        Geometry::Rigid(index) => capture
                            .geometry
                            .try_push(rigid_sample(index, world.to_matrix(), morph_weights), MATRICES_PER_FRAME)?,
                    }
                }
            }
            capture.next += 1;
            budget -= 1;
        }
        Ok(capture.next == parts.len())
    }
}

fn rigid_sample(surface: usize, world: Mat4, morph: Option<Arc<[f32]>>) -> PoseSample {
    match morph {
        Some(weights) => PoseSample::RigidMorph { surface, world, weights },
        None => PoseSample::Rigid(surface, world),
    }
}

pub(super) fn capture(
    mut state: ResMut<WeightEditor>,
    target: Target,
    sidebar: Res<SceneEditorSidebarState>,
    animation: Option<Res<AnimationEditorState>>,
    motion: Option<Res<AnimationPreviewRuntime>>,
    binding: Option<Res<WeightBinding>>,
    draw: Res<WeightPreview>,
    readback: Readback,
    mut retirement: Option<ResMut<crate::authoring::AuthoringRetirement>>,
) {
    let mut capture = match state.capture.take() {
        None => return,
        Some(Sampling::Motion(motion)) => motion,
        Some(Sampling::Rest(mut rest)) => {
            let paint = matches!(rest.action, Captured::Paint { .. });
            let result = state.session.as_ref().filter(|s| target.matches(&s.key)
                && !super::systems::source_conflict(animation.as_deref(), s)
                && !animation.as_deref().is_some_and(AnimationEditorState::weight_motion_active)
                && if paint { state.stroke.as_ref().is_some_and(|stroke| !stroke.cancelled) }
                    else { sidebar.right == EditorRightSidebarTab::Weights })
                .ok_or_else(|| "静置模型已切换或操作已取消".to_owned())
                .and_then(|session| readback.advance_rest(&mut rest, session, &target, &draw));
            match result {
                Ok(false) => state.capture = Some(Sampling::Rest(rest)),
                Ok(true) => {
                    let reason = if paint { Reason::Stroke } else { Reason::Display };
                    if !queue_pose(&mut state, rest.action, rest.geometry, reason, retirement.as_deref_mut())
                        && let Some(stroke) = &mut state.stroke { stroke.cancelled = true; }
                }
                Err(error) => {
                    if let Some(stroke) = &mut state.stroke { stroke.cancelled = true; stroke.dabs.clear(); }
                    state.notice = state.stroke_error(error);
                    state.bump();
                    retire(rest, retirement.as_deref_mut());
                }
            }
            return;
        }
    };
    let result = (|| {
        let session = state
            .session
            .as_ref()
            .filter(|session| target.matches(&session.key) && !session.stale
                && target.projection_ready(session) && !super::systems::source_conflict(animation.as_deref(), session))
            .ok_or("调权模型已切换")?;
        let (Some(animation), Some(motion), Some(binding)) =
            (animation.as_deref(), motion.as_deref(), binding.as_deref())
        else {
            return Err("当前工程动作已经结束".into());
        };
        if matches!(capture.action, Captured::Paint { .. })
            && state.stroke.as_ref().is_some_and(|stroke| stroke.cancelled_by_user)
        { return Err("权重姿态采样已取消".into()); }
        let stroke = state.stroke.as_ref().filter(|stroke| !stroke.cancelled
            && stroke.surface == session.surface && stroke.brush.joint == session.joint
            && std::ptr::eq(stroke.document.as_ptr(), Arc::as_ptr(&session.doc))
            && stroke.matches_pose(&capture.gesture));
        // 只有已经松手的同一笔画允许在侧栏隐藏后继续；点选和未确认笔画仍要求当前页面。
        let confirmed = matches!(capture.action, Captured::Paint { .. })
            && stroke.is_some_and(|stroke| stroke.released);
        if (sidebar.right != EditorRightSidebarTab::Weights && !confirmed)
            || !capture.gesture.current(animation, motion, binding, &session.key.path)
            || !target.pose_projection_ready(&session.source, binding)
            || matches!(capture.action, Captured::Paint { .. }) && stroke.is_none()
        {
            return Err("动作帧已切换，请重新操作".into());
        }
        if !readback.hierarchy_current(&draw) {
            return Err("动作容器层级已变化，请重新操作".into());
        }
        let Some((epoch, parts)) = draw.pose_parts(&session.key, capture.gesture.root) else {
            return Ok(false);
        };
        if capture
            .epoch
            .replace(epoch)
            .is_some_and(|previous| previous != epoch)
        {
            return Err("动作网格已重新加载，请重新操作".into());
        }
        if !readback.sampler.confirmed(&mut capture.evidence)? { return Ok(false); }
        let complete = readback.advance(&mut capture, parts, session, motion, binding)?;
        Ok(readback.sampler.confirmed(&mut capture.evidence)? && complete)
    })();
    match result {
        Ok(true) => {
            let epoch = capture.epoch.expect("已完成的姿态采集有显示代次");
            let (Some(frame), Some(selected)) = (capture.stamp, capture.selected) else {
                state.notice = "动作容器没有当前可见蒙皮图元".into();
                state.bump();
                retire(capture, retirement.as_deref_mut());
                return;
            };
            capture.gesture.proof = Some(FrameProof { frame, selected });
            let reason = match &capture.action {
                Captured::Problem(_) => Reason::Problem(capture.gesture.clone(), epoch),
                Captured::Paint { .. } => Reason::PosedStroke(capture.gesture.clone(), epoch),
            };
            let Capture { action, geometry, skins, .. } = capture;
            if !skins.is_empty() { retire(skins, retirement.as_deref_mut()); }
            if !queue_pose(&mut state, action, geometry, reason, retirement.as_deref_mut()) {
                if let Some(stroke) = state.stroke.as_mut() { stroke.cancelled = true; }
                state.notice = "权重任务已换代，姿态采样未采用".into();
                state.bump();
            }
        }
        Ok(false) => state.capture = Some(Sampling::Motion(capture)),
        Err(error) => {
            if matches!(capture.action, Captured::Paint { .. })
                && let Some(stroke) = state.stroke.as_mut()
            {
                // 之前批次也属于这一笔；姿态失效时由原撤销路径整体回滚。
                stroke.cancelled = true;
                stroke.dabs.clear();
            }
            state.notice = state.stroke_error(error);
            state.bump();
            retire(capture, retirement.as_deref_mut());
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use bevy::{ecs::system::SystemState, mesh::morph::{MeshMorphWeights, MorphWeights}};
    use feathrise_editor_animation_model::{
        data::AnimationDocument,
        media::AssetPreviewModelBounds,
        resources::{Edit, ModelEditOwner, Session as AnimationSession},
        types::{BindingIdentity, ModelBank, SkeletonMapping},
    };
    use feathrise_editor_glb_model::weights::{EditRequest, Joint, Prepared, Skin, SurfaceInfo, VertexWeights, WeightDocument};
    use std::{path::Path, sync::atomic::AtomicBool};

    struct TestDocument { surface: SurfaceInfo, position_morph: Option<Geometry> }
    impl WeightDocument for TestDocument {
        fn surface_count(&self) -> usize { 1 }
        fn surface(&self, _: usize) -> &SurfaceInfo { &self.surface }
        fn rigid_count(&self) -> usize { (self.position_morph == Some(Geometry::Rigid(0))) as usize }
        fn rigid_primitive(&self, _: usize) -> (usize, usize) { (1, 0) }
        fn has_position_morph(&self, geometry: Geometry) -> bool { self.position_morph == Some(geometry) }
        fn rest_positions(&self, _: usize) -> &[Vec3] { &[] }
        fn rest_visible(&self, _: Ray3d, _: Vec3, _: f32) -> bool { false }
        fn prepare(&self, _: EditRequest, _: &AtomicBool) -> Result<Prepared, String> { unreachable!() }
        fn encode_bytes(&self, _: &[Arc<[VertexWeights]>], _: &AtomicBool) -> Result<Arc<Vec<u8>>, String> { unreachable!() }
    }

    /// 使用真实 ECS 组件、姿态和蒙皮映射，检查采集游标与迟到失效，而非复制采集算法。
    pub(crate) fn large_capture() -> (World, Session, AnimationPreviewRuntime, WeightBinding, Capture, Entity) {
        capture_with_position_morph(None)
    }

    fn capture_with_position_morph(position_morph: Option<Geometry>)
        -> (World, Session, AnimationPreviewRuntime, WeightBinding, Capture, Entity)
    {
        let mut json = br#"{"asset":{"version":"2.0"},"scenes":[{"nodes":[0]}],"nodes":[{}]}"#.to_vec();
        json.resize(json.len().next_multiple_of(4), b' ');
        let mut bytes = b"glTF".to_vec();
        bytes.extend(2_u32.to_le_bytes());
        bytes.extend((20_u32 + json.len() as u32).to_le_bytes());
        bytes.extend((json.len() as u32).to_le_bytes());
        bytes.extend(b"JSON");
        bytes.extend(json);
        let path = Path::new("fixture.glb");
        let mut document = AnimationDocument::from_glb_bytes(path, bytes).unwrap();
        Edit::AppendClip(Arc::new(document.create_clip().unwrap())).apply(&mut document, true).unwrap();
        let mut animation = AnimationEditorState { active: Some(path.to_owned()), visible: true, embedded_motion: true, ..default() };
        animation.sessions.insert(path.to_owned(), AnimationSession::new(document));
        let document = animation.document_snapshot().unwrap();
        let mut world = World::new();
        world.init_resource::<Assets<SkinnedMeshInverseBindposes>>();
        world.init_resource::<StaticTransformOptimizations>();
        world.init_resource::<AssetTreeEyes>();
        let root = world.spawn((GlobalTransform::IDENTITY, TransformTreeChanged)).id();
        let mut entities = Vec::new();
        let mut joints = Vec::new();
        let mut matrices = Vec::new();
        for node in 0..300 {
            let transform = Transform::from_xyz(node as f32 * 0.01, 0.0, 0.0);
            entities.push(world.spawn(GlobalTransform::from(transform)).id());
            joints.push(Joint { node, name: format!("bone{node}"), parent: None, opposite: None, rest: transform.translation });
            matrices.push(transform.to_matrix());
        }
        let inverse = vec![Mat4::IDENTITY; joints.len()];
        let handle = world.resource_mut::<Assets<SkinnedMeshInverseBindposes>>()
            .add(SkinnedMeshInverseBindposes::from(inverse.clone()));
        let mesh = world.spawn((GlobalTransform::IDENTITY, InheritedVisibility::VISIBLE,
            SkinnedMesh { inverse_bindposes: handle, joints: entities.clone() })).id();
        let skin = Arc::new(Skin { index: 0, joints, inverse_bindposes: inverse, mirror: None });
        let doc = Arc::new(TestDocument { position_morph, surface: SurfaceInfo { node: 0, mesh: 0, primitive: 0,
            name: "mesh".into(), skin,
            original: vec![VertexWeights { joints: [0; 4], weights: [1.0, 0.0, 0.0, 0.0] }].into() } });
        let key = super::super::resources::Key { root: Default::default(), path: "fixture.glb".into(), tab: 1 };
        let session = Session::new(key, Handle::default(), doc, document.clone(), ModelEditOwner { tab: 1, root, generation: 1 });
        let pose = Arc::new(Pose { document: Arc::downgrade(&document), clip: 0, draft: None, time: 0.0,
            local: Vec::new(), materials: Default::default(), morph_weights: default(), model_local: None, world: matrices, model_world: None, skeleton: Arc::from([]),
            bounds: AssetPreviewModelBounds { minimum: Vec3::ZERO, maximum: Vec3::ONE } });
        let motion = AnimationPreviewRuntime { published_pose: Some(pose.clone()), ..default() };
        let mut binding = WeightBinding::default();
        binding.identity = Some(BindingIdentity { source: path.to_owned(), revision: animation.source_revision(),
            request: animation.model_binding_revision, model: "fixture.glb".into(), retarget: false, target: None, embedded_generation: Some(1) });
        binding.banks[0].nodes = entities.iter().copied().enumerate().collect();
        binding.banks[0].model_nodes = entities.into_iter().enumerate().collect();
        let frame = animation.weight_frame(0.0).unwrap();
        let gesture = Gesture::new(Bookmark { frame, view: default() }, root, Arc::downgrade(&pose));
        let view = ViewProjection::from_view(Projection::default(), Mat4::IDENTITY, Vec2::splat(100.0), 1.0).unwrap();
        let capture = Capture::new(gesture, Selection { view, cursor: Vec2::ZERO, extend: false, visible: true });
        (world, session, motion, binding, capture, mesh)
    }

    fn frozen_matrix(sample: &PoseSample, index: usize) -> Mat4 {
        let PoseSample::FrozenSkin { pose, .. } = sample else { panic!("缺少冻结蒙皮样本") };
        let skin = pose.skin.upgrade().unwrap();
        let frame = pose.pose.upgrade().unwrap();
        pose.root_world * frame.model_matrices(pose.embedded).unwrap()[skin.joints[index].node]
            * skin.inverse_bindposes[index]
    }

    #[test]
    fn capture_requires_rendered_morph_samples_for_reference_value_and_defaults() {
        let (mut world, session, motion, binding, capture, mesh) = capture_with_position_morph(Some(Geometry::Skin(0)));
        let Captured::Problem(selection) = capture.action else { unreachable!() };
        let source = world.spawn(MorphWeights::new(vec![0.625], None).unwrap()).id();
        let parts = [(mesh, Geometry::Skin(0))];
        let mut state = SystemState::<Readback>::new(&mut world);
        // 即使节点或网格实体已有明确权重，也不能凭主世界组件冒充绘制样本。
        for morph in [Some(MeshMorphWeights::Reference(source)),
            Some(MeshMorphWeights::Value { weights: vec![0.25] }), None]
        {
            let mut entity = world.entity_mut(mesh);
            if let Some(morph) = morph { entity.insert(morph); } else { entity.remove::<MeshMorphWeights>(); }
            let mut capture = Capture::new(capture.gesture.clone(), selection);
            let error = state.get(&world).unwrap().advance(&mut capture, &parts, &session, &motion, &binding)
                .unwrap_err();
            assert!(error.contains("缺少同帧形态权重"));
            assert!(capture.pending.is_none(), "缺样本时应在采集 300 个关节前退出");
            assert!(capture.geometry.is_empty());
        }
    }

    #[test]
    fn morph_attachment_requires_a_sample_only_for_visible_occlusion() {
        for (visible_only, visibility) in [(true, InheritedVisibility::VISIBLE),
            (false, InheritedVisibility::VISIBLE), (true, InheritedVisibility::HIDDEN)]
        {
            let (mut world, session, motion, binding, mut capture, mesh) =
                capture_with_position_morph(Some(Geometry::Rigid(0)));
            let attachment = world.spawn((GlobalTransform::IDENTITY, visibility,
                MeshMorphWeights::Value { weights: vec![0.25] })).id();
            let Captured::Problem(query) = &mut capture.action else { unreachable!() };
            query.visible = visible_only;
            let parts = [(attachment, Geometry::Rigid(0)), (mesh, Geometry::Skin(0))];
            let mut state = SystemState::<Readback>::new(&mut world);
            let readback = state.get(&world).unwrap();
            let first = readback.advance(&mut capture, &parts, &session, &motion, &binding);
            if visible_only && visibility.get() {
                assert!(first.unwrap_err().contains("缺少同帧形态权重"));
                assert!(capture.geometry.is_empty());
            } else {
                assert!(!first.unwrap());
                assert!(readback.advance(&mut capture, &parts, &session, &motion, &binding).unwrap());
                assert!(matches!(capture.geometry.iter().next(), Some(PoseSample::FrozenSkin { morph_weights: None, .. })));
            }
        }
    }

    #[test]
    fn captures_300_joints_in_batches_and_rejects_a_changed_selected_skin() {
        let (mut world, session, motion, binding, mut capture, mesh) = large_capture();
        let mut state = SystemState::<Readback>::new(&mut world);
        let parts = [(mesh, Geometry::Skin(0))];
        assert!(!state.get(&world).unwrap().advance(&mut capture, &parts, &session, &motion, &binding).unwrap());
        assert_eq!(capture.pending.as_ref().unwrap().cursor, MATRICES_PER_FRAME);
        assert!(state.get(&world).unwrap().advance(&mut capture, &parts, &session, &motion, &binding).unwrap());
        assert!(frozen_matrix(capture.geometry.iter().next().unwrap(), 299).transform_point3(Vec3::ZERO)
            .abs_diff_eq(Vec3::new(2.99, 0.0, 0.0), 1e-5));
        capture.gesture.proof = Some(FrameProof { frame: capture.stamp.unwrap(), selected: capture.selected.unwrap() });
        assert!(state.get(&world).unwrap().current(&capture.gesture, &binding));
        world.increment_change_tick();
        world.get_mut::<SkinnedMesh>(mesh).unwrap().joints.swap(0, 1);
        assert!(!state.get(&world).unwrap().current(&capture.gesture, &binding));
    }

    #[test]
    fn point_capture_rejects_a_replaced_pose_at_the_same_time() {
        let (mut world, session, mut motion, binding, mut capture, mesh) = large_capture();
        let mut state = SystemState::<Readback>::new(&mut world);
        let parts = [(mesh, Geometry::Skin(0))];
        assert!(matches!(&capture.action, Captured::Problem(_)));
        assert!(!state.get(&world).unwrap().advance(&mut capture, &parts, &session, &motion, &binding).unwrap());
        let old = motion.published_pose.take().unwrap();
        let next = Pose {
            document: old.document.clone(), clip: old.clip, draft: old.draft.clone(), time: old.time,
            local: old.local.clone(), materials: old.materials.clone(), morph_weights: old.morph_weights.clone(), model_local: old.model_local.clone(),
            world: old.world.clone(), model_world: old.model_world.clone(), skeleton: old.skeleton.clone(), bounds: old.bounds,
        };
        motion.published_pose = Some(Arc::new(next));
        let error = state.get(&world).unwrap().advance(&mut capture, &parts, &session, &motion, &binding).unwrap_err();
        assert!(error.contains("姿态已换代"));
    }

    #[test]
    fn changed_tree_inverse_or_joint_order_revokes_in_flight_capture() {
        for changed in 0..3 {
            let (mut world, session, motion, binding, mut capture, mesh) = large_capture();
            let mut state = SystemState::<Readback>::new(&mut world);
            let parts = [(mesh, Geometry::Skin(0))];
            assert!(!state.get(&world).unwrap().advance(&mut capture, &parts, &session, &motion, &binding).unwrap());
            world.increment_change_tick();
            match changed {
                0 => world.get_mut::<TransformTreeChanged>(capture.gesture.root).unwrap().set_changed(),
                1 => { world.resource_mut::<Assets<SkinnedMeshInverseBindposes>>().add(SkinnedMeshInverseBindposes::from(vec![])); },
                _ => world.get_mut::<SkinnedMesh>(mesh).unwrap().joints.swap(0, 1),
            }
            assert!(state.get(&world).unwrap().advance(&mut capture, &parts, &session, &motion, &binding).is_err());
        }
    }

    #[test]
    fn rejects_same_length_but_wrong_joint_mapping() {
        let (mut world, session, motion, mut binding, mut capture, mesh) = large_capture();
        let first = binding.banks[0].nodes[&0];
        let second = binding.banks[0].nodes[&1];
        binding.banks[0].nodes.insert(0, second);
        binding.banks[0].nodes.insert(1, first);
        let mut state = SystemState::<Readback>::new(&mut world);
        let error = state.get(&world).unwrap().advance(&mut capture, &[(mesh, Geometry::Skin(0))],
            &session, &motion, &binding).unwrap_err();
        assert!(error.contains("关节或逆绑定"));
    }

    #[test]
    fn external_motion_uses_target_nodes_and_target_world_not_source_indices() {
        let (mut world, session, mut motion, mut binding, mut capture, mesh) = large_capture();
        let mut pose = Arc::try_unwrap(motion.published_pose.take().unwrap()).ok().unwrap();
        pose.model_world = Some(std::mem::replace(&mut pose.world, vec![Mat4::from_translation(Vec3::Y * 20.0); 300]));
        let pose = Arc::new(pose);
        capture.gesture.pose = Arc::downgrade(&pose);
        motion.published_pose = Some(pose);
        let identity = binding.identity.as_mut().unwrap();
        identity.embedded_generation = None;
        identity.retarget = true;
        // 源动作编号故意与目标模型编号不同，必须使用目标节点实体索引。
        let first = binding.banks[0].nodes[&0];
        let second = binding.banks[0].nodes[&1];
        binding.banks[0].nodes.insert(0, second);
        binding.banks[0].nodes.insert(1, first);
        let mut state = SystemState::<Readback>::new(&mut world);
        let parts = [(mesh, Geometry::Skin(0))];
        assert!(!state.get(&world).unwrap().advance(&mut capture, &parts, &session, &motion, &binding).unwrap());
        assert!(state.get(&world).unwrap().advance(&mut capture, &parts, &session, &motion, &binding).unwrap());
        assert!(frozen_matrix(capture.geometry.iter().next().unwrap(), 299).transform_point3(Vec3::ZERO)
            .abs_diff_eq(Vec3::new(2.99, 0.0, 0.0), 1e-5));
    }

    #[test]
    fn late_pose_is_rejected_even_when_frame_time_is_unchanged() {
        let mut json = br#"{"asset":{"version":"2.0"},"scenes":[{"nodes":[0]}],"nodes":[{}]}"#.to_vec();
        json.resize(json.len().next_multiple_of(4), b' ');
        let mut bytes = b"glTF".to_vec();
        bytes.extend(2_u32.to_le_bytes());
        bytes.extend((20_u32 + json.len() as u32).to_le_bytes());
        bytes.extend((json.len() as u32).to_le_bytes());
        bytes.extend(b"JSON");
        bytes.extend(json);
        let path = Path::new("fixture.glb");
        let mut document = AnimationDocument::from_glb_bytes(path, bytes).unwrap();
        Edit::AppendClip(Arc::new(document.create_clip().unwrap())).apply(&mut document, true).unwrap();
        let mut animation = AnimationEditorState {
            active: Some(path.to_owned()), visible: true, embedded_motion: true, ..default()
        };
        animation.sessions.insert(path.to_owned(), AnimationSession::new(document));
        let document = animation.document_snapshot().unwrap();
        let root = Entity::PLACEHOLDER;
        let binding = WeightBinding {
            identity: Some(BindingIdentity { source: path.to_owned(), revision: animation.source_revision(),
                request: animation.model_binding_revision, model: "fixture.glb".into(),
                retarget: false, target: None, embedded_generation: Some(1) }),
            mapping: Some(SkeletonMapping { names: default(), retarget: None, embedded_nodes: default() }),
            banks: std::array::from_fn(|_| ModelBank { root: Some(root), scanned: true, ..default() }),
            active: true, ..default()
        };
        let make_pose = || Arc::new(Pose {
            document: Arc::downgrade(&document), clip: 0, draft: None, time: 0.0,
            local: Vec::new(), materials: Default::default(), morph_weights: default(), model_local: None, world: Vec::new(), model_world: None,
            skeleton: Arc::from([]), bounds: AssetPreviewModelBounds { minimum: Vec3::ZERO, maximum: Vec3::ONE },
        });
        let first = make_pose();
        let mut motion = AnimationPreviewRuntime {
            in_place_hidden_scene: Some(root), published_pose: Some(first.clone()), ..default()
        };
        let frame = animation.weight_frame(0.0).unwrap();
        let gesture = Gesture { bookmark: Bookmark { frame, view: default() }, root, pose: Arc::downgrade(&first), proof: None };
        assert!(gesture.current(&animation, &motion, &binding, "fixture.glb"));
        // 同一时间可能重新发布不同的骨骼变换，不能仅比较时间或文件路径。
        motion.published_pose = Some(make_pose());
        assert!(!gesture.current(&animation, &motion, &binding, "fixture.glb"));
        motion.published_pose = Some(first);
        animation.current_mut().unwrap().position = 0.25;
        assert!(!gesture.current(&animation, &motion, &binding, "fixture.glb"));
        animation.current_mut().unwrap().position = 0.0;
        motion.in_place_hidden_scene = None;
        assert!(!gesture.current(&animation, &motion, &binding, "fixture.glb"));
    }
}
