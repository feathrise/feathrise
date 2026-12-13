//! 两个独立的真实编辑器进程通过场景树菜单、轨道按钮、原生输入和 GPU 回读验证创建、存盘与重开。
use super::{
    view::{Action, Field, Panel, PropertiesHost, Splitter, Subtitle},
    *,
};
use crate::ui::{
    file_manager::{
        FileAction, FileManagerButton, FileNameInput,
    },
    file_manager_validation::{
        click, evidence, fixture_focus, mouse, move_cursor, pointer_drag, reveal_rules_control, right_click, visible,
    },
    gltf_browser::{EditorGltfBrowserEntryKind, EditorGltfBrowserState, SceneEditorGltfBrowserRow},
    scene_context_menu::{SceneMenuAction, SceneObjectKey, SceneObjectRow, visible_action_for_validation},
    sidebars::{EditorNavigatorTab, EditorSidebarTab, SceneEditorSidebarState, SceneEditorSidebarTabButton},
    vegetation_preset_editor::VegetationPresetEditorState,
};
use bevy::{
    app::AppExit,
    ecs::message::MessageUpdateSystems,
    input::{ButtonState, keyboard::Key, mouse::{MouseButtonInput, MouseMotion, MouseScrollUnit, MouseWheel}, touch::TouchPhase},
    picking::PickingSystems,
    text::{EditableText, TextEdit},
    ui::{RelativeCursorPosition, widget::ViewportNode},
    window::PrimaryWindow,
};
use crate::viewport::{components::{DocumentCanvas, ViewportCanvas, ViewportHost}, navigation::ViewportNavigationState};
use crate::{components::{SceneEditorActionButton, SceneEditorViewport}, types::EditorAction};
use feathrise_editor_ui::{EditorButtonClick, UiInteraction};
use feathrise_editor_ui::animation_timeline::panel as timeline_panel;
use feathrise_editor_core::PresetWorkspaceTab;
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};
const NAME: &str = "交付验收.cinematic.json";
const SCENE_ID: &str = "M1-SAMPLE";
const OTHER_SCENE: &str = "M1-EMPTY";
const OTHER_FILM: &str = "场景切换验收.cinematic.json";
const MENU_FILM: &str = "演出菜单验收.cinematic.json";
const MENU_RENAME: &str = "演出菜单改名";
const MENU_FILM_ID: &str = "scene_tree_menu_probe";
const TREE_DONE: u8 = 16;
const SAVED_CAMERA_PLAYBACK_DONE: u8 = 5;
const POLICY_START: usize = 47;
#[path = "validation_policy.rs"]
mod policy_validation;
#[path = "validation_animation.rs"]
mod animation_validation;
pub use animation_validation::seed_cinematic_animation;
#[derive(Resource)]
struct Run {
    work: PathBuf,
    root: PathBuf,
    phase: String,
    stage: usize,
    scene_requested: bool,
    hover: Option<Entity>,
    right: Option<(bevy::math::DVec2, u8)>,
    pointer: Option<bevy::math::DVec2>,
    wheel_point: Option<Vec2>,
    drag_step: u8,
    resize_origin: Option<bevy::math::DVec2>,
    since: Instant,
    click: Option<(Entity, bool)>,
    capture: Option<evidence::CaptureTask>,
    shot: Option<Value>,
    tree_shot: Option<Value>,
    menu_shot: Option<Value>,
    tree_step: u8,
    export_shot: Option<Value>,
    export_failure_shot: Option<Value>,
    export_failure_step: u8,
    policy_shot: Option<Value>,
    bound_rule: Option<String>,
    canceled_rule: Option<String>,
    film_id: String,
    base: Option<Transform>,
    viewport_step: u8,
    viewport_before: Option<(f32, f32)>,
    viewport_verified: bool,
    preview_step: u8,
    preview_lock_verified: bool,
    captured_time: Option<f32>,
    saved_camera_step: u8,
    draft_save_blocked: bool,
    scene_before: Option<SceneLayout>,
    layout_verified: bool,
    close_reopen_verified: bool,
    animation_shot: Option<Value>,
}
pub(crate) fn install(app: &mut App, work: PathBuf, phase: String) -> Result<(), String> {
    if !matches!(phase.as_str(), "edit" | "reopen")
        || std::fs::read(work.join(".cinematic-author-fixture"))
            .ok()
            .as_deref()
            != Some(b"cinematic-author-v1")
    {
        return Err("演出作者验收归属或阶段无效".into());
    }
    app.insert_resource(Run {
        root: work.join("project/assets"),
        work,
        phase,
        stage: 0,
        scene_requested: false,
        hover: None,
        right: None,
        pointer: None,
        wheel_point: None,
        drag_step: 0,
        resize_origin: None,
        since: Instant::now(),
        click: None,
        capture: None,
        shot: None,
        tree_shot: None,
        menu_shot: None,
        tree_step: 0,
        export_shot: None,
        export_failure_shot: None,
        export_failure_step: 0,
        policy_shot: None,
        bound_rule: None,
        canceled_rule: None,
        film_id: String::new(),
        base: None,
        viewport_step: 0,
        viewport_before: None,
        viewport_verified: false,
        preview_step: 0,
        preview_lock_verified: false,
        captured_time: None,
        saved_camera_step: 0,
        draft_save_blocked: false,
        scene_before: None,
        layout_verified: false,
        close_reopen_verified: false,
        animation_shot: None,
    })
    .add_systems(
        First,
        // 同一帧的合成光标和焦点先进入 Bevy 拾取，顶栏按下和松手才能命中同一按钮。
        (fixture_focus, hold).chain()
            .after(MessageUpdateSystems)
            .before(PickingSystems::Input),
    )
    .add_systems(Last, drive);
    Ok(())
}
fn hold(world: &mut World) {
    let run = world.resource::<Run>();
    let point = run
        .wheel_point
        .map(|p| p.as_dvec2())
        .or(run.pointer)
        .or_else(|| {
            run.click
                .map(|(e, _)| e)
                .or(run.hover)
                .and_then(|e| world.get::<UiGlobalTransform>(e))
                .map(|p| p.translation.as_dvec2())
        });
    if let Some(pt) = point
        && let Some(w) = world
            .query_filtered::<Entity, With<PrimaryWindow>>()
            .iter(world)
            .next()
    {
        move_cursor(world, w, pt);
    }
}
fn action(world: &mut World, r: &mut Run, w: Entity, a: Action) -> bool {
    let e = visible(world, |b: &Action| *b == a);
    if e.is_some_and(|e| !reveal_rules_control(world, w, e, &mut r.wheel_point)) {
        return false;
    }
    click(world, &mut r.click, w, e)
}

fn panel_button(world: &mut World, wanted: timeline_panel::Action) -> Option<Entity> {
    visible(world, |button: &timeline_panel::Button| button.0 == wanted)
}

fn panel_action(world: &mut World, r: &mut Run, window: Entity, action: timeline_panel::Action) -> bool {
    let button = panel_button(world, action);
    click(world, &mut r.click, window, button)
}

fn lane_button(world: &mut World, lane: Lane) -> Option<Entity> {
    visible(world, |button: &timeline_panel::RowButton| {
        !button.disclosure && button.row == Some(timeline_panel::RowId::Track(lane.index()))
    })
}

fn select_lane(world: &mut World, r: &mut Run, window: Entity, lane: Lane) -> bool {
    let row = lane_button(world, lane);
    click(world, &mut r.click, window, row)
}

fn public_button(world: &mut World, action: EditorAction) -> Option<Entity> {
    visible(world, |button: &SceneEditorActionButton| button.0 == action)
}

fn public_action(world: &mut World, r: &mut Run, w: Entity, action: EditorAction) -> bool {
    let button = public_button(world, action);
    // 松手事件要经过下一帧的公共按钮分派。未收到点击时留在原步骤重试。
    if let Some(released) = r.hover.take()
        && button == Some(released)
        && world.get::<EditorButtonClick>(released).is_some_and(EditorButtonClick::is_clicked)
    {
        return true;
    }
    if click(world, &mut r.click, w, button) {
        r.hover = button;
    }
    false
}

fn right_click_row(world: &mut World, r: &mut Run, window: Entity, row: Entity) -> bool {
    let at = world.get::<UiGlobalTransform>(row).unwrap().translation.as_dvec2();
    r.pointer = Some(at);
    let released = right_click(world, &mut r.right, window, at);
    if released { r.pointer = None; }
    released
}

fn menu_action(world: &mut World, r: &mut Run, window: Entity, action: SceneMenuAction) -> bool {
    let button = visible_action_for_validation(world, action);
    click(world, &mut r.click, window, button)
}

fn confirm_file(world: &mut World, r: &mut Run, window: Entity) -> bool {
    let button = visible(world, |b: &FileManagerButton| b.action == FileAction::Confirm);
    click(world, &mut r.click, window, button)
}
fn type_in<T: Component>(world: &mut World, select: impl Fn(&T) -> bool, value: &str) -> bool {
    let Some(e) = visible(world, select) else {
        return false;
    };
    let Some(mut t) = world.get_mut::<EditableText>(e) else {
        return false;
    };
    if t.value() == value {
        return true;
    }
    if t.pending_edits.is_empty() {
        t.pending_edits
            .extend([TextEdit::SelectAll, TextEdit::Insert(value.into())]);
    }
    false
}
fn set(world: &mut World, field: Field, v: &str) -> bool {
    type_in(world, |f: &Field| *f == field, v)
}
fn stable(world: &World) -> bool {
    world
        .get_resource::<Studio>()
        .is_some_and(|s| s.job.is_none() && s.timeline.is_some()
            && s.key == active(world.resource::<DocumentState>()))
}
fn drive(world: &mut World) {
    world.resource_scope(|world, mut run: Mut<Run>| {
        if run.stage == usize::MAX {
            return;
        }
        let Some(w) = world
            .query_filtered::<Entity, With<PrimaryWindow>>()
            .iter(world)
            .next()
        else {
            return;
        };
        let result = if run.since.elapsed() > Duration::from_secs(35) {
            let state = world.get_resource::<Studio>();
            let doc = world
                .get_resource::<DocumentState>()
                .and_then(|d| d.current())
                .map(|d| (&d.path, &d.status));
            Err(format!(
                "步骤 {} 等待超时（树验证步骤 {}、保存后播放步骤 {}、画面试播步骤 {}）；演出 {:?}，镜头数量 {:?}，动画指令 {:?}，文档 {:?}，状态 {:?}，文件操作 {:?}，回执 {:?}，按压 {:?}",
                run.stage,
                run.tree_step,
                run.saved_camera_step,
                run.preview_step,
                state.map(|s| (&s.notice, s.draft.lane, s.draft.kind, s.cursor, s.job.is_some(), s.previewing)),
                state.and_then(|s| s.timeline.as_ref()).map(|timeline| timeline.film.camera.len()),
                state.and_then(|s| s.timeline.as_ref()).map(|timeline| &timeline.film.scene_animations),
                doc,
                world
                    .get_resource::<crate::resources::SceneEditorState>()
                    .map(|s| &s.status),
                world.get_resource::<crate::ui::file_manager::FileManagerState>().map(|s|&s.notice),
                world.get_resource::<feathrise_editor_project_browser_model::file_operations::FileOperationService>()
                    .and_then(|service|service.snapshot()).and_then(|s|s.completed.last().map(|r|format!("{:?} {:?}",r.kind,r.error))),
                run.click.map(|(e,b)|(e,b,world.get::<feathrise_editor_ui::UiInteraction>(e)))
            ))
        } else {
            step(world, &mut run, w)
        };
        match result {
            Ok(true) => {
                run.stage += 1;
                run.since = Instant::now();
            }
            Ok(false) => {}
            Err(e) => finish(world, &mut run, Some(e)),
        }
    });
}
fn step(world: &mut World, r: &mut Run, w: Entity) -> Result<bool, String> {
    if !world
        .get_resource::<crate::resources::SceneEditorState>()
        .is_some_and(|e| e.open && !e.scene_transition_in_progress)
    {
        return Ok(false);
    }
    let path = r.root.join("scenes").join(SCENE_ID).join(NAME);
    if !r.scene_requested {
        world
            .resource_mut::<crate::resources::SceneEditorState>()
            .queue_scene_transition(
                feathrise_scene_content::SceneId::parse(SCENE_ID)?,
                "打开本轮剧情演出夹具场景",
            );
        r.scene_requested = true;
        return Ok(false);
    }
    let expected_scene = if r.phase == "reopen" && r.stage == 0 && (1..=13).contains(&r.tree_step) {
        OTHER_SCENE
    } else {
        SCENE_ID
    };
    if !world
        .resource::<crate::authoring::EditorAuthoringSession>()
        .draft
        .as_ref()
        .is_some_and(|d| d.scene_id.as_str() == expected_scene)
    {
        return Ok(false);
    }
    if r.phase == "reopen" {
        return Ok(match r.stage {
            0 => reopen_from_tree(world, r, w, &path)?,
            1 => {
                if !stable(world) {
                    return Ok(false);
                }
                let s = world.resource::<Studio>();
                let f = &s.timeline.as_ref().unwrap().film;
                if f.camera.len() != 2
                    || f.actors.len() != 1
                    || f.objects.len() != 1
                    || f.dialogue.len() != 2 || !animation_validation::has_cues(world, 3)
                {
                    return Err("新进程五轨回读结果不完整".into());
                }
                policy_validation::check_policy(&f)?;
                if !f.dialogue[0].wait {
                    return Err("新进程字幕等待选项没有保留".into());
                }
                true
            }
            2 => fit_reopen_lanes(world, r, w) && select_lane(world, r, w, Lane::Dialogue),
            3 => panel_action(world, r, w, timeline_panel::Action::NextKey),
            4 => {
                let Some(field) = visible(world, |f: &Field| *f == Field::Name) else {
                    return Ok(false);
                };
                let shaped = world
                    .get::<bevy::text::TextLayoutInfo>(field)
                    .is_some_and(|layout| layout.glyphs.len() >= 5);
                if !shaped || !storyboard_images_ready(world) {
                    return Ok(false);
                }
                if !world
                    .query_filtered::<&Text, With<Subtitle>>()
                    .iter(world)
                    .any(|t| t.as_str().contains("守卫接过剑"))
                {
                    return Ok(false);
                }
                let bounds = Rect::from_center_size(
                    world.get::<UiGlobalTransform>(field).unwrap().translation,
                    world.get::<ComputedNode>(field).unwrap().size(),
                );
                let interior = URect::from_corners(
                    (bounds.min + Vec2::splat(4.)).ceil().as_uvec2(),
                    (bounds.max - Vec2::splat(4.)).floor().as_uvec2(),
                );
                let Some(shot) = evidence::capture_field(
                    world,
                    &mut r.capture,
                    &r.work.join("cinematic-reopen.png"),
                    Some(interior),
                )?
                else {
                    return Ok(false);
                };
                r.shot = Some(shot);
                true
            }
            5 => drag_camera(world, r, w),
            6 => preview_retimed_camera(world, r, w),
            7 => public_action(world, r, w, EditorAction::Undo),
            8 => camera_time(world).is_some_and(|t| (t - 4.).abs() < 0.02),
            9 => public_action(world, r, w, EditorAction::Redo),
            10 => camera_time(world).is_some_and(|t| (t - 3.5).abs() < 0.02),
            11 => public_action(world, r, w, EditorAction::Undo),
            12 => camera_time(world).is_some_and(|t| (t - 4.).abs() < 0.02)
                && action(world, r, w, Action::Export),
            13 => {
                let Some(scene) = movie_control(world, "CinematicExportScene") else {
                    return Ok(false);
                };
                let default_output = world.resource::<Studio>().timeline.as_ref()
                    .map(|timeline| format!("{}.mp4", timeline.film.name));
                let path = movie_control(world, "CinematicExportFile")
                    .and_then(|field| world.get::<EditableText>(field))
                    .map(|entry| PathBuf::from(entry.value().to_string()));
                if world
                    .get::<EditableText>(scene)
                    .is_none_or(|field| field.value() != "M1-SAMPLE")
                    || path.as_deref().and_then(std::path::Path::file_name)
                        != default_output.as_deref().map(std::ffi::OsStr::new)
                    || movie_control(world, "CinematicExportBrowseOutput").is_none()
                    || movie_control(world, "CinematicExportEncoder").is_some()
                    || !current_film_stays_open(world)
                {
                    return Err(
                        "导出面板的场景、默认文件名、浏览入口、高级字段或中央演出不符".into(),
                    );
                }
                true
            }
            14 => {
                let Some(shot) = evidence::capture_field(
                    world,
                    &mut r.capture,
                    &r.work.join("cinematic-export.png"),
                    None,
                )?
                else {
                    return Ok(false);
                };
                r.export_shot = Some(shot);
                true
            }
            15 => type_in(
                world,
                |name: &Name| name.as_str() == "CinematicExportSize",
                "641x360",
            ),
            16 => movie_action(world, r, w, "CinematicExportStart"),
            17 => movie_status(world, "宽、高必须是正偶数"),
            18 => movie_action(world, r, w, "CinematicExportOptions"),
            19 => {
                let path = r.work.join("missing-ffmpeg.exe");
                type_in(
                    world,
                    |name: &Name| name.as_str() == "CinematicExportSize",
                    "640x360",
                ) && type_in(
                    world,
                    |name: &Name| name.as_str() == "CinematicExportEncoder",
                    &path.to_string_lossy(),
                )
            }
            20 => movie_action(world, r, w, "CinematicExportStart"),
            21 => movie_failure(world, r, w)?,
            22 => {
                use crate::standalone::validation_fixture::key_state;
                key_state(world, w, KeyCode::Escape, Key::Escape, ButtonState::Pressed);
                key_state(
                    world,
                    w,
                    KeyCode::Escape,
                    Key::Escape,
                    ButtonState::Released,
                );
                true
            }
            23 => {
                if movie_control(world, "CinematicExportDialog").is_some() {
                    return Ok(false);
                }
                if !current_film_stays_open(world) {
                    return Err("关闭视频对话框后未返回原演出".into());
                }
                true
            }
            24 => type_in(world, |field: &Field| *field == Field::At, "2.375"),
            25 => {
                if r.scene_before.is_none() { r.scene_before = scene_layout(world); }
                r.scene_before.is_some() && world.resource::<Studio>().has_form_edits()
                    && action(world, r, w, Action::Close)
            }
            26 => {
                if visible(world, |_: &Panel| true).is_some() { return Ok(false); }
                if scene_layout(world) != r.scene_before || in_scene(world.resource::<DocumentState>())
                    || visible(world, |_: &Subtitle| true).is_some()
                {
                    return Err("关闭演出时间轴改变了原场景画布或标签，或遗留字幕".into());
                }
                true
            }
            27 | 28 => {
                let row = tree_row(world, &path);
                click(world, &mut r.click, w, row)
            }
            29 => {
                if stable(world) && current_film_stays_open(world) && verify_layout(world, r)? {
                    let time = visible(world, |field: &Field| *field == Field::At)
                        .and_then(|entity| world.get::<EditableText>(entity));
                    if time.is_none_or(|input| input.value() != "2.375")
                        || !world.resource::<Studio>().has_form_edits()
                    {
                        return Err("重开演出后未恢复右侧属性的待应用输入".into());
                    }
                    r.close_reopen_verified = true;
                    return Ok(true);
                }
                false
            }
            30 => {
                r.drag_step = 0;
                action(world, r, w, Action::Discard)
            }
            31 => drag_playhead(world, r, w, 2.0),
            32 => {
                if animation_validation::at_x(world, 13.0) {
                    finish(world, r, None);
                }
                false
            }
            _ => false,
        });
    }
    if (5..=36).contains(&r.stage) && !stable(world) {
        return Ok(false);
    }
    if (39..POLICY_START).contains(&r.stage) && !current_film_stays_open(world) {
        return Err("创建、取消或保存触发规则时，中央离开了原场景".into());
    }
    if r.stage >= policy_validation::END {
        return animation_validation::step(world, r, w);
    }
    if r.stage >= POLICY_START {
        return policy_validation::step(world, r, w);
    }
    let ready = match r.stage {
        0 => {
            if !world.resource::<SceneEditorSidebarState>().scene_tree_visible() {
                let tab = visible(world, |tab: &SceneEditorSidebarTabButton|
                    tab.0 == EditorSidebarTab::Navigator(EditorNavigatorTab::SceneTree));
                click(world, &mut r.click, w, tab);
                return Ok(false);
            }
            let Some(row) = visible(world, |row: &SceneObjectRow| row.0.as_ref().is_some_and(|target|
                target.scene_id.as_str() == SCENE_ID
                    && matches!(target.key, SceneObjectKey::PlacementTreeRoot | SceneObjectKey::MainSceneGlb)))
            else { return Ok(false); };
            if r.scene_before.is_none() { r.scene_before = scene_layout(world); }
            if r.scene_before.is_none() { return Ok(false); }
            right_click_row(world, r, w, row)
        }
        1 => {
            let Some(e) = visible_action_for_validation(world, SceneMenuAction::NewGlbContent) else {
                return Ok(false);
            };
            let at = world
                .get::<UiGlobalTransform>(e)
                .unwrap()
                .translation
                .as_dvec2();
            move_cursor(world, w, at);
            r.hover = Some(e);
            let shown = visible_action_for_validation(world, SceneMenuAction::NewCinematic).is_some();
            if shown {
                r.hover = None;
            }
            shown
        }
        2 => menu_action(world, r, w, SceneMenuAction::NewCinematic),
        3 => type_in(world, |_: &FileNameInput| true, NAME),
        4 => confirm_file(world, r, w),
        5 => {
            if !path.is_file() || r.root.join(NAME).exists() {
                return Err("场景树新建的演出没有写入当前场景目录".into());
            }
            if tree_row(world, &path).is_none() || !verify_layout(world, r)? { return Ok(false); }
            r.layout_verified = true;
            let Some(shot) = evidence::capture(world, &mut r.capture, &r.work.join("cinematic-tree.png"))? else {
                return Ok(false);
            };
            r.tree_shot = Some(shot);
            true
        }
        6 => {
            // 等待文档完成重建。单次输入释放可能和工具栏重新布局落在同一帧。
            if stable(world) && world.resource::<Studio>().timeline.as_ref().unwrap().film.camera.is_empty() {
                action(world, r, w, Action::Capture);
            }
            stable(world) && world.resource::<Studio>().timeline.as_ref().unwrap().film.camera.len() == 1
        }
        7 => drag_playhead(world, r, w, 4.),
        8 => {
            if !stable(world) { return Ok(false); }
            let state = world.resource::<Studio>();
            if state.previewing {
                return Err("拖动时间尺接管了自由构图相机".into());
            }
            if state.timeline.as_ref().unwrap().film.camera.len() == 2 {
                return Ok(true);
            }
            if !r.viewport_verified && !probe_shared_viewport(world, r, w) {
                return Ok(false);
            }
            // 新增不填位置与旋转，直接记录改过构图的透视视口。关闭平滑后验证硬切的两端姿态。
            if world.resource::<Studio>().draft.form.smooth {
                action(world, r, w, Action::Smooth);
                return Ok(false);
            }
            let camera = world.resource::<crate::resources::SceneEditorViewportState>().camera;
            r.base = world.get::<Transform>(camera).copied();
            r.captured_time = Some(world.resource::<Studio>().cursor);
            action(world, r, w, Action::New);
            false
        }
        9 => {
            let s = world.resource::<Studio>();
            let [first, second] = s.timeline.as_ref().unwrap().film.camera.as_slice() else {
                return Ok(false);
            };
            let base = r.base.as_ref().ok_or("记录前没有可用的自由视口机位")?;
            if Some(second.time) != r.captured_time || second.smooth
                || Vec3::from_array(second.pose.translation).distance(base.translation) > 0.01
                || Quat::from_array(second.pose.rotation).angle_between(base.rotation) > 0.01
                || first.pose.translation == second.pose.translation
            {
                return Err("第二镜头的时刻或机位与实际自由视口不符".into());
            }
            play_saved_cameras(world, r, w)?
        }
        10 => select_lane(world, r, w, Lane::Actor),
        11 => {
            set(world, Field::Target, "guard_point#0")
                && set(world, Field::Position, "4, 0, 3")
                && set(world, Field::Rotation, "0, 90, 0")
        }
        12 => action(world, r, w, Action::New),
        13 => action(world, r, w, Action::Clip),
        14 => {
            set(world, Field::Target, "guard_point#0")
                && set(world, Field::Name, "Walk")
                && set(world, Field::Length, "2")
        }
        15 => action(world, r, w, Action::New),
        16 => select_lane(world, r, w, Lane::Object),
        17 => set(world, Field::Target, "sword_rack") && set(world, Field::Position, "2, 1, 3"),
        18 => action(world, r, w, Action::New),
        19 => select_lane(world, r, w, Lane::Dialogue),
        20 => {
            set(world, Field::Target, "line_guard")
                && set(world, Field::Name, "守卫接剑")
                && set(world, Field::Length, "3")
                && set(world, Field::At, "0")
        }
        21 => action(world, r, w, Action::New),
        22 => action(world, r, w, Action::Yarn),
        23 => {
            set(world, Field::Target, "yarn_guard")
                && set(world, Field::Name, "GuardDelivery")
                && set(world, Field::At, "3")
        }
        24 => action(world, r, w, Action::New),
        25 => panel_action(world, r, w, timeline_panel::Action::PreviousKey),
        26 => set(world, Field::Name, "守卫接过剑") && set(world, Field::At, "0.125"),
        27 => drag_playhead(world, r, w, 2.),
        28 => {
            let s = world.resource::<Studio>();
            if s.draft.form.name != "守卫接过剑" || s.draft.form.at != "0.125" || s.previewing {
                return Err("拖动时间尺抹掉了未应用的字幕属性或接管了相机".into());
            }
            let Some(save) = public_button(world, EditorAction::Save) else { return Ok(false); };
            world.get::<bevy::ui::InteractionDisabled>(save).is_some()
        }
        29 => {
            let docs = world.resource::<DocumentState>();
            let doc = docs.current().ok_or("当前演出不见了")?;
            if !doc.has_cinematic_form(&docs.cinematic_forms) || !doc.dirty() {
                return Ok(false);
            }
            r.draft_save_blocked = true;
            action(world, r, w, Action::Replace)
        }
        30 => public_action(world, r, w, EditorAction::Save),
        31 => {
            let d = world.resource::<DocumentState>();
            d.current()
                .is_some_and(|d| !d.dirty() && d.status.contains("已保存"))
        }
        32 => action(world, r, w, Action::PreviewFrame),
        33 => {
            if film_camera(world).is_none() {
                return Ok(false);
            }
            let s = world.resource::<Studio>();
            let t = &s.timeline.as_ref().unwrap().film;
            let Some(sample) = t.sample(s.cursor).camera else {
                return Err("未能重建中段机位".into());
            };
            let cam = world
                .resource::<crate::resources::SceneEditorViewportState>()
                .camera;
            let current = world.get::<Transform>(cam).ok_or("场景机位消失")?;
            if current
                .translation
                .distance(Vec3::from_array(sample.pose.translation))
                > 0.01
            {
                return Ok(false);
            }
            if !matches!(world.get::<Projection>(cam), Some(Projection::Perspective(p))
                if (p.fov - sample.fov_y_degrees.to_radians()).abs() < 0.001)
            {
                return Ok(false);
            }
            if !world
                .query_filtered::<&Text, With<Subtitle>>()
                .iter(world)
                .any(|t| t.as_str().contains("守卫接过剑"))
            {
                return Ok(false);
            }
            if !probe_preview_lock(world, r, w)? {
                return Ok(false);
            }
            let Some(shot) =
                evidence::capture(world, &mut r.capture, &r.work.join("cinematic-edit.png"))?
            else {
                return Ok(false);
            };
            r.shot = Some(shot);
            true
        }
        34 => panel_action(world, r, w, timeline_panel::Action::Play),
        35 => {
            let s = world.resource::<Studio>();
            if !s.playing {
                return Ok(false);
            }
            if s.cursor < 1.98 {
                return Err("从试播当前帧播放时没有沿用播放头位置".into());
            }
            action(world, r, w, Action::Stop)
        }
        36 => {
            if film_camera(world).is_none() {
                return Ok(false);
            }
            let cam = world
                .resource::<crate::resources::SceneEditorViewportState>()
                .camera;
            !world.resource::<Studio>().previewing && world
                .get::<Transform>(cam)
                .zip(r.base.as_ref())
                .is_some_and(|(a, b)| a.translation.distance(b.translation) < 0.01
                    && a.rotation.angle_between(b.rotation) < 0.01)
        }
        37 => {
            r.film_id = world
                .resource::<Studio>()
                .timeline
                .as_ref()
                .unwrap()
                .film
                .id
                .clone();
            binding_fields(world, r, w)
        }
        38 => type_in(
            world,
            |b: &super::binding::BindingField| *b == super::binding::BindingField::Target,
            "east_gate",
        ),
        39 => {
            let b = visible(world, |_: &super::binding::Bind| true);
            click(world, &mut r.click, w, b)
        }
        40 => {
            let Some(rule) = binding_action(world, r, w, "RulesCancel", "取消") else {
                return Ok(false);
            };
            r.canceled_rule = Some(rule);
            true
        }
        41 => {
            let docs = world.resource::<DocumentState>();
            let Some(doc) = docs.rules_sidebar_document().filter(|d| !d.dirty()) else {
                return Ok(false);
            };
            let restored: Value = serde_json::from_str(&doc.source).map_err(|e| e.to_string())?;
            if !restored["rules"].as_array().is_some_and(
                |rules| matches!(rules.as_slice(), [old] if old["id"] == "existing_watch"),
            ) {
                return Err("取消绑定后没有恢复原来的规则".into());
            }
            true
        }
        42 => binding_fields(world, r, w),
        43 => type_in(
            world,
            |b: &super::binding::BindingField| *b == super::binding::BindingField::Target,
            "east_gate",
        ),
        44 => {
            let bind = visible(world, |_: &super::binding::Bind| true);
            click(world, &mut r.click, w, bind)
        }
        45 => {
            let Some(rule) = binding_action(world, r, w, "RulesSave", "保存规则") else {
                return Ok(false);
            };
            if r.canceled_rule.as_ref() == Some(&rule) {
                return Err("重新绑定后仍选中了已取消的规则".into());
            }
            r.bound_rule = Some(rule);
            true
        }
        46 => {
            let listed = r.bound_rule.as_ref().is_some_and(|id| {
                world
                    .query::<(&Name, &Text, &ComputedNode, &InheritedVisibility)>()
                    .iter(world)
                    .any(|(name, text, node, vis)| {
                        name.as_str().starts_with("RulesCell")
                            && name.as_str().ends_with("Id")
                            && text.split_whitespace().last() == Some(id.as_str())
                            && vis.get()
                            && node.size().min_element() > 1.
                    })
            });
            if world
                .resource::<DocumentState>()
                .rules_sidebar_document()
                .is_some_and(|d| !d.dirty() && d.status.contains("已保存"))
                && r.bound_rule.is_some()
                && listed
            {
                return Ok(true);
            }
            false
        }
        _ => false,
    };
    Ok(ready)
}

fn play_saved_cameras(world: &mut World, r: &mut Run, w: Entity) -> Result<bool, String> {
    match r.saved_camera_step {
        0 => {
            if !public_action(world, r, w, EditorAction::Save) { return Ok(false); }
        }
        1 => {
            let saved = world.resource::<DocumentState>().current()
                .is_some_and(|doc| !doc.dirty() && doc.status.contains("已保存"));
            // 记录第二个镜头时播放头停在该键。保存后直接播放，期间不拖播放头也不试播当前帧。
            if !saved || !panel_action(world, r, w, timeline_panel::Action::Play) { return Ok(false); }
        }
        2 | 3 => {
            let Some(frame) = world.resource::<CinematicPreview>().active.as_ref() else { return Ok(false); };
            let film = &world.resource::<Studio>().timeline.as_ref().unwrap().film;
            let [first, second] = film.camera.as_slice() else { return Err("试播的两个镜头已改变".into()); };
            let before_cut = frame.time < second.time;
            if r.saved_camera_step == 2 && !before_cut {
                return Err("保存后直接播放跳过了第一镜头".into());
            }
            let shot = if r.saved_camera_step == 2 {
                if !frame.playing || frame.time <= first.time { return Ok(false); }
                first
            } else {
                if before_cut { return Ok(false); }
                second
            };
            let camera = world.resource::<crate::resources::SceneEditorViewportState>().camera;
            if world.get::<Transform>(camera).is_none_or(|pose| {
                pose.translation.distance(Vec3::from_array(shot.pose.translation)) > 0.01
                    || pose.rotation.angle_between(Quat::from_array(shot.pose.rotation)) > 0.01
            }) { return Ok(false); }
        }
        4 => {
            if !action(world, r, w, Action::Stop) { return Ok(false); }
        }
        SAVED_CAMERA_PLAYBACK_DONE => {
            return Ok(!world.resource::<Studio>().previewing && drag_playhead(world, r, w, 0.05));
        }
        _ => return Ok(false),
    }
    r.saved_camera_step += 1;
    r.since = Instant::now();
    Ok(false)
}

fn binding_fields(world: &mut World, r: &mut Run, w: Entity) -> bool {
    if visible(world, |_: &super::binding::Bind| true).is_some() {
        return true;
    }
    let toggle = visible(world, |_: &super::binding::ToggleBinding| true);
    click(world, &mut r.click, w, toggle)
}

/// 只点击正展示新绑定的表单内按钮，滚动经过剪裁边界的控件使用真实窗口滚轮。
fn binding_action(
    world: &mut World,
    r: &mut Run,
    window: Entity,
    name: &str,
    label: &str,
) -> Option<String> {
    world
        .resource::<DocumentState>()
        .rules_sidebar_document()
        .filter(|d| d.dirty())?;
    let rule = selected_binding(world, &r.film_id)?;
    let button = visible(world, |n: &Name| n.as_str() == name)?;
    let has_label = world.get::<Children>(button)?.iter().any(|child| {
        world
            .get::<Text>(child)
            .is_some_and(|text| text.as_str() == label)
    });
    (has_label
        && reveal_rules_control(world, window, button, &mut r.wheel_point)
        && click(world, &mut r.click, window, Some(button)))
    .then_some(rule)
}

/// 从原生输入框核对所选规则、事件目标与演出资产，避免只靠文件变脏来判定绑定成功。
fn selected_binding(world: &mut World, film_id: &str) -> Option<String> {
    let mut field = |name| {
        let entity = visible(world, |n: &Name| n.as_str() == name)?;
        Some(world.get::<EditableText>(entity)?.value().to_string())
    };
    let id = field("RulesFieldId")?;
    (id.starts_with("play_")
        && field("RulesFieldTrigger")? == "location.entered"
        && field("RulesFieldEventTarget")? == "east_gate"
        && field("RulesFieldActionName")? == "cinematic.play"
        && field("RulesFieldActionValue")? == film_id)
        .then_some(id)
}

fn tree_row(world: &mut World, path: &std::path::Path) -> Option<Entity> {
    let path = crate::ui::external_files::platform_path(path);
    let mut rows = world.query::<(Entity, &SceneEditorGltfBrowserRow, &ComputedNode, &InheritedVisibility)>();
    let browser = world.resource::<EditorGltfBrowserState>();
    let editor = world.resource::<crate::resources::SceneEditorState>();
    let session = world.resource::<crate::authoring::EditorAuthoringSession>();
    let host = world.get_resource::<crate::workbench::WorkbenchModel>();
    rows.iter(world).find_map(|(entity, row, node, visible)| {
        (!node.is_empty() && visible.get()
            && browser.cinematic_row_file(row, editor, session, host).is_some_and(|file| file.path == path)).then_some(entity)
    })
}

fn tree_lists(world: &World, path: &std::path::Path) -> bool {
    let path = crate::ui::external_files::platform_path(path);
    let browser = world.resource::<EditorGltfBrowserState>();
    browser.entries.iter().any(|entry| matches!(&entry.kind, EditorGltfBrowserEntryKind::Cinematic(index)
        if browser.cinematic_file(*index).is_some_and(|file| file.path == path)))
}

fn reopen_from_tree(world: &mut World, r: &mut Run, w: Entity, path: &std::path::Path) -> Result<bool, String> {
    if !world.resource::<SceneEditorSidebarState>().scene_tree_visible() {
        let tab = visible(world, |tab: &SceneEditorSidebarTabButton|
            tab.0 == EditorSidebarTab::Navigator(EditorNavigatorTab::SceneTree));
        click(world, &mut r.click, w, tab);
        return Ok(false);
    }
    let other = r.root.join("scenes").join(OTHER_SCENE).join(OTHER_FILM);
    let renamed = other.with_file_name("更名验收.cinematic.json");
    let menu_film = other.with_file_name(MENU_FILM);
    let menu_renamed = other.with_file_name(format!("{MENU_RENAME}.cinematic.json"));
    let renamed_asset = format!("scenes/{OTHER_SCENE}/{MENU_RENAME}.cinematic.json");
    match r.tree_step {
        0 if tree_row(world, path).is_some() => {
            if tree_lists(world, &other) { return Err("场景树列出了其他场景的演出".into()); }
            world.resource_mut::<crate::resources::SceneEditorState>().queue_scene_transition(
                feathrise_scene_content::SceneId::parse(OTHER_SCENE)?, "验证剧情演出按场景归属");
        }
        1 if tree_row(world, &other).is_some() => {
            if tree_lists(world, path) { return Err("切场景后保留了上一场景的演出".into()); }
            // 只改本轮协调器预置的探针文件，核对外部文件变化也能进入原目录监听。
            std::fs::rename(&other, &renamed).map_err(|error| format!("更名验收演出：{error}"))?;
        }
        2 if tree_row(world, &renamed).is_some() && !tree_lists(world, &other) => {
            std::fs::remove_file(&renamed).map_err(|error| format!("删除验收演出：{error}"))?;
        }
        3 if !tree_lists(world, &renamed) => {
            let row = tree_row(world, &menu_film);
            if !click(world, &mut r.click, w, row) { return Ok(false); }
        }
        4 => {
            let Some(details) = crate::ui::asset_preview::sidebar::validation_details_text(world) else { return Ok(false); };
            if !details.contains(MENU_FILM_ID) || !details.contains("5.00") || !details.contains("演出菜单验收") {
                return Ok(false);
            }
            if world.resource::<VegetationPresetEditorState>().active_tab != PresetWorkspaceTab::Scene {
                return Err("单击演出属性意外切换了中央场景标签".into());
            }
            if visible(world, |_: &crate::ui::asset_preview::components::AssetPreviewSidebarFrame| true).is_some() {
                return Err("剧情演出属性仍显示资源预览和代码工具条".into());
            }
            let Some(row) = tree_row(world, &menu_film) else { return Ok(false); };
            if !right_click_row(world, r, w, row) { return Ok(false); }
        }
        5 => {
            if r.menu_shot.is_none() {
                if [SceneMenuAction::OpenCinematic, SceneMenuAction::Rename, SceneMenuAction::Delete]
                    .into_iter().any(|action| visible_action_for_validation(world, action).is_none()) {
                    return Ok(false);
                }
                let Some(shot) = evidence::capture(world, &mut r.capture, &r.work.join("cinematic-properties-menu.png"))? else {
                    return Ok(false);
                };
                r.menu_shot = Some(shot);
            }
            if !menu_action(world, r, w, SceneMenuAction::Rename) { return Ok(false); }
        }
        6 if type_in(world, |_: &FileNameInput| true, MENU_RENAME) => {}
        7 => {
            if !confirm_file(world, r, w) { return Ok(false); }
        }
        8 if !menu_film.exists() && !tree_lists(world, &menu_film) => {
            let Some(row) = tree_row(world, &menu_renamed) else { return Ok(false); };
            let editor = world.resource::<crate::resources::SceneEditorState>();
            if editor.selected_asset.as_deref() != Some(renamed_asset.as_str()) { return Ok(false); }
            let bytes = std::fs::read(&menu_renamed).map_err(|error| error.to_string())?;
            if feathrise_cinematic::Cinematic::from_slice(&bytes)?.id != MENU_FILM_ID {
                return Err("菜单改名改变了演出 ID".into());
            }
            if !right_click_row(world, r, w, row) { return Ok(false); }
        }
        9 => {
            if !menu_action(world, r, w, SceneMenuAction::OpenCinematic) { return Ok(false); }
        }
        10 if stable(world) => {
            if world.resource::<Studio>().timeline.as_ref().unwrap().film.id != MENU_FILM_ID {
                return Err("右键打开了其他演出的时间轴".into());
            }
            if visible(world, |_: &super::super::components::DocumentPanel| true).is_some() {
                return Err("剧情演出时间轴仍打开了通用文档编辑面板".into());
            }
            let Some(row) = tree_row(world, &menu_renamed) else { return Ok(false); };
            if !right_click_row(world, r, w, row) { return Ok(false); }
        }
        11 => {
            if !menu_action(world, r, w, SceneMenuAction::Delete) { return Ok(false); }
        }
        12 => {
            if !menu_renamed.is_file() { return Err("删除确认前演出已消失".into()); }
            if !confirm_file(world, r, w) { return Ok(false); }
        }
        13 if !menu_renamed.exists() && !tree_lists(world, &menu_renamed) => {
            let editor = world.resource::<crate::resources::SceneEditorState>();
            if editor.selected_asset.is_some() || world.resource::<DocumentState>().cinematic.is_some() {
                return Ok(false); // 文件回执归还同一属性与时间轴会话后才切场景。
            }
            world.resource_mut::<crate::resources::SceneEditorState>().queue_scene_transition(
                feathrise_scene_content::SceneId::parse(SCENE_ID)?, "从原场景树重开已保存演出");
        }
        14 | 15 => {
            let row = tree_row(world, path);
            if !click(world, &mut r.click, w, row) { return Ok(false); }
        }
        _ => return Ok(false),
    }
    r.tree_step += 1;
    r.since = Instant::now();
    Ok(r.tree_step == TREE_DONE)
}

fn finish(world: &mut World, r: &mut Run, error: Option<String>) {
    let data = json!({"phase":r.phase,"passed":error.is_none(),"stage":r.stage,"error":error,"screenshot":r.shot,"saved_rule_from_form":r.bound_rule,"canceled_rule_from_form":r.canceled_rule,
        "storyboard_thumbnails_verified":r.phase == "reopen" && r.shot.is_some() && error.is_none(),
        "camera_retime_verified":r.phase == "reopen" && r.stage >= 13 && error.is_none(),
        "export_screenshot":r.export_shot,"export_input_checked":r.phase == "reopen" && r.stage >= 24 && error.is_none(),
        "export_failure_screenshot":r.export_failure_shot,"export_failure_verified":r.export_failure_step == 6 && error.is_none(),
        "policy_screenshot":r.policy_shot,"policy_input_checked":r.phase == "edit" && r.policy_shot.is_some() && error.is_none(),
        "shared_viewport_verified":r.viewport_verified,"preview_camera_navigation_locked":r.preview_lock_verified,
        "captured_time":r.captured_time,"draft_save_blocked":r.draft_save_blocked,
        "saved_camera_playback_verified":r.phase == "edit" && r.saved_camera_step == SAVED_CAMERA_PLAYBACK_DONE && error.is_none(),
        "scene_tree_screenshot":r.tree_shot,"scene_tree_reopen_verified":r.phase == "reopen" && r.tree_step == TREE_DONE && error.is_none(),
        "properties_menu_screenshot":r.menu_shot,"properties_menu_verified":r.tree_step == TREE_DONE && error.is_none(),
        "same_scene_layout_verified":r.layout_verified || r.close_reopen_verified,
        "close_reopen_verified":r.close_reopen_verified,
        "scene_animation_screenshot":r.animation_shot,
        "scene_animation_verified":error.is_none() && (r.animation_shot.is_some() || r.phase == "reopen" && r.stage == 32),
        "input":"场景树新建菜单与双击、文件提示框、五轨可视按钮、原生 EditableText 编辑队列和 Bevy 鼠标事件","os_input_verified":false});
    let ok = evidence::report(&r.work.join(format!("cinematic-{}.json", r.phase)), &data).is_ok();
    r.stage = usize::MAX;
    world.write_message(if ok && error.is_none() {
        AppExit::Success
    } else {
        AppExit::error()
    });
}

/// 演出画面必须绑定公共场景相机，不能仅验证资源中存在机位数据。
fn film_camera(world: &mut World) -> Option<Entity> {
    let camera = world.get_resource::<crate::resources::SceneEditorViewportState>()?.camera;
    if !world.get::<Camera>(camera).is_some_and(|c| c.is_active)
        || !world.get::<crate::viewport::components::ViewportCamera>(camera)
            .is_some_and(|c| c.0 == ViewportHost::Scene) {
        return None;
    }
    let (canvas, owner) = world.query_filtered::<(Entity, &ViewportCanvas), With<DocumentCanvas>>()
        .single(world).ok()?;
    if owner.0 != ViewportHost::Scene { return None; }
    world.query_filtered::<(&ChildOf, &ComputedNode, &ViewportNode, &InheritedVisibility), With<SceneEditorViewport>>()
        .iter(world).find_map(|(parent, node, target, visible)|
            (parent.parent() == canvas && !node.is_empty() && visible.get()
                && target.camera == Some(camera)).then_some(canvas))
}

#[derive(Clone, Copy, PartialEq)]
struct SceneLayout {
    canvas: Entity,
    tabs: usize,
}

fn scene_layout(world: &mut World) -> Option<SceneLayout> {
    if world.resource::<VegetationPresetEditorState>().active_tab != PresetWorkspaceTab::Scene {
        return None;
    }
    Some(SceneLayout {
        canvas: film_camera(world)?,
        tabs: world.resource::<DocumentState>().tab_count(),
    })
}

/// 核对实际 UI 层级与排版，复用场景画布并保留原中央标签数量。
fn verify_layout(world: &mut World, run: &Run) -> Result<bool, String> {
    let (Some(scene), Some(dock), Some(properties), Some(button), Some(field)) = (
        scene_layout(world),
        visible(world, |_: &Panel| true),
        visible(world, |_: &PropertiesHost| true),
        panel_button(world, timeline_panel::Action::Play),
        visible(world, |f: &Field| *f == Field::At),
    ) else { return Ok(false); };
    let bounds = |entity| Rect::from_center_size(
        world.get::<UiGlobalTransform>(entity).unwrap().translation,
        world.get::<ComputedNode>(entity).unwrap().size(),
    );
    let canvas = bounds(scene.canvas);
    let inside = |mut entity, parent| {
        while let Some(ancestor) = world.get::<ChildOf>(entity) {
            entity = ancestor.parent();
            if entity == parent { return true; }
        }
        false
    };
    if Some(scene) != run.scene_before || bounds(dock).min.y + 1.0 < canvas.max.y
        || bounds(properties).min.x + 1.0 < canvas.max.x
        || !inside(button, dock) || !inside(field, properties)
        || !in_scene(world.resource::<DocumentState>())
    {
        return Err("演出未保留原场景画布及中央标签，或按钮、属性未停靠到指定区域".into());
    }
    Ok(true)
}

fn point_film(world: &mut World, r: &mut Run, w: Entity) -> bool {
    let Some(film) = film_camera(world) else { return false; };
    let Some(point) = world.get::<UiGlobalTransform>(film).map(|t| t.translation.as_dvec2()) else { return false; };
    r.pointer = Some(point);
    move_cursor(world, w, point);
    world.get::<RelativeCursorPosition>(film).is_some_and(RelativeCursorPosition::cursor_over)
        && world.get::<UiInteraction>(film).is_some_and(|i| *i != UiInteraction::None)
}

fn film_view(world: &World) -> (f32, f32) {
    let state = world.resource::<crate::resources::SceneEditorViewportState>();
    (state.extent, state.yaw)
}

/// 在真实画布上发送滚轮和拖动，确认镜头文档使用公共导航状态。
fn probe_shared_viewport(world: &mut World, r: &mut Run, w: Entity) -> bool {
    match r.viewport_step {
        0 => { if point_film(world, r, w) { r.viewport_step = 1; } }
        1 => {
            r.viewport_before = Some(film_view(world));
            crate::standalone::validation_fixture::window_event(world, MouseWheel {
                window: w, unit: MouseScrollUnit::Line, x: 0., y: 2., phase: TouchPhase::Moved,
            });
            r.viewport_step = 2;
        }
        2 if film_view(world).0 < r.viewport_before.unwrap().0 => {
            r.viewport_before = Some(film_view(world));
            crate::standalone::validation_fixture::window_event(world, MouseButtonInput {
                window: w, button: MouseButton::Right, state: ButtonState::Pressed,
            });
            r.viewport_step = 3;
        }
        3 if world.resource::<ViewportNavigationState>().drag_target()
            .is_some_and(|(canvas, button)| button == MouseButton::Right && world.get::<DocumentCanvas>(canvas).is_some()) => {
            world.write_message(MouseMotion { delta: Vec2::new(36., -16.) });
            r.viewport_step = 4;
        }
        4 if film_view(world).1 != r.viewport_before.unwrap().1 => {
            crate::standalone::validation_fixture::window_event(world, MouseButtonInput {
                window: w, button: MouseButton::Right, state: ButtonState::Released,
            });
            r.viewport_step = 5;
        }
        5 if world.resource::<ViewportNavigationState>().drag_target().is_none() && film_camera(world).is_some() => {
            r.pointer = None;
            r.viewport_verified = true;
            return true;
        }
        _ => {}
    }
    false
}

/// 试播时仍向同一画布发送滚轮，确认样本镜头不会被观察导航改写。
fn probe_preview_lock(world: &mut World, r: &mut Run, w: Entity) -> Result<bool, String> {
    match r.preview_step {
        0 => { if point_film(world, r, w) { r.preview_step = 1; } }
        1 => {
            r.viewport_before = Some(film_view(world));
            crate::standalone::validation_fixture::window_event(world, MouseWheel {
                window: w, unit: MouseScrollUnit::Line, x: 0., y: 2., phase: TouchPhase::Moved,
            });
            r.preview_step = 2;
        }
        2 => {
            if film_view(world) != r.viewport_before.unwrap() {
                return Err("试播期间滚轮改变了场景观察状态".into());
            }
            r.pointer = None;
            r.preview_lock_verified = true;
            return Ok(true);
        }
        _ => {}
    }
    Ok(false)
}

fn movie_control(world: &mut World, name: &str) -> Option<Entity> {
    visible(world, |label: &Name| label.as_str() == name)
}

fn movie_action(world: &mut World, r: &mut Run, window: Entity, name: &str) -> bool {
    let target = movie_control(world, name);
    click(world, &mut r.click, window, target)
}

fn movie_status(world: &mut World, expected: &str) -> bool {
    movie_text(world, "CinematicExportStatus", expected)
}

fn movie_text(world: &mut World, name: &str, expected: &str) -> bool {
    movie_control(world, name)
        .and_then(|entity| world.get::<Text>(entity))
        .is_some_and(|text| text.as_str().contains(expected))
}

fn movie_failure(world: &mut World, r: &mut Run, window: Entity) -> Result<bool, String> {
    let advanced = |world: &mut World| movie_control(world, "CinematicExportEncoder");
    let terminal = |world: &mut World| movie_control(world, "工程日志正文");
    let ready = match r.export_failure_step {
        0 => {
            let has_output = terminal(world).and_then(|entity| world.get::<EditableText>(entity))
                .is_some_and(|log| log.value().to_string().contains("无法启动 FFmpeg"));
            if !has_output || !movie_text(world, "CinematicExportTaskDetail", "无法启动 FFmpeg") {
                return Ok(false);
            }
            if !movie_text(world, "CinematicExportPhase", "导出检查失败") || advanced(world).is_some()
                || movie_control(world, "CinematicExportElapsed").is_none()
            {
                return Err("失败回执未显示明确阶段或耗时，或未切走编辑表单".into());
            }
            if movie_control(world, "CinematicExportRevealOutput").is_some()
                || movie_control(world, "CinematicExportBrowseOutput").is_some()
            {
                return Err("导出失败时出现了成片定位或浏览按钮".into());
            }
            let path = r.work.join("cinematic-export-failure.png");
            let Some(shot) = evidence::capture(world, &mut r.capture, &path)? else { return Ok(false); };
            r.export_failure_shot = Some(shot);
            true
        }
        1 | 3 => movie_action(world, r, window, "CinematicExportLogs"),
        2 => terminal(world).is_none() && movie_text(world, "CinematicExportLatestLog", "无法启动 FFmpeg"),
        4 => terminal(world).is_some() && movie_action(world, r, window, "CinematicExportBack"),
        5 => {
            let Some(path) = advanced(world).and_then(|entity| world.get::<EditableText>(entity))
                .map(|field| field.value().to_string()) else { return Ok(false); };
            path.ends_with("missing-ffmpeg.exe") && terminal(world).is_none() && current_film_stays_open(world)
        }
        _ => return Ok(true),
    };
    if ready { r.export_failure_step += 1; }
    Ok(r.export_failure_step == 6)
}

fn current_film_stays_open(world: &World) -> bool {
    let workspace = world.resource::<VegetationPresetEditorState>();
    let docs = world.resource::<DocumentState>();
    workspace.active_tab == PresetWorkspaceTab::Scene
        && in_scene(docs)
        && docs.current().is_some_and(|doc| doc.path.ends_with(NAME))
}

fn drag_playhead(world: &mut World, r: &mut Run, window: Entity, time: f32) -> bool {
    let Some(ruler) = visible(world, |row: &timeline_panel::Lane| row.0.is_none()) else { return false; };
    let origin = world.get::<UiGlobalTransform>(ruler).unwrap().translation.as_dvec2();
    let width = world.get::<ComputedNode>(ruler).unwrap().size().x;
    let duration = world.resource::<Studio>().timeline.as_ref().unwrap().film.duration;
    let offset = f64::from(width * (time / duration - 0.5));
    let destination = origin + bevy::math::DVec2::new(offset, 0.);
    if !pointer_drag(world, window, origin, destination, &mut r.drag_step) {
        return false;
    }
    r.drag_step = 0;
    (world.resource::<Studio>().cursor - time).abs() < 0.02
}

fn camera_time(world: &World) -> Option<f32> {
    if !stable(world) {
        return None;
    }
    world
        .resource::<Studio>()
        .timeline
        .as_ref()?
        .film
        .camera
        .get(1)
        .map(|k| k.time)
}

fn storyboard_images_ready(world: &mut World) -> bool {
    let visible = super::thumbnails::storyboard_thumbnails(world);
    let images = world.resource::<Assets<Image>>();
    let pixels = |index| {
        let (_, handle) = visible.iter().find(|(key, _)| *key == index)?;
        images.get(handle)?.data.as_deref()
    };
    let (Some(first), Some(second)) = (pixels(0), pixels(1)) else {
        return false;
    };
    let has_ground = |pixels: &[u8]| {
        // 夹具的白色地面在两张构图的下半部占明显面积，左上角在地面范围之外。
        let sky = &pixels[..3];
        pixels[pixels.len() / 2..]
            .chunks_exact(4)
            .filter(|pixel| (0..3).any(|channel| pixel[channel].abs_diff(sky[channel]) > 16))
            .count()
            > pixels.len() / 32
    };
    let has_fixture_model = first.chunks_exact(4).chain(second.chunks_exact(4)).any(|pixel| {
        // 夹具 GLB 使用不受光照影响的蓝色材质，两个已落盘构图至少有一个看到它。
        pixel[0] > pixel[1].saturating_add(20) && pixel[1] > pixel[2].saturating_add(12)
    });
    first != second && has_ground(first) && has_ground(second) && has_fixture_model
}

fn fit_reopen_lanes(world: &mut World, r: &mut Run, window: Entity) -> bool {
    // 片段子轨可能把对白挤出首屏。使用公共分隔条把对白和分镜同时纳入截图。
    if r.resize_origin.is_none() && lane_button(world, Lane::Dialogue).is_some() {
        return true;
    }
    r.wheel_point = None;
    let Some(splitter) = visible(world, |_: &Splitter| true) else { return false; };
    let scale = world.get::<ComputedNode>(splitter).unwrap().inverse_scale_factor();
    let origin = *r.resize_origin.get_or_insert_with(|| {
        world.get::<UiGlobalTransform>(splitter).unwrap().translation.as_dvec2()
    });
    let distance = 3.0 * feathrise_editor_core::animation_timeline::ROW_HEIGHT / scale;
    if pointer_drag(world, window, origin, origin - bevy::math::DVec2::Y * f64::from(distance), &mut r.drag_step) {
        r.resize_origin = None;
        r.drag_step = 0;
    }
    false
}

fn preview_retimed_camera(world: &mut World, r: &mut Run, window: Entity) -> bool {
    if camera_time(world).is_none_or(|time| (time - 3.5).abs() >= 0.02) {
        return false;
    }
    if r.preview_step == 0 {
        if action(world, r, window, Action::PreviewFrame) { r.preview_step = 1; }
        return false;
    }
    if r.preview_step == 1 {
        // 公共画布必须仍绑定活动相机。构图取自该相机的 Transform 与 Projection。
        if film_camera(world).is_none() { return false; }
        let camera = world.resource::<crate::resources::SceneEditorViewportState>().camera;
        let studio = world.resource::<Studio>();
        let timeline = studio.timeline.as_ref().unwrap();
        let shot = &timeline.film.camera[1];
        let frame = world.resource::<CinematicPreview>().active.as_ref();
        if frame.is_none_or(|frame| frame.time != shot.time || !Arc::ptr_eq(&frame.bytes, &timeline.bytes))
            || world.get::<Transform>(camera).is_none_or(|pose| {
                pose.translation.distance(Vec3::from(shot.pose.translation)) > 0.01
                    || pose.rotation.angle_between(Quat::from_array(shot.pose.rotation).normalize()) > 0.01
            })
            || !matches!(world.get::<Projection>(camera), Some(Projection::Perspective(p))
                if (p.fov - shot.fov_y_degrees.to_radians()).abs() < 0.001)
        {
            return false;
        }
        r.preview_step = 2;
    }
    action(world, r, window, Action::Stop)
}

fn drag_camera(world: &mut World, r: &mut Run, w: Entity) -> bool {
    use bevy::input::ButtonState;
    let Some(marker) = visible(world, |m: &timeline_panel::Marker| {
        m.row_id == Some(timeline_panel::RowId::Track(Lane::Camera.index())) && m.index == Some(1)
    }) else {
        return false;
    };
    let Some(row) = world.get::<ChildOf>(marker).map(|c| c.parent()) else {
        return false;
    };
    let from = world
        .get::<UiGlobalTransform>(marker)
        .unwrap()
        .translation
        .as_dvec2();
    let dx = world.get::<ComputedNode>(row).unwrap().size().x as f64 * 0.1;
    let to = from - bevy::math::DVec2::new(dx, 0.);
    match r.drag_step {
        0 => {
            r.pointer = Some(from);
            move_cursor(world, w, from);
            r.drag_step += 1;
        }
        1 => {
            mouse(world, w, ButtonState::Pressed);
            r.drag_step += 1;
        }
        2 if world.resource::<Studio>().draft.selection == Some(Item::Camera(1)) => {
            r.pointer = Some(to);
            move_cursor(world, w, to);
            r.drag_step += 1;
        }
        3 => {
            // 松手前应同时看到时间和标记移动，演出文档仍保留原时刻。
            let sidebar_time = visible(world, |field: &Field| *field == Field::At)
                .and_then(|field| world.get::<EditableText>(field))
                .and_then(|entry| entry.value().to_string().parse::<f32>().ok());
            let studio = world.resource::<Studio>();
            let marker_moved = world.get::<UiGlobalTransform>(marker).is_some_and(|transform| {
                (transform.translation.x as f64 - r.pointer.unwrap().x).abs() < 4.0
            });
            if (studio.cursor - 3.5).abs() >= 0.02
                || sidebar_time.is_none_or(|time| (time - 3.5).abs() >= 0.02)
                || !marker_moved
                || camera_time(world).is_none_or(|time| (time - 4.).abs() >= 0.02)
            {
                return false;
            }
            mouse(world, w, ButtonState::Released);
            r.pointer = None;
            r.drag_step += 1;
            return true;
        }
        _ => {}
    }
    false
}
