//! 验收用独立坐标计算：只为真实点选寻找目标，不写入选择或权重状态。

use super::*;
use crate::ui::asset_preview::{animation::{AnimationPreviewRuntime, WeightBinding, WeightFrame}, tree_eyes::AssetTreeEyes};
use bevy::{ecs::change_detection::{DetectChanges, Tick}, mesh::skinning::{SkinnedMesh, SkinnedMeshInverseBindposes},
    tasks::{AsyncComputeTaskPool, Task, futures::check_ready}, transform::components::TransformTreeChanged};
use feathrise_editor_animation_model::{data::AnimationDocument, preview::Pose};
use feathrise_editor_glb_model::weights::{EditRequest, Geometry, Operation, PoseSample, Selection, WeightDocument};
use std::sync::atomic::{AtomicBool, Ordering};

/// 画布坐标和原顶点编号都由后台计算；最终命中必须由原输入流程再次确认。
pub(crate) struct PosePoint { pub vertex: u32, pub cursor: Vec2, pub rest: Vec2, pub distance_pixels: f32 }

pub(crate) struct PoseTarget {
    task: Task<Result<PosePoint, String>>,
    cancel: Arc<AtomicBool>,
    source: Arc<AnimationDocument>,
    doc: Arc<dyn WeightDocument>,
    weights: Arc<[VertexWeights]>,
    pose: Arc<Pose>,
    key: super::super::resources::Key,
    surface: usize,
    joint: usize,
    frame: WeightFrame,
    root: Entity,
    entity: Entity,
    root_world: Mat4,
    epoch: u64,
    tree: Tick,
    skin: Tick,
    entity_visibility: Tick,
    inverse: Tick,
    visibility: u64,
    binding: u64,
    camera: MoveCamera,
}

impl Drop for PoseTarget {
    fn drop(&mut self) { self.cancel.store(true, Ordering::Release); }
}

impl PoseTarget {
    pub(crate) fn root(&self) -> Entity { self.root }

    /// 夹具声明实际骨骼数以界定此验收的同步核对量；模型本身不受此限制。
    pub(crate) fn start(world: &mut World, expected_joints: usize, existing: bool,
        minimum_motion_pixels: f32, requested_vertex: Option<u32>) -> Result<Option<Self>, String> {
        let Some(camera) = view(world) else { return Ok(None) };
        let state = world.resource::<WeightEditor>();
        let Some(session) = state.session.as_ref().filter(|session| !state.busy() && !session.stale) else { return Ok(None) };
        let Some((source, owner)) = session.asset_source() else { return Err("点选夹具缺少作者文档".into()) };
        let shown = world.resource::<AssetPreviewState>().displayed_model_document(source);
        if shown.is_none_or(|shown| shown.root != owner.root || shown.generation != owner.generation || shown.gltf != session.gltf) { return Ok(None); }
        let source = source.clone();
        let doc = session.doc.clone();
        let surface = session.surface;
        let joint = session.joint;
        let key = session.key.clone();
        let weights = session.drafts[surface].weights.clone();
        let visible = session.visible_only;
        let original_skin = doc.surface(surface).skin.clone();
        if original_skin.joints.len() != expected_joints { return Err("点选夹具骨骼数量不符".into()); }
        let animation = world.resource::<AnimationEditorState>();
        let motion = world.resource::<AnimationPreviewRuntime>();
        let binding = world.resource::<WeightBinding>();
        let Some((frame, root)) = motion.displayed_weight_frame(animation, binding, &key.path) else { return Ok(None) };
        if world.get::<Visibility>(root) != Some(&Visibility::Inherited) { return Ok(None); }
        let Some(pose) = motion.published_pose.clone() else { return Ok(None) };
        let Some(model) = pose.model_matrices(binding.embedded()) else { return Ok(None) };
        let Some((epoch, parts)) = world.resource::<super::super::preview::WeightPreview>().pose_parts(&key, root) else { return Ok(None) };
        let Some((entity, _)) = parts.iter().find(|(_, geometry)| *geometry == Geometry::Skin(surface)) else { return Ok(None) };
        let entity = *entity;
        let source_entity = world.entity(entity);
        let Some(entity_visibility) = source_entity.get_ref::<InheritedVisibility>() else { return Ok(None) };
        if !entity_visibility.get() { return Ok(None); }
        let entity_visibility = entity_visibility.last_changed();
        let skin = source_entity.get_ref::<SkinnedMesh>().ok_or("显示图元缺少蒙皮")?;
        let inverse = world.get_resource_ref::<Assets<SkinnedMeshInverseBindposes>>().ok_or("缺少逆绑定资产")?;
        let actual_inverse = inverse.get(&skin.inverse_bindposes).ok_or("显示图元缺少逆绑定")?;
        if skin.joints.len() != expected_joints || actual_inverse.len() != expected_joints { return Ok(None); }
        let root_world = world.get::<GlobalTransform>(root).ok_or("缺少动作根变换")?.to_matrix();
        for (index, original) in original_skin.joints.iter().enumerate() {
            let Some(expected) = model.get(original.node) else { return Ok(None) };
            let Some(actual) = world.get::<GlobalTransform>(skin.joints[index]) else { return Ok(None) };
            if binding.model_node(motion.front, original.node) != Some(skin.joints[index])
                || actual_inverse[index] != original_skin.inverse_bindposes[index]
                || !actual.to_matrix().abs_diff_eq(root_world * *expected, 0.0001) { return Ok(None); }
        }
        let tree = world.entity(root).get_ref::<TransformTreeChanged>().ok_or("缺少动作根变换代次")?.last_changed();
        let visibility = world.resource::<AssetTreeEyes>().visibility_stamp().ok_or("动作显隐仍在变化")?;
        let skin_tick = skin.last_changed();
        let inverse_tick = inverse.last_changed();
        let binding_revision = binding.revision;
        let world_from_model = session.world_from_model();
        let projection = camera.projection().in_model_space(world_from_model).ok_or("点选投影不可用")?;
        let node = doc.surface(surface).node;
        let primitive = doc.surface(surface).primitive;
        let worker_source = source.clone();
        let worker_doc = doc.clone();
        let worker_weights = weights.clone();
        let worker_pose = pose.clone();
        let embedded = binding.embedded();
        let cancel = Arc::new(AtomicBool::new(false));
        let token = cancel.clone();
        let task = AsyncComputeTaskPool::get().spawn(async move {
            let (positions, _) = worker_source.inspect_structure(|structure| structure.primitive_geometry(node, primitive))?;
            let rest = worker_doc.rest_positions(surface);
            if positions.len() != worker_weights.len() || rest.len() != positions.len() { return Err("点选夹具顶点身份不一致".into()); }
            let model = worker_pose.model_matrices(embedded).ok_or("目标姿态已失效")?;
            let matrices: Arc<Vec<Mat4>> = Arc::new(original_skin.joints.iter().enumerate().map(|(index, joint)| {
                model.get(joint.node).map(|matrix| root_world * *matrix * original_skin.inverse_bindposes[index])
                    .ok_or("目标姿态缺少关节")
            }).collect::<Result<_, _>>()?);
            let mut candidates = Vec::new();
            for (index, (&position, row)) in positions.iter().zip(worker_weights.iter()).enumerate() {
                if index % 2048 == 0 && token.load(Ordering::Acquire) { return Err("点选目标计算已取消".into()); }
                if requested_vertex.is_some_and(|vertex| vertex as usize != index) { continue; }
                let influence = row.weight(joint);
                if influence >= 0.99 || existing && influence <= 0.01 { continue; }
                let mut point = Vec3::ZERO;
                for (slot, weight) in row.joints.into_iter().zip(row.weights).filter(|(_, weight)| *weight > 0.) {
                    point += matrices.get(slot).ok_or("点选目标关节越界")?.transform_point3(position) * weight;
                }
                let Some(cursor) = camera.project(point) else { continue };
                let Some(rest_cursor) = camera.project(world_from_model.transform_point3(rest[index])) else { continue };
                let distance = ((cursor - rest_cursor) * camera.size * camera.inverse_scale).length();
                if cursor.abs().max_element() < 0.45 && distance >= minimum_motion_pixels {
                    candidates.push((cursor.length_squared(), index as u32, cursor, rest_cursor, distance));
                }
            }
            candidates.sort_by(|a, b| a.0.total_cmp(&b.0));
            // 只用于寻找夹具中的可见点击位置；真实选区仍由窗口事件和业务系统生成。
            for (_, vertex, cursor, rest, distance_pixels) in candidates {
                if token.load(Ordering::Acquire) { return Err("点选目标计算已取消".into()); }
                let prepared = worker_doc.prepare(EditRequest { surface, before: worker_weights.clone(),
                    selection: Arc::from([]), joint, heat_peers: Vec::new(),
                    operation: Operation::Select(Selection { view: projection, cursor, extend: false, visible },
                        Some(vec![PoseSample::Skin { surface, matrices: matrices.clone(), weights: worker_weights.clone() }])) }, &token)?;
                if prepared.picked_vertex == Some(vertex) && prepared.selection.as_ref() == [vertex] {
                    return Ok(PosePoint { vertex, cursor, rest, distance_pixels });
                }
            }
            Err("当前真实姿态没有找到符合条件的点选顶点".into())
        });
        Ok(Some(Self { task, cancel, source, doc, weights, pose, key, surface, joint, frame, root, entity, root_world, epoch,
            tree, skin: skin_tick, entity_visibility, inverse: inverse_tick, visibility, binding: binding_revision, camera }))
    }

    /// 从取点到按键使用同一文档、姿态、实例和相机，帧号相同不能代替身份核对。
    pub(crate) fn current(&self, world: &mut World) -> bool {
        let Some(camera) = view(world) else { return false };
        let state = world.resource::<WeightEditor>();
        let Some(session) = state.session.as_ref() else { return false };
        let current_source = session.asset_source().is_some_and(|(source, owner)| {
            Arc::ptr_eq(source, &self.source)
                && world.resource::<AssetPreviewState>().displayed_model_document(source)
                    .is_some_and(|shown| shown.root == owner.root && shown.generation == owner.generation && shown.gltf == session.gltf)
        });
        let motion = world.resource::<AnimationPreviewRuntime>();
        let binding = world.resource::<WeightBinding>();
        let animation = world.resource::<AnimationEditorState>();
        let tree = world.get_entity(self.root).ok().and_then(|entity| entity.get_ref::<TransformTreeChanged>().map(|value| value.last_changed()));
        let skin = world.get_entity(self.entity).ok().and_then(|entity| entity.get_ref::<SkinnedMesh>().map(|value| value.last_changed()));
        let entity_visibility = world.get_entity(self.entity).ok().and_then(|entity|
            entity.get_ref::<InheritedVisibility>().filter(|value| value.get()).map(|value| value.last_changed()));
        let inverse = world.get_resource_ref::<Assets<SkinnedMeshInverseBindposes>>().map(|value| value.last_changed());
        !session.stale && session.key == self.key && session.surface == self.surface && session.joint == self.joint
            && current_source
            && Arc::ptr_eq(&session.doc, &self.doc) && Arc::ptr_eq(&session.drafts[self.surface].weights, &self.weights)
            && motion.published_pose.as_ref().is_some_and(|pose| Arc::ptr_eq(pose, &self.pose))
            && motion.displayed_weight_frame(animation, binding, &self.key.path) == Some((self.frame, self.root))
            && world.get::<Visibility>(self.root) == Some(&Visibility::Inherited)
            && world.get::<GlobalTransform>(self.root).is_some_and(|value| value.to_matrix() == self.root_world)
            && world.resource::<super::super::preview::WeightPreview>().pose_parts(&self.key, self.root)
                .is_some_and(|(epoch, parts)| epoch == self.epoch
                    && parts.iter().any(|(entity, geometry)| *entity == self.entity && *geometry == Geometry::Skin(self.surface)))
            && tree == Some(self.tree) && skin == Some(self.skin) && inverse == Some(self.inverse)
            && entity_visibility == Some(self.entity_visibility)
            && world.resource::<AssetTreeEyes>().visibility_stamp() == Some(self.visibility)
            && binding.revision == self.binding && camera == self.camera
    }

    /// 真实鼠标按下后的手势必须冻结与目标计算完全相同的姿态。
    pub(crate) fn gesture_matches(&self, world: &World) -> bool {
        world.resource::<WeightEditor>().stroke.as_ref().and_then(|stroke| stroke.problem.as_ref())
            .is_some_and(|gesture| gesture.root == self.root && gesture.bookmark.frame == self.frame
                && std::ptr::eq(gesture.pose.as_ptr(), Arc::as_ptr(&self.pose)))
    }

    pub(crate) fn poll(&mut self, world: &mut World) -> Result<Option<PosePoint>, String> {
        if !self.current(world) { return Err("点选目标的显示姿态或来源已换代".into()); }
        Ok(check_ready(&mut self.task).transpose()?)
    }
}
