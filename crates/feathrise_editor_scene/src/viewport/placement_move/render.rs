//! 场景手柄几何与拾取共用同一实际相机；工程视口沿用已有语义预览。

use super::super::modes::{ViewportMode, ViewportModeState};
use super::super::LayerCandidateState;
use super::{
    group_types::GroupPhase,
    input::{placement_scale_basis, selected_record, yaw_only},
    math::{MoveCamera, move_plane_corners},
    resources::PlacementMoveState,
    rotation::rotation_ring,
    scale::{scale_gizmo, UNIFORM_SCALE_RADIUS, frame_scale_basis},
    types::{MoveAxis, MoveHandle, MovePlane, TransformHandles},
};
use crate::authoring::EditorAuthoringSession;
use crate::components::SceneEditorViewport;
use crate::resources::{SceneEditorState, SceneEditorViewportState};
use crate::types::EditorTool;
use crate::ui::{
    asset_preview::{AnimationEditorState, AssetPreviewState, gltf_tree::TreeView, morph_author},
    gltf_browser::EditorGltfBrowserState,
    placement_transform::PlacementTransformInputState,
    scene_motion::Workbench,
    sidebars::{EditorRightSidebarTab, SceneEditorSidebarState},
    vegetation_preset_editor::{PresetWorkspaceTab, VegetationPresetEditorState},
};
use bevy::{ecs::system::SystemParam, prelude::*, ui::RelativeCursorPosition};
use feathrise_author_tools::{AuthorTool, TransformPreview};
use crate::viewport::tool_preview::{AuthorToolFrame, foreground::{Canvas, Foreground}};
use crate::standalone::embedded_snapshot::EmbeddedSnapshotState;
use feathrise_editor_animation_model::gizmo::{self, MeshEditTool, MoveConstraint};

#[derive(SystemParam)]
pub(crate) struct NodeGizmoHost<'w, 's> {
    browser: Res<'w, EditorGltfBrowserState>,
    tree: TreeView<'w>,
    preview: Option<Res<'w, AssetPreviewState>>,
    animation: Option<Res<'w, AnimationEditorState>>,
    morph: Option<Res<'w, morph_author::Tool>>,
    sidebar: Option<Res<'w, SceneEditorSidebarState>>,
    pointer: crate::viewport::context::ViewportPointer<'w, 's>,
}

pub(crate) fn draw_placement_move(
    editor: Res<SceneEditorState>,
    session: Res<EditorAuthoringSession>,
    state: Res<PlacementMoveState>,
    mode: Res<ViewportModeState>,
    viewport: Option<Res<SceneEditorViewportState>>,
    nodes: Query<(&ComputedNode, &RelativeCursorPosition), With<SceneEditorViewport>>,
    host: NodeGizmoHost,
    candidates: Res<LayerCandidateState>,
    workspace: Res<VegetationPresetEditorState>,
    transform: Res<PlacementTransformInputState>,
    mut tools: ResMut<AuthorToolFrame>,
    multi_selection: Option<Res<crate::viewport::multi_select::PlacementSelectionSet>>,
    animation: Option<Res<Workbench>>,
    snapshot: Option<Res<EmbeddedSnapshotState>>,
    mouse: Res<ButtonInput<MouseButton>>,
    mut foreground: ResMut<Foreground>,
) {
    if !editor.open
        || !(mode.mode == ViewportMode::Select || editor.placement_transform_enabled && mode.mode.transforms_placement())
        || editor.tool != EditorTool::Inspect
        || editor.scene_transition_in_progress
        || editor.new_scene_dialog_open
        || transform.relocation_armed()
    {
        return;
    }
    let local = !snapshot.is_some_and(|snapshot| snapshot.enabled);
    let held = mouse.pressed(MouseButton::Left);
    if workspace.active_tab != PresetWorkspaceTab::Scene {
        use crate::viewport::components::ViewportHost;
        let (Some(display), Some(animation), Some(preview), Some(frame)) = (
            state.source_display.as_ref(), host.animation.as_deref(), host.preview.as_deref(),
            host.pointer.current_frame(ViewportHost::Asset),
        ) else { return; };
        if !local || !mode.mode.transforms_placement() || animation.editing_animation()
            || host.morph.as_deref().is_some_and(|tool| tool.active())
            || host.sidebar.as_ref().is_some_and(|sidebar| matches!(sidebar.right, EditorRightSidebarTab::Weights | EditorRightSidebarTab::Rigging))
            || !display.current_asset(&host.tree, animation, preview, &editor) { return; }
        let size = frame.camera.size * frame.camera.inverse_scale;
        let pointer = frame.cursor.map(|point| point * size);
        foreground.set_host(ViewportHost::Asset);
        tools.set_host(ViewportHost::Asset);
        let mut canvas = foreground.canvas(size);
        PlacementGizmo {
            camera: frame.camera, origin: display.origin, basis: display.basis, building: false, local,
            animated: false, yaw_only: false, active: state.hover,
            guide: state.source_drag.as_ref().filter(|_| held).map(|drag| drag.handle),
            yaw: 0.0, before_yaw: None, anchor: None,
        }.draw(mode.mode, pointer, &mut tools, &mut canvas);
        return;
    }
    let browser = &host.browser;
    let (Some(viewport), Ok((node, relative))) = (viewport, nodes.single()) else { return; };
    let Some(camera) = MoveCamera::new(&editor, &viewport, node.inverse_scale_factor()) else { return; };
    let size = camera.size * camera.inverse_scale;
    let pointer = relative.normalized.map(|point| point * size);
    let mut canvas = foreground.canvas(size);
    if let Some(selection) = multi_selection.as_ref().filter(|selection| selection.members.len() > 1) {
        if selection.ready_for_viewport(&session) || state.group.is_some() {
            PlacementGizmo {
                camera, origin: selection.center + state.group_delta(), basis: Mat3::IDENTITY,
                active: state.group.as_ref().map(|group| group.handle).or(state.hover),
                guide: state.group.as_ref().filter(|group| held && group.phase == GroupPhase::Dragging).map(|group| group.handle),
                building: false, local, animated: false,
                yaw_only: selection.terrain_patch_selected || !crate::authoring::placement_pose::placement_supports_full_rotation(),
                yaw: state.group.as_ref().map_or(0.0, |group| group.rotation.to_euler(EulerRot::YXZ).0.to_degrees()),
                before_yaw: None, anchor: None,
            }.draw(mode.mode, pointer, &mut tools, &mut canvas);
        }
        return; // 多选始终绘制共同中心手柄，不借用单体选择。
    }
    if browser.transform_source_node().is_some() {
        if local && mode.mode.transforms_placement()
            && let Some(display) = state.source_display.as_ref().filter(|display| display.current(&browser, session.revision))
        {
            PlacementGizmo {
                camera, origin: display.origin, basis: display.basis, building: false, local,
                animated: false, yaw_only: false, active: state.hover,
                guide: state.source_drag.as_ref().filter(|_| held).map(|drag| drag.handle),
                yaw: 0.0, before_yaw: None, anchor: None,
            }.draw(mode.mode, pointer, &mut tools, &mut canvas);
        }
        return;
    }
    if mode.mode.transforms_placement()
        && let Some(target) = super::wall::Target::selected(&editor, &session, &candidates, &viewport)
        && let Some(origin) = state.wall.displayed_origin(&target, session.boundary_revision)
    {
        let active = state.wall.active_handle();
        let pose = state.wall.preview(target.index, target.path, session.boundary_revision);
        PlacementGizmo {
            camera, origin, basis: target.scale_basis(), building: false, local, animated: false, yaw_only: true,
            active: active.or(state.hover), guide: active.filter(|_| held),
            yaw: target.yaw() + pose.map_or(0.0, |pose| pose.yaw),
            before_yaw: pose.map(|_| target.yaw()), anchor: None,
        }.draw(mode.mode, pointer, &mut tools, &mut canvas);
        return;
    }
    let Some((_, record)) = selected_record(&editor, &session, &browser, &candidates, &viewport)
    else {
        return;
    };
    let preview = state
        .drag
        .as_ref()
        .or_else(|| state.pending_building.as_ref().map(|pending| &pending.drag))
        .filter(|drag| drag.before.id == record.id && drag.author_revision == session.revision);
    let Some(draft) = session.draft.as_ref() else { return; };
    let animated = animation.as_ref().filter(|workbench| workbench.owns(&draft.scene_id, &record.id));
    let displayed = preview.map_or(record, |drag| &drag.preview);
    let (origin, basis, scale) = if let Some(workbench) = animated {
        if !workbench.can_pose(&draft.scene_id, &record.id) { return; }
        let Some(pose) = state.animation_pose(&draft.scene_id, &record.id)
            .or_else(|| workbench.pose_for(record, &draft.scene_id)) else { return; };
        (Vec3::from_array(pose.translation), frame_scale_basis(pose.rotation_degrees), pose.scale)
    } else {
        let Ok(frame) = crate::authoring::placement_pose::placement_record_frame(draft, record) else { return; };
        let origin = preview.map_or_else(|| frame.as_transform().transform_point(record.translation.into()),
            |drag| drag.preview_world_position());
        (origin, placement_scale_basis(frame, displayed), displayed.scale)
    };
    let building = record.building_preset_id.is_some();
    if local && animated.is_none() && let Some(guide) = super::light::LightGuide::new(origin, basis, displayed) {
        let active = preview.map(|drag| drag.handle).or(state.hover);
        guide.draw(camera, &mut canvas, active);
    }
    if local && let Some((wind_grade, edge_fade)) = crate::authoring::wind_zones::parameters(&displayed.asset_target) {
        draw_wind_zone(camera, &mut canvas, origin, basis, Vec3::from_array(scale), wind_grade, edge_fade);
    }
    PlacementGizmo {
        camera, origin, basis, building, local, animated: animated.is_some(),
        yaw_only: animated.is_none() && yaw_only(record),
        active: preview.map(|drag| drag.handle).or(state.hover),
        guide: preview.filter(|_| held && state.drag.is_some()).map(|drag| drag.handle),
        yaw: preview.map_or(record.yaw_degrees, |drag| drag.preview.yaw_degrees),
        before_yaw: preview.map(|drag| drag.before.yaw_degrees),
        anchor: (building && preview.is_some()).then_some(record.translation),
    }.draw(mode.mode, pointer, &mut tools, &mut canvas);
}

/// 元素编辑只提供世界选区中心和可用操作；手柄使用与对象模式相同的绘制。
pub(crate) fn draw_element_transform(
    camera: MoveCamera,
    origin: Vec3,
    handles: TransformHandles,
    horizontal: bool,
    active: Option<MoveHandle>,
    guide: Option<MoveHandle>,
    cursor: Option<Vec2>,
    tools: &mut AuthorToolFrame,
    foreground: &mut Foreground,
) {
    let size = camera.size * camera.inverse_scale;
    let mut canvas = foreground.canvas(size);
    PlacementGizmo {
        camera, origin, basis: Mat3::IDENTITY, building: horizontal, local: true,
        animated: false, yaw_only: false, active, guide,
        yaw: 0.0, before_yaw: None, anchor: None,
    }.draw(handles, cursor.map(|point| point * size), tools, &mut canvas);
}

fn draw_wind_zone(camera: MoveCamera, canvas: &mut Canvas, origin: Vec3, basis: Mat3, size: Vec3, wind_grade: f32, edge_fade: f32) {
    let half = size * 0.5;
    let tint = Color::srgb_u8(107, 218, 224);
    draw_wind_box(camera, canvas, origin, basis, half, tint);
    let inner = half - Vec3::splat(edge_fade);
    if edge_fade > 0.0 && inner.cmpgt(Vec3::ZERO).all() {
        // 浅色内框标出达到完整风级的位置。过渡宽于任一半边长时，整个盒子都处于过渡带。
        draw_wind_box(camera, canvas, origin, basis, inner, tint.with_alpha(0.48));
    }

    // 0 级静风仍显示体积和过渡，只有存在有效气流时才画方向箭头。
    let horizontal = (-basis.z_axis).with_y(0.0);
    if wind_grade == 0.0 || horizontal.length_squared() <= 1e-12 { return; }
    let forward = horizontal.normalize();
    let length = (half / (basis.transpose() * forward).abs()).min_element();
    let tip = origin + forward * (length * 0.85);
    let tail = origin - forward * (length * 0.7);
    let wing = half.min_element() * 0.22;
    let base = tip - forward * (wing * 1.8);
    let side = forward.cross(Vec3::Y);
    canvas.world_line(camera, tail, tip, 2.5, tint);
    for side in [side, -side, Vec3::Y, Vec3::NEG_Y] {
        canvas.world_line(camera, base + side * wing, tip, 2.5, tint);
    }
}

fn draw_wind_box(camera: MoveCamera, canvas: &mut Canvas, origin: Vec3, basis: Mat3, half: Vec3, tint: Color) {
    // 单位盒与运行时采样体积一致，用正在预览的公共变换绘制十二条边。
    let corners: [Vec3; 8] = std::array::from_fn(|index| {
        let sign = |bit| if index & bit == 0 { -1.0 } else { 1.0 };
        origin + basis * (half * Vec3::new(sign(1), sign(2), sign(4)))
    });
    for (index, corner) in corners.into_iter().enumerate() {
        for bit in [1, 2, 4] {
            if index & bit == 0 {
                canvas.world_line(camera, corner, corners[index | bit], 1.5, tint);
            }
        }
    }
}

struct PlacementGizmo {
    camera: MoveCamera,
    origin: Vec3,
    basis: Mat3,
    building: bool,
    local: bool,
    animated: bool,
    yaw_only: bool,
    active: Option<MoveHandle>,
    guide: Option<MoveHandle>,
    yaw: f32,
    before_yaw: Option<f32>,
    anchor: Option<[f32; 3]>,
}

const COPPER: Color = Color::srgba(0.745, 0.529, 0.243, 0.8);

impl PlacementGizmo {
    fn tint(&self, handle: MoveHandle, normal: Color) -> Color {
        handle_color(normal, self.active == Some(handle))
    }

    fn draw(self, handles: impl Into<TransformHandles>, pointer: Option<Vec2>, tools: &mut AuthorToolFrame, canvas: &mut Canvas) {
        let handles = handles.into();
        if self.local && self.guide == Some(MoveHandle::UniformScale) {
            // 等比拖动期间凸显中心和径向反馈，松开后恢复可选择的轴、平面和外环。
            self.publish_scale_center(tools);
            if let Some((center, pointer)) = canvas.point(self.camera, self.origin).zip(pointer) {
                canvas.radial_scale_guide(center, pointer, UNIFORM_SCALE_RADIUS);
            }
            return;
        }
        if self.local && let Some(handle) = self.guide && let Some(length) = self.camera.handle_length(self.origin) {
            // 单轴、平面与局部缩放按已捕获的约束绘制。自由旋转和等比缩放没有轴线。
            for axis in MoveAxis::ALL {
                let direction = axis.direction();
                let direction = if handle.scales_axis(axis) {
                    self.basis * direction
                } else if handle.moves_axis(axis)
                    || handle == MoveHandle::RotationY && axis == MoveAxis::Y
                    || matches!(handle, MoveHandle::AnimationRotation(constraint) if constraint.axis() == Some(direction))
                {
                    direction
                } else { continue; };
                // 按参考图调成同一轴色的浅色贯穿线，长线经过模型表面时仍易识别。
                let tint = transform_axis_color(axis, true).mix(&Color::srgb_u8(198, 198, 198), 0.5);
                canvas.guide(self.camera, self.origin, direction, length, tint);
            }
        }
        if handles.shows(ViewportMode::Move) { self.draw_move(tools, canvas); }
        if handles.shows(ViewportMode::Rotate) { self.draw_rotate(tools, canvas); }
        if handles.shows(ViewportMode::Scale) && !self.building {
            self.draw_scale(handles.mode == ViewportMode::Transform, tools, canvas);
        }
    }

    fn draw_move(&self, tools: &mut AuthorToolFrame, canvas: &mut Canvas) {
        let Some(length) = self.camera.handle_length(self.origin) else { return; };
        let axes = visible_axes(self.camera, self.origin, length, if self.building { 0b101 } else { 0b111 });
        let active_axes = match self.active {
            Some(MoveHandle::Axis(axis)) => axes & (1 << axis.index()),
            _ => 0,
        };
        let plane = self.camera.plane_quad(self.origin, length).is_some();
        tools.push(AuthorTool::Transform(TransformPreview::Move {
            spatial: false, origin: self.origin.to_array(), length, axes, active_axes, plane,
            plane_active: plane && self.active == Some(MoveHandle::XzPlane), plane_cross: false,
            plane_color: transform_axis_color(MoveAxis::Y, false).to_linear().to_f32_array(),
            color_active: active_move_color(self.active),
            axis_colors: axis_colors(), anchor: self.anchor, marker_radius: self.anchor.map(|_| length * 0.15),
        }));
        if self.local && !self.building {
            for plane in [MovePlane::Xy, MovePlane::Yz] {
                let corners = move_plane_corners(self.origin, length, plane);
                if let Some(points) = self.camera.project_quad(corners) {
                    canvas.plane(points, transform_axis_color(plane.normal(), self.active == Some(MoveHandle::from(plane))));
                }
            }
        }
    }

    fn draw_rotate(&self, tools: &mut AuthorToolFrame, canvas: &mut Canvas) {
        if !self.local || self.yaw_only {
            if !self.animated && let Some(ring) = rotation_ring(self.camera, self.origin) {
                tools.push(AuthorTool::Transform(TransformPreview::Rotate {
                    origin: self.origin.to_array(), radius: ring.world[0].distance(self.origin),
                    yaw_degrees: Some(self.yaw), before_yaw_degrees: self.before_yaw,
                    color: transform_axis_color(MoveAxis::Y, self.active == Some(MoveHandle::RotationY)).to_linear().to_f32_array(),
                }));
            }
            return;
        }
        gizmo::handle_segments(MeshEditTool::Rotate, *self.camera, self.origin, |constraint, a, b| {
            let active = self.active == Some(MoveHandle::AnimationRotation(constraint));
            let color = match constraint {
                MoveConstraint::X => transform_axis_color(MoveAxis::X, active),
                MoveConstraint::Y => transform_axis_color(MoveAxis::Y, active),
                MoveConstraint::Z => transform_axis_color(MoveAxis::Z, active),
                MoveConstraint::View => handle_color(Color::WHITE, active),
            };
            canvas.world_line(self.camera, a, b, 3., color);
        });
    }

    fn publish_scale_center(&self, tools: &mut AuthorToolFrame) {
        if let Some(corners) = feathrise_editor_animation_model::gizmo::scale::center_frame(*self.camera, self.origin)
            && let Some(preview) = screen_scale_preview(self.origin, corners, self.tint(MoveHandle::UniformScale, Color::WHITE))
        {
            tools.push(AuthorTool::Transform(preview));
        }
    }

    fn draw_scale(&self, combined: bool, tools: &mut AuthorToolFrame, canvas: &mut Canvas) {
        if !self.local { self.publish_scale_center(tools); return; }
        use feathrise_editor_animation_model::gizmo::scale::{ScaleShape, ScaleTarget};
        let Some(geometry) = scale_gizmo(self.camera, self.origin, self.basis, combined) else { return; };
        geometry.shapes(|target, shape| {
            let active = self.active == Some(MoveHandle::from(target));
            let color = match target {
                ScaleTarget::Axis(axis) => transform_axis_color(axis, active),
                ScaleTarget::Plane(plane) => transform_axis_color(plane.normal(), active),
                ScaleTarget::Uniform => self.tint(MoveHandle::UniformScale, Color::WHITE),
            };
            match shape {
                ScaleShape::Center => self.publish_scale_center(tools),
                ScaleShape::Line(a, b) => canvas.world_line(self.camera, a, b, 2., color),
                ScaleShape::Quad(corners) => if let Some(points) = canvas.quad_points(self.camera, corners) {
                    if matches!(target, ScaleTarget::Plane(_)) { canvas.plane(points, color); }
                    else { canvas.quad(points, color); }
                },
            }
        });
    }
}

/// 发送前保留原相机的逐轴退化门；共享绘制端不能把不可拾取的轴重新画出来。
pub(crate) fn visible_axes(camera: MoveCamera, origin: Vec3, length: f32, allowed: u8) -> u8 {
    MoveAxis::ALL.into_iter().fold(0, |mask, axis| {
        let bit = 1 << axis.index();
        mask | if allowed & bit != 0 && camera.axis_segment(origin, axis, length).is_some() { bit } else { 0 }
    })
}

pub(crate) fn axis_colors() -> [[f32; 4]; 3] {
    MoveAxis::ALL.map(|axis| transform_axis_color(axis, false).to_linear().to_f32_array())
}

pub(crate) fn transform_axis_color(axis: MoveAxis, active: bool) -> Color {
    // Blender 默认轴色。悬停和捕获只提高不透明度，轴与平面保持其方向色。
    let color = match axis {
        MoveAxis::X => Color::srgb_u8(255, 51, 82),
        MoveAxis::Y => Color::srgb_u8(139, 220, 0),
        MoveAxis::Z => Color::srgb_u8(40, 144, 255),
    };
    handle_color(color, active)
}

pub(crate) fn handle_color(color: Color, active: bool) -> Color {
    color.with_alpha(if active { 1. } else { 0.6 })
}

pub(crate) fn active_move_color(handle: Option<MoveHandle>) -> [f32; 4] {
    let tint = match handle {
        Some(MoveHandle::Axis(axis)) => transform_axis_color(axis, true),
        Some(MoveHandle::XzPlane) => transform_axis_color(MoveAxis::Y, true),
        _ => COPPER,
    };
    tint.to_linear().to_f32_array()
}

/// 继续使用原screen_square的实际四角，只把显示转换为正交基与世界半边长。
pub(super) fn screen_scale_preview(origin: Vec3, corners: [Vec3; 4], color: Color) -> Option<TransformPreview> {
    let right = (corners[1] - corners[0]) * 0.5;
    let up = (corners[3] - corners[0]) * 0.5;
    Some(TransformPreview::Scale {
        origin: origin.to_array(), right: right.try_normalize()?.to_array(), up: up.try_normalize()?.to_array(),
        half_size: right.length(), color: color.to_linear().to_f32_array(), cube: false,
    })
}
