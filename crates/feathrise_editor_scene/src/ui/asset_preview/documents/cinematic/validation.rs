//! 两个独立的真实编辑器进程通过原文件菜单、轨道按钮、原生输入和 GPU 回读验证创建、存盘与重开。
use super::{
    view::{Action, Field, Subtitle},
    *,
};
use crate::ui::{
    file_manager::{
        FileAction, FileManagerButton, FileManagerContextRequest, FileNameInput, OpenManagedFile,
    },
    file_manager_validation::{
        click, evidence, fixture_focus, mouse, move_cursor, reveal_rules_control, visible,
    },
    vegetation_preset_editor::VegetationPresetEditorState,
};
use bevy::{
    app::AppExit,
    input::{ButtonState, keyboard::Key, mouse::{MouseButtonInput, MouseMotion, MouseScrollUnit, MouseWheel}, touch::TouchPhase},
    text::{EditableText, TextEdit},
    ui::{RelativeCursorPosition, widget::ViewportNode},
    window::PrimaryWindow,
};
use crate::viewport::{components::{ViewportCanvas, ViewportHost}, navigation::ViewportNavigationState};
use feathrise_editor_ui::UiInteraction;
use feathrise_editor_core::PresetWorkspaceTab;
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};
const NAME: &str = "交付验收.cinematic.json";
#[path = "validation_policy.rs"]
mod policy_validation;
#[derive(Resource)]
struct Run {
    work: PathBuf,
    root: PathBuf,
    phase: String,
    stage: usize,
    scene_requested: bool,
    hover: Option<Entity>,
    pointer: Option<bevy::math::DVec2>,
    wheel_point: Option<Vec2>,
    drag_step: u8,
    since: Instant,
    click: Option<(Entity, bool)>,
    capture: Option<evidence::CaptureTask>,
    shot: Option<Value>,
    export_shot: Option<Value>,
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
        pointer: None,
        wheel_point: None,
        drag_step: 0,
        since: Instant::now(),
        click: None,
        capture: None,
        shot: None,
        export_shot: None,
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
    })
    .add_systems(PreUpdate, hold.before(bevy::ui::UiSystems::Focus))
    .add_systems(
        Update,
        fixture_focus.before(crate::SceneEditorSystemSet::Input),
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
        .is_some_and(|s| s.job.is_none() && s.timeline.is_some())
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
                "步骤 {} 等待超时；演出 {:?}，文档 {:?}，状态 {:?}，文件操作 {:?}，回执 {:?}，按压 {:?}",
                run.stage,
                state.map(|s| (&s.notice, s.lane, s.kind, s.cursor, s.job.is_some())),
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
    let path = r.root.join(NAME);
    if !r.scene_requested {
        world
            .resource_mut::<crate::resources::SceneEditorState>()
            .queue_scene_transition(
                feathrise_scene_content::SceneId::parse("M1-SAMPLE")?,
                "打开本轮剧情演出夹具场景",
            );
        r.scene_requested = true;
        return Ok(false);
    }
    if !world
        .resource::<crate::authoring::EditorAuthoringSession>()
        .draft
        .as_ref()
        .is_some_and(|d| d.scene_id.as_str() == "M1-SAMPLE")
    {
        return Ok(false);
    }
    if r.phase == "reopen" {
        return Ok(match r.stage {
            0 => {
                world.write_message(OpenManagedFile { path });
                true
            }
            1 => {
                if !stable(world) {
                    return Ok(false);
                }
                let s = world.resource::<Studio>();
                let f = &s.timeline.as_ref().unwrap().film;
                if f.camera.len() != 2
                    || f.actors.len() != 1
                    || f.objects.len() != 1
                    || f.dialogue.len() != 2
                {
                    return Err("新进程四轨回读结果不完整".into());
                }
                policy_validation::check_policy(&f)?;
                if !f.dialogue[0].wait {
                    return Err("新进程字幕等待选项没有保留".into());
                }
                true
            }
            2 => action(world, r, w, Action::Lane(Lane::Dialogue)),
            3 => action(world, r, w, Action::Next),
            4 => {
                let Some(field) = visible(world, |f: &Field| *f == Field::Name) else {
                    return Ok(false);
                };
                let shaped = world
                    .get::<bevy::text::TextLayoutInfo>(field)
                    .is_some_and(|layout| layout.glyphs.len() >= 5);
                if !shaped {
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
            6 => camera_time(world).is_some_and(|t| (t - 3.5).abs() < 0.02),
            7 => action(world, r, w, Action::Undo),
            8 => camera_time(world) == Some(4.),
            9 => action(world, r, w, Action::Redo),
            10 => camera_time(world).is_some_and(|t| (t - 3.5).abs() < 0.02),
            11 => action(world, r, w, Action::Undo),
            12 => camera_time(world) == Some(4.) && action(world, r, w, Action::Export),
            13 => {
                let Some(scene) = movie_control(world, "CinematicExportScene") else {
                    return Ok(false);
                };
                if world
                    .get::<EditableText>(scene)
                    .is_none_or(|field| field.value() != "M1-SAMPLE")
                    || movie_control(world, "CinematicExportEncoder").is_some()
                    || !current_film_stays_open(world)
                {
                    return Err(
                        "导出面板未按当前场景初始化、透出了高级字段，或改变了中央演出".into(),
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
            21 => movie_status(world, "无法启动 FFmpeg"),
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
                if movie_control(world, "CinematicExportDialog").is_none() {
                    if !current_film_stays_open(world) {
                        return Err("关闭视频对话框后未返回原演出".into());
                    }
                    finish(world, r, None);
                }
                false
            }
            _ => false,
        });
    }
    if (6..=31).contains(&r.stage) && !stable(world) {
        return Ok(false);
    }
    if (34..=41).contains(&r.stage) {
        let docs = world.resource::<DocumentState>();
        let workspace = world.resource::<VegetationPresetEditorState>();
        if workspace.active_tab != PresetWorkspaceTab::Document
            || !docs.in_center()
            || !docs.current().is_some_and(|doc| doc.path.ends_with(NAME))
        {
            return Err("创建、取消或保存触发规则时，中央离开了原演出".into());
        }
    }
    if r.stage >= 42 {
        return policy_validation::step(world, r, w);
    }
    let ready = match r.stage {
        0 => {
            if world
                .get_resource::<crate::resources::SceneEditorViewportState>()
                .is_none()
            {
                return Ok(false);
            }
            world.write_message(FileManagerContextRequest {
                position: Vec2::new(160., 155.),
                directory: r.root.clone(),
                sources: default(),
                open_directory: r.root.clone(),
                is_directory: Some(true),
            });
            true
        }
        1 => {
            let Some(e) = visible(world, |b: &FileManagerButton| {
                b.window.is_none() && b.action == FileAction::NewMenu
            }) else {
                return Ok(false);
            };
            let at = world
                .get::<UiGlobalTransform>(e)
                .unwrap()
                .translation
                .as_dvec2();
            move_cursor(world, w, at);
            r.hover = Some(e);
            let shown = visible(world, |b: &FileManagerButton| {
                b.action == FileAction::NewCinematic
            })
            .is_some();
            if shown {
                r.hover = None;
            }
            shown
        }
        2 => {
            let b = visible(world, |b: &FileManagerButton| {
                b.window.is_none() && b.action == FileAction::NewCinematic
            });
            click(world, &mut r.click, w, b)
        }
        3 => type_in(world, |_: &FileNameInput| true, NAME),
        4 => {
            let b = visible(world, |b: &FileManagerButton| {
                b.action == FileAction::Confirm
            });
            click(world, &mut r.click, w, b)
        }
        5 => stable(world) && probe_shared_viewport(world, r, w),
        6 => {
            let e = world
                .resource::<crate::resources::SceneEditorViewportState>()
                .camera;
            r.base = world.get::<Transform>(e).copied();
            action(world, r, w, Action::Capture)
        }
        7 => {
            if world
                .resource::<Studio>()
                .timeline
                .as_ref()
                .unwrap()
                .film
                .camera
                .len()
                != 1
            {
                return Ok(false);
            }
            set(world, Field::At, "4") && set(world, Field::Position, "8, 3, 7")
        }
        8 => action(world, r, w, Action::New),
        9 => action(world, r, w, Action::Lane(Lane::Actor)),
        10 => {
            set(world, Field::Target, "guard_point#0")
                && set(world, Field::Position, "4, 0, 3")
                && set(world, Field::Rotation, "0, 90, 0")
        }
        11 => action(world, r, w, Action::New),
        12 => action(world, r, w, Action::Clip),
        13 => {
            set(world, Field::Target, "guard_point#0")
                && set(world, Field::Name, "Walk")
                && set(world, Field::Length, "2")
        }
        14 => action(world, r, w, Action::New),
        15 => action(world, r, w, Action::Lane(Lane::Object)),
        16 => set(world, Field::Target, "sword_rack") && set(world, Field::Position, "2, 1, 3"),
        17 => action(world, r, w, Action::New),
        18 => action(world, r, w, Action::Lane(Lane::Dialogue)),
        19 => {
            set(world, Field::Target, "line_guard")
                && set(world, Field::Name, "守卫接过剑")
                && set(world, Field::Length, "3")
        }
        20 => action(world, r, w, Action::New),
        21 => action(world, r, w, Action::Yarn),
        22 => {
            set(world, Field::Target, "yarn_guard")
                && set(world, Field::Name, "GuardDelivery")
                && set(world, Field::At, "3")
        }
        23 => action(world, r, w, Action::New),
        24 => action(world, r, w, Action::Save),
        25 => {
            let d = world.resource::<DocumentState>();
            d.current()
                .is_some_and(|d| !d.dirty() && d.status.contains("已保存"))
        }
        26 => set(world, Field::At, "2"),
        27 => action(world, r, w, Action::Go),
        28 => {
            if film_camera(world).is_none() {
                return Ok(false);
            }
            let s = world.resource::<Studio>();
            let t = &s.timeline.as_ref().unwrap().film;
            let Some(sample) = t.sample(2.).camera else {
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
        29 => action(world, r, w, Action::Play),
        30 => {
            if world.resource::<Studio>().cursor <= 2. {
                return Ok(false);
            }
            action(world, r, w, Action::Stop)
        }
        31 => {
            if film_camera(world).is_none() {
                return Ok(false);
            }
            let cam = world
                .resource::<crate::resources::SceneEditorViewportState>()
                .camera;
            world
                .get::<Transform>(cam)
                .zip(r.base.as_ref())
                .is_some_and(|(a, b)| a.translation.distance(b.translation) < 0.01)
        }
        32 => {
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
        33 => type_in(
            world,
            |b: &super::binding::BindingField| *b == super::binding::BindingField::Target,
            "east_gate",
        ),
        34 => {
            let b = visible(world, |_: &super::binding::Bind| true);
            click(world, &mut r.click, w, b)
        }
        35 => {
            let Some(rule) = binding_action(world, r, w, "RulesCancel", "取消") else {
                return Ok(false);
            };
            r.canceled_rule = Some(rule);
            true
        }
        36 => {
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
        37 => binding_fields(world, r, w),
        38 => type_in(
            world,
            |b: &super::binding::BindingField| *b == super::binding::BindingField::Target,
            "east_gate",
        ),
        39 => {
            let bind = visible(world, |_: &super::binding::Bind| true);
            click(world, &mut r.click, w, bind)
        }
        40 => {
            let Some(rule) = binding_action(world, r, w, "RulesSave", "保存规则") else {
                return Ok(false);
            };
            if r.canceled_rule.as_ref() == Some(&rule) {
                return Err("重新绑定后仍选中了已取消的规则".into());
            }
            r.bound_rule = Some(rule);
            true
        }
        41 => {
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

fn finish(world: &mut World, r: &mut Run, error: Option<String>) {
    let data = json!({"phase":r.phase,"passed":error.is_none(),"stage":r.stage,"error":error,"screenshot":r.shot,"saved_rule_from_form":r.bound_rule,"canceled_rule_from_form":r.canceled_rule,
        "export_screenshot":r.export_shot,"export_input_checked":r.phase == "reopen" && r.stage == 23 && error.is_none(),
        "policy_screenshot":r.policy_shot,"policy_input_checked":r.phase == "edit" && r.policy_shot.is_some() && error.is_none(),
        "shared_viewport_verified":r.viewport_verified,"preview_camera_navigation_locked":r.preview_lock_verified,
        "input":"原新建菜单、文件提示框、四轨可视按钮、原生 EditableText 编辑队列和 Bevy 鼠标事件","os_input_verified":false});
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
    world.query_filtered::<(Entity, &ViewportCanvas, &ComputedNode, &ViewportNode, &InheritedVisibility), With<FilmImage>>()
        .iter(world).find_map(|(entity, canvas, node, target, visible)|
            (canvas.0 == ViewportHost::Scene && !node.is_empty() && visible.get()
                && target.camera == Some(camera)).then_some(entity))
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
            .is_some_and(|(canvas, button)| button == MouseButton::Right && world.get::<FilmImage>(canvas).is_some()) => {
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
    movie_control(world, "CinematicExportStatus")
        .and_then(|entity| world.get::<Text>(entity))
        .is_some_and(|text| text.as_str().contains(expected))
}

fn current_film_stays_open(world: &World) -> bool {
    let workspace = world.resource::<VegetationPresetEditorState>();
    let docs = world.resource::<DocumentState>();
    workspace.active_tab == PresetWorkspaceTab::Document
        && docs.in_center()
        && docs.current().is_some_and(|doc| doc.path.ends_with(NAME))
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
fn drag_camera(world: &mut World, r: &mut Run, w: Entity) -> bool {
    use bevy::input::ButtonState;
    use feathrise_editor_ui::UiInteraction;
    let Some(marker) = visible(world, |m: &view::MarkerWidget| {
        m.lane == Lane::Camera && m.index == 1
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
        1 if world.get::<UiInteraction>(marker) == Some(&UiInteraction::Hovered) => {
            mouse(world, w, ButtonState::Pressed);
            r.drag_step += 1;
        }
        2 if world.get::<UiInteraction>(marker) == Some(&UiInteraction::Pressed) => {
            r.pointer = Some(to);
            move_cursor(world, w, to);
            r.drag_step += 1;
        }
        3 if (world.resource::<Studio>().cursor - 3.5).abs() < 0.02 => {
            mouse(world, w, ButtonState::Released);
            r.pointer = None;
            r.drag_step += 1;
            return true;
        }
        _ => {}
    }
    false
}
