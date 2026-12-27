//! 画布点选骨骼和三轴姿势手柄；复用编辑器投影与环拾取，松开才提交一次动画历史。

use feathrise_editor_ui::UiInteraction;
use feathrise_editor_animation_model::{host::AnimationHost, media::*};
use feathrise_editor_animation_model::request::GlbTreeSelection;
use super::{context::AnimationContext, preview::{Pose, PreviewRuntime}, resources::*, skeleton, types::*};
use feathrise_editor_core::SceneEditorSystemSet;
use feathrise_editor_animation_model::{assembly::AnimationSystems, gizmo::{
    GizmoCamera, MoveAxis, TransformDelta, scale::ScaleTarget,
    transform::{TransformHandle, TransformHandles, node_scale_basis},
}};
#[cfg(test)]
use feathrise_editor_animation_model::gizmo::{MoveConstraint, move_arrows};
use bevy::{
    camera::Projection,
    ecs::system::SystemParam,
    prelude::*,
    tasks::{AsyncComputeTaskPool, futures::check_ready},
    transform::TransformSystems,
    ui::RelativeCursorPosition,
};

pub(super) fn install(app: &mut App) {
    install_visuals(app);
    app.add_systems(
        Update,
        input
            .after(super::timeline::apply)
            .in_set(AnimationSystems::Input)
            .in_set(SceneEditorSystemSet::Input),
    );
}

pub(super) fn install_visuals(app: &mut App) {
    app.init_resource::<PoseInputState>()
        .init_resource::<PoseGizmo>()
        .add_systems(
            PostUpdate,
            draw.after(TransformSystems::Propagate).in_set(AnimationSystems::Presentation),
        );
}

fn pose_mode(state: &AnimationEditorState) -> PoseTool {
    // 重定向只支持旋转，不能在目标角色上生成无效的位置或缩放键。
    if state.retargeting() && state.pose_tool == PoseTool::Transform { PoseTool::Rotate } else { state.pose_tool }
}

fn camera(
    scene: bool,
    host: Option<&AnimationHost>,
    canvases: &Query<
        (&ComputedNode, &RelativeCursorPosition, &UiInteraction),
        With<AssetPreviewCanvas>,
    >,
    cameras: &Query<(&Projection, &GlobalTransform), With<AssetPreviewCamera>>,
) -> Option<(GizmoCamera, Option<Vec2>, bool)> {
    if scene {
        let view = host?.scene_view.as_ref()?;
        return Some((view.camera, view.cursor, view.hovered));
    }
    let (node, cursor, interaction) = canvases.single().ok()?;
    let (projection, transform) = cameras.single().ok()?;
    Some((
        GizmoCamera::from_projection(
            projection,
            transform,
            node.size(),
            node.inverse_scale_factor(),
        )?,
        cursor.normalized,
        cursor.cursor_over() && *interaction != UiInteraction::None,
    ))
}

#[derive(SystemParam)]
pub(super) struct RigPoseTargets<'w, 's> {
    binding: Option<Res<'w, BindingState>>,
    media: Option<Res<'w, AssetPreviewWorkspace>>,
    joints: Query<'w, 's, (&'static GlobalTransform, Option<&'static ChildOf>)>,
}

impl RigPoseTargets<'_, '_> {
    fn scene_frame(&self) -> Option<(u64, Entity, Mat4)> {
        self.media.as_ref()?.scene_animation.as_ref().map(|target| (target.id, target.root, target.world))
    }

    fn frame(
        &self, state: &AnimationEditorState, runtime: &PreviewRuntime, pose: &Pose, node: usize,
    ) -> Option<(Vec3, Mat4)> {
        let session = state.current()?;
        // 隐藏骨骼仍参与姿势求值；锁定骨骼可选中查看。两者均不绘制或拾取变换手柄。
        if !session.document.bone_visible(node) || session.document.bone_locked(node) { return None; }
        if !state.retargeting() {
            let origin = pose.world.get(node)?.transform_point3(Vec3::ZERO);
            let parent = session.document.nodes.get(node)?.parent
                .and_then(|p| pose.world.get(p)).copied()
                .unwrap_or_else(|| self.scene_frame().map_or(Mat4::IDENTITY, |(_, _, world)| world));
            return Some((origin, parent));
        }
        // 外部动作原地播放只映射旋转。位置/缩放仍可在源曲线上调整，不能套用目标骨长。
        if !state.in_place_rig_preview() || pose_mode(state) != PoseTool::Rotate {
            return None;
        }
        let binding = self.binding.as_ref()?;
        let identity = binding.identity.as_ref()?;
        if !binding.active || !binding.ready() || !identity.retarget
            || runtime.binding_revision != binding.revision || !runtime.rig_pose_published(state)
            || identity.revision != state.source_revision() || identity.request != state.model_binding_revision
            || state.source() != Some(identity.source.as_path())
            || state.preview_model_path() != Some(identity.model.as_str())
        {
            return None;
        }
        if !session.document.can_animate_node(node) {
            return None;
        }
        let rig = binding.mapping.as_ref()?.retarget.as_ref()?;
        let joint = rig.mapping.pair(node)?;
        let (world, parent) = self.joints.get(binding.node(runtime.front, node)?).ok()?;
        let parent = parent.map_or(Some(Quat::IDENTITY), |p| {
            self.joints.get(p.parent()).ok().map(|(transform, _)| transform.rotation())
        })?;
        // 目标局部旋转 = before × 源局部旋转 × after。用目标父级 × before 共轭消除显示坐标差异。
        let prefix = joint.prefix(|i| pose.local[i].rotation);
        Some((world.translation(), Mat4::from_quat((parent * prefix).normalize())))
    }
}

pub(super) fn input(
    context: AnimationContext,
    preview: Res<AssetPreviewState>,
    media: Res<AssetPreviewWorkspace>,
    settings: Option<Res<feathrise_editor_core::EditorSettings>>,
    documents: Res<AnimationHost>,
    pointer: feathrise_editor_ui::CanvasPointer,
    mut keys: Option<ResMut<ButtonInput<KeyCode>>>,
    mut state: ResMut<AnimationEditorState>,
    mut interaction: ResMut<PoseInputState>,
    mut selection: ResMut<GlbTreeSelection>,
    runtime: Res<PreviewRuntime>,
    targets: RigPoseTargets,
    canvases: Query<
        (&ComputedNode, &RelativeCursorPosition, &UiInteraction),
        With<AssetPreviewCanvas>,
    >,
    cameras: Query<(&Projection, &GlobalTransform), With<AssetPreviewCamera>>,
) {
    state.pose_mouse_owned = false;
    let available = state.visible()
        && (!state.retargeting() || state.in_place_rig_preview() && state.editable())
        && !context.host.weights_own_viewport
        && context.available(&preview, &media)
        && context.source_matches(&state, &preview, &media, documents.asset_root());
    if !available && let Some(pick) = &mut interaction.pick {
        pick.revisions = None;
    }
    if let Some(result) = interaction
        .pick
        .as_mut()
        .and_then(|pick| check_ready(&mut pick.task))
    {
        let pick = interaction.pick.take().unwrap();
        if available
            && state.source() == Some(pick.source.as_path())
            && pick.revisions == Some((state.revision, selection.revision))
            && let Some(node) = result
        {
            state.select_pose_node(node);
            selection.inspect_animation_node(&state);
        }
    }
    let escape = keys
        .as_ref()
        .is_some_and(|k| k.just_pressed(KeyCode::Escape));
    let scene_frame = targets.scene_frame();
    let mouse = &pointer.buttons;
    let released = mouse.just_released(MouseButton::Left);
    let primary = pointer.primary_active();
    let control = keys.as_ref().is_some_and(|keys|
        keys.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]));
    let camera = camera(scene_frame.is_some(), Some(&documents), &canvases, &cameras)
        .and_then(|(camera, cursor, hovered)| Some((camera, pointer.position(cursor)?, hovered)));
    if let Some(gesture) = interaction.gesture.take() {
        state.pose_mouse_owned = true;
        // 编辑权限随动作和工具页变化，失效时还原按下前的姿势，禁止松手自动插帧。
        let valid = available
            && state.editable()
            && !state.busy()
            && !escape
            && gesture.scene_frame == scene_frame
            && state.source() == Some(gesture.source.as_path())
            && state.revision == gesture.revision
            && state.source_revision == gesture.source_revision
            && state.active_clip() == gesture.clip
            && state.current().is_some_and(|s| gesture.version.matches(s))
            && (!state.in_place_rig_preview() || runtime.published_pose.as_ref()
                .is_some_and(|pose| targets.frame(&state, &runtime, pose, gesture.node).is_some()))
            && primary && camera.is_some_and(|(camera, ..)| gesture.camera == camera);
        if !valid {
            // 同路径重开不能回填旧稿；同会话切换到新集合版本时丢弃拖动中的临时姿势。
            if let Some(s) = state.sessions.get_mut(&gesture.source)
                && gesture.version.same_session(s) && s.clip == gesture.clip
            {
                s.pose = if gesture.version.matches(s) { gesture.previous } else { None };
            }
            state.changed();
            return;
        }
        let (_, at, _) = camera.unwrap();
        update_pose_drag(&mut state, &mut interaction, gesture, at, control, released);
        return;
    }
    if !available
        || state.busy()
        || interaction.pick.is_some()
        || state.timeline_held
        || context.guard.blocked()
        || context.numeric.as_ref().is_some_and(|n| n.entity.is_some())
        || context
            .numeric_text
            .as_ref()
            .is_some_and(|n| n.entity.is_some())
        || context.text.as_ref().is_some_and(|t| t.block_shortcuts)
        || context.host.scene_dragging
    {
        return;
    }
    let Some((camera, at, hovered)) = camera else {
        return;
    };
    let hovered = hovered && !context.host.shading_hovered;
    // 工具快捷键仅在动画画布悬停且没有鼠标手势时生效；文本、模态、只读和隐藏页沿用上面的门禁。
    if hovered
        && !context.text_input_focused()
        && !mouse.any_pressed([MouseButton::Left, MouseButton::Right, MouseButton::Middle])
        && state.editable()
        && state.current().is_some_and(|s| s.selected_node.is_some())
        && let Some(keys) = keys.as_mut()
        && !keys.any_pressed([
            KeyCode::ControlLeft,
            KeyCode::ControlRight,
            KeyCode::AltLeft,
            KeyCode::AltRight,
            KeyCode::SuperLeft,
            KeyCode::SuperRight,
            KeyCode::ShiftLeft,
            KeyCode::ShiftRight,
        ])
    {
        let action = if keys.just_pressed(KeyCode::KeyG) {
            Some((KeyCode::KeyG, super::components::AnimationAction::MovePose))
        } else if keys.just_pressed(KeyCode::KeyR) {
            Some((
                KeyCode::KeyR,
                super::components::AnimationAction::RotatePose,
            ))
        } else if keys.just_pressed(KeyCode::KeyS) {
            Some((KeyCode::KeyS, super::components::AnimationAction::ScalePose))
        } else {
            None
        };
        if let Some((key, action)) = action {
            super::control::action(&mut state, action);
            keys.clear_just_pressed(key);
            return;
        }
    }
    if !primary || !mouse.just_pressed(MouseButton::Left) { return; }
    let Some(start) = pointer.start(hovered, Some(at)) else { return; };
    let Some(pose) = runtime.published_pose.as_ref() else {
        return;
    };
    if !pose.can_start_edit(&state) {
        state.pose_mouse_owned = true;
        state.status = "正在准备当前姿态，请稍候再操作骨骼".into();
        return;
    }
    let Some(s) = state.current() else {
        return;
    };
    if let Some(node) = s.selected_node.filter(|&node| s.document.can_animate_node(node))
        && let Some((origin, parent)) = targets.frame(&state, &runtime, pose, node)
    {
        let basis = node_scale_basis(parent, pose.local[node]);
        let handles = TransformHandles::from(pose_mode(&state));
        if state.editable()
            && let Some(handle) = handles.pick(camera, origin, basis, start, false, false, true)
        {
            let chain = if s.ik_enabled && handle.mode() == PoseTool::Move && !state.retargeting() {
                let root = scene_frame.map_or(Mat4::IDENTITY, |(_, _, world)| world);
                match super::kinematics::chain(&s.document, node, &pose.local, &pose.world, root) {
                    // 末端手柄会同时写入两个祖先的旋转，任一锁定时不启动整次拖动。
                    Ok(chain) if chain.nodes.iter().any(|&i| s.document.bone_locked(i)) => {
                        state.pose_mouse_owned = true;
                        state.status = feathrise_editor_animation_model::data::BONE_LOCKED.into();
                        return;
                    }
                    Ok(chain) => Some(chain),
                    Err(error) => {
                        state.pose_mouse_owned = true;
                        state.status = error;
                        return;
                    }
                }
            } else { None };
            let gesture = PoseGesture {
                chain,
                source: state.source().expect("已验证当前动画源").to_owned(),
                version: AnimationDocumentVersion::capture(s),
                revision: state.revision,
                source_revision: state.source_revision,
                clip: s.clip,
                node,
                before: pose.local[node],
                previous: s.pose.clone(),
                snapping: feathrise_editor_core::EditorSettings::snapping(settings.as_deref()),
                parent,
                origin,
                start,
                camera,
                scene_frame,
                basis,
                handle,
            };
            if state.pose_tool == PoseTool::Transform && let Some(session) = state.current_mut() {
                session.select_tool_channel(handle.mode());
            }
            // 点击播放中的角色时，以实际已经显示的完整姿态冻结时间，避免手柄起点跳到尚未显示的帧。
            state.seek(pose.time);
            state.playing = false;
            state.pose_mouse_owned = true;
            if released {
                update_pose_drag(&mut state, &mut interaction, gesture, at, control, true);
            } else {
                interaction.gesture = Some(gesture);
            }
            return;
        }
    }
    if state.retargeting() {
        return; // 当前角色用映射后的手柄，不能拿源骨架轮廓拾取目标骨骼。
    }
    // 相机还在重新投影时，等待与视口中菱形、骨段相同的一帧再拾取。
    let Some(view) = runtime.published_skeleton_view.filter(|view|
        view.camera == camera && view.selected == s.selected_node)
    else { return };
    state.seek(pose.time);
    let pose = pose.clone();
    let source = state.source().expect("已验证当前动画源").to_owned();
    // 全骨架拾取移至唯一后台槽；大骨架不在点击帧遍历，迟到结果按源与修订拒绝。
    interaction.pick = Some(PosePick {
        source,
        revisions: Some((state.revision, selection.revision)),
        task: AsyncComputeTaskPool::get().spawn(async move { skeleton::pick(&pose, view, start) }),
    });
    state.playing = false;
    state.pose_mouse_owned = true;
}

/// 按下即松手与跨帧拖动共用同一套变换和自动插帧。调用前已核对画布、来源与鼠标所有权。
fn update_pose_drag(
    state: &mut AnimationEditorState,
    interaction: &mut PoseInputState,
    gesture: PoseGesture,
    at: Vec2,
    control: bool,
    released: bool,
) {
    let mut value = gesture.before;
    let mut ik = None;
    if let Some(delta) = gesture.handle.drag(gesture.camera, gesture.origin, gesture.basis,
        gesture.start, at, gesture.snapping, control) {
        match delta {
            TransformDelta::Move(delta) if gesture.chain.is_some() => {
                let chain = gesture.chain.expect("IK 手柄持有按下帧的骨链");
                if delta != Vec3::ZERO {
                    match super::kinematics::solve(chain, gesture.origin + delta) {
                        Ok((rotations, clamped)) => {
                            if clamped { state.status = "已到达骨链可及的边界".into(); }
                            ik = Some((chain.nodes, rotations));
                        }
                        Err(error) => state.status = error,
                    }
                }
            }
            TransformDelta::Move(delta) => {
                let local_delta = gesture.parent.inverse().transform_vector3(delta);
                // 父级缩放为零时世界位移无法逆算为局部坐标，不能写入非有限关键帧。
                if local_delta.is_finite() { value.translation += local_delta; }
            }
            TransformDelta::Scale(factor) => {
                if let TransformHandle::Scale(target) = gesture.handle {
                    for axis in MoveAxis::ALL {
                        let affected = match target {
                            ScaleTarget::Uniform => true,
                            ScaleTarget::Axis(selected) => selected == axis,
                            ScaleTarget::Plane(plane) => plane.normal() != axis,
                        };
                        if affected { value.scale[axis.index()] *= factor; }
                    }
                    if !value.scale.is_finite() { value = gesture.before; }
                }
            }
            TransformDelta::Rotate { axis, radians } => {
                if radians != 0.0 {
                    let (_, parent, _) = gesture.parent.to_scale_rotation_translation();
                    let rotated = parent.inverse() * Quat::from_axis_angle(axis, radians)
                        * parent * gesture.before.rotation;
                    if rotated.is_finite() { value.rotation = rotated.normalize(); }
                }
            }
        }
    }
    let Some(property) = PoseProperty::for_tool(gesture.handle.mode()) else { return };
    let moved = value != gesture.before || ik.is_some();
    if let Some(s) = state.current_mut() {
        let changed = if let Some(([upper, middle, _], [a, b])) = ik {
            // 两个局部旋转进入同一份姿势，末端的局部位移始终不变。
            let first = s.set_pose(upper, a, PoseProperty::Rotation);
            s.set_pose(middle, b, PoseProperty::Rotation) || first
        } else if !moved {
            let changed = s.pose != gesture.previous;
            if changed {
                s.pose = gesture.previous.clone();
            }
            changed
        } else {
            s.set_pose(gesture.node, value, property)
        };
        if changed {
            state.pose_revision = state.pose_revision.wrapping_add(1);
        }
    }
    if !released {
        interaction.gesture = Some(gesture);
    } else {
        if moved {
            if state.auto_key {
                super::control::action(state, super::components::AnimationAction::InsertPose);
            } else {
                state.status = "继续调整骨骼，或将整组姿势插入当前帧".into();
            }
        }
        state.changed();
    }
}

fn draw(
    state: Res<AnimationEditorState>,
    host: Option<Res<AnimationHost>>,
    preview: Res<AssetPreviewState>,
    interaction: Res<PoseInputState>,
    runtime: Res<PreviewRuntime>,
    targets: RigPoseTargets,
    canvases: Query<
        (&ComputedNode, &RelativeCursorPosition, &UiInteraction),
        With<AssetPreviewCanvas>,
    >,
    cameras: Query<(&Projection, &GlobalTransform), With<AssetPreviewCamera>>,
    mut output: ResMut<PoseGizmo>,
) {
    *output = default();
    let scene = targets.scene_frame().is_some();
    if !state.editable() || !state.visible() || !state.pose_tool.transforms_placement()
        || host.as_ref().is_some_and(|host| host.weights_own_viewport)
        || if state.in_place_rig_preview() {
            !preview.render_visible || runtime.in_place_hidden_scene != preview.scene_root()
        } else {
            !runtime.document_ready(&state, &preview)
        }
    {
        return;
    }
    let Some(s) = state.current() else {
        return;
    };
    let Some((node, pose)) = s.selected_node.zip(runtime.published_pose.as_ref()) else {
        return;
    };
    if !pose.can_draw_tools(&state, interaction.gesture.is_some()) {
        return;
    }
    let Some((origin, parent)) = targets.frame(&state, &runtime, pose, node) else { return; };
    let Some((camera, cursor, hovered)) = camera(scene, host.as_deref(), &canvases, &cameras) else { return; };
    let mode = pose_mode(&state);
    let basis = node_scale_basis(parent, pose.local[node]);
    let guide = interaction.gesture.as_ref().filter(|g| g.node == node).map(|g| g.handle);
    let active = guide.or_else(|| {
        if !hovered || state.busy() { return None; }
        TransformHandles::from(mode).pick(camera, origin, basis, cursor?, false, false, true)
    });
    output.frame = Some(PoseGizmoFrame { camera, origin, basis, mode, active, guide, cursor });
}

#[cfg(any(test, feature = "validation"))]
pub fn animation_overlay_submitted(world: &World) -> bool {
    skeleton::submitted(world) || animation_handles_submitted(world)
}

/// 只读取姿势手柄和它的悬停高亮；常驻的骨架轮廓不能证明当前节点仍可操作。
#[cfg(any(test, feature = "validation"))]
pub fn animation_handles_submitted(world: &World) -> bool {
    world.get_resource::<PoseGizmo>().is_some_and(|pose| pose.submitted)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bone_segment_selects_its_head_and_joint_selection_has_priority() {
        let mut document = super::super::data::tests::test_document();
        document.nodes[1].translation = [2.0, 0.0, 0.0];
        let document = std::sync::Arc::new(document);
        let runtime = super::super::preview::for_input_tests(document.clone());
        let pose = runtime.published_pose.as_ref().unwrap();
        let projection = Projection::default();
        let transform =
            GlobalTransform::from(Transform::from_xyz(1., 0., 6.).looking_at(Vec3::X, Vec3::Y));
        let camera =
            GizmoCamera::from_projection(&projection, &transform, Vec2::splat(600.), 1.).unwrap();
        let at = |world| camera.project(world).unwrap();
        let view = super::super::preview::SkeletonView { camera, selected: None, onion: None };
        assert_eq!(skeleton::pick(pose, view, at(Vec3::X)), Some(0));
        assert_eq!(skeleton::pick(pose, view, at(Vec3::ZERO)), Some(0));
        assert_eq!(
            skeleton::pick(pose, view, at(Vec3::X * 2.)),
            Some(1)
        );
        assert_eq!(skeleton::pick(pose, view, at(Vec3::Y * 2.)), None);
    }

    fn fixture(auto_key: bool) -> (App, Entity, Vec2) {
        let (mut app, _, _) = super::super::editor_tests::app_context();
        app.init_resource::<PoseInputState>()
            .init_resource::<GlbTreeSelection>()
            .init_resource::<ButtonInput<KeyCode>>()
            .add_systems(Update, input);
        let document = app
            .world()
            .resource::<AnimationEditorState>()
            .document_snapshot()
            .unwrap();
        let runtime = super::super::preview::for_input_tests(document);
        let origin = runtime.published_pose.as_ref().unwrap().world[0].transform_point3(Vec3::ZERO);
        let transform =
            GlobalTransform::from(Transform::from_xyz(0., 2., 6.).looking_at(origin, Vec3::Y));
        let projection = Projection::default();
        let camera =
            GizmoCamera::from_projection(&projection, &transform, Vec2::splat(400.), 1.).unwrap();
        let arrow = move_arrows(camera, origin)
            .into_iter()
            .flatten()
            .find(|a| a.constraint == MoveConstraint::X)
            .unwrap();
        let at = arrow.screen[1] / 400.;
        let canvas = app
            .world_mut()
            .spawn((
                AssetPreviewCanvas,
                ComputedNode {
                    size: Vec2::splat(400.),
                    inverse_scale_factor: 1.,
                    ..default()
                },
                RelativeCursorPosition {
                    cursor_over: true,
                    normalized: Some(at),
                },
                UiInteraction::Hovered,
            ))
            .id();
        app.world_mut()
            .spawn((AssetPreviewCamera, projection, transform));
        app.insert_resource(runtime);
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        state.auto_key = auto_key;
        state.current_mut().unwrap().select_node(0);
        (app, canvas, at)
    }

    #[test]
    fn rig_rotation_uses_visible_target_joint_and_converts_back_to_source_axes() {
        use bevy::ecs::system::RunSystemOnce;
        use feathrise_editor_animation_model::request::{PreviewRigAnimation, RigPreviewRequest};
        use crate::{data::Keyframe, retarget::{mapping, tests::test_rig}};

        let (mut app, source, _) = super::super::editor_tests::app_context();
        let root = app.world().resource::<AnimationHost>().asset_root().to_owned();
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        let mut document = test_rig(1., 0., 0.);
        let node = 4;
        let mut clip = document.new_imported_clip("转臂");
        clip.push_transform_channel(node, &document.nodes[node].name, "rotation", vec![Keyframe {
            time: 0., value: Quat::IDENTITY.to_array().into(), in_tangent: vec![], out_tangent: vec![],
        }]).unwrap();
        document.clips.push(clip);
        // 辅助骨位于可见关节之前。手柄的父空间必须与公共映射按真实父链算出的校正一致。
        let mut target = test_rig(1., 0., -0.3);
        let mut helper = target.nodes[node].clone();
        helper.name = "手柄辅助骨".into();
        helper.rotation = Quat::from_rotation_x(-0.4).to_array();
        target.nodes[node].parent = Some(target.nodes.len());
        target.nodes.push(helper);
        let mapping = mapping(&document, &target).unwrap();
        let pair = mapping.retarget.as_ref().unwrap().mapping.pair(node).unwrap();
        let (before, after) = (pair.before, pair.after);
        assert!(!before.abs_diff_eq(Quat::IDENTITY, 1e-5));
        *state.current_mut().unwrap() = Session::new(document);
        let revision = state.source_revision();
        state.rig_preview = Some(RigPreviewRequest {
            ticket: revision, source: source.clone(), ready: true, failed: false,
            request: PreviewRigAnimation {
                model_path: "rig.glb".into(), animation_path: "motion.glb".into(), clip_index: 0,
                host_path: "rig.glb".into(), host_generation: 1, host_tab: 1, asset_root: root,
                recheck_source: false,
            },
        });
        state.pose_tool = PoseTool::Rotate;
        let mut runtime = super::super::preview::for_input_tests(state.document_snapshot().unwrap());
        runtime.in_place_hidden_scene = Some(Entity::PLACEHOLDER);
        let request = state.model_binding_revision;
        let parent_rotation = Quat::from_rotation_y(0.6);
        let parent = app.world_mut().spawn(GlobalTransform::from(Transform::from_rotation(parent_rotation))).id();
        let origin = Vec3::new(1.0, 2.0, 3.0);
        let joint = app.world_mut().spawn((GlobalTransform::from_translation(origin), ChildOf(parent))).id();
        let mut binding = BindingState {
            active: true,
            identity: Some(BindingIdentity {
                source, revision, request, model: "rig.glb".into(), retarget: true, target: None, embedded_generation: None,
            }),
            mapping: Some(mapping),
            ..default()
        };
        binding.banks[0].scanned = true;
        binding.banks[0].nodes.insert(node, joint);
        binding.banks[1].scanned = true;
        app.insert_resource(runtime).insert_resource(binding);
        let (center, basis) = app.world_mut().run_system_once(move |
            state: Res<AnimationEditorState>, runtime: Res<PreviewRuntime>, targets: RigPoseTargets,
        | targets.frame(&state, &runtime, runtime.published_pose.as_ref().unwrap(), node))
            .unwrap().expect("已发布的目标关节有且仅有旋转工具");
        assert_eq!(center, origin);
        let (_, basis, _) = basis.to_scale_rotation_translation();
        let delta_world = Quat::from_rotation_z(0.2);
        let new_source = basis.inverse() * delta_world * basis;
        let new_target = parent_rotation * before * new_source * after;
        assert!(new_target.abs_diff_eq(delta_world * parent_rotation * before * after, 1.0e-5));
    }

    #[test]
    fn canvas_tool_shortcuts_switch_and_do_not_steal_text_or_outside_keys() {
        let (mut app, canvas, at) = fixture(true);
        assert!(app.world().resource::<AnimationEditorState>().pose_tool == PoseTool::Move);
        let press = |app: &mut App, key| {
            let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
            *keys = default();
            keys.press(key);
            drop(keys);
            app.update();
        };
        press(&mut app, KeyCode::KeyR);
        assert!(app.world().resource::<AnimationEditorState>().pose_tool == PoseTool::Rotate);
        assert!(
            !app.world()
                .resource::<ButtonInput<KeyCode>>()
                .just_pressed(KeyCode::KeyR)
        );
        app.world_mut()
            .get_mut::<RelativeCursorPosition>(canvas)
            .unwrap()
            .cursor_over = false;
        press(&mut app, KeyCode::KeyG);
        assert!(app.world().resource::<AnimationEditorState>().pose_tool == PoseTool::Rotate);
        assert!(
            app.world()
                .resource::<ButtonInput<KeyCode>>()
                .just_pressed(KeyCode::KeyG)
        );
        app.world_mut()
            .get_mut::<RelativeCursorPosition>(canvas)
            .unwrap()
            .cursor_over = true;
        app.insert_resource(feathrise_editor_ui::ActiveNumericInput {
            entity: Some(canvas),
            ..default()
        });
        press(&mut app, KeyCode::KeyG);
        assert!(app.world().resource::<AnimationEditorState>().pose_tool == PoseTool::Rotate);
        app.world_mut()
            .resource_mut::<feathrise_editor_ui::ActiveNumericInput>()
            .entity = None;
        app.init_resource::<bevy::input_focus::InputFocus>();
        for native in [false, true] {
            let field = if native {
                app.world_mut().spawn(bevy::text::EditableText::default()).id()
            } else {
                app.world_mut().spawn(feathrise_editor_core::EditorTextInput).id()
            };
            app.world_mut().resource_mut::<bevy::input_focus::InputFocus>()
                .set(field, bevy::input_focus::FocusCause::Navigated);
            press(&mut app, KeyCode::KeyG);
            assert!(app.world().resource::<AnimationEditorState>().pose_tool == PoseTool::Rotate);
            assert!(app.world().resource::<ButtonInput<KeyCode>>().just_pressed(KeyCode::KeyG),
                "普通文字焦点也保有G键，不仅保护IME输入帧");
            app.world_mut().resource_mut::<bevy::input_focus::InputFocus>().clear();
        }
        press(&mut app, KeyCode::KeyG);
        assert!(app.world().resource::<AnimationEditorState>().pose_tool == PoseTool::Move);
        assert!(
            !app.world()
                .resource::<AnimationEditorState>()
                .current()
                .unwrap()
                .dirty()
        );
        begin_move(&mut app, canvas, at); // 切换后的真实箭头可直接起手拖动，而非只改按钮选中色。
        press(&mut app, KeyCode::KeyR);
        assert!(app.world().resource::<AnimationEditorState>().pose_tool == PoseTool::Move);
    }

    fn begin_move(app: &mut App, canvas: Entity, at: Vec2) {
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Left);
        app.update();
        assert!(app.world().resource::<PoseInputState>().gesture.is_some());
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .clear();
        app.world_mut()
            .get_mut::<RelativeCursorPosition>(canvas)
            .unwrap()
            .normalized = Some(at + Vec2::new(0.1, 0.));
        app.update();
        assert!(
            app.world()
                .resource::<AnimationEditorState>()
                .current()
                .unwrap()
                .pose
                .as_ref()
                .unwrap()
                .get(0)
                .unwrap()
                .transform
                .translation
                .x
                > 0.1
        );
        assert!(
            app.world()
                .resource::<AnimationEditorState>()
                .pending
                .is_none()
        );
    }

    fn click_published_move_handle(app: &mut App, canvas: Entity) {
        click_move_node(app, canvas, 0);
    }

    fn click_move_node(app: &mut App, canvas: Entity, node: usize) {
        let origin = app.world().resource::<PreviewRuntime>().published_pose.as_ref().unwrap().world[node]
            .transform_point3(Vec3::ZERO);
        let camera = app.world_mut().query_filtered::<(&Projection, &GlobalTransform), With<AssetPreviewCamera>>()
            .single(app.world()).unwrap();
        let camera = GizmoCamera::from_projection(camera.0, camera.1, Vec2::splat(400.), 1.).unwrap();
        let arrow = move_arrows(camera, origin).into_iter().flatten()
            .find(|arrow| arrow.constraint == MoveConstraint::X).unwrap();
        app.world_mut().get_mut::<RelativeCursorPosition>(canvas).unwrap().normalized = Some(arrow.screen[1] / 400.);
        *app.world_mut().resource_mut::<ButtonInput<MouseButton>>() = default();
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
        app.update();
    }

    #[test]
    fn kinematics_drag_rotates_both_parents_and_auto_keys_once_or_cancels() {
        use super::super::{kinematics_tests, components::AnimationAction, control};
        for cancel in [false, true] {
            let (mut app, canvas, _) = fixture(true);
            let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
            let path = state.active.clone().unwrap();
            state.sessions.insert(path, Session::new(kinematics_tests::legs()));
            state.select_current_clip();
            state.select_pose_node(3);
            control::action(&mut state, AnimationAction::ToggleIk);
            let runtime = super::super::preview::for_input_tests(state.document_snapshot().unwrap());
            app.insert_resource(runtime);
            click_move_node(&mut app, canvas, 3);
            assert!(app.world().resource::<PoseInputState>().gesture.as_ref().unwrap().chain.is_some());
            app.world_mut().resource_mut::<ButtonInput<MouseButton>>().clear();
            *app.world_mut().get_mut::<RelativeCursorPosition>(canvas).unwrap().normalized.as_mut().unwrap()
                += Vec2::new(0.035, 0.);
            app.update();
            let draft = app.world().resource::<AnimationEditorState>().current().unwrap().pose.as_ref().unwrap();
            assert_eq!(draft.len(), 2);
            for node in [1, 2] {
                let value = draft.get(node).unwrap();
                assert!(value.contains(PoseProperty::Rotation));
                assert!(!value.contains(PoseProperty::Translation));
                assert_ne!(value.transform.rotation, Quat::IDENTITY);
            }
            if cancel { app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Escape); }
            app.world_mut().resource_mut::<ButtonInput<MouseButton>>().release(MouseButton::Left);
            app.update();
            let state = app.world().resource::<AnimationEditorState>();
            if cancel { assert!(state.pending.is_none() && state.current().unwrap().pose.is_none()); }
            else { assert!(matches!(state.pending, Some(PendingAction::Command(super::super::types::Command::Pose { .. })))); }
        }
    }

    #[test]
    fn bone_collection_lock_rejects_handles_numeric_pose_and_partial_ik() {
        use super::super::{kinematics_tests, components::AnimationAction, control};
        use feathrise_editor_animation_model::data::{BONE_LOCKED, BoneCollectionEdit::*, tests::with_bone_group};
        for (member, setting) in [
            (3, SetVisible { index: 0, visible: false }),
            (3, SetLocked { index: 0, locked: true }),
            (2, SetLocked { index: 0, locked: true }),
        ] {
            let (mut app, canvas, _) = fixture(true);
            let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
            let doc = with_bone_group(&kinematics_tests::legs(), &[member], setting);
            *state.current_mut().unwrap() = Session::new(doc);
            state.select_current_clip();
            state.select_pose_node(3);
            if member == 2 { control::action(&mut state, AnimationAction::ToggleIk); }
            if state.current().unwrap().document.bone_locked(3) {
                state.edit_pose(3, Transform::IDENTITY, Transform::from_translation(Vec3::X));
                assert_eq!(state.status, BONE_LOCKED);
            }
            let runtime = super::super::preview::for_input_tests(state.document_snapshot().unwrap());
            app.insert_resource(runtime);
            click_move_node(&mut app, canvas, 3);
            let state = app.world().resource::<AnimationEditorState>();
            if member == 2 { assert_eq!(state.status, BONE_LOCKED); }
            assert!(app.world().resource::<PoseInputState>().gesture.is_none());
            assert!(state.pending.is_none() && state.current().unwrap().pose.is_none());
        }
    }

    #[test]
    fn pose_drag_cannot_publish_or_restore_into_a_replaced_document() {
        for reopen in [false, true] {
            let (mut app, canvas, at) = fixture(true);
            begin_move(&mut app, canvas, at);
            let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
            let session = state.current_mut().unwrap();
            let replacement = (*session.document).clone();
            if reopen {
                *session = Session::new(replacement);
                session.set_pose(1, Transform::IDENTITY, PoseProperty::Rotation);
            } else {
                session.document = std::sync::Arc::new(replacement);
            }
            app.world_mut().resource_mut::<ButtonInput<MouseButton>>().release(MouseButton::Left);
            app.update();
            let state = app.world().resource::<AnimationEditorState>();
            assert!(state.pending.is_none() && app.world().resource::<PoseInputState>().gesture.is_none());
            let draft = state.current().unwrap().pose.as_ref();
            if reopen { assert!(draft.unwrap().get(1).is_some()); } else { assert!(draft.is_none()); }
        }
    }

    #[test]
    fn read_only_canvas_ignores_pose_tools_and_keeps_bone_selection() {
        let (mut app, canvas, _) = fixture(true);
        app.world_mut().resource_mut::<AnimationEditorState>().exit_animation_edit();
        for (key, tool) in [(KeyCode::KeyR, PoseTool::Move), (KeyCode::KeyG, PoseTool::Rotate)] {
            app.world_mut().resource_mut::<AnimationEditorState>().pose_tool = tool;
            let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
            *keys = default();
            keys.press(key);
            drop(keys);
            app.update();
            assert!(app.world().resource::<AnimationEditorState>().pose_tool == tool);
        }
        app.world_mut().resource_mut::<AnimationEditorState>().pose_tool = PoseTool::Move;
        click_published_move_handle(&mut app, canvas);
        assert!(app.world().resource::<PoseInputState>().gesture.is_none());

        select_joint_on_canvas(&mut app, canvas, 1);
        let state = app.world().resource::<AnimationEditorState>();
        assert_eq!(state.current().unwrap().selected_node, Some(1));
        assert_eq!(app.world().resource::<GlbTreeSelection>().pending_node(state.source().unwrap()), Some(1));
        assert!(state.pending.is_none() && !state.current().unwrap().dirty());
    }

    fn select_joint_on_canvas(app: &mut App, canvas: Entity, node: usize) {
        let camera = app.world_mut().query_filtered::<(&Projection, &GlobalTransform), With<AssetPreviewCamera>>()
            .single(app.world()).unwrap();
        let camera = GizmoCamera::from_projection(camera.0, camera.1, Vec2::splat(400.), 1.).unwrap();
        let selected = app.world().resource::<AnimationEditorState>().current().unwrap().selected_node;
        let mut runtime = app.world_mut().resource_mut::<PreviewRuntime>();
        let target = runtime.published_pose.as_ref().unwrap().world[node].transform_point3(Vec3::ZERO);
        runtime.published_skeleton_view = Some(super::super::preview::SkeletonView { camera, selected, onion: None });
        drop(runtime);
        app.world_mut().get_mut::<RelativeCursorPosition>(canvas).unwrap().normalized = camera.project(target);
        let mut mouse = app.world_mut().resource_mut::<ButtonInput<MouseButton>>();
        *mouse = default();
        mouse.press(MouseButton::Left);
        drop(mouse);
        app.update();
        let started = std::time::Instant::now();
        while app.world().resource::<PoseInputState>().pick.is_some() {
            assert!(started.elapsed() < std::time::Duration::from_secs(5), "预览选骨任务应完成");
            app.update();
            std::thread::yield_now();
        }
    }

    #[test]
    fn cleared_tree_pose_rejects_the_old_handle_and_canvas_can_reselect_the_same_joint() {
        let (mut app, canvas, _) = fixture(true);
        app.world_mut().resource_mut::<AnimationEditorState>().clear_pose_node();
        click_published_move_handle(&mut app, canvas);
        assert!(app.world().resource::<PoseInputState>().gesture.is_none());
        assert!(!app.world().resource::<AnimationEditorState>().current().unwrap().dirty());
        select_joint_on_canvas(&mut app, canvas, 0);
        let state = app.world().resource::<AnimationEditorState>();
        assert_eq!(state.current().unwrap().selected_node, Some(0));
        assert_eq!(app.world().resource::<GlbTreeSelection>().pending_node(state.source().unwrap()), Some(0));
        click_published_move_handle(&mut app, canvas);
        assert!(app.world().resource::<PoseInputState>().gesture.is_some());
    }

    #[test]
    fn interrupted_pose_drag_never_inserts_a_key() {
        for reason in ["丢失左键", "中键导航", "右键取消", "视口变宽"] {
            let (mut app, canvas, at) = fixture(true);
            begin_move(&mut app, canvas, at);
            if reason == "视口变宽" {
                app.world_mut().get_mut::<ComputedNode>(canvas).unwrap().size.x += 80.;
            }
            let mut mouse = app.world_mut().resource_mut::<ButtonInput<MouseButton>>();
            mouse.release(MouseButton::Left);
            match reason {
                "丢失左键" => mouse.clear(),
                "中键导航" => mouse.press(MouseButton::Middle),
                "右键取消" => mouse.press(MouseButton::Right),
                _ => {}
            }
            app.update();
            let state = app.world().resource::<AnimationEditorState>();
            assert!(app.world().resource::<PoseInputState>().gesture.is_none(), "{reason}");
            assert!(state.current().unwrap().pose.is_none(), "{reason}");
            assert!(state.pending.is_none() && !state.current().unwrap().dirty(), "{reason}");
        }
    }

    #[test]
    fn weights_taking_over_canvas_restores_pose_without_auto_keying() {
        let (mut app, canvas, at) = fixture(true);
        begin_move(&mut app, canvas, at);
        app.world_mut().resource_mut::<AnimationHost>().weights_own_viewport = true;
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().release(MouseButton::Left);
        app.update();
        let state = app.world().resource::<AnimationEditorState>();
        assert!(app.world().resource::<PoseInputState>().gesture.is_none());
        assert!(state.current().unwrap().pose.is_none());
        assert!(state.pending.is_none() && !state.current().unwrap().dirty());
    }

    #[test]
    fn scene_drag_uses_the_instance_parent_and_cancels_on_replacement() {
        use feathrise_editor_animation_model::host::SceneAnimationView;
        let (mut app, _, _) = fixture(true);
        let parent = Mat4::from_scale_rotation_translation(Vec3::new(2., 1., 3.),
            Quat::from_rotation_y(std::f32::consts::FRAC_PI_2), Vec3::new(8., 3., 2.));
        let mut runtime = app.world_mut().resource_mut::<PreviewRuntime>();
        let pose = std::sync::Arc::get_mut(runtime.published_pose.as_mut().unwrap()).unwrap();
        let before = pose.local[0];
        pose.world[0] = parent * before.to_matrix();
        let origin = pose.world[0].transform_point3(Vec3::ZERO);
        let camera = GizmoCamera::from_projection(&Projection::default(),
            &GlobalTransform::from(Transform::from_translation(origin + Vec3::new(0., 2., 6.)).looking_at(origin, Vec3::Y)),
            Vec2::splat(400.), 1.).unwrap();
        let tip = move_arrows(camera, origin)[0].as_ref().unwrap().world[1];
        let root = app.world_mut().spawn_empty().id();
        let mut host = app.world_mut().resource_mut::<AnimationHost>();
        host.tab = feathrise_editor_core::PresetWorkspaceTab::Scene;
        host.scene_view = Some(SceneAnimationView { entity: root, camera, cursor: camera.project(tip), hovered: true });
        let asset_root = host.asset_root().to_owned();
        let mut preview = app.world_mut().resource_mut::<AssetPreviewState>();
        let path = preview.selected_path.clone().unwrap();
        preview.selected_tab = Some(91);
        app.world_mut().resource_mut::<AssetPreviewWorkspace>().scene_animation = Some(SceneAnimationTarget {
            id: 91, scene: default(), asset_root, path, root, instance: "one".into(), index: 0, world: parent, layer: 0, model_tool: false,
        });
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
        app.update();
        app.world_mut().resource_mut::<AnimationHost>().scene_view.as_mut().unwrap().cursor = camera.project(tip + Vec3::X);
        app.update();
        let state = app.world().resource::<AnimationEditorState>();
        let draft = state.current().unwrap().pose.as_ref().unwrap().get(0).unwrap();
        let world_delta = parent.transform_vector3(draft.transform.translation - before.translation);
        assert!(world_delta.abs_diff_eq(Vec3::X, 1e-4), "{world_delta:?}");
        app.world_mut().resource_mut::<AssetPreviewWorkspace>().scene_animation.as_mut().unwrap().root = Entity::PLACEHOLDER;
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().release(MouseButton::Left);
        app.update();
        let state = app.world().resource::<AnimationEditorState>();
        assert!(state.current().unwrap().pose.is_none() && state.pending.is_none());
    }

    #[test]
    fn combined_gizmo_locks_the_hit_channel_and_plane_for_the_whole_drag() {
        use feathrise_editor_animation_model::gizmo::{MovePlane, rotation_rings, transform::move_plane_corners};
        for property in PoseProperty::ALL {
            let (mut app, canvas, _) = fixture(false);
            app.world_mut().resource_mut::<AnimationEditorState>().pose_tool = PoseTool::Transform;
            let before = app.world().resource::<PreviewRuntime>().published_pose.as_ref().unwrap().local[0];
            let origin = before.translation;
            let (projection, transform) = app.world_mut().query_filtered::<(&Projection, &GlobalTransform),
                With<AssetPreviewCamera>>().single(app.world()).unwrap();
            let camera = GizmoCamera::from_projection(projection, transform, Vec2::splat(400.), 1.).unwrap();
            let handles = TransformHandles::from(PoseTool::Transform);
            let (start, end) = match property {
                PoseProperty::Translation => {
                    let length = camera.handle_length(origin).unwrap();
                    let corners = move_plane_corners(origin, length, MovePlane::Xy);
                    let center = corners[0].lerp(corners[2], 0.5);
                    let at = camera.project(center).unwrap();
                    assert_eq!(handles.pick(camera, origin, Mat3::IDENTITY, at, false, false, true),
                        Some(TransformHandle::Plane(MovePlane::Xy)));
                    (at, at + Vec2::new(0.08, 0.06))
                }
                PoseProperty::Rotation => {
                    let ring = rotation_rings(camera, origin)[2].take().unwrap();
                    let at = ring.screen.iter().map(|p| *p / 400.).find(|&p|
                        handles.pick(camera, origin, Mat3::IDENTITY, p, false, false, true)
                            == Some(TransformHandle::Rotate(MoveConstraint::Z))).unwrap();
                    (at, at + Vec2::new(0.07, 0.08))
                }
                PoseProperty::Scale => {
                    let at = camera.project(origin).unwrap();
                    (at, at + Vec2::X * 0.06)
                }
            };
            app.world_mut().get_mut::<RelativeCursorPosition>(canvas).unwrap().normalized = Some(start);
            app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
            app.update();
            app.world_mut().get_mut::<RelativeCursorPosition>(canvas).unwrap().normalized = Some(end);
            app.world_mut().resource_mut::<ButtonInput<MouseButton>>().release(MouseButton::Left);
            app.update();
            let state = app.world().resource::<AnimationEditorState>();
            let value = state.current().unwrap().pose.as_ref().unwrap().get(0).unwrap();
            assert_eq!(state.pose_tool, PoseTool::Transform);
            for channel in PoseProperty::ALL { assert_eq!(value.contains(channel), channel == property); }
            match property {
                PoseProperty::Translation => {
                    let delta = value.transform.translation - before.translation;
                    assert!(delta.x.abs() > 0.01 && delta.y.abs() > 0.01 && delta.z == 0.0);
                }
                PoseProperty::Rotation => assert_ne!(value.transform.rotation, before.rotation),
                PoseProperty::Scale => assert!(value.transform.scale.cmpgt(before.scale).all()),
            }
        }
    }

    #[test]
    fn gizmo_release_records_once_and_escape_restores_the_draft() {
        let (mut app, canvas, at) = fixture(true);
        begin_move(&mut app, canvas, at);
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .release(MouseButton::Left);
        app.update();
        assert!(matches!(
            app.world().resource::<AnimationEditorState>().pending,
            Some(PendingAction::Command(
                super::super::editing::Command::Pose { .. }
            ))
        ));
        let (mut app, canvas, at) = fixture(true);
        begin_move(&mut app, canvas, at);
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::Escape);
        app.update();
        let state = app.world().resource::<AnimationEditorState>();
        assert!(state.current().unwrap().pose.is_none());
        assert!(state.pending.is_none());
        assert!(!state.current().unwrap().dirty());
    }
    #[test]
    fn manual_pose_blocks_interpolation_until_explicitly_reset() {
        use super::super::{components::*, control};
        let (mut app, canvas, at) = fixture(false);
        begin_move(&mut app, canvas, at);
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().release(MouseButton::Left);
        app.update();
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        let pose = state.current().unwrap().pose.clone();
        let document = state.document_snapshot().unwrap();
        control::action(&mut state, AnimationAction::CycleInterpolation);
        assert!(state.pending.is_none(), "修改插值不能通过后台编辑清掉未插帧姿势");
        assert_eq!(state.current().unwrap().pose, pose);
        assert!(state.current().unwrap().dirty());
        assert!(std::sync::Arc::ptr_eq(&document, &state.document_snapshot().unwrap()));
        control::action(&mut state, AnimationAction::ResetPose);
        control::action(&mut state, AnimationAction::CycleInterpolation);
        assert!(matches!(state.pending, Some(PendingAction::Edit(Edit::Interpolation { .. }))));
    }

    #[test]
    fn pose_input_rejects_published_pose_from_another_clip_or_document() {
        use super::super::{components::AnimationAction, control};
        use std::sync::Arc;
        for change_clip in [true, false] {
            let (mut app, canvas, _) = fixture(true);
            let document = {
                let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
                let mut document = (*state.document_snapshot().unwrap()).clone();
                document.clips[1] = document.clips[0].clone();
                for key in &mut document.clips[1].channels[0].keys {
                    key.value[1] += 0.5;
                }
                *state.current_mut().unwrap() = Session::new(document);
                state.document_snapshot().unwrap()
            };
            // 保留上一份完整画面，模拟新采样和分帧发布仍未完成的真实窗口。
            app.insert_resource(super::super::preview::for_input_tests(document.clone()));
            {
                let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
                if change_clip {
                    control::action(&mut state, AnimationAction::NextClip);
                    // 模拟明确选定另一动作后进入编辑，只考察旧姿态的身份保护。
                    assert!(state.select_current_clip() && state.enter_animation_edit());
                } else {
                    let mut document = (*document).clone();
                    for key in &mut document.clips[0].channels[0].keys {
                        key.value[1] += 0.5;
                    }
                    state.current_mut().unwrap().document = Arc::new(document);
                    state.changed();
                }
            }
            app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
            app.update();
            let interaction = app.world().resource::<PoseInputState>();
            assert!(interaction.gesture.is_none(), "旧动作或旧文档不能作为新编辑的姿势起点");
            assert!(interaction.pick.is_none(), "旧姿态也不能按新文档的节点索引启动拾取");
            let state = app.world().resource::<AnimationEditorState>();
            assert!(state.current().unwrap().pose.is_none());
            assert!(state.pending.is_none());
            let document = state.document_snapshot().unwrap();
            let clip = state.active_clip();
            app.insert_resource(super::super::preview::for_input_tests_at(document, clip, 0.0, None));
            click_published_move_handle(&mut app, canvas);
            assert!(app.world().resource::<PoseInputState>().gesture.is_some(), "当前动作完整发布后恢复手柄操作");
        }
    }

    #[test]
    fn paused_seek_waits_for_current_pose_while_playback_can_freeze_the_displayed_frame() {
        let (mut app, canvas, _) = fixture(true);
        app.world_mut().resource_mut::<AnimationEditorState>().seek(1.0);
        click_published_move_handle(&mut app, canvas);
        assert!(app.world().resource::<PoseInputState>().gesture.is_none());
        assert!(app.world().resource::<PoseInputState>().pick.is_none());
        assert_eq!(app.world().resource::<AnimationEditorState>().position(), 1.0);
        app.world_mut().resource_mut::<AnimationEditorState>().playing = true;
        click_published_move_handle(&mut app, canvas);
        assert!(app.world().resource::<PoseInputState>().gesture.is_some());
        let state = app.world().resource::<AnimationEditorState>();
        assert_eq!(state.position(), 0.0, "播放中从已经显示的完整帧开始，而非尚未发布的播放头");
        assert!(!state.playing);
    }

    #[test]
    fn reset_pose_cannot_revive_the_last_displayed_manual_transform() {
        use super::super::{components::AnimationAction, control};
        let (mut app, canvas, at) = fixture(false);
        begin_move(&mut app, canvas, at);
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().release(MouseButton::Left);
        app.update();
        let (document, draft) = {
            let state = app.world().resource::<AnimationEditorState>();
            (state.document_snapshot().unwrap(), state.current().unwrap().pose.clone())
        };
        assert!(draft.is_some());
        app.insert_resource(super::super::preview::for_input_tests_at(document.clone(), 0, 0.0, draft));
        control::action(&mut app.world_mut().resource_mut::<AnimationEditorState>(), AnimationAction::ResetPose);
        click_published_move_handle(&mut app, canvas);
        assert!(app.world().resource::<PoseInputState>().gesture.is_none());
        assert!(app.world().resource::<PoseInputState>().pick.is_none());
        assert!(!app.world().resource::<AnimationEditorState>().current().unwrap().dirty());
        app.insert_resource(super::super::preview::for_input_tests(document));
        click_published_move_handle(&mut app, canvas);
        assert!(app.world().resource::<PoseInputState>().gesture.is_some());
    }

    #[test]
    fn manual_pose_is_dirty_and_cannot_be_lost_by_scrub_or_save() {
        let (mut app, canvas, at) = fixture(false);
        begin_move(&mut app, canvas, at);
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .release(MouseButton::Left);
        app.update();
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        assert!(state.current().unwrap().dirty());
        assert!(state.pending.is_none());
        state.seek(1.0);
        assert_eq!(state.position(), 0.0);
        // 顶栏与工程保存最终共用这个入口，尚未插帧的姿势不能被保存覆盖。
        let path = state.source().unwrap().to_owned();
        let error = super::super::drive::launch_save(&mut state, &path, None).unwrap_err();
        assert!(error.contains("未提交姿态"), "{error}");
        assert!(state.work.is_none() && state.pending.is_none());
        super::super::control::action(
            &mut state,
            super::super::components::AnimationAction::ResetPose,
        );
        assert!(!state.current().unwrap().dirty());
    }
}
