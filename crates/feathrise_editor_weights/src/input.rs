//! 画布捕获、单点拾取和按逻辑像素采样的笔刷提示。

use feathrise_editor_glb_model::weights::{Operation, Selection, Tool};
use super::{
    animation::{AnimationEditorState, AnimationPreviewRuntime, WeightBinding},
    posed::{Bookmark, Capture, Gesture},
    resources::{Reason, Stroke, WeightEditor},
    skeleton::BoneTargets,
    systems::{Gate, Target, queue},
};
use feathrise_editor_scene_model::{
    viewport::{ViewportCanvas, ViewportPointer},
    sidebars::{EditorRightSidebarTab, SceneEditorSidebarState},
};
use feathrise_editor_animation_model::media::AssetPreviewNavigation;
use feathrise_editor_weights_model::host::WeightHost;
use bevy::{
    prelude::*,
    ui::{FocusPolicy, RelativeCursorPosition},
};
use std::{collections::VecDeque, sync::atomic::Ordering};

pub(super) fn input(
    mut state: ResMut<WeightEditor>,
    target: Target,
    gate: Gate,
    editor: Res<WeightHost>,
    sidebar: Res<SceneEditorSidebarState>,
    mut animation: Option<ResMut<AnimationEditorState>>,
    mut motion: Option<ResMut<AnimationPreviewRuntime>>,
    binding: Option<Res<WeightBinding>>,
    navigation: Res<AssetPreviewNavigation>,
    input: feathrise_editor_ui::CanvasPointer,
    mut keys: Option<ResMut<ButtonInput<KeyCode>>>,
    pointer: ViewportPointer,
    mut bones: ResMut<BoneTargets>,
) {
    let mouse = &input.buttons;
    state.mouse = false;
    let canvas = pointer.frame(target.host());
    let moving = animation.as_deref().is_some_and(AnimationEditorState::weight_motion_active);
    let enabled = gate.open(&editor)
        && state.pose_handoff.is_none()
        && sidebar.right == EditorRightSidebarTab::Weights
        && state.session.as_ref().is_some_and(|session| {
            target.matches(&session.key)
                && target.projection_ready(session)
                && gate.source_available(&session.key)
                && !super::systems::source_conflict(animation.as_deref(), session)
                && (!moving || binding.as_deref().is_some_and(|binding|
                    target.pose_projection_ready(&session.source, binding)))
                && !session.stale
                && match session.tool {
                    Tool::Bone => session.show_skeleton && target.visible(session),
                    Tool::Set => false,
                    tool if moving => tool == Tool::Point || tool.paint() && !session.original,
                    _ => !session.original,
                }
        })
        && pointer.focused();
    if state.stroke.as_ref().is_some_and(|stroke| stroke.released || stroke.cancelled) {
        if state.stroke.as_ref().is_some_and(|stroke| stroke.released && !stroke.cancelled)
            && gate.open(&editor) && pointer.focused()
            && keys.as_ref().is_some_and(|keys| keys.just_pressed(KeyCode::Escape))
        {
            if let Some(keys) = keys.as_deref_mut() { keys.clear_just_pressed(KeyCode::Escape); }
            let stroke = state.stroke.as_mut().expect("已确认笔画仍在处理");
            stroke.cancelled = true;
            stroke.cancelled_by_user = true;
            stroke.dabs.clear();
            if let Some(work) = state.work.as_ref() { work.cancel.store(true, Ordering::Release); }
            state.notice = "正在取消本笔，原有权重草稿会保留".into();
            state.bump();
        }
        return;
    }
    if state.confirmed_pose_stroke.is_some() && gate.open(&editor) && pointer.focused()
        && keys.as_ref().is_some_and(|keys| keys.just_pressed(KeyCode::Escape))
    {
        if let Some(keys) = keys.as_deref_mut() { keys.clear_just_pressed(KeyCode::Escape); }
        // 已完成的笔画仍留在局部草稿；用户可返回权重页继续提交或显式放弃。
        state.confirmed_pose_stroke = None;
        state.notice = "已停止等待模型历史，权重草稿仍保留".into();
        state.bump();
        return;
    }
    if state.stroke.is_none() {
        if !enabled || !gate.can_press(&editor) || state.busy() || bones.picking()
            || !mouse.just_pressed(MouseButton::Left) || !input.primary_active()
            || !pointer.accepts(target.host()) { return; }
        let Some(frame) = canvas else { return; };
        let Some(position) = input.start(frame.hovered, frame.cursor) else { return; };
        let view = frame.camera;
        let Some(session) = state.session.as_ref() else {
            return;
        };
        if session.tool == Tool::Bone {
            // 骨骼点击只更新当前关节，播放仍使用已发布的动作姿态。
            let pose = moving.then(|| motion.as_deref().and_then(|motion| motion.published_pose.as_ref())).flatten();
            bones.request_pick(session, view, pose, position);
            state.mouse = true;
            return;
        }
        let problem = if moving {
            let (Some(animation), Some(motion), Some(binding)) = (
                animation.as_deref_mut(),
                motion.as_deref_mut(),
                binding.as_deref(),
            ) else {
                return;
            };
            let Some((frame, root)) = motion.freeze_weight_frame(animation, binding, &session.key.path)
            else {
                state.notice = "请等待工程动作的当前姿态显示后再操作".into();
                state.bump();
                return;
            };
            Some(Gesture::new(
                Bookmark {
                    frame,
                    view: navigation.view,
                },
                root,
                std::sync::Arc::downgrade(motion.published_pose.as_ref().expect("冻结动作帧必须有已发布姿态")),
            ))
        } else {
            None
        };
        let brush = session.brush();
        let dabs = if brush.tool.paint() {
            VecDeque::from([position])
        } else {
            VecDeque::new()
        };
        let extend = keys
            .as_ref()
            .is_some_and(|keys| keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]));
        // 静置索引用模型局部坐标，动作采样已包含实例世界变换，不能再乘一次。
        let projection = view.projection();
        let projection = if !moving && target.preview.scene_tool_active() {
            let Some(local) = projection.in_model_space(target.world_from_model()) else { return };
            local
        } else { projection };
        state.stroke = Some(Stroke {
            surface: session.surface,
            document: std::sync::Arc::downgrade(&session.doc),
            before: session.drafts[session.surface].weights.clone(),
            brush,
            view: projection,
            latest: position,
            last_queued: position,
            dabs,
            extend,
            released: false,
            cancelled: false,
            cancelled_by_user: false,
            problem,
        });
        state.mouse = true;
        // 快速笔画也要取到真实终点。不能延迟到下一帧再把那时的鼠标位置当作松手。
        if !mouse.just_released(MouseButton::Left) { return; }
    }

    if let Some(stroke) = state.stroke.as_mut() {
        let escape = keys
            .as_ref()
            .is_some_and(|keys| keys.just_pressed(KeyCode::Escape));
        if escape && let Some(keys) = keys.as_deref_mut() {
            keys.clear_just_pressed(KeyCode::Escape);
        }
        let release = mouse.just_released(MouseButton::Left);
        let position = canvas.and_then(|frame| input.position(frame.cursor));
        if escape
            || !enabled
            || stroke.problem.as_ref().is_some_and(|gesture| {
                animation.as_deref().zip(motion.as_deref()).zip(binding.as_deref())
                    .is_none_or(|((animation, motion), binding)|
                        !gesture.current(animation, motion, binding, target.path().unwrap_or_default()))
            })
            || canvas.is_none_or(|frame| frame.camera.size != stroke.view.size)
            || stroke.problem.is_none() && target.preview.scene_tool_active()
                && canvas.is_none_or(|frame| frame.camera.projection().in_model_space(target.world_from_model()) != Some(stroke.view))
            || !input.primary_active() || position.is_none()
        {
            stroke.cancelled = true;
            stroke.cancelled_by_user = escape;
            stroke.dabs.clear();
        } else if let (Some(frame), Some(position)) = (canvas, position) {
            let normalized = position.clamp(Vec2::splat(-0.5), Vec2::splat(0.5));
            if !stroke.brush.tool.paint() || frame.cursor_over {
                stroke.advance(normalized, release);
            }
        }
        stroke.released = release;
        let select = !stroke.brush.tool.paint() && (stroke.released || stroke.cancelled);
        if escape && let Some(work) = state.work.as_ref() { work.cancel.store(true, Ordering::Release); }
        state.mouse = true; // 包括松键帧，笔画从视口拖到别处也不触发场景作者工具。
        if select {
            let stroke = state.stroke.take().expect("当前选区手势");
            if !stroke.cancelled {
                let selection = Selection {
                    view: stroke.view,
                    cursor: stroke.latest,
                    extend: stroke.extend,
                    visible: stroke.brush.visible_only,
                };
                if let Some(gesture) = stroke.problem {
                    // 点选使用已显示动作帧的同一姿态及原始顶点身份。
                    state.capture = Some(super::posed::Sampling::Motion(Capture::new(gesture, selection)));
                    state.notice = "正在计算问题帧点选…".into();
                    state.bump();
                } else {
                    queue(
                        &mut state,
                        Operation::Select(selection, None),
                        Reason::Display,
                    );
                }
            }
        }
    }
}

#[derive(Component)]
pub(super) struct CursorOverlay;

pub(super) fn setup_overlay(
    mut commands: Commands,
    canvases: Query<Entity, Added<feathrise_editor_ui::DocumentCanvas>>,
) {
    for canvas in &canvases {
        commands.spawn((
            CursorOverlay,
            Node {
                display: Display::None,
                position_type: PositionType::Absolute,
                border: UiRect::all(px(1)),
                ..default()
            },
            BorderColor::all(Color::srgb(0.35, 0.95, 0.89)),
            FocusPolicy::Pass,
            Pickable::IGNORE,
            ChildOf(canvas),
        ));
    }
}

pub(super) fn present_overlay(
    state: Res<WeightEditor>,
    target: Target,
    sidebar: Res<SceneEditorSidebarState>,
    animation: Option<Res<AnimationEditorState>>,
    canvas: Query<(&ViewportCanvas, &ComputedNode, &RelativeCursorPosition)>,
    mut overlays: Query<(&ChildOf, &mut Node), With<CursorOverlay>>,
) {
    let brush = (|| {
        let session = state.session.as_ref()?;
        let moving = animation.as_deref().is_some_and(AnimationEditorState::weight_motion_active);
        if !target.matches(&session.key) || !target.visible(session) || !target.projection_ready(session)
            || sidebar.right != EditorRightSidebarTab::Weights
            || session.stale
            || session.original && !moving
        {
            return None;
        }
        let (_, node, cursor) = canvas.iter().find(|(host, _, _)| host.0 == target.host())?;
        let size = node.size() * node.inverse_scale_factor();

        if session.tool.paint() && !session.original && cursor.cursor_over() {
            let position = (cursor.normalized? + 0.5) * size;
            let radius = session.radius;
            return Some((position - radius, Vec2::splat(radius * 2.0), radius));
        }
        None
    })();
    for (parent, mut node) in &mut overlays {
        if let Some((min, size, radius)) = brush
            && canvas.get(parent.parent()).is_ok_and(|(host, ..)| host.0 == target.host())
        {
            node.display = Display::Flex;
            node.left = px(min.x);
            node.top = px(min.y);
            node.width = px(size.x);
            node.height = px(size.y);
            node.border_radius = BorderRadius::all(px(radius));
        } else if node.display != Display::None {
            node.display = Display::None;
        }
    }
}
