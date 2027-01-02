//! 独占工程通过原视口手柄、时间轴和保存入口验收主 GLB 动画。

mod triggers;
mod walls;
mod timeline;
mod material;
pub use triggers::{prepare_unbound_clip, read_saved_trigger_regions};

use bevy::{
    app::AppExit, input::{ButtonState, keyboard::Key, mouse::MouseButtonInput},
    input_focus::InputFocus, math::DVec2, prelude::*,
    render::view::screenshot::{Screenshot, ScreenshotCaptured},
    tasks::{IoTaskPool, Task, futures::check_ready}, text::{EditableText, TextEdit},
    ui::{InteractionDisabled, RelativeCursorPosition, UiGlobalTransform}, window::{Ime, PrimaryWindow},
};
use feathrise_editor_core::{PresetWorkspaceState, PresetWorkspaceTab};
use feathrise_editor_animation_model::data::AnimationDocument;
use feathrise_editor_ui::{NumericInputCommitOutcome, NumericInputCommitSource,
    NumericInputCommitted, NumericInputDisabled, NumericInputDisplayText, NumericInputValue, NumericValue, UiInteraction};
use serde_json::{Value, json};
use std::{path::{Path, PathBuf}, time::{Duration, Instant}};
use crate::{
    authoring::{EditorAuthoringSession, scene_motion::{SCENE_ANIMATION_DRAFT_EXTRA, SceneMotionTiming}},
    components::SceneEditorViewport,
    resources::{SceneEditorState, SceneEditorViewportState},
    standalone::{author_status, preview_ready_for, request_open_scene,
        validation_fixture::{canvas_sampled_cursor, key_state},
        scene_format_validation::{action_button, tree_branch_arrow, tree_icon_offset, tree_row_glyph, visible_placement_row}},
    types::{EditorAction, EditorView},
    ui::{
        file_manager_validation::{click as click_hovered, fixture_focus, move_cursor, pointer_click},
        gltf_browser::{EditorGltfBrowserState, MainSceneGlbRow,
            SceneEditorGltfBrowserRow, SceneEditorGltfBrowserRowText},
        placement_transform::PlacementTransformField,
        scene_context_menu::{SceneContextMenuState, SceneMenuAction, visible_action_for_validation, visible_rename_controls_for_validation},
        sidebars::{EditorNavigatorTab, EditorRightSidebarTab, EditorSidebarHelp, EditorSidebarTab,
            SceneEditorSidebarHelpButton, SceneEditorSidebarState, SceneEditorSidebarTabButton},
    },
    viewport::{modes::{ViewportMode, ViewportModeState, validation_press_mode},
        placement_move::{MoveAxis, MoveHandle, PlacementMoveState, validation_animation_drag_active, validation_animation_drag_points}},
};
pub use super::{SceneMotionButton, SceneMotionField};
use super::{Channel, Workbench};

const SCENE: &str = "M1-SAMPLE";
const PLATFORM: &str = "validation-elevator";
const PLATFORM_NAME: &str = "验收电梯";
const TREE_SCREENSHOT: &str = "scene-motion-channel-tree.png";
const REFERENCED_MODEL: &str = "sample-model";
const CLIP_NAME: &str = "电梯往返验收";
const SECOND_CLIP_NAME: &str = "门闩复位验收";
const SECOND_DURATION: f32 = 3.0;
const END_FRAME: f32 = 120.0;
const PEAK_FRAME: f32 = 105.0;
const HEIGHT: f32 = 5.0;
const TURN: f32 = 60.0;
const TURN_X_ON_TRIAL: f32 = 12.0;
const END_SCALE_X: f32 = 1.25;

#[derive(Debug, Clone, Copy)]
enum Step {
    Enter, Tree, MainGlbExpanded, NewAnimationMenu, OpenCreation, NewAnimation, SelectAnimationForRename, RenameMenu, RenameAnimation,
    EnterName, ConfirmName, FocusPropertyName, EnterPropertyName, CommitPropertyName, ReleasePropertyEnter,
    VerifyRename, CloseRenamedClip, OpenRenamedClip, PreviewSecondary, SecondLength, PlayEmpty, SelectPrimaryClip, SwitchPrimaryClip, VerifyPrimaryClip,
    FirstAnimationClick, SecondAnimationClick, SceneTimeline, CaptureOverview, AwaitOverviewCapture,
    PickOverviewPlacement, OverviewPlacementSelected, CollapseTimelineGroup, ExpandTimelineGroup, TimelineGroupExpanded,
    Select, FoldSelected, UnfoldSelected, SelectedRowVisible, Properties, Length, Loop, PingPong, AutoPlay, ManualKeys,
    KeyOrigin, SeekLow, KeyLow, SeekPeak, MoveTool, BeginMove, Move, ReleaseMove, PositionTrack, KeyPosition,
    RotateTool, BeginTurn, Turn, ReleaseTurn, ReleaseAngleSnap, EditRotationProperty, RestoreRotationProperty,
    RotationTrack, KeyRotation, Undo, Redo, ScaleTrack, ScaleOrigin, KeyScaleOrigin, SeekScalePeak,
    ScaleTool, BeginScale, DragScale, ReleaseScale, KeyScale,
    First, Play, Playback, Review, Verify, Material, SharedTimeline, Triggers, Walls, Save, ReleaseSave, Receipt,
    Capture, Finish(usize), EditReopenedMaterial, MaterialLayout(usize), FailureImage,
}

#[derive(Debug, Clone, Copy)]
enum MenuClick { Pressed(Entity), Released(Entity) }

#[derive(Resource)]
struct Run {
    directory: PathBuf,
    reopen: bool,
    started: Instant,
    step: Step,
    click: Option<(DVec2, u8)>,
    ui_click: Option<(Entity, bool)>,
    menu_click: Option<MenuClick>,
    menu_observed: Option<String>,
    drag: Option<HandleDrag>,
    save_before: u64,
    clip_to_rename: &'static str,
    clip_rename_id: Option<String>,
    scene_glb_tree: Option<Value>,
    checked_tracks: usize,
    property_pose_verified: bool,
    material: material::Step,
    timeline: timeline::Check,
    timeline_proof: Option<Value>,
    triggers: triggers::Check,
    walls: walls::Check,
    wall_baseline: Option<Value>,
    report: Value,
}

#[derive(Debug, Clone, Copy)]
struct HandleDrag {
    window: Entity,
    handle: MoveHandle,
    captured: Option<MoveHandle>,
    rotation: Option<[f32; 3]>,
    ctrl_at_end: bool,
    start: DVec2,
    end: DVec2,
}

#[derive(Resource)]
struct ImageWrite(Task<Result<(), String>>);

fn shared_timeline_enabled() -> bool {
    std::env::var("FEATHRISE_SHARED_TIMELINE_VALIDATION").as_deref() == Ok("1")
}

pub fn install(app: &mut App, directory: PathBuf, reopen: bool) {
    app.insert_resource(Run {
        directory, reopen, started: Instant::now(), step: Step::Enter, click: None, ui_click: None,
        menu_click: None, menu_observed: None,
        drag: None, save_before: 0, clip_to_rename: CLIP_NAME, clip_rename_id: None,
        scene_glb_tree: None, checked_tracks: 0, property_pose_verified: false, material: default(),
        timeline: default(), timeline_proof: None,
        triggers: default(), walls: default(), wall_baseline: None,
        report: Value::Null,
    })
        .add_systems(PreUpdate, fixture_focus.before(bevy::ui::UiSystems::Focus))
        .add_systems(Last, drive);
}

/// 使用画布实际布局转换到窗口物理像素，让侧栏、浮层和视口读到同一个指针。
fn begin_drag(world: &mut World, run: &mut Run, mode: ViewportMode, handle: MoveHandle, delta: f32) -> Result<bool, String> {
    if world.resource::<ViewportModeState>().mode != mode { return Ok(false); }
    let Some((from, to)) = validation_animation_drag_points(world, mode, delta) else { return Ok(false); };
    let window = world.query_filtered::<Entity, With<PrimaryWindow>>().single(world).map_err(|e| e.to_string())?;
    let (node, transform) = world.query_filtered::<(&ComputedNode, &UiGlobalTransform), With<SceneEditorViewport>>()
        .single(world).map_err(|e| e.to_string())?;
    let physical = |p: Vec2| (*transform * (node.size() * p)).as_dvec2();
    let (start, end) = (physical(from), physical(to));
    run.drag = Some(HandleDrag { window, handle, start, end, captured: None, rotation: None, ctrl_at_end: false });
    // 只重发未采到的移动。等正式拾取高亮目标手柄，再发唯一一次按下。
    if !canvas_sampled_cursor::<SceneEditorViewport>(world, window, start) {
        move_cursor(world, window, start);
        return Ok(false);
    }
    let movement = world.resource::<PlacementMoveState>();
    if movement.active_or_hovered_handle() != Some(handle) || movement.owns_mouse()
        || world.resource::<crate::resources::SceneEditorNumericScrubMouseGuard>().blocked()
        || world.resource::<ButtonInput<MouseButton>>().any_pressed([MouseButton::Left, MouseButton::Right, MouseButton::Middle])
    { return Ok(false); }
    // 在窗口事件流中也把该坐标紧贴按下发送，避免拾取沿用上次控件的事件位置。
    move_cursor(world, window, start);
    crate::ui::file_manager_validation::mouse(world, window, ButtonState::Pressed);
    Ok(true)
}

fn drag_observed(world: &mut World, run: &Run) -> Value {
    let sampled = world.query_filtered::<&RelativeCursorPosition, With<SceneEditorViewport>>().single(world).ok()
        .map(|cursor| (cursor.cursor_over(), cursor.normalized));
    let movement = world.resource::<PlacementMoveState>();
    json!({
        "mode": format!("{:?}", world.resource::<ViewportModeState>().mode),
        "selected": world.resource::<EditorGltfBrowserState>().selected_placement_id,
        "start": run.drag.map(|drag| drag.start), "end": run.drag.map(|drag| drag.end),
        "handle": format!("{:?}", run.drag.map(|drag| drag.handle)),
        "captured": format!("{:?}", run.drag.and_then(|drag| drag.captured)),
        "rotation_degrees_before_release": run.drag.and_then(|drag| drag.rotation),
        "ctrl_before_release": run.drag.map(|drag| drag.ctrl_at_end),
        "hover": format!("{:?}", movement.active_or_hovered_handle()),
        "physical": run.drag.and_then(|drag| world.get::<Window>(drag.window)?.physical_cursor_position()),
        "viewport": sampled, "owns_mouse": movement.owns_mouse(),
        "guard_blocked": world.resource::<crate::resources::SceneEditorNumericScrubMouseGuard>().blocked(),
        "pressed": world.resource::<ButtonInput<MouseButton>>().pressed(MouseButton::Left),
        "ctrl": world.resource::<ButtonInput<KeyCode>>().pressed(KeyCode::ControlLeft)
    })
}

fn drive(world: &mut World) {
    world.resource_scope(|world, mut run: Mut<Run>| {
        let result = if run.started.elapsed() > Duration::from_secs(120) && !matches!(run.step, Step::FailureImage) {
            Err(format!("场景动画验收超时于 {:?}：{}", run.step, author_status(world).unwrap_or_default()))
        } else { advance(world, &mut run) };
        let report = match result {
            Ok(false) => return,
            Ok(true) => run.report.clone(),
            Err(error) => {
                let focused = world.query_filtered::<&Window, With<PrimaryWindow>>().single(world)
                    .ok().map(|window| window.focused);
                let drag = drag_observed(world, &run);
                let preview = world.get_resource::<crate::ui::asset_preview::AssetPreviewState>();
                let mut failed = json!({"passed":false,"reopened":run.reopen,"placement_id":PLATFORM,
                    "phase":format!("{:?}",run.step),"timeline_step":format!("{:?}",run.timeline),
                    "material_step":format!("{:?}",run.material),
                    "window_focused":focused,"preview_status":preview.map(|p| p.status.as_str()),
                    "preview_visible":preview.map(|p| p.render_visible),
                    "ui_click":format!("{:?}",run.ui_click), "menu_click":format!("{:?}",run.menu_click),
                    "menu_observed":run.menu_observed, "drag":drag,
                    "document_clip":world.resource::<EditorAuthoringSession>().draft.as_ref().and_then(|draft| draft.motion.active_clip_id()),
                    "workbench_clip":world.resource::<Workbench>().clip_id.as_deref(),
                    "trigger_step":format!("{:?}",run.triggers),"wall_step":format!("{:?}",run.walls),"error":error,"observed":probe(world,PLATFORM)});
                let screenshot = if shared_timeline_enabled() {
                    Some("scene-timeline-failure.png")
                } else if triggers::enabled() || walls::enabled() { Some("trigger-failure.png") } else { None };
                if let Some(screenshot) = screenshot.filter(|_| !matches!(run.step, Step::FailureImage)) {
                    failed["failure_screenshot"] = json!(screenshot);
                    run.report=failed; run.step=Step::FailureImage;
                    request_screenshot(world,run.directory.join(screenshot));
                    return;
                }
                failed
            }
        };
        let written = serde_json::to_vec_pretty(&report).map_err(|error| error.to_string())
            .and_then(|bytes| std::fs::write(run.directory.join("scene-motion.json"), bytes).map_err(|error| error.to_string()));
        if let Err(error) = &written { error!("无法写入场景动画验收报告：{error}"); }
        world.write_message(if written.is_ok() && report["passed"] == true { AppExit::Success } else { AppExit::error() });
    });
}

fn advance(world: &mut World, run: &mut Run) -> Result<bool, String> {
    use Step::*;
    use SceneMotionButton as Action;
    match run.step {
        Enter => {
            if shared_timeline_enabled() && !run.reopen && !timeline::preflight(world, run)? { return Ok(false); }
            if preview_ready_for(world, SCENE) {
                run.save_before = world.resource::<EditorAuthoringSession>().successful_save_sequence;
                run.step = if walls::enabled() { Walls } else if triggers::enabled() { Triggers } else { Tree };
            } else if world.resource::<SceneEditorState>().open { let _ = request_open_scene(world, SCENE); }
        }
        Tree => {
            let tab = sidebar(world, EditorSidebarTab::Navigator(EditorNavigatorTab::SceneTree));
            if (world.resource::<SceneEditorSidebarState>().scene_tree_visible() && !click_pending(run))
                || click(world, run, tab)? { run.step = MainGlbExpanded; }
        }
        MainGlbExpanded => {
            if let Some(proof) = inspect_main_glb_tree(world, run.reopen)? {
                run.scene_glb_tree = Some(proof);
                run.step = if run.reopen { FirstAnimationClick } else { NewAnimationMenu };
            }
        }
        NewAnimationMenu => {
            let row = main_glb_row(world, MainSceneGlbRow::File);
            if click_with_button(world, run, row, SceneMenuAction::NewGlbContent)? { run.step = OpenCreation; }
        }
        OpenCreation => {
            let item = visible_action_for_validation(world, SceneMenuAction::NewGlbContent);
            if click(world, run, item)? { run.step = NewAnimation; }
            else if item.is_none() && !world.resource::<SceneContextMenuState>().owns_mouse() {
                return Err(format!("新建动作菜单在选择前关闭：{:?}", run.menu_observed));
            }
        }
        NewAnimation => {
            let item = visible_action_for_validation(world, SceneMenuAction::NewSceneAnimation);
            if click(world, run, item)? { run.step = SelectAnimationForRename; }
        }
        SelectAnimationForRename => {
            if !click_pending(run) {
                let active = world.resource::<EditorAuthoringSession>().draft.as_ref()
                    .and_then(|draft| draft.motion.active_clip_id()).map(str::to_owned);
                if active.is_none() || world.resource::<Workbench>().clip_id != active
                    || !timeline_without_placement(world)? || button(world, Action::Close).is_none()
                { return Ok(false); }
                run.clip_rename_id = active;
            }
            let row = active_animation_row(world);
            if click(world, run, row)? {
                run.step = if run.clip_to_rename == SECOND_CLIP_NAME { FocusPropertyName } else { RenameMenu };
            }
        }
        RenameMenu => {
            let row = active_animation_row(world);
            if run.menu_click.is_none() && !row.is_some_and(|row| tree_animation_selected(world, row)) { return Ok(false); }
            if click_with_button(world, run, row, SceneMenuAction::Rename)? {
                if let Some(proof) = &mut run.scene_glb_tree {
                    proof["context_create_opened_without_placement"] = json!(true);
                    proof["selected_animation_before_rename"] = json!(true);
                }
                run.step = RenameAnimation;
            }
        }
        RenameAnimation => {
            let item = visible_action_for_validation(world, SceneMenuAction::Rename);
            if click(world, run, item)? { run.step = EnterName; }
            else if item.is_none() && !world.resource::<SceneContextMenuState>().owns_mouse() {
                return Err(format!("重命名菜单在选择前关闭：{:?}", run.menu_observed));
            }
        }
        EnterName => {
            let Some((input, _)) = visible_rename_controls_for_validation(world) else { return Ok(false); };
            if world.resource::<InputFocus>().get() != Some(input) { return Ok(false); }
            let mut text = world.get_mut::<EditableText>(input).ok_or("名称输入未提供原文本编辑组件")?;
            text.queue_edit(TextEdit::SelectAll);
            text.queue_edit(TextEdit::Insert(run.clip_to_rename.into()));
            run.step = ConfirmName;
        }
        ConfirmName => {
            let controls = visible_rename_controls_for_validation(world);
            if !click_pending(run) && !controls.and_then(|(input, _)| world.get::<EditableText>(input))
                .is_some_and(|text| text.value().to_string() == run.clip_to_rename)
            {
                return Ok(false);
            }
            if click(world, run, controls.map(|(_, confirm)| confirm))? { run.step = VerifyRename; }
        }
        FocusPropertyName => {
            let Some(input) = property_name_field(world) else { return Ok(false); };
            if !property_name_controls_clear(world, input)? { return Ok(false); }
            if click(world, run, Some(input))? {
                if let Some(proof) = &mut run.scene_glb_tree {
                    proof["rename_controls_do_not_overlap_help"] = json!(true);
                }
                run.step = EnterPropertyName;
            }
        }
        EnterPropertyName => {
            let Some(input) = property_name_field(world) else { return Ok(false); };
            if world.resource::<InputFocus>().get() != Some(input) { return Ok(false); }
            world.get_mut::<EditableText>(input).ok_or("属性名称缺少公共编辑组件")?.queue_edit(TextEdit::SelectAll);
            let window = world.query_filtered::<Entity, With<PrimaryWindow>>().single(world).map_err(|error| error.to_string())?;
            crate::standalone::validation_fixture::window_event(world, Ime::Commit {
                window, value: run.clip_to_rename.to_owned(),
            });
            run.step = CommitPropertyName;
        }
        CommitPropertyName => {
            let Some(input) = property_name_field(world) else { return Ok(false); };
            if world.resource::<InputFocus>().get() != Some(input)
                || world.get::<EditableText>(input).is_none_or(|text| text.value().to_string() != run.clip_to_rename)
            { return Ok(false); }
            property_enter(world, ButtonState::Pressed)?;
            run.step = ReleasePropertyEnter;
        }
        ReleasePropertyEnter => {
            property_enter(world, ButtonState::Released)?;
            run.step = VerifyRename;
        }
        VerifyRename => {
            if !timeline_without_placement(world)? { return Ok(false); }
            let row = active_animation_row(world);
            if let Some(name) = row.filter(|&row| tree_animation_selected(world, row))
                .and_then(|row| tree_label(world, row)).filter(|&name| name == run.clip_to_rename) {
                if name == CLIP_NAME {
                    if let Some(proof) = &mut run.scene_glb_tree {
                        proof["animation"] = json!(name);
                        proof["renamed_without_placement"] = json!(true);
                    }
                    // 在同一个主 GLB 再走一遍右键新建和改名，验证首片段存在时仍可添加。
                    run.clip_to_rename = SECOND_CLIP_NAME;
                    run.step = NewAnimationMenu;
                } else {
                    if active_clip_name(world) != Some(SECOND_CLIP_NAME)
                        || clip_id(world, SECOND_CLIP_NAME) != run.clip_rename_id.as_deref()
                        || world.resource::<Workbench>().clip_id != run.clip_rename_id
                    {
                        return Err("属性改名必须保留原片段 ID 和已打开的时间轴".into());
                    }
                    if let Some(proof) = &mut run.scene_glb_tree {
                        proof["renamed_in_properties_with_enter"] = json!(true);
                    }
                    run.step = CloseRenamedClip;
                }
            }
        }
        CloseRenamedClip => {
            if click_button(world, run, Action::Close)? { run.step = OpenRenamedClip; }
        }
        OpenRenamedClip => {
            if !click_pending(run) && world.resource::<Workbench>().scene.is_some() { return Ok(false); }
            let open = triggers::named_button(world, "打开时间轴");
            if click(world, run, open)? { run.step = PreviewSecondary; }
        }
        PreviewSecondary => if timeline_without_placement(world)? && enter_preview_edit(world, run)? {
            run.step = SecondLength;
        },
        SecondLength => {
            if timeline_without_placement(world)? && commit(world, SceneMotionField::EndFrame, SECOND_DURATION * super::FPS as f32) {
                if let Some(proof) = &mut run.scene_glb_tree {
                    proof["renamed_clip_reopened_from_same_properties"] = json!(true);
                }
                run.step = PlayEmpty;
            }
        }
        PlayEmpty => {
            if clip_settings(world).0 == SECOND_DURATION && click_button(world, run, Action::TogglePlay)? {
                run.step = SelectPrimaryClip;
            }
        }
        SelectPrimaryClip => {
            if !click_pending(run) {
                // 没有对象轨道的片段仍应响应真实播放按钮和计时器。
                if world.resource::<Workbench>().frame_time() <= 0.0 { return Ok(false); }
                if let Some(proof) = &mut run.scene_glb_tree {
                    proof["empty_clip_played_with_requested_duration"] = json!(true);
                }
            }
            let row = named_animation_row(world, CLIP_NAME);
            if click(world, run, row)? { run.step = SwitchPrimaryClip; }
        }
        SwitchPrimaryClip => {
            if !click_pending(run) {
                let row = named_animation_row(world, CLIP_NAME);
                if !row.is_some_and(|row| tree_animation_selected(world, row)) { return Ok(false); }
                if active_clip_name(world) != Some(SECOND_CLIP_NAME) {
                    return Err("单击电梯片段时，已打开的门闩时间轴应继续保留".into());
                }
            }
            let open = triggers::named_button(world, "打开时间轴");
            if click(world, run, open)? { run.step = VerifyPrimaryClip; }
        }
        VerifyPrimaryClip => {
            if !timeline_without_placement(world)? || active_clip_name(world) != Some(CLIP_NAME) { return Ok(false); }
            if world.resource::<Workbench>().clip_id.as_deref() != clip_id(world, CLIP_NAME)
                || clip_settings(world).0 != SceneMotionTiming::default().duration_seconds
            {
                return Err("从属性栏切回电梯片段时应恢复它自己的时间轴和时长".into());
            }
            if let Some(proof) = &mut run.scene_glb_tree {
                proof["secondary_animation"] = json!(SECOND_CLIP_NAME);
                proof["single_click_kept_open_clip"] = json!(true);
                proof["switched_to_primary_from_inspector"] = json!(true);
            }
            if enter_preview_edit(world, run)? { run.step = Select; }
        }
        FirstAnimationClick | SecondAnimationClick => {
            let first = matches!(run.step, FirstAnimationClick);
            let row = named_animation_row(world, CLIP_NAME);
            if !click_pending(run) {
                if world.resource::<Workbench>().scene.is_some()
                    || world.resource::<EditorGltfBrowserState>().selected_placement_id.is_some()
                {
                    return Err("动画行需要双击，并可在未选摆放对象时打开当前场景时间轴".into());
                }
                if !first {
                    let Some(row) = row.filter(|&row| tree_animation_selected(world, row)) else { return Ok(false); };
                    let field = property_name_field(world);
                    if !field.and_then(|id| world.get::<EditableText>(id))
                        .is_some_and(|text| text.value().to_string() == CLIP_NAME)
                    { return Ok(false); }
                    let Some(properties) = world.resource::<feathrise_editor_animation_model::request::GlbTreeSelection>().properties.as_ref()
                    else { return Ok(false); };
                    if !properties.fields.iter().any(|(label, value)| *label == "通道" && value == "5 条") {
                        return Err("重开片段的属性应统计三个变换通道和两个材质通道".into());
                    }
                    if let Some(proof) = &mut run.scene_glb_tree {
                        proof["single_click_selected_with_timeline_closed"] = json!(true);
                        proof["reloaded_clip_name_in_properties"] = json!(CLIP_NAME);
                        proof["reloaded_clip_channels"] = json!(5);
                    }
                    // 首击已经定位到当前行，第二击仍核对实际悬停，直接进入共用按钮的按下阶段。
                    run.ui_click = Some((row, false));
                }
            }
            // 同一实际树行走两次原窗口按松，由生产场景树判定双击。
            if click(world, run, row)? {
                run.step = if first { SecondAnimationClick } else { SceneTimeline };
            }
        }
        SceneTimeline => {
            // 慢帧或树行换绑可能使一次松开只被视为单击，继续用实际输入等待双击回执。
            if world.resource::<Workbench>().scene.is_none() {
                run.step = SecondAnimationClick;
                return Ok(false);
            }
            if !timeline_without_placement(world)? { return Ok(false); }
            if world.resource::<Workbench>().editing || button(world, Action::InsertKey).is_some() {
                return Err("双击场景片段后应为只读预览".into());
            }
            if !check_track_rows(world, run, true)? { return Ok(false); }
            let Some((row, expanded)) = timeline::reveal_row(world, PLATFORM, None)? else { return Ok(false); };
            if !expanded || !contains_text(world, row, PLATFORM_NAME) || key_counts(world) != (3, 3) || scale_key_count(world) != 2 {
                return Ok(false);
            }
            if button(world, Action::TogglePlay).is_some() && commit(world, SceneMotionField::Frame, PEAK_FRAME) {
                if let Some(proof) = &mut run.scene_glb_tree {
                    proof["double_click_opened_without_placement"] = json!(true);
                    proof["double_click_preview_only"] = json!(true);
                    proof["timeline_group_name"] = json!(PLATFORM_NAME);
                    proof["timeline_track_keys"] = json!([3, 3, 2]);
                }
                run.checked_tracks = 0;
                run.step = CaptureOverview;
            }
        }
        CaptureOverview => {
            if !timeline_without_placement(world)? || !at_frame(world, PEAK_FRAME)
                || super::tree::row_for_validation(world, PLATFORM, None).is_none_or(|(_, expanded)| !expanded)
            { return Ok(false); }
            // 播放头和共享数值控件分阶段更新，等到控件的可见数字也追上第 105 帧。
            let Some(frame) = field(world, SceneMotionField::Frame) else { return Ok(false); };
            if world.get::<NumericInputValue>(frame).and_then(|value| value.0.as_f32()) != Some(PEAK_FRAME)
                || !world.get::<Children>(frame).is_some_and(|children| children.iter().any(|child| {
                    world.get::<NumericInputDisplayText>(child).is_some_and(|text| text.root == frame)
                        && world.get::<InheritedVisibility>(child).is_some_and(|visibility| visibility.get())
                        && world.get::<Text>(child).is_some_and(|text| text.as_str() == "105")
                }))
            { return Ok(false); }
            let Some(input) = property_name_field(world) else { return Ok(false); };
            if !property_scroll_matches_content(world, input)? { return Ok(false); }
            // 截图写盘后再点击对象组，避免把捕获中的折叠动作混入截图。
            request_screenshot(world, run.directory.join(TREE_SCREENSHOT));
            run.step = AwaitOverviewCapture;
        }
        AwaitOverviewCapture => {
            let Some(result) = screenshot_result(world) else { return Ok(false); };
            result?;
            if let Some(proof) = &mut run.scene_glb_tree {
                proof["timeline_tree_screenshot"] = json!(TREE_SCREENSHOT);
                proof["properties_scroll_matches_content"] = json!(true);
            }
            run.step = PickOverviewPlacement;
        }
        PickOverviewPlacement => {
            if !click_pending(run) && !at_frame(world, PEAK_FRAME) { return Ok(false); }
            let row = super::tree::row_for_validation(world, PLATFORM, None).map(|(entity, _)| entity);
            if click(world, run, row)? { run.step = OverviewPlacementSelected; }
        }
        OverviewPlacementSelected => {
            if !platform_selected(world) { return Ok(false); }
            if !current_scene_timeline(world) || !at_frame(world, PEAK_FRAME)
                || world.resource::<Workbench>().clip_id.as_deref() != clip_id(world, CLIP_NAME)
            {
                return Err("从时间轴对象组选择对象应保留当前片段和第 105 帧".into());
            }
            if super::tree::row_for_validation(world, PLATFORM, None).is_none_or(|(_, expanded)| !expanded) { return Ok(false); }
            run.step = CollapseTimelineGroup;
        }
        CollapseTimelineGroup => {
            let row = super::tree::disclosure_for_validation(world, PLATFORM).map(|(entity, _)| entity);
            if click(world, run, row)? { run.step = ExpandTimelineGroup; }
        }
        ExpandTimelineGroup => {
            if !click_pending(run) && super::tree::row_for_validation(world, PLATFORM, None).is_none_or(|(_, expanded)| expanded) { return Ok(false); }
            let row = super::tree::disclosure_for_validation(world, PLATFORM).map(|(entity, _)| entity);
            if click(world, run, row)? { run.step = TimelineGroupExpanded; }
        }
        TimelineGroupExpanded => {
            if !check_track_rows(world, run, false)? || timeline::reveal_row(world, PLATFORM, None)?.is_none_or(|(_, expanded)| !expanded) {
                return Ok(false);
            }
            if !platform_selected(world) || !current_scene_timeline(world) || !at_frame(world, PEAK_FRAME) {
                return Err("折叠和展开对象组应保留场景选择、片段及播放头".into());
            }
            if let Some(proof) = &mut run.scene_glb_tree {
                proof["selected_from_timeline_group"] = json!(true);
                proof["group_collapsed_and_expanded"] = json!(true);
                proof["group_selection_frame"] = json!(PEAK_FRAME);
            }
            run.step = FoldSelected;
        }
        Select => {
            let scene = feathrise_scene_content::SceneId::parse(SCENE)?;
            let row = visible_placement_row(world, &scene, PLATFORM).map(|(row, _)| row);
            if click(world, run, row)? { run.step = Properties; }
        }
        FoldSelected => {
            if !click_pending(run) && !platform_selected(world) { return Ok(false); }
            let arrow = main_glb_arrow(world);
            if click(world, run, arrow)? { run.step = UnfoldSelected; }
        }
        UnfoldSelected => {
            if !click_pending(run) {
                let scene = feathrise_scene_content::SceneId::parse(SCENE)?;
                if visible_placement_row(world, &scene, PLATFORM).is_some()
                    || visible_placement_row(world, &scene, REFERENCED_MODEL).is_some()
                {
                    return Ok(false);
                }
                if !platform_selected(world) {
                    return Err("折叠主 GLB 后应保留立方体的当前选择".into());
                }
            }
            let arrow = main_glb_arrow(world);
            if click(world, run, arrow)? { run.step = SelectedRowVisible; }
        }
        SelectedRowVisible => {
            // 箭头消费松手并重新呈现电梯行后才移出左树，同帧移动会让这次实际点击失效。
            let scene = feathrise_scene_content::SceneId::parse(SCENE)?;
            if visible_placement_row(world, &scene, PLATFORM).is_none() { return Ok(false); }
            let (window, bounds) = world.query_filtered::<(Entity, &Window), With<PrimaryWindow>>()
                .single(world).map_err(|error| error.to_string())?;
            let away = bounds.physical_size().as_dvec2() * DVec2::new(0.71, 0.89);
            move_cursor(world, window, away);
            run.step = Properties;
        }
        Properties => {
            if !platform_selected(world) { return Ok(false); }
            if !current_scene_timeline(world) { return Err("选择立方体时应保留已打开的场景时间轴".into()); }
            if run.reopen && let Some(proof) = &mut run.scene_glb_tree {
                let scene = feathrise_scene_content::SceneId::parse(SCENE)?;
                let Some((platform, _)) = visible_placement_row(world, &scene, PLATFORM) else { return Ok(false); };
                let mut rows = world.query_filtered::<(Entity, &BackgroundColor, &ComputedNode, &InheritedVisibility), With<SceneEditorGltfBrowserRow>>();
                let mut selected = rows.iter(world).filter_map(|(row, fill, node, v)|
                    (visible(node, v) && fill.0 == crate::ui::theme::SELECT_BG).then_some(row));
                if selected.next() != Some(platform) || selected.next().is_some() { return Ok(false); }
                if !current_scene_timeline(world) || !at_frame(world, PEAK_FRAME) {
                    return Err("选择立方体并折叠展开时应保留已打开的场景时间轴和播放头".into());
                }
                if button(world, Action::TogglePlay).is_none() { return Ok(false); }
                proof["playhead_retained_after_selection"] = json!(true);
                proof["selection_retained_after_fold"] = json!(true);
                proof["sole_highlight_after_fold"] = json!(PLATFORM_NAME);
            }
            let tab = sidebar(world, EditorSidebarTab::Right(EditorRightSidebarTab::Scene));
            if (world.resource::<SceneEditorSidebarState>().right == EditorRightSidebarTab::Scene && !click_pending(run))
                || click(world, run, tab)?
            {
                let mut editor = world.resource_mut::<SceneEditorState>();
                editor.view = EditorView::Perspective;
                editor.orthographic = false;
                let mut view = world.resource_mut::<SceneEditorViewportState>();
                view.center = Vec3::new(0.0, 2.75, 0.0);
                view.extent = 13.0;
                view.yaw = 0.72;
                view.pitch = 0.56;
                run.step = if run.reopen { Verify } else { Length };
            }
        }
        Length => if commit(world, SceneMotionField::EndFrame, END_FRAME) { run.step = Loop; },
        Loop => if clip_settings(world).0 == 4.0 && click_button(world, run, Action::CyclePlayback)? { run.step = PingPong; },
        PingPong => if click_button(world, run, Action::CyclePlayback)? { run.step = AutoPlay; },
        AutoPlay => {
            if !click_pending(run) {
                let (_, playback, auto_play) = clip_settings(world);
                if playback != "ping_pong" { return Ok(false); }
                if auto_play { return Err("新建的场景动画应默认手动播放".into()); }
            }
            if click_button(world, run, Action::ToggleAutoPlay)? { run.step = ManualKeys; }
        }
        ManualKeys => {
            // 先关闭共用的自动插帧，随后才能逐个验证位置、旋转、缩放的手工插键过程。
            if click_animation(world, run, feathrise_editor_animation::AnimationAction::ToggleAutoKey)? {
                run.step = KeyOrigin;
            }
        }
        KeyOrigin => {
            if clip_settings(world) == (4.0, "ping_pong", true) && key_tracks(world) == (true, true)
                && click_button(world, run, Action::InsertKey)?
            {
                run.step = SeekLow;
            }
        }
        SeekLow => if key_counts(world) == (1,1) && commit(world, SceneMotionField::Frame, 15.0) { run.step = KeyLow; },
        KeyLow => if at_frame(world, 15.0) && click_button(world, run, Action::InsertKey)? { run.step = SeekPeak; },
        SeekPeak => if key_counts(world) == (2,2) && commit(world, SceneMotionField::Frame, PEAK_FRAME) { run.step = MoveTool; },
        MoveTool => if at_frame(world, PEAK_FRAME) {
            validation_press_mode(world, ViewportMode::Move)?;
            run.step = BeginMove;
        },
        RotateTool => {
            if key_counts(world) != (3, 2) { return Ok(false); }
            validation_press_mode(world, ViewportMode::Rotate)?;
            run.step = BeginTurn;
        }
        BeginMove | BeginTurn | BeginScale => {
            use feathrise_editor_animation_model::gizmo::{MoveConstraint, SCALE_DOUBLE_LOGICAL_PIXELS};
            let (mode, handle, delta, next) = match run.step {
                BeginMove => (ViewportMode::Move, MoveHandle::Axis(MoveAxis::Y), HEIGHT, Move),
                BeginTurn => (ViewportMode::Rotate, MoveHandle::AnimationRotation(MoveConstraint::Y), TURN, Turn),
                _ => (ViewportMode::Transform, MoveHandle::AxisScale(MoveAxis::X),
                    SCALE_DOUBLE_LOGICAL_PIXELS * END_SCALE_X.log2(), DragScale),
            };
            if begin_drag(world, run, mode, handle, delta)? { run.step = next; }
        }
        Move | Turn | DragScale => {
            let drag = run.drag.as_mut().ok_or("场景动画缺少手柄起点")?;
            drag.captured = world.resource::<PlacementMoveState>().active_or_hovered_handle();
            if !validation_animation_drag_active(world) || drag.captured != Some(drag.handle) {
                crate::ui::file_manager_validation::mouse(world, drag.window, ButtonState::Released);
                return Err(format!("按下 {:?} 未捕获预期动画手柄，实际 {:?}", drag.handle, drag.captured));
            }
            if matches!(run.step, Turn) {
                // 旋转环的整像素落点存在角度误差，使用正式 15° 吸附并保留原属性精度核验。
                key_state(world, drag.window, KeyCode::ControlLeft, Key::Control, ButtonState::Pressed);
            }
            move_cursor(world, drag.window, drag.end);
            run.step = match run.step { Move => ReleaseMove, Turn => ReleaseTurn, _ => ReleaseScale };
        }
        ReleaseMove | ReleaseTurn | ReleaseScale => {
            let drag = run.drag.as_mut().ok_or("场景动画缺少手柄终点")?;
            if !validation_animation_drag_active(world) { return Err("移动到终点前丢失场景动画拖动事务".into()); }
            if !canvas_sampled_cursor::<SceneEditorViewport>(world, drag.window, drag.end) {
                move_cursor(world, drag.window, drag.end);
                return Ok(false);
            }
            drag.ctrl_at_end = world.resource::<ButtonInput<KeyCode>>().pressed(KeyCode::ControlLeft);
            drag.rotation = world.resource::<SceneEditorState>().selected_scene_id.as_ref()
                .and_then(|scene| world.resource::<PlacementMoveState>().animation_pose(scene, PLATFORM))
                .map(|pose| pose.rotation_degrees);
            move_cursor(world, drag.window, drag.end);
            crate::ui::file_manager_validation::mouse(world, drag.window, ButtonState::Released);
            run.step = match run.step { ReleaseMove => PositionTrack, ReleaseTurn => ReleaseAngleSnap, _ => KeyScale };
        }
        ReleaseAngleSnap => {
            // 松手帧仍要用同一吸附状态确认最终角度，下一帧才归还 Ctrl。
            let drag = run.drag.ok_or("场景动画缺少旋转手柄")?;
            key_state(world, drag.window, KeyCode::ControlLeft, Key::Control, ButtonState::Released);
            if !drag.ctrl_at_end { return Err("旋转松手前未收到 Ctrl 吸附输入".into()); }
            run.step = EditRotationProperty;
        }
        EditRotationProperty => {
            if validation_animation_drag_active(world) || !at_peak(world, true)
                || !property_display(world, PlacementTransformField::TranslationY, 0.25 + HEIGHT)
                || !property_display(world, PlacementTransformField::RotationY, TURN)
            {
                return Ok(false);
            }
            let input = property_field(world, PlacementTransformField::RotationX).map(|(entity, _)| entity);
            if commit_numeric(world, input, TURN_X_ON_TRIAL) { run.step = RestoreRotationProperty; }
        }
        RestoreRotationProperty => {
            let expected = Quat::from_euler(EulerRot::XYZ, TURN_X_ON_TRIAL.to_radians(), TURN.to_radians(), 0.0);
            let input = property_field(world, PlacementTransformField::RotationX)
                .filter(|(_, value)| (*value - TURN_X_ON_TRIAL).abs() < 0.05).map(|(entity, _)| entity);
            // 先核对属性输入确实改变视口当前帧，再还原夹具姿势，原载人游戏验证跑同一往返关键帧。
            if preview_transform(world).is_some_and(|pose| pose.rotation().angle_between(expected) < 0.01)
                && commit_numeric(world, input, 0.0)
            {
                run.property_pose_verified = true;
                run.step = RotationTrack;
            }
        }
        PositionTrack | RotationTrack => {
            let position = matches!(run.step, PositionTrack);
            let action = if position { Action::SelectPosition } else { Action::SelectRotation };
            if click_button(world, run, action)? {
                run.step = if position { KeyPosition } else { KeyRotation };
            }
        }
        KeyPosition => {
            if validation_animation_drag_active(world) || !at_peak(world, false) || key_tracks(world) != (true, false) {
                return Ok(false);
            }
            if click_button(world, run, Action::InsertKey)? { run.step = RotateTool; }
        }
        KeyRotation => {
            if validation_animation_drag_active(world) || !at_peak(world, true) || key_tracks(world) != (false, true)
                || !property_display(world, PlacementTransformField::RotationX, 0.0)
            {
                return Ok(false);
            }
            if click_button(world, run, Action::InsertKey)? { run.step = Undo; }
        }
        Undo | Redo => {
            let (count, action, next) = if matches!(run.step, Undo) { ((3,3), EditorAction::Undo, Redo) }
                else { ((3,2), EditorAction::Redo, ScaleTrack) };
            if key_counts(world) != count && !click_pending(run) { return Ok(false); }
            let entity = action_button(world, action);
            if click(world, run, entity)? { run.step = next; }
        }
        ScaleTrack => if key_counts(world) == (3,3) && click_button(world, run, Action::SelectScale)? { run.step = ScaleOrigin; },
        ScaleOrigin => if world.resource::<Workbench>().keys_channel(Channel::Scale)
            && timeline::reveal_row(world, PLATFORM, None)?.is_some() && click_button(world, run, Action::First)? { run.step = KeyScaleOrigin; },
        KeyScaleOrigin => if at_frame(world, 0.0) && click_button(world, run, Action::InsertKey)? { run.step = SeekScalePeak; },
        SeekScalePeak => if scale_key_count(world) == 1 && commit(world, SceneMotionField::Frame, PEAK_FRAME) { run.step = ScaleTool; },
        ScaleTool => if at_frame(world, PEAK_FRAME) {
            validation_press_mode(world, ViewportMode::Transform)?;
            run.step = BeginScale;
        },
        KeyScale => if !validation_animation_drag_active(world) && at_scale_peak(world)
            && click_button(world, run, Action::InsertKey)? { run.step = First; },
        First => if scale_key_count(world) == 2 && click_button(world, run, Action::First)? { run.step = Play; },
        Play => {
            if (click_pending(run) || at_frame(world, 0.0))
                && click_button(world, run, Action::TogglePlay)?
            {
                run.step = Playback;
            }
        }
        Playback => {
            if !click_pending(run) && preview_transform(world).is_none_or(|pose| pose.translation().y < 0.40) {
                return Ok(false);
            }
            if click_button(world, run, Action::TogglePlay)? { run.step = Review; }
        }
        // 释放播放按钮后等实际暂停，避免把跳帧与尚未消费的播放切换合并为同一帧输入。
        Review => if !world.resource::<Workbench>().playing && commit(world, SceneMotionField::Frame, PEAK_FRAME) {
            run.step = Verify;
        },
        Verify => {
            if !at_frame(world, PEAK_FRAME) || !at_peak(world, true) || !at_scale_peak(world) { return Ok(false); }
            run.step = Material;
        }
        Material => {
            if run.reopen {
                if !material::restored(world) { return Ok(false); }
                run.report = verify_report(world, run)?;
                run.step = Capture;
            } else if material::advance(world, run)? {
                run.step = if shared_timeline_enabled() { SharedTimeline } else { Save };
            }
        }
        SharedTimeline => if let Some(proof) = timeline::advance(world, run)? {
            run.timeline_proof = Some(proof);
            run.step = Save;
        },
        Walls => if walls::advance(world, run)? {
            if run.reopen { run.report = walls::report(world,run)?; return Ok(true); }
            run.step = Save;
        },
        Triggers => if triggers::advance(world, run)? {
            if run.reopen { run.report = triggers::report(world,run)?; return Ok(true); }
            else { run.step = Save; }
        },
        Save => {
            if triggers::enabled() || walls::enabled() {
                triggers::save_shortcut(world,true)?;
                run.step=ReleaseSave;
            } else {
                let entity = action_button(world, EditorAction::Save);
                if click(world, run, entity)? { run.step = Receipt; }
            }
        }
        ReleaseSave => { triggers::save_shortcut(world,false)?; run.step=Receipt; }
        Receipt => {
            let session = world.resource::<EditorAuthoringSession>();
            if session.saving || session.successful_save_sequence <= run.save_before { return Ok(false); }
            if walls::enabled() { run.report=walls::report(world,run)?; return Ok(true); }
            if triggers::enabled() { run.report=triggers::report(world,run)?; return Ok(true); }
            run.report = verify_report(world, run)?;
            run.step = Capture;
        }
        Capture => {
            if !preview_ready_for(world, SCENE) || !at_peak(world, true) { return Ok(false); }
            request_screenshot(world, run.directory.join("scene-motion.png"));
            run.step = Finish(0);
        }
        Finish(index) => {
            let Some(result) = screenshot_result(world) else { return Ok(false); };
            result?;
            if !run.reopen || run.report["standard_mesh"] != true { return Ok(true); }
            // 重开默认只读，先走正式按钮进入编辑，再核对材质输入框。
            run.step = if index == 0 { EditReopenedMaterial } else { MaterialLayout(index) };
        }
        EditReopenedMaterial => if enter_preview_edit(world, run)? { run.step = MaterialLayout(0); },
        MaterialLayout(index) => return material::layout(world, run, index),
        FailureImage => if let Some(result) = screenshot_result(world) { result?; return Ok(true); },
    }
    Ok(false)
}

pub(crate) fn request_screenshot(world: &mut World, output: PathBuf) {
    world.spawn(Screenshot::primary_window()).observe(move |shot: On<ScreenshotCaptured>, mut commands: Commands| {
        let image = shot.image.clone(); let output = output.clone();
        commands.insert_resource(ImageWrite(IoTaskPool::get().spawn(async move {
            image.try_into_dynamic().map_err(|error| error.to_string())?.save(output).map_err(|error| error.to_string())
        })));
    });
}

pub(crate) fn screenshot_result(world: &mut World) -> Option<Result<(), String>> {
    let result = check_ready(&mut world.get_resource_mut::<ImageWrite>()?.0)?;
    world.remove_resource::<ImageWrite>();
    Some(result)
}

fn key_counts(world: &World) -> (usize, usize) {
    world.resource::<EditorAuthoringSession>().draft.as_ref().and_then(|draft| draft.motion.get(PLATFORM))
        .map_or((0,0), |track| (track.position.len(), track.rotation.len()))
}

fn key_tracks(world: &World) -> (bool, bool) {
    let state = world.resource::<Workbench>();
    (state.keys_channel(Channel::Position), state.keys_channel(Channel::Rotation))
}

fn scale_key_count(world: &World) -> usize {
    world.resource::<EditorAuthoringSession>().draft.as_ref().and_then(|draft| draft.motion.get(PLATFORM))
        .map_or(0, |track| track.scale.len())
}

fn at_scale_peak(world: &World) -> bool {
    preview_transform(world).is_some_and(|pose| pose.to_scale_rotation_translation().0
        .abs_diff_eq(Vec3::new(END_SCALE_X, 1.0, 1.0), 0.025))
}

fn clip_settings(world: &World) -> (f32, &'static str, bool) {
    use crate::authoring::scene_motion::SceneMotionPlayback::*;
    world.resource::<EditorAuthoringSession>().draft.as_ref().map_or((0.0, "", false), |draft| {
        let timing = draft.motion.timing();
        let playback = match timing.playback { Once => "once", Loop => "loop", PingPong => "ping_pong" };
        (timing.duration_seconds, playback, timing.auto_play)
    })
}

fn active_clip_name(world: &World) -> Option<&str> {
    world.resource::<EditorAuthoringSession>().draft.as_ref()?.motion.clip_name()
}

fn clip_id<'a>(world: &'a World, name: &str) -> Option<&'a str> {
    world.resource::<EditorAuthoringSession>().draft.as_ref()?.motion.clips()
        .find_map(|(id, item)| (item == name).then_some(id))
}

fn at_frame(world: &World, frame: f32) -> bool {
    let workbench = world.resource::<Workbench>();
    (workbench.frame_time() * f64::from(workbench.clock.fps) - f64::from(frame)).abs() < 0.015
}

fn preview_transform(world: &World) -> Option<&GlobalTransform> {
    let entity = world.get_resource::<Workbench>()?.pose.as_ref()?.entity;
    world.get::<GlobalTransform>(entity)
}

fn at_peak(world: &World, check_turn: bool) -> bool {
    preview_transform(world).is_some_and(|pose| {
        (pose.translation().y - (0.25 + HEIGHT)).abs() < 0.12
            && (!check_turn || (pose.rotation().angle_between(Quat::IDENTITY).to_degrees() - TURN).abs() < 1.0)
    })
}

fn verify_report(world: &World, run: &Run) -> Result<Value, String> {
    let session = world.resource::<EditorAuthoringSession>();
    let draft = session.draft.as_ref().ok_or("当前场景草稿丢失")?;
    let track = draft.motion.get(PLATFORM).ok_or("当前场景没有已保存的对象动画")?;
    let record = draft.placements.placements.iter().find(|record| record.id == PLATFORM).ok_or("缺少对象动画夹具")?;
    material::verify_static(world, &record.asset_target)?;
    let material = material::saved_keys(&track.material)?;
    let times = |keys: &[_]| keys.iter().map(|key: &crate::authoring::scene_motion::SceneMotionKey| key.time).collect::<Vec<_>>();
    if draft.motion.dirty || world.resource::<SceneEditorState>().dirty
        || times(&track.position) != [0.0, 0.5, 3.5] || times(&track.rotation) != [0.0, 0.5, 3.5]
        || clip_settings(world) != (4.0, "ping_pong", true) || record.translation != [0.0, 0.25, 0.0] || record.yaw_degrees != 0.0
    {
        return Err("位置与旋转关键帧、片段时长或原静态摆放不符合夹具编辑结果".into());
    }
    let primary_id = clip_id(world, CLIP_NAME).ok_or("场景草稿缺少电梯片段")?;
    let secondary_id = clip_id(world, SECOND_CLIP_NAME).ok_or("场景草稿缺少独立的门闩片段")?;
    if draft.motion.clip_count() != 2 || primary_id == secondary_id || draft.motion.active_clip_id() != Some(primary_id) {
        return Err("保存和重开需保留两个独立片段及电梯时间轴".into());
    }
    let secondary_timing = SceneMotionTiming { duration_seconds: SECOND_DURATION, ..default() };
    if draft.motion.timing_for(secondary_id) != Some(secondary_timing) || draft.motion.get_for(secondary_id, PLATFORM).is_some() {
        return Err("门闩草稿的时长未保留或混入了电梯轨道".into());
    }
    let pose = preview_transform(world).ok_or("场景动画画面缺少对象")?;
    Ok(json!({"passed":true,"reopened":run.reopen,"scene_id":draft.scene_id,"placement_id":PLATFORM,
        "standard_mesh":!record.asset_target.is_builtin_mesh(),
        "track":track,"material":material,"duration_seconds":4.0,"playback":"ping_pong","auto_play":true,"translation":record.translation,
        "primary_clip_id":primary_id,"secondary_clip_id":secondary_id,
        "preview_translation":pose.translation(),"preview_rotation":pose.rotation().to_array(),
        "save_sequence":session.successful_save_sequence,"screenshot":"scene-motion.png",
        "scene_glb_tree":run.scene_glb_tree,"property_pose_verified":run.property_pose_verified,
        "shared_timeline":run.timeline_proof}))
}

fn main_glb_row(world: &mut World, kind: MainSceneGlbRow) -> Option<Entity> {
    world.query::<(Entity, &SceneEditorGltfBrowserRow, &ComputedNode, &InheritedVisibility)>()
        .iter(world)
        .find_map(|(entity, row, node, v)| (row.main_glb.as_ref() == Some(&kind) && visible(node, v)).then_some(entity))
}

fn active_animation_row(world: &mut World) -> Option<Entity> {
    let id = world.resource::<EditorAuthoringSession>().draft.as_ref()?.motion.active_clip_id()?.to_owned();
    animation_row(world, &id)
}

fn named_animation_row(world: &mut World, name: &str) -> Option<Entity> {
    let id = clip_id(world, name)?.to_owned();
    animation_row(world, &id)
}

fn animation_row(world: &mut World, id: &str) -> Option<Entity> {
    world.query::<(Entity, &SceneEditorGltfBrowserRow, &ComputedNode, &InheritedVisibility)>()
        .iter(world)
        .find_map(|(entity, row, node, v)| {
            (matches!(&row.main_glb, Some(MainSceneGlbRow::Animation { id: row_id, .. }) if row_id == id)
                && visible(node, v)).then_some(entity)
        })
}

fn main_glb_arrow(world: &mut World) -> Option<Entity> {
    let row = main_glb_row(world, MainSceneGlbRow::File)?;
    tree_branch_arrow(world, row)
}

fn platform_selected(world: &World) -> bool {
    world.resource::<EditorGltfBrowserState>().selected_placement_id.as_deref() == Some(PLATFORM)
}

fn current_scene_timeline(world: &World) -> bool {
    world.resource::<Workbench>().scene.as_ref().is_some_and(|scene| scene.as_str() == SCENE)
        && world.resource::<SceneEditorState>().selected_scene_id.as_ref().is_some_and(|scene| scene.as_str() == SCENE)
        && world.resource::<PresetWorkspaceState>().active_tab == PresetWorkspaceTab::Scene
}

fn timeline_without_placement(world: &World) -> Result<bool, String> {
    let workbench = world.resource::<Workbench>();
    if workbench.scene.is_none() { return Ok(false); }
    if !current_scene_timeline(world) || workbench.target.is_some()
        || world.resource::<EditorGltfBrowserState>().selected_placement_id.is_some()
    {
        return Err("场景动画应在原场景标签打开时间轴，并保留未选中摆放的状态".into());
    }
    Ok(true)
}

fn tree_caption_child<T: Component>(world: &World, row: Entity) -> Option<Entity> {
    world.get::<Children>(row)?.iter().filter_map(|child| world.get::<Children>(child))
        .flat_map(|children| children.iter())
        .find(|&child| world.get::<T>(child).is_some())
}

fn tree_label(world: &World, row: Entity) -> Option<&str> {
    world.get::<Text>(tree_caption_child::<SceneEditorGltfBrowserRowText>(world, row)?)
        .map(|text| text.as_str())
}

fn contains_text(world: &World, entity: Entity, expected: &str) -> bool {
    if world.get::<Text>(entity).is_some_and(|text| text.as_str().contains(expected)) { return true; }
    world.get::<Children>(entity).is_some_and(|children| {
        children.iter().any(|child| contains_text(world, child, expected))
    })
}

/// 窗口只需容纳一行即可检查真实绑定和菱形，遍历完成后由调用方滚回对象组。
fn check_track_rows(world: &mut World, run: &mut Run, markers: bool) -> Result<bool, String> {
    let Some(&(channel, expected)) = [(Channel::Position, 3), (Channel::Rotation, 3), (Channel::Scale, 2)].get(run.checked_tracks) else {
        return Ok(true);
    };
    if let Some((row, _)) = timeline::reveal_row(world, PLATFORM, Some(channel))?
        && (!markers || visible_key_markers(world, row) == expected) { run.checked_tracks += 1; }
    Ok(false)
}

/// 帧尺先于通道和关键帧出现。等公共行池实际显示目标通道，再截图或点击。
pub(crate) fn visible_keyed_track(world: &mut World, channel: usize) -> Option<Entity> {
    use feathrise_editor_ui::animation_timeline::panel::RowId;
    let (row, _) = super::tree::timeline_row(world, RowId::Track(channel), false)?;
    (visible_key_markers(world, row) > 0).then_some(row)
}

fn visible_key_markers(world: &mut World, caption: Entity) -> usize {
    // 轨道名称和标记共用可见行槽位。按实际标记的显示状态核对，避免依赖标题的父子层数。
    use feathrise_editor_ui::animation_timeline::panel::{Host, Marker, RowButton};
    let Some(slot) = world.get::<RowButton>(caption).map(|row| row.slot) else { return 0; };
    world.query::<(&Host, &Marker, &Node, &InheritedVisibility)>().iter(world)
        .filter(|(host, marker, node, visibility)| **host == Host::Animation && marker.index.is_some() && marker.row == slot && node.display != Display::None && visibility.get()).count()
}

fn tree_animation_selected(world: &World, row: Entity) -> bool {
    tree_caption_child::<SceneEditorGltfBrowserRowText>(world, row)
        .and_then(|label| world.get::<TextColor>(label))
        .is_some_and(|color| color.0 == crate::ui::theme::TEXT_ACCENT)
}

fn ui_position(world: &World, entity: Entity) -> Option<Vec2> {
    Some(world.get::<UiGlobalTransform>(entity)?.translation)
}

fn inspect_main_glb_tree(world: &mut World, reopened: bool) -> Result<Option<Value>, String> {
    let main = main_glb_row(world, MainSceneGlbRow::File);
    let animation_row_entity = named_animation_row(world, CLIP_NAME);
    let secondary = named_animation_row(world, SECOND_CLIP_NAME);
    if reopened && (animation_row_entity.is_none() || secondary.is_none()) { return Ok(None); }
    let scene = feathrise_scene_content::SceneId::parse(SCENE)?;
    let platform = visible_placement_row(world, &scene, PLATFORM).map(|(row, _)| row);
    let reference = visible_placement_row(world, &scene, REFERENCED_MODEL).map(|(row, _)| row);
    let scene_group_visible = world.query::<(Entity, &SceneEditorGltfBrowserRow, &ComputedNode, &InheritedVisibility)>()
        .iter(world).any(|(row, _, node, v)| visible(node, v) && tree_label(world, row).is_some_and(|label| {
            label.strip_prefix("场景 ").or_else(|| label.strip_prefix("Scene "))
                .and_then(|suffix| suffix.split_whitespace().next())
                .is_some_and(|number| number.parse::<usize>().is_ok())
        }));
    let proof = || {
        let (main, platform, reference) = (main?, platform?, reference?);
        let rows = [main, platform, reference];
        let ys = rows.map(|row| ui_position(world, row).map(|position| position.y));
        let [Some(main_y), Some(platform_y), Some(reference_y)] = ys else {
            return None;
        };
        // 当前场景的根对象、动画和外部引用直接列在主文件下，核对可见图标而非内部索引。
        let root = tree_row_glyph(world, main)?;
        let cuboid = tree_row_glyph(world, platform)?;
        let indent = tree_icon_offset(world, root, cuboid)?;
        let aligned = |row| tree_icon_offset(world, cuboid, tree_row_glyph(world, row)?)
            .map(|offset| offset.abs() < 1.1);
        let animation = |row| -> Option<(&str, bool)> {
            let y = ui_position(world, row)?.y;
            Some((tree_label(world, row)?, main_y < y && y < platform_y && aligned(row)?))
        };
        Some((main_y < platform_y && platform_y < reference_y,
            indent, tree_label(world, platform)?, aligned(reference)?, tree_label(world, main)?,
            if let Some(row) = animation_row_entity { Some(animation(row)?) } else { None },
            if let Some(row) = secondary { Some(animation(row)?) } else { None }))
    };
    let Some((ordered, indent, placement_label, reference_icon_aligned, main_label, animation, secondary)) = proof() else {
        return Ok(None);
    };
    let cuboid_indented = placement_label == PLATFORM_NAME
        && (indent - crate::ui::scene_sidebar::TREE_INDENT).abs() < 1.1;
    if !(ordered && cuboid_indented && !scene_group_visible && reference_icon_aligned && main_label.contains("scene.glb")
        && animation.is_none_or(|(label, inside)| label == CLIP_NAME && inside)
        && secondary.is_none_or(|(label, inside)| label == SECOND_CLIP_NAME && inside))
    {
        return Err(format!("主 GLB 树验证失败，顺序 {ordered}，摆放行 {placement_label}，缩进 {indent}，场景分组可见 {scene_group_visible}，引用图标对齐 {reference_icon_aligned}，动画 {animation:?} 和 {secondary:?}"));
    }
    Ok(Some(json!({"main_glb":main_label,"animation":animation.map(|(label, _)| label),"root_above_meshes":ordered,
        "cuboid_directly_under_main_glb":cuboid_indented,"scene_groups_hidden":!scene_group_visible,
        "animation_icon_aligned":animation.map(|(_, inside)| inside),
        "secondary_animation":secondary.map(|(label, _)| label),"secondary_animation_icon_aligned":secondary.map(|(_, inside)| inside),
        "reference_icon_aligned":reference_icon_aligned})))
}

pub fn inspect_saved_glb(path: &Path, id: &str) -> Result<Value, String> {
    let saved = AnimationDocument::load(path)?;
    let clip = saved.clips.iter().find(|clip| clip.name == CLIP_NAME
        && saved.clip_extra(clip.source_index, "feathrise_scene_animation").and_then(Value::as_bool) == Some(true))
        .ok_or("主场景 GLB 缺少已命名的电梯片段")?;
    let primary_id = saved.clip_extra(clip.source_index, "feathrise_clip_id")
        .and_then(Value::as_str).filter(|id| !id.is_empty()).ok_or("主场景 GLB 缺少电梯片段 ID")?;
    // 未插帧片段保存在场景根元数据，文件里仍只有含通道的标准 GLB 动画。
    let secondary_id = saved.source_structure().json()["nodes"].as_array().ok_or("主场景缺少节点")?
        .iter().filter(|node| node["extras"]["feathrise_scene_id"].as_str() == Some(SCENE))
            .find_map(|node| {
                let entry = &node["extras"][SCENE_ANIMATION_DRAFT_EXTRA];
                if entry["name"].as_str() != Some(SECOND_CLIP_NAME)
                    || entry["duration_seconds"].as_f64() != Some(f64::from(SECOND_DURATION))
                { return None; }
                entry["id"].as_str().filter(|id| !id.is_empty()).map(str::to_owned)
            }).filter(|id| id != primary_id).ok_or("主场景 GLB 缺少门闩片段的独立 ID 或时长")?;
    let auto_play = saved.clip_extra(clip.source_index, "feathrise_autoplay").and_then(Value::as_bool);
    if auto_play != Some(true) { return Err("主场景 GLB 未保存自动播放设置".into()); }
    let channel = |property| clip.channels.iter().find(|channel| channel.path == property
        && saved.node_extra(channel.node,"feathrise_id").and_then(Value::as_str) == Some(id));
    let position = channel("translation").ok_or("主 GLB 没有目标对象的位置通道")?;
    let rotation = channel("rotation").ok_or("主 GLB 没有目标对象的旋转通道")?;
    let scale = channel("scale").ok_or("主 GLB 没有目标对象的缩放通道")?;
    let material = saved.clip_extra(clip.source_index, feathrise_scene_content::SCENE_MOTION_MATERIAL_TRACKS_EXTRA)
        .and_then(|tracks| tracks.get(id)).ok_or("主 GLB 没有目标对象的材质关键帧")?;
    let material = serde_json::from_value(material.clone()).map_err(|error| error.to_string())?;
    let material = material::saved_keys(&material)?;
    if scale.keys.len() != 2 || scale.keys[1].value.first().is_none_or(|value| (*value - END_SCALE_X).abs() > 0.025) {
        return Err("主 GLB 的两个缩放关键帧与视口手柄不一致".into());
    }
    if rotation.keys.iter().any(|key| key.value.len() != 4) { return Err("主 GLB 旋转通道未保存标准四元数".into()); }
    Ok(json!({"clip_name":clip.name,"position_keys":position.keys.len(),"rotation_keys":rotation.keys.len(),"scale_keys":scale.keys.len(),"auto_play":auto_play,
        "primary_clip_id":primary_id,"secondary_clip_id":secondary_id,"material":material,
        "position_times":position.keys.iter().map(|key|key.time).collect::<Vec<_>>(),
        "rotation_times":rotation.keys.iter().map(|key|key.time).collect::<Vec<_>>(),
        "end_position":position.keys.last().map(|key| &key.value),
        "end_rotation":rotation.keys.last().map(|key| &key.value), "end_scale":scale.keys.last().map(|key| &key.value)}))
}

fn commit(world: &mut World, slot: SceneMotionField, value: f32) -> bool {
    let entity = field(world, slot);
    commit_numeric(world, entity, value)
}

fn commit_numeric(world: &mut World, entity: Option<Entity>, value: f32) -> bool {
    let Some(entity) = entity else { return false; };
    world.write_message(NumericInputCommitted { entity, value: NumericValue::F32(value),
        outcome: NumericInputCommitOutcome::Accepted, source: NumericInputCommitSource::Text,
        changed: true, edited: true });
    true
}

fn property_field(world: &mut World, field: PlacementTransformField) -> Option<(Entity, f32)> {
    visible_field(world, field, true)
}

fn visible_field(world: &mut World, field: PlacementTransformField, editable: bool) -> Option<(Entity, f32)> {
    world.query::<(Entity, &PlacementTransformField, &NumericInputValue, &ComputedNode, &InheritedVisibility, Has<NumericInputDisabled>)>()
        .iter(world).find_map(|(entity, candidate, value, node, v, disabled)| {
            if *candidate != field || editable == disabled || !visible(node, v) { return None; }
            value.0.as_f32().map(|value| (entity, value))
        })
}

fn property_display(world: &mut World, field: PlacementTransformField, expected: f32) -> bool {
    property_field(world, field).is_some_and(|(_, value)| (value - expected).abs() < 0.05)
}

/// 单选摆放仍显示普通属性分组，源节点只显示变换。两条「多个值」提示也带 LOD 分组标记，单选时都应隐藏。
fn object_sections_match(world: &mut World, source: bool) -> bool {
    use crate::ui::placement_transform::{MixedMode, PlacementPropertiesSection as Section};
    world.query::<(&Section, &Node, Has<MixedMode>)>().iter(world).all(|(section, node, mixed)| {
        let shown = node.display != Display::None;
        if mixed { return !shown; }
        if source { return shown == matches!(section, Section::Transform); }
        shown || !matches!(section, Section::Height | Section::Geometry | Section::Apply
            | Section::DisplayLod | Section::CollisionLod)
    })
}

#[test]
fn single_object_distinguishes_lod_sections_from_mixed_labels() {
    use crate::ui::placement_transform::{MixedMode, PlacementPropertiesSection as Section};
    for section in [Section::DisplayLod, Section::CollisionLod] {
        let mut world = World::new();
        world.spawn((Section::Transform, Node::default()));
        let panel = world.spawn((section, Node::default())).id();
        let label = world.spawn((section, MixedMode, Node { display: Display::None, ..default() })).id();
        assert!(object_sections_match(&mut world, false));
        assert!(!object_sections_match(&mut world, true));
        world.get_mut::<Node>(label).unwrap().display = Display::Flex;
        assert!(!object_sections_match(&mut world, false));
        world.get_mut::<Node>(label).unwrap().display = Display::None;
        world.get_mut::<Node>(panel).unwrap().display = Display::None;
        assert!(!object_sections_match(&mut world, false));
        assert!(object_sections_match(&mut world, true));
    }
}

/// 选中对象后核对右栏里实际可用的九轴。换文档只换数据，连输入框实体也必须复用。
pub(crate) fn check_object_axes(world: &mut World, previous: &mut Option<[Entity; 9]>, editable: bool) -> Result<bool, String> {
    use crate::ui::scene_source_glb::SourceNodeInspector;
    use feathrise_editor_animation_model::resources::AnimationEditorState;
    use PlacementTransformField::*;
    let source = world.resource::<SourceNodeInspector>().visible;
    if !object_sections_match(world, source) { return Ok(false); }
    let mut axes = [Entity::PLACEHOLDER; 9];
    for (axis, field) in axes.iter_mut().zip([
        TranslationX, TranslationY, TranslationZ, RotationX, RotationY, RotationZ, ScaleX, ScaleY, ScaleZ,
    ]) {
        let Some((entity, value)) = visible_field(world, field, editable) else { return Ok(false); };
        if !value.is_finite() || !crate::standalone::validation_fixture::ui_visible(world, entity) { return Ok(false); }
        *axis = entity;
    }
    // GLB 选区先于姿势发布，不能用上一个节点的九轴通过本次检查。
    if world.resource::<AnimationEditorState>().editing_animation()
        && SourceNodeInspector::animation_field(world, TranslationX) != Some(axes[0]) { return Ok(false); }
    if *previous.get_or_insert(axes) != axes { return Err("切换动画文档时替换了右栏的对象变换输入框".into()); }
    Ok(true)
}

fn visible(node: &ComputedNode, visibility: &InheritedVisibility) -> bool {
    visibility.get() && node.size().min_element() > 2.0
}

fn track_channel(action: SceneMotionButton) -> Option<Channel> {
    match action {
        SceneMotionButton::SelectPosition => Some(Channel::Position), SceneMotionButton::SelectRotation => Some(Channel::Rotation),
        SceneMotionButton::SelectScale => Some(Channel::Scale), _ => None,
    }
}

pub fn button(world: &mut World, action: SceneMotionButton) -> Option<Entity> {
    if action == SceneMotionButton::Close {
        return world.query_filtered::<(Entity, &ComputedNode, &InheritedVisibility),
            (With<feathrise_editor_animation_model::assembly::AnimationTimelineClose>, Without<InteractionDisabled>)>()
            .iter(world).find_map(|(entity, node, visibility)| visible(node, visibility).then_some(entity));
    }
    if let Some(channel) = track_channel(action) {
        let id = world.get_resource::<Workbench>()?.target.as_ref()?.placement_id.clone();
        return super::tree::row_for_validation(world, &id, Some(channel)).map(|(entity, _)| entity);
    }
    use feathrise_editor_ui::animation_timeline::panel::{Action, Button, Host};
    let shared = match action {
        SceneMotionButton::First => Some(Action::First), SceneMotionButton::Fit => Some(Action::Fit),
        SceneMotionButton::TogglePlay => Some(Action::Play), SceneMotionButton::CyclePlayback => Some(Action::PlaybackMode),
        SceneMotionButton::InsertKey => Some(Action::InsertKey),
        _ => None,
    };
    if let Some(action) = shared {
        return world.query_filtered::<(Entity, &Host, &Button, &ComputedNode, &InheritedVisibility), Without<InteractionDisabled>>()
            .iter(world).find_map(|(entity, host, button, node, v)| (*host == Host::Animation && button.0 == action && visible(node, v)).then_some(entity));
    }
    world.query_filtered::<(Entity, &SceneMotionButton, &ComputedNode, &InheritedVisibility), Without<InteractionDisabled>>()
        .iter(world).find_map(|(entity, button, node, v)| (*button == action && visible(node, v)).then_some(entity))
}

pub fn field(world: &mut World, slot: SceneMotionField) -> Option<Entity> {
    world.query_filtered::<(Entity, &SceneMotionField, &ComputedNode, &InheritedVisibility), Without<NumericInputDisabled>>()
        .iter(world).find_map(|(entity, field, node, v)| (*field == slot && visible(node, v)).then_some(entity))
}

pub fn probe(world: &World, placement_id: &str) -> Option<Value> {
    let state = world.get_resource::<Workbench>()?;
    let session = world.get_resource::<EditorAuthoringSession>()?;
    let draft = session.draft.as_ref()?;
    Some(json!({"dirty":draft.motion.dirty,"track":draft.motion.get(placement_id),"timing":clip_settings(world),
        "keyTracks":key_tracks(world),
        "previewPlaying":state.playing,"previewSeconds":state.frame_time(),"dragActive":validation_animation_drag_active(world),
        "previewTranslation":preview_transform(world).map(GlobalTransform::translation),
        "previewRotation":preview_transform(world).map(GlobalTransform::rotation)}))
}

fn sidebar(world: &mut World, tab: EditorSidebarTab) -> Option<Entity> {
    world.query::<(Entity, &SceneEditorSidebarTabButton, &ComputedNode, &InheritedVisibility)>()
        .iter(world).find_map(|(entity, button, node, v)| (button.0 == tab && visible(node, v)).then_some(entity))
}

fn click_animation(world: &mut World, run: &mut Run, action: feathrise_editor_animation::AnimationAction) -> Result<bool, String> {
    let entity = world.query_filtered::<(Entity, &feathrise_editor_animation::AnimationButton, &ComputedNode, &InheritedVisibility),
        Without<InteractionDisabled>>().iter(world)
        .find_map(|(id, b, node, v)| (b.action == action && visible(node, v)).then_some(id));
    click(world, run, entity)
}

fn enter_preview_edit(world: &mut World, run: &mut Run) -> Result<bool, String> {
    if !click_pending(run) && world.resource::<Workbench>().editing {
        return Err("打开时间轴未经确认就进入了编辑态".into());
    }
    click_animation(world, run, feathrise_editor_animation::AnimationAction::ToggleEditing)
}

fn click_button(world: &mut World, run: &mut Run, action: SceneMotionButton) -> Result<bool, String> {
    let entity = if let Some(channel) = track_channel(action) {
        let Some(id) = world.resource::<Workbench>().target.as_ref().map(|t| t.placement_id.clone()) else { return Ok(false); };
        timeline::reveal_row(world, &id, Some(channel))?.map(|(entity, _)| entity)
    } else { button(world, action) };
    if action == SceneMotionButton::ToggleAutoPlay && !click_pending(run) && let Some(button) = entity {
        use crate::standalone::validation_fixture::{reveal_property_control, ui_visible};
        if !ui_visible(world, button) {
            reveal_property_control(world, button)?;
            return Ok(false);
        }
    }
    click(world, run, entity)
}

fn property_name_field(world: &mut World) -> Option<Entity> {
    world.query_filtered::<(Entity, &ComputedNode, &InheritedVisibility),
        (With<super::name::NameField>, Without<InteractionDisabled>)>()
        .iter(world).find_map(|(entity, node, visible)| {
            (visible.get() && node.size().min_element() > 0.0).then_some(entity)
        })
}

fn property_name_controls_clear(world: &mut World, input: Entity) -> Result<bool, String> {
    let Some(confirm) = triggers::named_button(world, "确认名称") else { return Ok(false); };
    let Some(help) = world.query::<(Entity, &SceneEditorSidebarHelpButton, &ComputedNode, &InheritedVisibility)>()
        .iter(world).find_map(|(entity, help, node, visibility)| {
            (help.0 == EditorSidebarHelp::Assets && visible(node, visibility)).then_some(entity)
        }) else { return Ok(false); };
    // 用原生计算布局核对整个命中矩形。确认按钮即使还能点到一部分，也不能被问号覆盖。
    let bounds = |entity| Some(Rect::from_center_size(
        world.get::<UiGlobalTransform>(entity)?.translation, world.get::<ComputedNode>(entity)?.size(),
    ));
    let (Some(input), Some(confirm), Some(help)) = (bounds(input), bounds(confirm), bounds(help))
        else { return Ok(false); };
    if [input, confirm].into_iter().any(|control| control.intersect(help).size().min_element() > 0.0) {
        return Err("场景动画属性的帮助问号覆盖了名称输入或确认按钮".into());
    }
    Ok(true)
}

fn property_scroll_matches_content(world: &mut World, input: Entity) -> Result<bool, String> {
    let mut parents = world.query::<&ChildOf>();
    let Some(viewport) = parents.query(world).iter_ancestors(input)
        .find(|&ancestor| world.get::<crate::components::SceneEditorRightPanelScroll>(ancestor).is_some())
        else { return Ok(false); };
    let (Some(layout), Some(at), Some(contents)) = (
        world.get::<ComputedNode>(viewport), world.get::<UiGlobalTransform>(viewport), world.get::<Children>(viewport),
    ) else { return Ok(false); };
    // 按真实正文节点的下边缘验收，避免内在文字测量的虚假高度也被当成期望滚动范围。
    let bottom = at.translation.y + layout.size().y * 0.5;
    let overflow = contents.iter().any(|child| {
        let (Some(child_layout), Some(child_at), Some(style)) = (
            world.get::<ComputedNode>(child), world.get::<UiGlobalTransform>(child), world.get::<Node>(child),
        ) else { return false; };
        style.position_type == PositionType::Relative && child_layout.size().y > 0.0
            && child_at.translation.y + child_layout.size().y * 0.5 + layout.scroll_position.y > bottom + 0.5
    });
    let mut bars = world.query::<(&bevy::ui_widgets::Scrollbar, &Node)>();
    let Some((_, bar)) = bars.iter(world).find(|(bar, _)| bar.target == viewport) else { return Ok(false); };
    if (bar.display != Display::None) != overflow {
        return Err("场景动画属性滚动条与正文实际高度不一致".into());
    }
    Ok(true)
}

fn property_enter(world: &mut World, state: ButtonState) -> Result<(), String> {
    let window = world.query_filtered::<Entity, With<PrimaryWindow>>().single(world).map_err(|error| error.to_string())?;
    crate::standalone::validation_fixture::key_state(world, window, KeyCode::Enter, Key::Enter, state);
    Ok(())
}

fn click(world: &mut World, run: &mut Run, entity: Option<Entity>) -> Result<bool, String> {
    let window = world.query_filtered::<Entity, With<PrimaryWindow>>().single(world).map_err(|error| error.to_string())?;
    // 树行和菜单可能在布局后重建；确认真实悬停与按下后才发送释放。
    Ok(click_hovered(world, &mut run.ui_click, window, entity))
}

fn click_pending(run: &Run) -> bool {
    run.click.is_some() || run.ui_click.is_some() || run.menu_click.is_some()
}

fn click_with_button(world: &mut World, run: &mut Run, entity: Option<Entity>, action: SceneMenuAction) -> Result<bool, String> {
    let window = world.query_filtered::<Entity, With<PrimaryWindow>>().single(world).map_err(|error| error.to_string())?;
    let mouse = world.resource::<ButtonInput<MouseButton>>();
    let window_state = world.get::<Window>(window).ok_or("缺少窗口")?;
    run.menu_observed = Some(format!("row={entity:?}, interaction={:?}, focused={}, physical_cursor={:?}, right_pressed={}, guard_blocked={}, menu_owns_mouse={}",
        entity.and_then(|row| world.get::<UiInteraction>(row)), window_state.focused, window_state.physical_cursor_position(),
        mouse.pressed(MouseButton::Right), world.resource::<crate::resources::SceneEditorNumericScrubMouseGuard>().blocked(),
        world.resource::<SceneContextMenuState>().owns_mouse()));
    match run.menu_click {
        Some(MenuClick::Pressed(row)) => {
            // 先完成原右键释放，即使树行刚好重建也不能留下按住状态。
            crate::standalone::validation_fixture::window_event(world, MouseButtonInput {
                window, button: MouseButton::Right, state: ButtonState::Released,
            });
            run.menu_click = Some(MenuClick::Released(row));
        }
        Some(MenuClick::Released(row)) => {
            if entity != Some(row) { return Err(format!("右键目标行在等待菜单时变化：{:?}", run.menu_observed)); }
            if visible_action_for_validation(world, action).is_some() {
                run.menu_click = None;
                return Ok(true);
            }
            if !world.resource::<SceneContextMenuState>().owns_mouse() {
                return Err(format!("右键未打开预期菜单 {action:?}：{:?}", run.menu_observed));
            }
        }
        None => {
            let Some(row) = entity else { return Ok(false); };
            let Some(position) = world.get::<UiGlobalTransform>(row).map(|transform| transform.translation.as_dvec2()) else { return Ok(false); };
            move_cursor(world, window, position);
            // 悬停和鼠标门都由正式 UI 更新得到；只发送输入，不伪造菜单成功状态。
            let mouse = world.resource::<ButtonInput<MouseButton>>();
            if world.get::<UiInteraction>(row) == Some(&UiInteraction::Hovered)
                && !world.resource::<crate::resources::SceneEditorNumericScrubMouseGuard>().blocked()
                && !mouse.any_pressed([MouseButton::Left, MouseButton::Right, MouseButton::Middle])
                && [MouseButton::Left, MouseButton::Middle].into_iter().all(|button| !mouse.just_released(button))
            {
                crate::standalone::validation_fixture::window_event(world, MouseButtonInput {
                    window, button: MouseButton::Right, state: ButtonState::Pressed,
                });
                run.menu_click = Some(MenuClick::Pressed(row));
            }
        }
    }
    Ok(false)
}
