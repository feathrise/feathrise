//! F3 只在独占灰屋顶工程上驱动原属性、预览与返回。作者修订和工程采用修订分别取证。

use super::{
    EmbeddedStatus, Mode, Phase, Plan, RequestViewportMode, ViewportMode, author, capture_author,
    capture_report, current_snapshot_applied, guest_capture, preserve_author, record, same_world,
    unchanged_save, window_evidence,
};
use crate::{embedded_viewport::{PreviewMatch, preview_version}, locale_validation};
use bevy::prelude::*;
use feathrise_editor_scene::standalone::validation_fixture::{StatusTextRole, numeric_displayed, status_text};
use feathrise_editor_ui::localization::EditorLocale;
use serde_json::json;

mod evidence;
mod fixture;
pub(crate) use evidence::{verify_delivery, verify_run};
pub(crate) use fixture::{prepare, saved_color};

pub(super) const SCENARIO: &str = "preview-version";
pub(super) const SCOPE: &str = "resident_project_preview_version";
pub(crate) const ID: &str = "f3-roof";
pub(crate) const GRAY: [u8; 3] = [144; 3];
const CYAN: [u8; 3] = [24, 210, 210];
const RED: [u8; 3] = [232, 40, 40];
pub(super) const POSITION: [f32; 3] = [0., 1.8, 0.];

pub(super) fn selected() -> bool {
    std::env::var("FEATHRISE_EMBEDDED_SCENARIO").as_deref() == Ok(SCENARIO)
}

pub(crate) fn installed(world: &World) -> bool {
    world.get_resource::<Plan>().is_some_and(|plan| plan.roof)
}

pub(crate) fn check_red(world: &World) -> Result<[u8; 3], String> {
    let color = author::live::cuboid_color(world, ID)?;
    if color != RED { return Err("独立启动或导出丢失作者红色屋顶".into()); }
    Ok(color)
}

/// 作者改红后，旧正式根仍可能被保留。只认本轮场景可见的活动网格，复核它实际绑定的材质。
fn visible_roof_rgb(world: &mut World) -> Result<[u8; 3], String> {
    let mut instances = world.query::<(Entity, &feathrise_scene::ScenePlacementInstance)>();
    let mut roofs = instances.iter(world)
        .filter(|(_, instance)| instance.id() == ID && instance.scene_id().as_str() == "M1-SAMPLE")
        .filter_map(|(root, _)| feathrise_runtime::project::validation_placement_rgb(world, root));
    let rgb = roofs.next().ok_or("编辑视口没有材质已就绪的可见活动屋顶网格")?;
    if roofs.next().is_some() { return Err("编辑视口有多份可见的屋顶网格".into()); }
    Ok(rgb)
}

pub(super) fn handoff(world: &mut World, plan: &Plan) -> Result<(), String> {
    preserve_author(world, plan)?;
    crate::project_export::validation::resume_preview_version(
        world, plan.initial.as_ref().ok_or("缺少预览开始前的保存点")?,
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Step {
    Gray,
    SubmitCyan,
    Cyan([Entity; 3]),
    SubmitRed,
    Red([Entity; 3]),
    NewFrame,
    EditingRed,
    Standalone,
}

/// 首次预览和独立启动共用原按钮。用实际布局投递移动事件，等悬停延迟和正文排版结束才拍照。
pub(super) fn launch_hint(world: &mut World, plan: &mut Plan, preview: bool) -> Result<bool, String> {
    use feathrise_editor_core::{ProjectLaunchButton, ProjectLaunchSettings};
    let (stage, key) = if preview { ("f3-preview", "tooltip.launch_preview") }
        else { ("f3-run", "tooltip.launch_run") };
    let button = world.query_filtered::<Entity, With<ProjectLaunchButton>>().single(world)
        .map_err(|_| "版本提示缺少唯一启动按钮")?;
    let window = world.query_filtered::<Entity, With<bevy::window::PrimaryWindow>>().single(world)
        .map_err(|_| "版本提示缺少唯一作者窗口")?;
    if !locale_validation::capture_matrix(world, &plan.directory, stage, |world, locale| {
        world.resource::<ProjectLaunchSettings>().preview == preview
            && world.get::<bevy::ui::InteractionDisabled>(button).is_none()
            && locale_validation::move_to(world, window, button)
            && world.get::<feathrise_editor_ui::UiInteraction>(button) == Some(&feathrise_editor_ui::UiInteraction::Hovered)
            && locale_validation::visible_text(world, locale.text(key))
    })? { return Ok(false); }
    let step = plan.steps.last_mut().ok_or("入口提示缺少当前作者阶段")?;
    step["launch_hint"] = json!({"entity":button.to_bits(),"key":key,
        "screenshots":locale_validation::matrix_files(stage)});
    Ok(true)
}

/// 先冻结当前作者窗口和草稿事实，截图真正写完才允许提交下一笔或交接窗口。
fn checkpoint(world: &mut World, plan: &mut Plan, stage: &str) -> Result<bool, String> {
    if let Some(receiver) = &plan.completion {
        return match receiver.try_recv() {
            Ok(result) => {
                plan.completion = None;
                result.map(|()| true)
            }
            Err(async_channel::TryRecvError::Empty) => Ok(false),
            Err(async_channel::TryRecvError::Closed) => Err(format!("{stage} 作者截图中断")),
        };
    }
    // 观察工作台实际显示的本地化任务文字。模式回执与 UI 投影可能相差一帧，不能抢拍旧提示。
    let mut task = None;
    let mut matrix = None;
    if let Some(version) = preview_version(world) {
        let label = match version.state {
            PreviewMatch::Current => "预览与场景草稿一致",
            PreviewMatch::Changed => "重新预览后生效",
            PreviewMatch::Unconfirmed | PreviewMatch::MotionUnsaved => return Ok(false),
        };
        let visible = |world: &mut World, locale: EditorLocale| {
            let expected = locale.editor_notice(label);
            status_text(world, StatusTextRole::Task).filter(|text| text.contains(expected.as_ref()))
        };
        if matches!(stage, "playing_cyan" | "playing_cyan_after_red") {
            let prefix = format!("author-{stage}");
            if !locale_validation::capture_matrix(world, &plan.directory, &prefix,
                |world, locale| visible(world, locale).is_some())? {
                return Ok(false);
            }
            matrix = Some(locale_validation::matrix_files(&prefix));
        }
        let locale = *world.resource::<EditorLocale>();
        task = visible(world, locale);
        if task.is_none() { return Ok(false); }
    }
    record(world, plan, stage)?;
    let file = format!("author-{stage}.png");
    let step = plan.steps.last_mut().ok_or("预览版本缺少作者阶段")?;
    step["author_png"] = json!(file);
    step["author_rgb"] = json!(author::live::cuboid_color(world, ID)?);
    if stage == "saved_gray" {
        step["load_migration"] = json!(author::live::unedited_load_migration(world));
    }
    step["status_bar_task"] = json!(task);
    step["status_bar_screenshots"] = json!(matrix);
    step["preview_version"] = json!(preview_version(world).map(|version| json!({
        "scene":version.scene_id, "revision":version.revision, "state":format!("{:?}",version.state),
        "draft_scene":version.draft_scene_id, "draft_revision":version.draft_revision,
    })));
    if stage == "playing_cyan_after_red" {
        step["frame_before_resample"] = json!(plan.frame_before);
        step["author_material_rgb"] = json!(visible_roof_rgb(world)?);
    }
    capture_author(world, plan, &file, None);
    Ok(false)
}

fn confirmed(world: &World, state: PreviewMatch) -> bool {
    preview_version(world).is_some_and(|version| {
        version.state == state && version.scene_id == Some("M1-SAMPLE")
            && version.draft_scene_id == version.scene_id
            && version.revision == world.resource::<EmbeddedStatus>().applied_revision
    })
}

/// 从原 Playing 守卫进入。首轮提交红色时不返回编辑，第二轮确认已采用红色后再正常退出。
pub(super) fn playing(world: &mut World, plan: &mut Plan) -> Result<(), String> {
    let second = plan.added.is_some();
    if !confirmed(world, PreviewMatch::Current) {
        return Err("预览已运行却没有确认当前场景草稿的采用回执".into());
    }
    let stage = if second { "playing_red" } else { "playing_cyan" };
    if !checkpoint(world, plan, stage)? { return Ok(()); }
    if second {
        request_return(world, plan)?;
    } else {
        plan.current_revision = world.resource::<EmbeddedStatus>().applied_revision;
        plan.advance(Phase::Roof(Step::SubmitRed));
    }
    Ok(())
}

fn request_return(world: &World, plan: &mut Plan) -> Result<(), String> {
    plan.pause_requested_after_frame = world.resource::<EmbeddedStatus>().frames;
    plan.game_mouse_release = Some(window_evidence::request_game_return(
        plan.region_evidence.as_ref().ok_or("缺少试玩窗口取证")?, plan.pid,
    )?);
    plan.advance(Phase::Paused);
    Ok(())
}

pub(super) fn advance(world: &mut World, plan: &mut Plan, step: Step) -> Result<(), String> {
    let status = world.resource::<EmbeddedStatus>();
    let (pid, revision, frames, ticks) = (status.pid, status.applied_revision, status.frames, status.ticks);
    if plan.pid != 0 && step != Step::Standalone {
        same_world(plan, pid, status.world_id)?;
        if step != Step::EditingRed && (!status.playing || status.observed_mode != Some(Mode::Playing)
            || revision != plan.current_revision)
        {
            return Err("试玩中改稿意外改变预览模式或采用修订".into());
        }
    }
    let current = author::probe(world)?;
    unchanged_save(plan, &current)?;
    match step {
        Step::Gray => {
            // 旧样例首次载入可补齐字段，不能把任意零历史的脏草稿都当成已保存基线。
            let migration = author::live::unedited_load_migration(world);
            let color = author::live::cuboid_color(world, ID)?;
            if color != GRAY || current.undo_len != 0 || current.redo_len != 0 || current.dirty && !migration {
                return Err(format!("初始屋顶应为未编辑的灰色 {GRAY:?}，实际 {color:?}，纯加载迁移 {migration}，作者 {current:?}"));
            }
            if author::live::numeric_field(world).is_some() && checkpoint(world, plan, "saved_gray")? {
                plan.advance(Phase::Roof(Step::SubmitCyan));
            }
        }
        Step::SubmitCyan | Step::SubmitRed => {
            let cyan = step == Step::SubmitCyan;
            if let Some(inputs) = author::live::commit_cuboid_color(world, ID, if cyan { CYAN } else { RED })? {
                plan.advance(Phase::Roof(if cyan { Step::Cyan(inputs) } else { Step::Red(inputs) }));
            }
        }
        Step::Cyan(inputs) | Step::Red(inputs) => {
            let cyan = matches!(step, Step::Cyan(_));
            let initial = plan.initial.as_ref().ok_or("缺少原始草稿")?;
            let expected = if cyan { CYAN } else { RED };
            let undo = initial.undo_len + if cyan { 3 } else { 6 };
            let color = author::live::cuboid_color(world, ID)?;
            if !current.dirty || current.undo_len != undo || current.redo_len != 0 || color != expected {
                return Err(format!("原 RGB 提交应为 {expected:?}、撤销 {undo} 条，实际 {color:?}，作者 {current:?}"));
            }
            // 草稿提交后，属性面板的回显消息要到下次输入处理才消费。等待原 RGB 文字，不能重发提交。
            if !inputs.into_iter().zip(expected).all(|(root, value)| numeric_displayed(world, root, value.into())) {
                return Ok(());
            }
            if cyan {
                if checkpoint(world, plan, "draft_cyan")? {
                    world.write_message(RequestViewportMode(ViewportMode::EmbeddedWorld));
                    plan.advance(Phase::Embedded);
                }
            } else if confirmed(world, PreviewMatch::Changed) {
                // 只切换原工具栏的显示开关，要求在红色编辑之后取得同一 World、同一青色修订的新帧。
                let proof = plan.region_evidence.as_ref().ok_or("缺少首次试玩窗口取证")?;
                plan.frame_before = frames.max(proof["capture_frame"].as_u64().ok_or("首次试玩缺少帧号")?);
                plan.game_mouse_release = Some(window_evidence::request_game_toolbar_button(proof, pid, "显示碰撞网格")?);
                plan.advance(Phase::Roof(Step::NewFrame));
            }
        }
        Step::NewFrame => {
            if plan.game_mouse_release.is_some() || frames <= plan.frame_before
                || !guest_capture(world, plan, pid, revision, true, plan.frame_before.saturating_add(1))?
            {
                return Ok(());
            }
            if plan.region_evidence.as_ref().is_none_or(|proof| proof["preview_toolbar"]["collision"] != true) {
                plan.evidence_ready = None;
                return Ok(());
            }
            if !confirmed(world, PreviewMatch::Changed) { return Err("改红后误报预览已同步".into()); }
            if checkpoint(world, plan, "playing_cyan_after_red")? {
                request_return(world, plan)?;
            }
        }
        Step::EditingRed => {
            if status.playing || ticks != plan.ticks_before || preview_version(world).is_some() {
                return Err("返回编辑后仍保留旧预览身份或继续运行".into());
            }
            if revision > plan.current_revision && current_snapshot_applied(world, revision)
                && guest_capture(world, plan, pid, revision, false, plan.pause_requested_after_frame.saturating_add(1))?
                && checkpoint(world, plan, "editing_red")?
            {
                plan.added = Some(current);
                plan.advance(Phase::PreviewFocus);
            }
        }
        Step::Standalone => {
            let launch = world.resource::<crate::native_play::NativePlayStatus>();
            if status.active || preview_version(world).is_some() || launch.started > 1 {
                return Err("独立启动与旧预览重叠或重复启动".into());
            }
            if launch.active || launch.completed == 0 { return Ok(()); }
            if launch.started != 1 || launch.completed != 1 || launch.last_exit_code != Some(0)
                || !matches!(&launch.last_result, Some(Ok(())))
            {
                return Err(format!("独立启动没有成功返回：{launch:?}"));
            }
            preserve_author(world, plan)?;
            check_red(world)?;
            record(world, plan, "standalone_returned_to_red_draft")?;
            capture_report(world, plan);
        }
    }
    Ok(())
}
