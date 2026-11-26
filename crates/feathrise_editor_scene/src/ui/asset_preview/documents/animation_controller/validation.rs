//! 归属核验后用原新建命令、窗口图按钮、正式保存和 GPU 回读验证作者流程。

use super::{view::Action, *};
use crate::ui::{
    file_manager::{FileAction, FileManagerButton, FileManagerCommand, FileNameInput, OpenManagedFile},
    file_manager_validation::{click, evidence, fixture_focus, move_cursor, visible},
};
use bevy::{app::AppExit, text::{EditableText, TextEdit}, window::PrimaryWindow};
use serde_json::{Value, json};
use std::{path::PathBuf, time::{Duration, Instant}};

const NAME: &str = "状态图验收.animation_controller.json";

#[derive(Resource)]
struct Run {
    work: PathBuf,
    phase: String,
    stage: usize,
    since: Instant,
    pending_click: Option<(Entity, bool)>,
    capture: Option<evidence::CaptureTask>,
    shot: Option<Value>,
    target: Option<String>,
}

pub(crate) fn install(app: &mut App, work: PathBuf, phase: String) -> Result<(), String> {
    if !matches!(phase.as_str(), "edit" | "reopen")
        || std::fs::read(work.join(".animation-controller-fixture")).ok().as_deref() != Some(b"animation-controller-v1")
    {
        return Err("动画控制器验收归属或阶段无效".into());
    }
    app.insert_resource(Run {
        work, phase, stage: 0, since: Instant::now(), pending_click: None,
        capture: None, shot: None, target: None,
    })
    .add_systems(PreUpdate, hold.before(bevy::ui::UiSystems::Focus))
    .add_systems(Update, fixture_focus.before(crate::SceneEditorSystemSet::Input))
    .add_systems(Last, drive);
    Ok(())
}

fn hold(world: &mut World) {
    let run = world.resource::<Run>();
    let entity = run.pending_click.map(|(entity, _)| entity);
    if let Some(at) = entity.and_then(|entity| world.get::<UiGlobalTransform>(entity).map(|t| t.translation.as_dvec2()))
        && let Some(window) = world.query_filtered::<Entity, With<PrimaryWindow>>().iter(world).next()
    {
        move_cursor(world, window, at);
    }
}

fn action(world: &mut World, run: &mut Run, window: Entity, action: Action) -> bool {
    let target = visible(world, |candidate: &Action| *candidate == action);
    click(world, &mut run.pending_click, window, target)
}

fn ready(world: &World) -> bool {
    let s = world.resource::<Studio>();
    let docs = world.resource::<DocumentState>();
    s.job.is_none() && s.definition.is_some() && s.key == active(docs)
        && docs.current().is_some_and(|doc| doc.path == NAME)
}

fn step(world: &mut World, run: &mut Run, window: Entity) -> Result<bool, String> {
    let assets = run.work.join("project/assets");
    let file_context = world.get_resource::<crate::ui::file_manager::FileManagerState>()
        .is_some_and(|files| files.service_context() != 0);
    let catalog = world.get_resource::<crate::asset_catalog::project_files::EditorProjectFileCatalog>();
    let source_matches = catalog.and_then(|catalog| catalog.asset_root())
        .map(crate::ui::external_files::platform_path)
        .is_some_and(|root| root == crate::ui::external_files::platform_path(&assets));
    // 文档创作可在空场景完成。等待真实文件服务绑定本轮资产根，随后发送一次新建意图。
    if !world.resource::<crate::resources::SceneEditorState>().open || !file_context || !source_matches {
        return Ok(false);
    }
    if run.phase == "edit" {
        let done = match run.stage {
            0 => {
                // 与「新建 → 动画控制器」发送同一业务命令，名字和确认继续使用实际窗口。
                world.write_message(FileManagerCommand {
                    action: FileAction::NewController, path: Some(assets), sources: default(),
                });
                true
            }
            1 => {
                let Some(entity) = visible(world, |_: &FileNameInput| true) else { return Ok(false); };
                let Some(mut text) = world.get_mut::<EditableText>(entity) else { return Ok(false); };
                if text.value() == NAME { true }
                else {
                    if text.pending_edits.is_empty() {
                        text.pending_edits.extend([TextEdit::SelectAll, TextEdit::Insert(NAME.into())]);
                    }
                    false
                }
            }
            2 => {
                let target = visible(world, |button: &FileManagerButton| button.action == FileAction::Confirm);
                click(world, &mut run.pending_click, window, target)
            }
            3 => {
                // 新建回执落盘后仍以正式文件打开消息进入原会话。
                let path = assets.join(NAME);
                if !path.is_file() { return Ok(false); }
                world.write_message(OpenManagedFile { path });
                true
            }
            4 => ready(world) && action(world, run, window, Action::Template),
            5 => ready(world) && world.resource::<Studio>().layer().is_some_and(|layer| layer.states.len() == 4)
                && action(world, run, window, Action::NewState),
            6 => ready(world) && action(world, run, window, Action::Fit),
            7 => {
                let Some(Selection::State(id)) = world.resource::<Studio>().selected.clone() else { return Ok(false); };
                run.target = Some(id);
                action(world, run, window, Action::Port("walk".into()))
            }
            8 => {
                let Some(id) = run.target.clone() else { return Err("新增节点的身份缺失".into()); };
                action(world, run, window, Action::State(id))
            }
            9 => ready(world) && has_connection(world) && action(world, run, window, Action::Save),
            10 => world.resource::<DocumentState>().current().is_some_and(|doc| !doc.dirty()),
            _ => return capture(world, run),
        };
        return Ok(done);
    }
    Ok(match run.stage {
        0 => { world.write_message(OpenManagedFile { path: assets.join(NAME) }); true }
        1 => ready(world) && has_connection(world) && action(world, run, window, Action::Fit),
        _ => return capture(world, run),
    })
}

fn has_connection(world: &World) -> bool {
    world.resource::<Studio>().layer().is_some_and(|layer| layer.transitions.iter()
        .any(|edge| edge.from == "walk" && edge.to.starts_with("state_")))
}

fn capture(world: &mut World, run: &mut Run) -> Result<bool, String> {
    let path = run.work.join(format!("controller-{}.png", run.phase));
    run.shot = evidence::capture(world, &mut run.capture, &path)?;
    Ok(false)
}

fn drive(world: &mut World) {
    world.resource_scope(|world, mut run: Mut<Run>| {
        if run.stage == usize::MAX { return; }
        let Some(window) = world.query_filtered::<Entity, With<PrimaryWindow>>().iter(world).next()
        else { return; };
        let error = if run.since.elapsed() > Duration::from_secs(35) {
            Some(format!(
                "状态图验收步骤 {} 等待超时；图 {:?}；文件窗口 {:?}；当前文件 {:?}；按钮 {:?}；工程资产根 {:?}；视口存在 {}",
                run.stage, world.resource::<Studio>().notice,
                world.get_resource::<crate::ui::file_manager::FileManagerState>().map(|files| files.notice.as_str()),
                world.resource::<DocumentState>().current().map(|doc| (&doc.path, &doc.status)),
                run.pending_click.map(|(entity, pressed)| (entity, pressed, world.get::<feathrise_editor_ui::UiInteraction>(entity))),
                world.get_resource::<crate::asset_catalog::project_files::EditorProjectFileCatalog>()
                    .and_then(|catalog| catalog.asset_root()),
                world.contains_resource::<crate::resources::SceneEditorViewportState>(),
            ))
        } else {
            match step(world, &mut run, window) {
                Ok(true) => { run.stage += 1; run.since = Instant::now(); None }
                Ok(false) => None,
                Err(error) => Some(error),
            }
        };
        if error.is_none() && run.shot.is_none() { return; }
        let report = run.work.join(format!("controller-{}.json", run.phase));
        let saved = evidence::report(&report, &json!({"passed":error.is_none(),"error":error,
            "stage":run.stage,"screenshot":run.shot,"native_os_input_verified":false}));
        run.stage = usize::MAX;
        world.write_message(if error.is_none() && saved.is_ok() { AppExit::Success } else { AppExit::error() });
    });
}
