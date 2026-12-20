//! 场景手柄几何与拾取共用同一实际相机；工程视口沿用已有语义预览。

use super::super::modes::{ViewportMode, ViewportModeState};
use super::super::LayerCandidateState;
use super::{
    group_types::GroupPhase,
    input::{placement_scale_basis, selected_record, yaw_only},
    math::MoveCamera,
    resources::PlacementMoveState,
    scale::frame_scale_basis,
    types::{MoveHandle, TransformHandles},
};
use crate::authoring::EditorAuthoringSession;
use crate::viewport::components::ViewportHost;
use crate::resources::{SceneEditorState, SceneEditorViewportState};
use crate::types::EditorTool;
use crate::ui::{
    asset_preview::{AnimationEditorState, AssetPreviewState, gltf_tree::TreeView},
    gltf_browser::EditorGltfBrowserState,
    placement_transform::PlacementTransformInputState,
    scene_motion::Workbench,
    sidebars::{EditorRightSidebarTab, SceneEditorSidebarState},
};
use bevy::{ecs::system::SystemParam, prelude::*};
use crate::viewport::tool_preview::{AuthorToolFrame, ToolRenderer, foreground::{Canvas, Foreground}};
use crate::standalone::embedded_snapshot::EmbeddedSnapshotState;
use feathrise_editor_animation_model::{gizmo::presentation::PlacementGizmo, types::PoseGizmo};
pub(crate) use feathrise_editor_animation_model::gizmo::presentation::{
    active_move_color, axis_colors, handle_color, transform_axis_color, visible_axes,
};
#[cfg(test)]
pub(super) use feathrise_editor_animation_model::gizmo::presentation::screen_scale_preview;

#[derive(SystemParam)]
pub(crate) struct NodeGizmoHost<'w, 's> {
    browser: Res<'w, EditorGltfBrowserState>,
    tree: TreeView<'w>,
    preview: Option<Res<'w, AssetPreviewState>>,
    media: Option<Res<'w, crate::ui::asset_preview::AssetPreviewWorkspace>>,
    animation: Option<Res<'w, AnimationEditorState>>,
    sidebar: Option<Res<'w, SceneEditorSidebarState>>,
    pointer: crate::viewport::context::ViewportPointer<'w, 's>,
}

pub(crate) fn draw_placement_move(
    renderer: Res<ToolRenderer>,
    editor: Res<SceneEditorState>,
    session: Res<EditorAuthoringSession>,
    state: Res<PlacementMoveState>,
    mode: Res<ViewportModeState>,
    viewport: Option<Res<SceneEditorViewportState>>,
    host: NodeGizmoHost,
    candidates: Res<LayerCandidateState>,
    transform: Res<PlacementTransformInputState>,
    mut tools: ResMut<AuthorToolFrame>,
    multi_selection: Option<Res<crate::viewport::multi_select::PlacementSelectionSet>>,
    animation: Option<Res<Workbench>>,
    snapshot: Option<Res<EmbeddedSnapshotState>>,
    mouse: Res<ButtonInput<MouseButton>>,
    mut foreground: ResMut<Foreground>,
) {
    if !editor.open
        || host.media.as_ref().is_some_and(|media| media.scene_animation.is_some())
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
    let Some(owner) = host.pointer.document_host() else { return; };
    let asset = owner == ViewportHost::Asset;
    let Some(frame) = host.pointer.current_frame(owner) else { return; };
    let camera = frame.camera;
    let size = camera.size * camera.inverse_scale;
    let pointer = frame.cursor.map(|point| point * size);
    let mut canvas = foreground.canvas(size);
    let browser = &host.browser;
    if !asset && let Some(selection) = multi_selection.as_ref().filter(|selection| selection.members.len() > 1) {
        if selection.ready_for_viewport(&session) || state.group.is_some() {
            (renderer.handles)(&PlacementGizmo {
                camera, origin: selection.center + state.group_delta(), basis: Mat3::IDENTITY,
                active: state.group.as_ref().map(|group| group.handle).or(state.hover),
                guide: state.group.as_ref().filter(|group| held && group.phase == GroupPhase::Dragging).map(|group| group.handle),
                building: false, local, animated: false,
                yaw_only: selection.terrain_patch_selected || !crate::authoring::placement_pose::placement_supports_full_rotation(),
                yaw: state.group.as_ref().map_or(0.0, |group| group.rotation.to_euler(EulerRot::YXZ).0.to_degrees()),
                before_yaw: None, anchor: None,
            }, mode.mode.into(), pointer, &mut tools, &mut canvas);
        }
        return; // 多选始终绘制共同中心手柄，不借用单体选择。
    }
    // 源节点仅按当前内容核对身份，手柄、旋转环和拖动引导均沿用同一份实际相机投影。
    if asset || browser.transform_source_node().is_some() {
        let Some(display) = state.source_display.as_ref() else { return; };
        if !local || !mode.mode.transforms_placement() { return; }
        if asset {
            let (Some(animation), Some(preview)) = (host.animation.as_deref(), host.preview.as_deref()) else { return; };
            if animation.editing_animation()
                || host.sidebar.as_ref().is_some_and(|sidebar| matches!(sidebar.right, EditorRightSidebarTab::Weights | EditorRightSidebarTab::Rigging))
                || !display.current_asset(&host.tree, animation, preview, &editor) { return; }
        } else if !display.current(browser, session.revision) { return; }
        (renderer.handles)(&PlacementGizmo {
            camera, origin: display.origin, basis: display.basis, building: false, local,
            animated: false, yaw_only: false, active: state.hover,
            guide: state.source_drag.as_ref().filter(|_| held).map(|drag| drag.handle),
            yaw: 0.0, before_yaw: None, anchor: None,
        }, mode.mode.into(), pointer, &mut tools, &mut canvas);
        return;
    }
    let Some(viewport) = viewport else { return; };
    if mode.mode.transforms_placement()
        && let Some(target) = super::wall::Target::selected(&editor, &session, &candidates, &viewport)
        && let Some(origin) = state.wall.displayed_origin(&target, session.boundary_revision)
    {
        let active = state.wall.active_handle();
        let pose = state.wall.preview(target.index, target.path, session.boundary_revision);
        (renderer.handles)(&PlacementGizmo {
            camera, origin, basis: target.scale_basis(), building: false, local, animated: false, yaw_only: true,
            active: active.or(state.hover), guide: active.filter(|_| held),
            yaw: target.yaw() + pose.map_or(0.0, |pose| pose.yaw),
            before_yaw: pose.map(|_| target.yaw()), anchor: None,
        }, mode.mode.into(), pointer, &mut tools, &mut canvas);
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
    (renderer.handles)(&PlacementGizmo {
        camera, origin, basis, building, local, animated: animated.is_some(),
        yaw_only: animated.is_none() && yaw_only(record),
        active: preview.map(|drag| drag.handle).or(state.hover),
        guide: preview.filter(|_| held && state.drag.is_some()).map(|drag| drag.handle),
        yaw: preview.map_or(record.yaw_degrees, |drag| drag.preview.yaw_degrees),
        before_yaw: preview.map(|drag| drag.before.yaw_degrees),
        anchor: (building && preview.is_some()).then_some(record.translation),
    }, mode.mode.into(), pointer, &mut tools, &mut canvas);
}

/// 在角色姿态发布后加入本帧公共前景，动画模块不再维护独立的线框手柄。
pub(crate) fn draw_pose_transform(
    renderer: Res<ToolRenderer>,
    pose: Option<ResMut<PoseGizmo>>,
    mut tools: ResMut<AuthorToolFrame>,
    mut foreground: ResMut<Foreground>,
) {
    let Some(mut pose) = pose else { return; };
    let Some(frame) = pose.frame.as_ref() else { return; };
    let camera = MoveCamera(frame.camera);
    let before = (tools.preview.items.len(), foreground.vertex_count());
    draw_element_transform(&renderer, camera, frame.origin, frame.basis, frame.mode.into(),
        frame.active.map(Into::into), frame.guide.map(Into::into), frame.cursor, &mut tools, &mut foreground);
    pose.submitted = tools.error.is_none() && before != (tools.preview.items.len(), foreground.vertex_count());
}

/// 网格与动画只提供选区中心、局部缩放基和当前约束，统一走对象的手柄绘制。
pub(crate) fn draw_element_transform(
    renderer: &ToolRenderer,
    camera: MoveCamera,
    origin: Vec3,
    basis: Mat3,
    handles: TransformHandles,
    active: Option<MoveHandle>,
    guide: Option<MoveHandle>,
    cursor: Option<Vec2>,
    tools: &mut AuthorToolFrame,
    foreground: &mut Foreground,
) {
    let size = camera.size * camera.inverse_scale;
    let mut canvas = foreground.canvas(size);
    (renderer.handles)(&PlacementGizmo {
        camera, origin, basis, building: false, local: true,
        animated: false, yaw_only: false, active, guide,
        yaw: 0.0, before_yaw: None, anchor: None,
    }, handles, cursor.map(|point| point * size), tools, &mut canvas);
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
