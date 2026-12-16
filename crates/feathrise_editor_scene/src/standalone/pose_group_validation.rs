//! 自有角色夹具在同一帧编辑手臂和骨盆，经视口选骨、拖动手柄、插帧与保存后从新进程重开。

use super::validation_fixture::ui_visible;
use crate::{
    asset_catalog::{EditorAssetCatalog, request_asset_reveal},
    resources::SceneEditorState,
    types::EditorAction,
    ui::{
        asset_preview::{
            AnimationEditorState, AssetPreviewState, AssetPreviewWorkspace, OpenAssetPreview, gltf_tree, validation_item_fields,
            animation::workflow_validation as bridge,
            rigging_validation::viewport_more_button,
        },
        file_manager_validation::{DRAG_RELEASE_FRAME, move_cursor, pointer_click, pointer_drag},
        placement_transform::PlacementTransformField, scene_source_glb::SourceNodeInspector,
        sidebars::{EditorRightSidebarTab, SceneEditorSidebarState},
    },
};
use bevy::{
    app::AppExit,
    math::DVec2,
    prelude::*,
    render::view::screenshot::{Screenshot, ScreenshotCaptured},
    tasks::{IoTaskPool, Task, futures::check_ready},
    ui::UiGlobalTransform,
    window::PrimaryWindow,
};
use bridge::{AnimationCommand as Action, KeyIdentity};
use feathrise_editor_animation_model::{
    data::{ContentItem, ContentKind, Keyframe},
    gizmo::{GizmoCamera, MoveConstraint, RING_SEGMENTS, move_arrows, rotation_delta, rotation_rings,
        scale::UNIFORM_SCALE_RADIUS, transform::{TransformHandle, TransformHandles}},
    media::{AssetPreviewCanvas, AssetPreviewContent, AssetPreviewPhase},
    preview::PreviewRuntime,
    request::{GlbTreeRow, GlbTreeSelection},
    resources::BindingState,
    types::{PoseGizmo, PoseTool},
};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

const NEUTRAL_MODEL: &str = "roles/nested/hero.glb";
const POSE_TIME: f32 = 0.5;
const HIP_X: f32 = 0.25;
const ARM_DEGREES_X: f32 = 35.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Reveal,
    Open,
    OpenCreateMenu,
    Create,
    Enter,
    Seek,
    ManualKeys,
    Arm,
    SetArm,
    TypeArm,
    DragScale,
    ResetScale,
    CheckScaleRestored,
    DragArm,
    SelectTool,
    PickHips,
    TransformTool,
    DragHips,
    Insert,
    Undo,
    Redo,
    Save,
    Receipt,
    SelectSavedClip,
    OpenSavedTimeline,
    EditSavedTimeline,
    Reopen,
    ReadSavedFrame,
    ReviewHips,
    FirstFrame,
    Capture,
    Finish,
}

#[derive(Resource)]
struct Probe {
    assets: PathBuf,
    model: &'static str,
    output: PathBuf,
    reopen: bool,
    phase: Phase,
    started: Instant,
    click: Option<(DVec2, u8)>,
    drag: Option<(DVec2, DVec2, u8)>,
    initial_clips: Option<usize>,
    tracks: Option<Tracks>,
    arm_scale_factor: f32,
    arm_scale: Option<Vec3>,
    first_frame_binding: u64,
    rest_capture: bool,
    report: Value,
}

struct Tracks {
    clip: usize,
    hips: usize,
    arm: usize,
    hips_channel: usize,
    arm_channel: usize,
    hips_name: String,
    arm_name: String,
    hips_rest: Vec3,
    arm_rest: Quat,
    arm_parent: Quat,
    hips_parent: Mat4,
    drag_tolerance: f32,
}

#[derive(Resource)]
struct ImageWrite(Task<Result<usize, String>>);

pub fn install(app: &mut App, output: PathBuf, assets: PathBuf, model: &'static str, reopen: bool) {
    app.insert_resource(Probe {
        assets,
        model,
        output,
        reopen,
        phase: Phase::Reveal,
        started: Instant::now(),
        click: None,
        drag: None,
        initial_clips: None,
        tracks: None,
        arm_scale_factor: 1.0,
        arm_scale: None,
        first_frame_binding: 0,
        rest_capture: false,
        report: Value::Null,
    })
    .add_systems(Last, drive);
}

fn drive(world: &mut World) {
    world.resource_scope(|world, mut probe: Mut<Probe>| {
        let result = if probe.started.elapsed() > Duration::from_secs(120) {
            Err(format!(
                "姿势组验收超时于 {:?}，目标时间 {}，已发布 {:?}，树已就绪 {}，右栏 {:?}：{}",
                probe.phase, if probe.rest_capture || probe.phase == Phase::FirstFrame { 0. } else { POSE_TIME },
                world.resource::<PreviewRuntime>().published_pose.as_ref().map(|pose| pose.time),
                gltf_tree::validation_tree_settled(world, &probe.assets.join(probe.model)),
                validation_item_fields(world), bridge::diagnostic(world)
            ))
        } else {
            advance(world, &mut probe)
        };
        match result {
            Ok(false) => {}
            Ok(true) => finish(world, &probe, probe.report.clone()),
            Err(error) => {
                // 报告区分「尚未写入目标姿势」和「目标按钮被滚动视区裁剪」，保留原验收条件。
                let action = match probe.phase {
                    Phase::Undo => Some(EditorAction::Undo),
                    Phase::Redo => Some(EditorAction::Redo),
                    Phase::Save => Some(EditorAction::Save),
                    _ => None,
                };
                let button = action.map(|action| {
                    let entity = super::scene_format_validation::action_button(world, action);
                    json!({"enabled":entity.is_some(),"center_visible":entity.is_some_and(|id| ui_visible(world,id))})
                });
                let pair = probe.tracks.as_ref().and_then(|tracks| {
                    let (hips, arm) = tracks.keys(world).ok()?;
                    Some(json!({"hips_times":hips.iter().map(|key| key.time).collect::<Vec<_>>(),
                        "arm_times":arm.iter().map(|key| key.time).collect::<Vec<_>>(),
                        "matches_expected":tracks.has_pair(world)}))
                });
                finish(world, &probe, json!({"passed":false,"phase":format!("{:?}",probe.phase),
                    "error":error,"history_button":button,"pose_keys":pair}));
            }
        }
    });
}

fn finish(world: &mut World, probe: &Probe, result: Value) {
    let written = serde_json::to_vec_pretty(&result)
        .map_err(|error| error.to_string())
        .and_then(|data| {
            std::fs::write(probe.output.join("pose-group.json"), data)
                .map_err(|error| error.to_string())
        });
    if let Err(error) = &written {
        error!("无法写入姿势组验收报告：{error}");
    }
    world.write_message(if written.is_ok() && result["passed"] == true {
        AppExit::Success
    } else {
        AppExit::error()
    });
}

fn advance(world: &mut World, probe: &mut Probe) -> Result<bool, String> {
    match probe.phase {
        Phase::Reveal => {
            if !world.resource::<SceneEditorState>().open {
                return Ok(false);
            }
            world.resource_scope(|world, mut catalog: Mut<EditorAssetCatalog>| {
                world.resource_scope(|world, mut editor: Mut<SceneEditorState>| {
                    request_asset_reveal(
                        &mut catalog,
                        &mut editor,
                        &mut world.resource_mut::<SceneEditorSidebarState>(),
                        probe.model,
                    )
                })
            })?;
            probe.phase = Phase::Open;
        }
        Phase::Open => {
            let workspace = world.resource::<AssetPreviewWorkspace>();
            if workspace.central_active
                && workspace
                    .expanded
                    .as_ref()
                    .is_some_and(|tab| tab.path == probe.model)
            {
                let preview = world.resource::<AssetPreviewState>();
                if preview.selected_path.as_deref() == Some(probe.model)
                    && preview.render_visible
                    && matches!(
                        &preview.content,
                        AssetPreviewContent::Model {
                            phase: AssetPreviewPhase::Ready,
                            ..
                        }
                    )
                {
                    probe.phase = if probe.reopen {
                        // 新进程默认收起时间轴，通过树行与属性按钮显式打开保存的动作。
                        Phase::SelectSavedClip
                    } else {
                        Phase::OpenCreateMenu
                    };
                }
            } else if world
                .resource::<SceneEditorState>()
                .selected_asset
                .as_deref()
                == Some(probe.model)
                && world.resource::<SceneEditorSidebarState>().right
                    == EditorRightSidebarTab::Assets
            {
                world.write_message(OpenAssetPreview { path: probe.model.into() });
            }
        }
        Phase::OpenCreateMenu => {
            // 由公共属性视口打开新建动画入口，先完成已经发出的窗口点击。
            let opened = if let Some((position, _)) = probe.click {
                click_at(world, probe, position)?
            } else if bridge::original_button(world, Action::CreateClip).is_some() {
                true
            } else if bridge::input_ready(world) && let Some(button) = viewport_more_button(world) {
                click_entity(world, probe, button)?
            } else {
                false
            };
            if opened {
                probe.phase = Phase::Create;
            }
        }
        Phase::Create => {
            // 文件可自带片段；只在本轮通过真实按钮追加的新片段上插帧。
            let Some(session) = world.resource::<AnimationEditorState>().current() else { return Ok(false); };
            let before = *probe.initial_clips.get_or_insert(session.document.clips.len());
            let cursor = history_cursor(world);
            if probe.click.is_some() || cursor == Some(0) {
                click_action(world, probe, Action::CreateClip)?;
            } else if cursor == Some(1)
                && session.clip == before && session.document.clips.len() == before + 1
                && world.resource::<AnimationEditorState>().can_edit_selected()
            {
                probe.phase = Phase::Enter;
            }
        }
        Phase::Enter => {
            if probe.click.is_none() && world.resource::<AnimationEditorState>().editing_animation() {
                let Some(tracks) = Tracks::read(world)? else { return Ok(false); };
                probe.tracks = Some(tracks);
                probe.phase = Phase::Seek;
            } else {
                click_action(world, probe, Action::ToggleEditing)?;
            }
        }
        Phase::Seek => {
            let editor = world.resource::<AnimationEditorState>();
            if !editor.editing_animation() {
                return Ok(false);
            }
            if click_midpoint(world, probe)? {
                probe.phase = Phase::ManualKeys;
            }
        }
        Phase::ManualKeys => {
            let editor = world.resource::<AnimationEditorState>();
            if !editor.auto_key && probe.click.is_none() {
                if (editor.position() - POSE_TIME).abs() > 0.02 {
                    return Err("原时间尺未将播放头定位到中间姿势".into());
                }
                probe.phase = Phase::Arm;
            } else if click_action(world, probe, Action::ToggleAutoKey)? {
                probe.phase = Phase::Arm;
            }
        }
        Phase::Arm => {
            if !bridge::input_ready(world) {
                return Ok(false);
            }
            let tracks = probe.tracks.as_ref().unwrap();
            bridge::select_channel(
                world,
                KeyIdentity {
                    clip: tracks.clip,
                    channel: tracks.arm_channel,
                    key: 0,
                },
            )?;
            probe.phase = Phase::SetArm;
        }
        Phase::SetArm => {
            let tracks = probe.tracks.as_ref().unwrap();
            if probe.click.is_none() {
                let editor = world.resource::<AnimationEditorState>();
                if editor.current().and_then(|session| session.channel) != Some(tracks.arm_channel)
                    || !bridge::input_ready(world) { return Ok(false); }
                if editor.auto_key || (editor.position() - POSE_TIME).abs() > 0.02 {
                    return Err("调整两个骨骼时须保留暂停的同一播放帧".into());
                }
                if !showing_bone(world, &tracks.arm_name) { return Ok(false); }
            }
            if probe.model == NEUTRAL_MODEL {
                if let Some(field) = SourceNodeInspector::animation_field(world, PlacementTransformField::RotationX)
                    && click_entity(world, probe, field)? { probe.phase = Phase::TypeArm; }
            } else if probe.arm_scale.is_none() {
                if click_action(world, probe, Action::ScalePose)? { probe.phase = Phase::DragScale; }
            } else if click_action(world, probe, Action::RotatePose)? {
                probe.phase = Phase::DragArm;
            }
        }
        Phase::TypeArm => {
            let rest_x = probe.tracks.as_ref().unwrap().arm_rest.to_euler(EulerRot::XYZ).0.to_degrees();
            let field = SourceNodeInspector::animation_field(world, PlacementTransformField::RotationX);
            if super::validation_fixture::type_numeric(world, field, &(rest_x + ARM_DEGREES_X).to_string())? {
                probe.phase = Phase::SelectTool;
            }
        }
        Phase::DragScale => {
            if world.resource::<AnimationEditorState>().pose_tool != PoseTool::Scale { return Ok(false); }
            let arm = probe.tracks.as_ref().unwrap().arm;
            let Some((camera, origin, canvas)) = arm_frame(world, arm) else { return Ok(false); };
            let Some(center) = camera.project(origin) else { return Ok(false); };
            // 从中心圆内沿半径向外拖一个圆半径。按窗口实际整数像素计算预期的等比放大倍率。
            let pivot = canvas.center() + center * canvas.size();
            let radius = UNIFORM_SCALE_RADIUS / camera.inverse_scale;
            let start = (pivot + Vec2::X * (radius * 0.5)).round();
            let end = start + Vec2::X * radius.round();
            if !canvas.contains(end) { return Err("所选骨骼的缩放轨迹超出夹具视口".into()); }
            probe.arm_scale_factor = 1.0 + (end.distance(pivot) - start.distance(pivot)) / radius;
            // 同一批窗口事件完成缩放，后续旋转和移动继续验证逐帧拖动。
            let window = world.query_filtered::<Entity, With<PrimaryWindow>>().single(world).map_err(|e| e.to_string())?;
            crate::ui::asset_preview::rigging_validation::drag_window_in_one_batch(world, window, start.as_dvec2(), end.as_dvec2());
            probe.phase = Phase::ResetScale;
        }
        Phase::ResetScale => {
            // 核对发布姿势、渲染关节和属性，再用原按钮还原。最终动作只保存随后明确插入的两条轨道。
            if probe.arm_scale.is_none() {
                let Some(scale) = verified_arm_scale(world, probe, probe.arm_scale_factor) else { return Ok(false); };
                probe.arm_scale = Some(scale);
            }
            if click_action(world, probe, Action::ResetPose)? { probe.phase = Phase::CheckScaleRestored; }
        }
        Phase::CheckScaleRestored => {
            if bridge::draft_bone_count(world) == 0 && history_cursor(world) == Some(1)
                && verified_arm_scale(world, probe, 1.0).is_some()
            {
                probe.phase = Phase::Arm;
            }
        }
        Phase::DragArm => {
            if probe.drag.is_none() {
                if world.resource::<AnimationEditorState>().pose_tool != PoseTool::Rotate { return Ok(false); }
                let arm = probe.tracks.as_ref().unwrap().arm;
                let Some((start, end)) = arm_ring_targets(world, arm) else { return Ok(false); };
                probe.drag = Some((start, end, 0));
            }
            if advance_drag(world, &mut probe.drag)? { probe.phase = Phase::SelectTool; }
        }
        Phase::SelectTool => {
            let state = world.resource::<AnimationEditorState>();
            if probe.click.is_none() && (state.owns_mouse() || bridge::draft_bone_count(world) != 1
                || !world.resource::<PreviewRuntime>().published_pose.as_ref().is_some_and(|pose| pose.can_start_edit(state)))
            { return Ok(false); }
            if click_action(world, probe, Action::SelectPose)? {
                probe.phase = Phase::PickHips;
            }
        }
        Phase::PickHips => {
            let editor = world.resource::<AnimationEditorState>();
            if editor.pose_tool != PoseTool::Select { return Ok(false); }
            let tracks = probe.tracks.as_ref().unwrap();
            let Some((joint, _, _)) = hip_targets(world, tracks.hips) else { return Ok(false) };
            let selected = world.resource::<AnimationEditorState>().current().and_then(|s| s.selected_node);
            if probe.click.is_none() && selected == Some(tracks.hips) {
                if showing_bone(world, &tracks.hips_name) { probe.phase = Phase::TransformTool; }
            } else {
                // 上一操作选中左臂；只有窗口点击触发正式骨骼拾取后，才能继续切变换工具。
                click_at(world, probe, joint)?;
            }
        }
        Phase::TransformTool => {
            if click_action(world, probe, Action::TransformPose)? {
                probe.phase = Phase::DragHips;
            }
        }
        Phase::DragHips => {
            if probe.drag.is_none() {
                if world.resource::<AnimationEditorState>().pose_tool != PoseTool::Transform { return Ok(false); }
                let hips = probe.tracks.as_ref().unwrap().hips;
                let Some((_, start, end)) = hip_targets(world, hips) else { return Ok(false) };
                if world.resource::<AnimationEditorState>().current().and_then(|s| s.selected_node) != Some(hips) {
                    return Err("切换变换工具后，骨盆选择已丢失".into());
                }
                probe.drag = Some((start, end, 0));
            }
            if advance_drag(world, &mut probe.drag)? { probe.phase = Phase::Insert; }
        }
        Phase::Insert => {
            let Some(session) = world.resource::<AnimationEditorState>().current() else {
                return Ok(false);
            };
            if (bridge::draft_bone_count(world) != 2 || session.cursor != 1)
                && probe.click.is_none()
            {
                return Ok(false);
            }
            if probe.model != NEUTRAL_MODEL && probe.click.is_none() {
                let tracks = probe.tracks.as_ref().unwrap();
                let Some(local) = session.pose.as_ref().and_then(|draft| draft.get(tracks.hips)).map(|hip| hip.transform) else { return Ok(false); };
                if bone_fields(world, &tracks.hips_name, local).is_none() { return Ok(false); }
            }
            if click_action(world, probe, Action::InsertPose)? {
                probe.phase = Phase::Undo;
            }
        }
        Phase::Undo => {
            if probe.click.is_none() {
                if history_cursor(world) != Some(2) { return Ok(false); }
                // 插帧历史已发布，后续帧不会自行改正错误的位移或旋转。
                if !probe.tracks.as_ref().unwrap().has_pair(world) {
                    let report = pair_report(world, probe)?;
                    return Err(format!("两骨骼插帧值与窗口操作不符，位移 {}，旋转 {}°",
                        report["world_delta"], report["arm_world_x_degrees"]));
                }
            }
            if click_global_action(world, probe, EditorAction::Undo)? {
                probe.phase = Phase::Redo;
            }
        }
        Phase::Redo => {
            if (history_cursor(world) != Some(1)
                || probe.tracks.as_ref().unwrap().keys(world)?.0.len() != 2
                || probe.tracks.as_ref().unwrap().keys(world)?.1.len() != 2)
                && probe.click.is_none()
            {
                return Ok(false);
            }
            if click_global_action(world, probe, EditorAction::Redo)? {
                probe.phase = Phase::Save;
            }
        }
        Phase::Save => {
            if (!probe.tracks.as_ref().unwrap().has_pair(world) || history_cursor(world) != Some(2)) && probe.click.is_none() {
                return Ok(false);
            }
            if click_global_action(world, probe, EditorAction::Save)? {
                probe.phase = Phase::Receipt;
            }
        }
        Phase::Receipt => {
            let editor = world.resource::<AnimationEditorState>();
            let Some((path, receipt)) = &editor.project_save_receipt else {
                return Ok(false);
            };
            if path != &probe.assets.join(probe.model) {
                return Err("保存回执没有指向本轮角色 GLB".into());
            }
            receipt.as_ref().map_err(Clone::clone)?;
            if editor.busy() {
                return Ok(false);
            }
            if editor.current().is_none_or(|session| session.dirty()) || !probe.tracks.as_ref().unwrap().has_pair(world) {
                return Err("保存后仍有草稿或关键帧已失效".into());
            }
            probe.report = pair_report(world, probe)?;
            probe.report["used_global_history_buttons"] = json!(true);
            probe.phase = Phase::Capture;
        }
        Phase::SelectSavedClip => {
            let path = probe.assets.join(probe.model);
            if probe.click.is_none() && !gltf_tree::validation_tree_settled(world, &path) { return Ok(false); }
            let editor = world.resource::<AnimationEditorState>();
            let Some(session) = editor.current() else { return Ok(false); };
            if editor.editing_animation() || session.timeline_open || session.dirty() {
                return Err("独立重开应保留初始只读状态并收起时间轴".into());
            }
            let Some(clip) = session.document.clips.last() else { return Ok(false); };
            let item = ContentItem { kind: ContentKind::Animation, id: clip.source_index };
            let row = super::glb_tree_validation::visible_item(world, &path, item);
            let point = row.and_then(|row| super::glb_tree_validation::caption_point(world, row));
            if let Some(point) = point && click_at(world, probe, point)? {
                probe.phase = Phase::OpenSavedTimeline;
            }
        }
        Phase::OpenSavedTimeline => {
            let button = world.query_filtered::<Entity, With<feathrise_editor_animation_model::request::OpenTreeClip>>()
                .iter(world).find(|&entity| ui_visible(world, entity));
            let done = if let Some((point, _)) = probe.click {
                click_at(world, probe, point)?
            } else if let Some(button) = button {
                click_entity(world, probe, button)?
            } else { false };
            if done { probe.phase = Phase::EditSavedTimeline; }
        }
        Phase::EditSavedTimeline => {
            let editor = world.resource::<AnimationEditorState>();
            if !editor.timeline_shown() || !editor.can_edit_selected() { return Ok(false); }
            if probe.click.is_none() && editor.editing_animation() {
                return Err("重新打开动作后应先预览，再点击编辑动画".into());
            }
            if click_action(world, probe, Action::ToggleEditing)? { probe.phase = Phase::Reopen; }
        }
        Phase::Reopen => {
            let editor = world.resource::<AnimationEditorState>();
            let Some(session) = editor.current() else { return Ok(false); };
            if session.clip + 1 != session.document.clips.len() {
                return Ok(false);
            }
            let Some(tracks) = Tracks::read(world)? else { return Ok(false); };
            if !tracks.has_pair(world) { return Err("重开的新建片段缺少本轮两骨关键帧".into()); }
            probe.tracks = Some(tracks);
            let media = world.resource::<AssetPreviewWorkspace>();
            if !editor.editing_animation() || !session.timeline_open || session.dirty()
                || media.expanded.as_ref().is_none_or(|tab| tab.path != probe.model)
            {
                return Err("打开已保存动作后，标签、时间轴或干净编辑状态异常".into());
            }
            probe.report = pair_report(world, probe)?;
            probe.phase = Phase::ReadSavedFrame;
        }
        Phase::ReadSavedFrame => {
            if click_midpoint(world, probe)? {
                probe.phase = if probe.reopen && probe.model != NEUTRAL_MODEL { Phase::ReviewHips } else { Phase::Capture };
            }
        }
        Phase::ReviewHips => {
            // 新进程中通过真实左栏树行选择骨盆，作者进程则直接检查保存后保留的最后一次视口选骨。
            let path = probe.assets.join(probe.model);
            if probe.click.is_none() && !gltf_tree::validation_tree_settled(world, &path) { return Ok(false); }
            let hips = probe.tracks.as_ref().unwrap().hips;
            let row = gltf_tree::validation_node_row(world, hips).filter(|&entity| world.get::<GlbTreeRow>(entity)
                .is_some_and(|row| row.path == path && row.item == ContentItem { kind: ContentKind::Node, id: hips }));
            let point = if let Some((point, frame)) = probe.click {
                if frame <= 2 && !row.is_some_and(|row| {
                    world.get::<ComputedNode>(row).zip(world.get::<UiGlobalTransform>(row))
                        .is_some_and(|(node, transform)| node.contains_point(*transform, point.as_vec2()))
                        && world.get::<bevy::ui::CalculatedClip>(row).is_none_or(|clip| clip.contains_point(point.as_vec2()))
                }) { return Err(format!("树行按下到释放期间，窗口坐标 {point:?} 已不再命中骨骼 {hips}")); }
                point
            } else {
                let Some(point) = row.and_then(|entity| super::glb_tree_validation::caption_point(world, entity)) else { return Ok(false); };
                point
            };
            if click_at(world, probe, point)? {
                probe.report["reopen_tree_pick_px"] = json!(point.to_array());
                probe.phase = Phase::Capture;
            }
        }
        Phase::FirstFrame => {
            if probe.click.is_some_and(|(_, frame)| frame == 1) {
                // 保存后的同源热更可能在移动光标时换绑按钮。等当前按钮真正悬停后才发送按下。
                let hovered = bridge::input_ready(world) && bridge::original_button(world, Action::FirstFrame)
                    .is_some_and(|entity| world.get::<feathrise_editor_ui::UiInteraction>(entity)
                        == Some(&feathrise_editor_ui::UiInteraction::Hovered));
                if !hovered {
                    probe.click = None;
                    return Ok(false);
                }
                probe.first_frame_binding = world.resource::<AnimationEditorState>().revision;
            }
            if click_action(world, probe, Action::FirstFrame)? {
                // 窗口释放只完成输入序列。快照必须等原控件执行 seek(0)，换代取消的按下由新绑定接收。
                let editor = world.resource::<AnimationEditorState>();
                if editor.current().is_some_and(|session| session.position == 0.) {
                    probe.report["first_frame_seconds"] = json!(editor.position());
                    probe.rest_capture = true;
                    probe.phase = Phase::Capture;
                } else if bridge::input_ready(world) && editor.revision == probe.first_frame_binding {
                    return Err(format!("同一绑定的首帧按钮在释放后未把播放头移到零：{}", bridge::diagnostic(world)));
                }
            }
        }
        Phase::Capture => {
            let editor = world.resource::<AnimationEditorState>();
            let preview = world.resource::<AssetPreviewState>();
            let runtime = world.resource::<PreviewRuntime>();
            if !runtime.document_ready(editor, preview)
                || runtime
                    .published_pose
                    .as_ref()
                    .is_none_or(|pose| (pose.time - if probe.rest_capture { 0. } else { POSE_TIME }).abs() > 0.02)
            {
                return Ok(false);
            }
            let neutral = probe.model == NEUTRAL_MODEL;
            if !neutral {
                let tracks = probe.tracks.as_ref().unwrap();
                if editor.current().and_then(|session| session.selected_node) != Some(tracks.hips)
                    || runtime.published_skeleton_view.and_then(|view| view.selected) != Some(tracks.hips)
                    || !tracks.rendered(world, probe) { return Ok(false); }
                let local = runtime.published_pose.as_ref().unwrap().local[tracks.hips];
                let path = probe.assets.join(probe.model);
                let item = ContentItem { kind: ContentKind::Node, id: tracks.hips };
                if !world.resource::<GlbTreeSelection>().contains(&path, item)
                    || !gltf_tree::validation_tree_settled(world, &path)
                    || gltf_tree::validation_node_row(world, tracks.hips).is_none() { return Ok(false); }
                let Some(fields) = bone_fields(world, &tracks.hips_name, local) else { return Ok(false); };
                probe.report[if probe.rest_capture { "rest_hips_inspector" } else { "keyed_hips_inspector" }] = fields;
            }
            let (node, transform) = world.query_filtered::<(&ComputedNode, &UiGlobalTransform), With<AssetPreviewCanvas>>()
                .single(world).map_err(|error| error.to_string())?;
            let center = transform.translation;
            let half = node.size() * Vec2::new(0.40, 0.42); // 只比较真正的画布，排除边缘工具按钮。
            let area = Rect::from_corners(center - half, center + half);
            let output = probe.output.join("pose-group.png");
            let rest_output = probe.rest_capture.then(|| probe.output.join("pose-rest.png"));
            world.spawn(Screenshot::primary_window()).observe(
                move |event: On<ScreenshotCaptured>, mut commands: Commands| {
                    let image = event.image.clone();
                    let output = output.clone();
                    let rest_output = rest_output.clone();
                    commands.insert_resource(ImageWrite(IoTaskPool::get().spawn(async move {
                        let image = image
                            .try_into_dynamic()
                            .map_err(|error| error.to_string())?
                            .to_rgb8();
                        let (width, height) = image.dimensions();
                        if let Some(rest_output) = rest_output {
                            // 同一角色回到零帧后比较实窗图。取十字形内部像素，排除单条细网格或骨线变化。
                            let edited = image::open(output).map_err(|e| e.to_string())?.to_rgb8();
                            if edited.dimensions() != image.dimensions() { return Err("两帧画布尺寸不同".into()); }
                            let min = area.min.max(Vec2::splat(2.)).ceil().as_uvec2();
                            let max = area.max.min(Vec2::new(width.saturating_sub(2) as f32, height.saturating_sub(2) as f32)).floor().as_uvec2();
                            let changed = |x, y| edited.get_pixel(x, y).0.iter().zip(image.get_pixel(x, y).0)
                                .map(|(a,b)| u32::from(a.abs_diff(b))).sum::<u32>() > 48;
                            let count = (min.y..max.y).map(|y| (min.x..max.x).filter(|&x|
                                changed(x,y) && changed(x-2,y) && changed(x+2,y) && changed(x,y-2) && changed(x,y+2)).count()).sum();
                            if count < 32 { return Ok(0); }
                            image.save(rest_output).map_err(|e| e.to_string())?;
                            return Ok(count);
                        }
                        // 原 49 关节中性夹具仍需出现其橙色躯干；外部模型使用两帧实际网格和像素差。
                        let model_visible = !neutral || image
                            .enumerate_pixels()
                            .filter(|(x, y, pixel)| {
                                let [red, green, blue] = pixel.0;
                                *x > width / 3
                                    && *x < width * 2 / 3
                                    && *y > height / 5
                                    && *y < height / 2
                                    && red > 150
                                    && red.saturating_sub(green) > 40
                                    && green.saturating_sub(blue) > 25
                            })
                            .take(128)
                            .count()
                            == 128;
                        if model_visible {
                            image.save(output).map_err(|error| error.to_string())?;
                        }
                        Ok(usize::from(model_visible))
                    })));
                },
            );
            probe.phase = Phase::Finish;
        }
        Phase::Finish => {
            let Some(result) = world
                .get_resource_mut::<ImageWrite>()
                .and_then(|mut task| check_ready(&mut task.0))
            else {
                return Ok(false);
            };
            // GPU 画面未到齐时重试截图，已完成的写图任务不再进入下一轮轮询。
            world.remove_resource::<ImageWrite>();
            let count = result?;
            if probe.model == NEUTRAL_MODEL {
                if count > 0 { return Ok(true); }
                probe.phase = Phase::Capture;
            } else if !probe.rest_capture {
                probe.phase = Phase::FirstFrame;
            } else if count > 0 {
                probe.report["gpu_pose_changed_pixels"] = json!(count);
                return Ok(true);
            } else {
                probe.rest_capture = false;
                probe.phase = Phase::ReadSavedFrame;
            }
        }
    }
    Ok(false)
}

fn showing_bone(world: &mut World, name: &str) -> bool {
    let fields = validation_item_fields(world).join(" ");
    fields.contains(name) && fields.contains("父级")
        && crate::ui::scene_source_glb::file_axes_for_validation(world, name, None).is_some()
}

/// 报告记录骨骼属性面板的局部坐标和角度，另由原姿势校验复核文件中的局部四元数。
fn bone_fields(world: &mut World, name: &str, local: Transform) -> Option<Value> {
    if !validation_item_fields(world).iter().any(|value| value == name) { return None; }
    let axes = crate::ui::scene_source_glb::file_axes_for_validation(world, name, Some(local))?;
    Some(json!({"name":name, "position":&axes[..3], "rotation_degrees":&axes[3..6], "scale":&axes[6..]}))
}

fn click_midpoint(world: &mut World, probe: &mut Probe) -> Result<bool, String> {
    if let Some((position, _)) = probe.click {
        return click_at(world, probe, position);
    }
    let Some((ruler, midpoint)) = bridge::timeline_ruler(world) else {
        return Ok(false);
    };
    if (midpoint - POSE_TIME).abs() > 0.02 {
        return Err("原时间尺中心与夹具的目标帧不一致".into());
    }
    click_entity(world, probe, ruler)
}

fn click_action(world: &mut World, probe: &mut Probe, action: Action) -> Result<bool, String> {
    if let Some((position, _)) = probe.click {
        return click_at(world, probe, position);
    }
    if !bridge::input_ready(world) {
        return Ok(false);
    }
    let Some(entity) = bridge::original_button(world, action) else {
        return Ok(false);
    };
    click_entity(world, probe, entity)
}

/// 面板专用操作仍走时间轴，作者历史通过真实顶栏按钮发起。
fn click_global_action(world: &mut World, probe: &mut Probe, action: EditorAction) -> Result<bool, String> {
    if let Some((position, _)) = probe.click {
        return click_at(world, probe, position);
    }
    let Some(entity) = super::scene_format_validation::action_button(world, action) else { return Ok(false); };
    click_entity(world, probe, entity)
}

fn click_entity(world: &mut World, probe: &mut Probe, entity: Entity) -> Result<bool, String> {
    if !ui_visible(world, entity) {
        return Ok(false);
    }
    let Some(transform) = world.get::<UiGlobalTransform>(entity) else {
        return Ok(false);
    };
    click_at(world, probe, transform.translation.as_dvec2())
}

fn click_at(world: &mut World, probe: &mut Probe, at: DVec2) -> Result<bool, String> {
    let window = world
        .query_filtered::<Entity, With<PrimaryWindow>>()
        .single(world)
        .map_err(|error| error.to_string())?;
    Ok(pointer_click(
        world,
        &mut probe.click,
        window,
        at,
        MouseButton::Left,
    ))
}

pub(crate) fn advance_drag(world: &mut World, drag: &mut Option<(DVec2, DVec2, u8)>) -> Result<bool, String> {
    let (start, end, frame) = drag.as_mut().ok_or("缺少已定位的手柄")?;
    let window = world.query_filtered::<Entity, With<PrimaryWindow>>().single(world).map_err(|e| e.to_string())?;
    // 窗口可能合并相邻的移动事件。等实际手柄读到目标物理像素才松开，防止在上一采样点截断旋转。
    if *frame == DRAG_RELEASE_FRAME {
        let rect = pose_canvas(world).ok_or("拖动时画布已切换")?;
        let cursor = world.resource::<PoseGizmo>().frame.as_ref().and_then(|g| g.cursor);
        if cursor.is_none_or(|at| (rect.center() + at * rect.size()).round() != end.as_vec2().round()) {
            move_cursor(world, window, *end);
            return Ok(false);
        }
    }
    let finished = pointer_drag(world, window, *start, *end, frame);
    if finished { *drag = None; }
    Ok(finished)
}

pub(crate) fn pose_canvas(world: &mut World) -> Option<Rect> {
    use crate::viewport::components::{ViewportCanvas, ViewportHost};
    let host = if world.resource::<AssetPreviewWorkspace>().scene_animation.is_some() {
        ViewportHost::Scene
    } else { ViewportHost::Asset };
    let (_, canvas, transform) = world.query::<(&ViewportCanvas, &ComputedNode, &UiGlobalTransform)>()
        .iter(world).find(|(view, ..)| view.0 == host)?;
    Some(Rect::from_center_size(transform.translation, canvas.size()))
}

/// 缩放和旋转探针都只从已经出现在当前画布上的同一根骨骼发起手势。
fn arm_frame(world: &mut World, arm: usize) -> Option<(GizmoCamera, Vec3, Rect)> {
    let rect = pose_canvas(world)?;
    let editor = world.resource::<AnimationEditorState>();
    let runtime = world.resource::<PreviewRuntime>();
    let pose = runtime.published_pose.as_ref()?;
    if !pose.can_start_edit(editor) { return None; }
    // 手柄跟随当前画布，异步骨架线框可能仍对应上一次布局。
    let gizmo = world.resource::<PoseGizmo>();
    let frame = gizmo.frame.as_ref()?;
    if !gizmo.submitted || editor.current()?.selected_node != Some(arm) || frame.mode != editor.pose_tool
        || frame.camera.size != rect.size() { return None; }
    Some((frame.camera, frame.origin, rect))
}

fn verified_arm_scale(world: &mut World, probe: &Probe, factor: f32) -> Option<Vec3> {
    let tracks = probe.tracks.as_ref()?;
    let session = world.resource::<AnimationEditorState>().current()?;
    let rest = Vec3::from_array(session.document.nodes.get(tracks.arm)?.scale);
    let runtime = world.resource::<PreviewRuntime>();
    let local = *runtime.published_pose.as_ref()?.local.get(tracks.arm)?;
    let node = world.resource::<BindingState>().node(runtime.front, tracks.arm)?;
    let rendered = world.get::<Transform>(node)?.scale;
    if !(local.scale / rest).abs_diff_eq(Vec3::splat(factor), 0.001)
        || !rendered.abs_diff_eq(local.scale, 1e-5) { return None; }
    bone_fields(world, &tracks.arm_name, local)?;
    Some(local.scale)
}

/// 取可见 X 环上避开其他环的点，将终点绕世界 X 转过要求的角度；点击和轨迹均投递到窗口。
fn arm_ring_targets(world: &mut World, arm: usize) -> Option<(DVec2, DVec2)> {
    let (camera, origin, canvas) = arm_frame(world, arm)?;
    let size = canvas.size();
    let center = canvas.center();
    let ring = rotation_rings(camera, origin).into_iter().flatten().find(|r| r.constraint == MoveConstraint::X && !r.edge_on)?;
    let turn = Quat::from_rotation_x(ARM_DEGREES_X.to_radians());
    let pixels = |p| camera.project(p).map(|point| (center + point * size).round());
    for &point in ring.world[..RING_SEGMENTS].iter().step_by(4) {
        let Some((start, end)) = pixels(point).zip(pixels(origin + turn * (point - origin))) else { continue; };
        let from = (start - center) / size;
        let to = (end - center) / size;
        if from.abs().max_element() > 0.44 || to.abs().max_element() > 0.44 { continue; }
        if TransformHandles::from(PoseTool::Rotate).pick(camera, origin, Mat3::IDENTITY, from, false, false, true)
            != Some(TransformHandle::Rotate(MoveConstraint::X)) { continue; }
        // 候选点落到窗口整数像素后仍须能表达 35°，避免选择透视下几乎重合的起止点。
        if rotation_delta(camera, from, to, origin, MoveConstraint::X).is_ok_and(|(_, angle)|
            (angle.to_degrees() - ARM_DEGREES_X).abs() <= 0.7)
        {
            return Some((start.as_dvec2(), end.as_dvec2()));
        }
    }
    None
}

/// 从画面已发布的关节和移动箭头取物理像素，拖动仍完全经过原视口的按下、命中、更新和释放。
pub(crate) fn hip_targets(world: &mut World, hip: usize) -> Option<(DVec2, DVec2, DVec2)> {
    let canvas = pose_canvas(world)?;
    let physical = |point: Vec2| (canvas.center() + point * canvas.size()).as_dvec2();
    let editor = world.resource::<AnimationEditorState>();
    let session = editor.current()?;
    let runtime = world.resource::<PreviewRuntime>();
    let pose = runtime.published_pose.as_ref()?;
    if !pose.can_start_edit(editor) { return None; }
    let (view, origin) = if matches!(editor.pose_tool, PoseTool::Transform | PoseTool::Move) {
        let gizmo = world.resource::<PoseGizmo>();
        let frame = gizmo.frame.as_ref()?;
        if !gizmo.submitted || session.selected_node != Some(hip) || frame.mode != editor.pose_tool
            || frame.camera.size != canvas.size() { return None; }
        (frame.camera, frame.origin)
    } else {
        let view = runtime.published_skeleton_view.filter(|view| view.selected == session.selected_node)?;
        (view.camera, pose.world.get(hip)?.transform_point3(Vec3::ZERO))
    };
    let [joint, start, end] = hip_projection(view, origin)?;
    Some((physical(joint), physical(start), physical(end)))
}

fn hip_projection(camera: GizmoCamera, origin: Vec3) -> Option<[Vec2; 3]> {
    let arrow = move_arrows(camera, origin).into_iter().flatten().find(|a| a.constraint == MoveConstraint::X)?;
    // 取箭杆中部，避开组合工具外侧的局部缩放方帽。
    let tip = origin.lerp(arrow.world[1], 0.70);
    Some([camera.project(origin)?, camera.project(tip)?, camera.project(tip + Vec3::X * HIP_X)?])
}

impl Tracks {
    /// 从实际片段一次取得两条轨道和父坐标系。公开夹具与 Mixamo 角色有不同的骨名和静置旋转。
    fn read(world: &World) -> Result<Option<Self>, String> {
        let editor = world.resource::<AnimationEditorState>();
        let Some(session) = editor.current() else { return Ok(None); };
        let runtime = world.resource::<PreviewRuntime>();
        let Some(pose) = runtime.published_pose.as_ref()
            .filter(|pose| pose.matches_session(session)) else { return Ok(None); };
        let Some(clip) = session.document.clips.get(session.clip) else { return Ok(None); };
        let channel = |names: &[&str], path: &str| {
            clip.channels.iter().enumerate().find(|(_, c)|
                c.path == path && names.contains(&c.node_name.as_str()))
        };
        let (hips_channel, hips) = channel(&["mixamorig:Hips", "Root"], "translation").ok_or("角色缺少骨盆位置通道")?;
        let (arm_channel, arm) = channel(&["mixamorig:LeftArm", "LeftUpperArm"], "rotation").ok_or("角色缺少左臂旋转通道")?;
        let hip_node = &session.document.nodes[hips.node];
        let Some(view) = runtime.published_skeleton_view else { return Ok(None); };
        let Some([_, start, end]) = hip_projection(view.camera, pose.world[hips.node].transform_point3(Vec3::ZERO)) else { return Ok(None); };
        let pixels = ((end - start) * view.camera.size).length();
        if pixels < 2.0 { return Err("夹具镜头下四分之一米不足两个窗口像素".into()); }
        Ok(Some(Self {
            clip: session.clip, hips: hips.node, arm: arm.node, hips_channel, arm_channel,
            hips_name: hips.node_name.clone(), arm_name: arm.node_name.clone(),
            hips_rest: Vec3::from_array(hip_node.translation),
            arm_rest: Quat::from_array(session.document.nodes[arm.node].rotation).normalize(),
            arm_parent: session.document.nodes[arm.node].parent.map_or(Quat::IDENTITY, |parent|
                pose.world[parent].to_scale_rotation_translation().1),
            hips_parent: hip_node.parent.map_or(Mat4::IDENTITY, |parent| pose.world[parent]),
            // 起止点各自最多舍入半个对角像素，容差随该角色实际取景和 DPI 换算为世界米。
            drag_tolerance: HIP_X * std::f32::consts::SQRT_2 / pixels + 0.0001,
        }))
    }

    fn keys<'a>(&self, world: &'a World) -> Result<(&'a [Keyframe], &'a [Keyframe]), String> {
        let clip = world.resource::<AnimationEditorState>().active_document()
            .and_then(|doc| doc.clips.get(self.clip)).ok_or("角色的新建动画尚未读取")?;
        Ok((&clip.channels[self.hips_channel].keys, &clip.channels[self.arm_channel].keys))
    }

    /// 同时核实前台蒙皮容器、两骨刚发布的动画采样和写入渲染实体的局部变换。
    fn rendered(&self, world: &World, probe: &Probe) -> bool {
        let runtime = world.resource::<PreviewRuntime>();
        let binding = world.resource::<BindingState>();
        let Some(root) = runtime.weight_frame_root(binding, probe.model) else { return false; };
        let Some(pose) = runtime.published_pose.as_ref().filter(|pose| pose.clip == self.clip) else { return false; };
        if world.get::<InheritedVisibility>(root).is_none_or(|visible| !visible.get())
            || binding.banks[runtime.front].mesh_count == 0 { return false; }
        let transform = |node| world.get::<Transform>(binding.node(runtime.front, node)?);
        let Some((hips, arm)) = transform(self.hips).zip(transform(self.arm)) else { return false; };
        let Ok((hip_keys, arm_keys)) = self.keys(world) else { return false; };
        let i = usize::from(!probe.rest_capture);
        let t = Vec3::from_slice(&hip_keys[i].value);
        let r = Quat::from_array(arm_keys[i].value.as_slice().try_into().unwrap());
        hips.translation.distance(t) < 0.001 && pose.local[self.hips].translation.distance(t) < 0.001
            && arm.rotation.dot(r).abs() > 0.9999 && pose.local[self.arm].rotation.dot(r).abs() > 0.9999
    }

    fn has_pair(&self, world: &World) -> bool {
        let Ok(([_, hips, _], [_, arm, _])) = self.keys(world) else { return false; };
        let (Ok(t), Ok(r)) = (hips.value.as_slice().try_into(), arm.value.as_slice().try_into()) else { return false; };
        let rotation = self.arm_parent.inverse() * Quat::from_rotation_x(ARM_DEGREES_X.to_radians())
            * self.arm_parent * self.arm_rest;
        let delta = self.hips_parent.transform_vector3(Vec3::from_array(t) - self.hips_rest);
        hips.time == arm.time && (hips.time - POSE_TIME).abs() < 0.02
            // 窗口将起止点分别舍入到物理像素；核对的是世界 X 位移，包括带旋转的包装父节点。
            && delta.distance(Vec3::X * HIP_X) <= self.drag_tolerance
            && Quat::from_array(r).dot(rotation).abs() > 0.9999
    }
}

fn history_cursor(world: &World) -> Option<usize> {
    world
        .resource::<AnimationEditorState>()
        .current()
        .map(|session| session.cursor)
}

fn pair_report(world: &World, probe: &Probe) -> Result<Value, String> {
    let tracks = probe.tracks.as_ref().unwrap();
    let (hips, arm) = tracks.keys(world)?;
    let doc = world.resource::<AnimationEditorState>().active_document().ok_or("缺少角色文档")?;
    let t = Vec3::from_slice(&hips[1].value);
    let r = Quat::from_array(arm[1].value.as_slice().try_into().map_err(|_| "左臂旋转维数异常")?);
    let world_turn = tracks.arm_parent * r * tracks.arm_rest.inverse() * tracks.arm_parent.inverse();
    Ok(
        json!({"passed": true, "reopened": probe.reopen, "asset":probe.model, "bones":2, "time":hips[1].time,
        "clip":tracks.clip, "clip_name":doc.clips[tracks.clip].name, "hips_name":tracks.hips_name, "arm_name":tracks.arm_name,
        "hips_rest":tracks.hips_rest.to_array(), "arm_rest":tracks.arm_rest.to_array(),
        "world_delta":tracks.hips_parent.transform_vector3(t - tracks.hips_rest).to_array(), "drag_tolerance_m":tracks.drag_tolerance,
        "hips_translation":hips[1].value,"arm_rotation":arm[1].value,"history_cursor":history_cursor(world),
        "viewport_pick_and_drag":!probe.reopen, "track_and_viewport_bone_properties":!probe.reopen,
        "draft_hips_inspector_verified":!probe.reopen && probe.model != NEUTRAL_MODEL,
        "viewport_rotate_arm":!probe.reopen && probe.model != NEUTRAL_MODEL,
        "arm_scale_before_reset":probe.arm_scale.map(|scale| scale.to_array()),
        "arm_rest_scale":doc.nodes[tracks.arm].scale,
        "arm_world_x_degrees":2.0 * world_turn.x.atan2(world_turn.w).to_degrees()}),
    )
}
