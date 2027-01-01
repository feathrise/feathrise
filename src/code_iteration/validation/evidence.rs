//! 真实子进程组件、GPU与作者快照的有界取证；文件检查和PNG写入全部使用唯一后台槽。

use super::resources::Plan;
use crate::embedded_viewport::{EmbeddedStatus, validation as embedded};
use bevy::{prelude::*, render::view::screenshot::{Screenshot, ScreenshotCaptured}, tasks::{IoTaskPool, futures::check_ready}};
use feathrise_editor_scene::standalone::{self, embedded_validation as author};
use serde_json::{Value, json};
use std::{fs, io::Read, time::{Duration, Instant}};

pub(super) fn author_state(world: &mut World) -> Result<Value, String> {
    let presentation = serde_json::to_value(author::presentation_probe(world)?).map_err(|error| error.to_string())?;
    let documents = standalone::source_location_probe(world).map(|probe| probe["documents"].clone()).unwrap_or(json!([]));
    let geometry = world.resource::<crate::viewport_mode::ViewportGeometry>();
    Ok(json!({"author":author::probe(world)?,"presentation":presentation,"documents":documents,
        "physical_rect":geometry.rect,"excluded_rects":geometry.excluded_rects,"excluded_shapes":geometry.excluded_shapes}))
}

/// 编译诊断和源码页会改变中央布局、渲染尺寸与相机激活状态。只剔除这些呈现差异，
/// 单独保留原文档和地图历史、相机实体与姿态、选区。每次应用前后的全布局比较仍由 preserved 负责。
pub(super) fn original_content(world: &mut World) -> Result<Value, String> {
    let mut state = author_state(world)?;
    let note = state["documents"].as_array().and_then(|rows| rows.iter()
        .find(|row| row["path"] == super::driver::NOTE)).ok_or("作者文本草稿已丢失")?;
    let note = note.clone();
    let presentation = &mut state["presentation"];
    presentation["camera"].as_object_mut().ok_or("未找到作者相机")?.remove("active");
    presentation["navigation"].as_object_mut().ok_or("未找到作者导航姿态")?.remove("render_size");
    Ok(json!({"camera":presentation["camera"], "navigation":presentation["navigation"],
        "selection":presentation["selection"], "note":note, "scene":state["author"]}))
}

pub(super) fn current_snapshot(world: &World) -> bool {
    use feathrise_editor_embedded_preview::embedded_snapshot::{self, EmbeddedSnapshotState};
    embedded_snapshot::ready_is_current(world) && world.resource::<EmbeddedSnapshotState>().ready.as_ref()
        .is_some_and(|snapshot| world.resource::<EmbeddedStatus>().applied_revision >= snapshot.author_revision)
}

pub(super) fn preserved(world: &mut World, baseline: &Value) -> Result<(), String> {
    let actual = author_state(world)?;
    for field in ["author", "documents", "physical_rect", "excluded_rects", "excluded_shapes"] {
        if actual[field] != baseline[field] { return Err(format!("应用新代码改变了作者{field}：before={} actual={}", baseline[field], actual[field])); }
    }
    for field in ["roots", "headers", "layout", "camera", "navigation", "selection", "panes"] {
        if actual["presentation"][field] != baseline["presentation"][field] {
            return Err(format!("应用新代码没有恢复作者{field}：before={} actual={}", baseline["presentation"][field], actual["presentation"][field]));
        }
    }
    Ok(())
}

pub(super) fn current_gpu(game: &Value, status: &EmbeddedStatus) -> bool {
    game["pid"] == status.pid && game["world_id"] == status.world_id
        && game["revision"] == status.applied_revision && game["patch_epoch"] == status.patch_epoch
        && game["mode"] == if status.playing { "playing" } else { "editing" }
}

#[test]
fn gpu_completion_is_bound_to_the_live_revision_mode_and_epoch() {
    let status = EmbeddedStatus { pid: 51, world_id: 32, applied_revision: 4, patch_epoch: 2, ..default() };
    let game = json!({"pid":51,"world_id":32,"revision":4,"patch_epoch":2,"mode":"editing"});
    assert!(current_gpu(&game, &status));
    for (field, wrong) in [("pid", json!(50)), ("world_id", json!(2)), ("revision", json!(3)),
        ("patch_epoch", json!(1)), ("mode", json!("playing"))] {
        let mut stale = game.clone();
        stale[field] = wrong;
        assert!(!current_gpu(&stale, &status), "{field}");
    }
}

pub(super) fn capture(world: &mut World, plan: &mut Plan, speed: f64) -> Result<Option<Value>, String> {
    let status = world.resource::<EmbeddedStatus>();
    if !status.ready || status.playing || !current_snapshot(world) { return Ok(None); }
    let key = (status.pid, status.world_id, status.applied_revision, status.patch_epoch);
    if plan.evidence_key != Some(key) {
        if let Some(task) = &mut plan.evidence_task {
            if check_ready(task).is_none() { return Ok(None); }
            plan.evidence_task = None; // 旧身份的成功或失败都不得混入当前采样。
        }
        plan.evidence_key = Some(key);
        plan.evidence = None;
    }
    if let Some(result) = plan.evidence_task.as_mut().and_then(check_ready) {
        plan.evidence_task = None;
        plan.evidence = result?;
        plan.retry = Instant::now() + Duration::from_millis(150);
    }
    if let Some(value) = &plan.evidence {
        if !current_gpu(&value["game"], status) { plan.evidence = None; return Ok(None); }
        if value["runtime"]["pid"] == key.0 && value["runtime"]["world_id"] == key.1
            && value["runtime"]["revision"] == key.2 && value["runtime"]["walk_speed"].as_f64() == Some(speed)
        { return Ok(Some(value.clone())); }
        return Err(format!("真实FreeCamera组件不是本次采用的速度{speed}：{}", value["runtime"]));
    }
    if plan.evidence_task.is_some() || Instant::now() < plan.retry { return Ok(None); }
    let geometry = world.resource::<crate::viewport_mode::ViewportGeometry>().clone();
    let expected = serde_json::to_value(author::probe(world)?).map_err(|error| error.to_string())?;
    let directory = plan.directory.clone();
    plan.evidence_task = Some(IoTaskPool::get().spawn(async move {
        let Some(mut evidence) = embedded::code_iteration_capture(&directory.join("game"), key.0, key.2, 0, &expected, &geometry)? else { return Ok(None); };
        if evidence["game"]["world_id"] != key.1 { return Err("运行实例GPU证据来自不同World".into()); }
        if evidence["game"]["patch_epoch"] != key.3 { return Ok(None); }
        let runtime = runtime_path(&directory, key);
        let Some(proof) = runtime_sample(&runtime, key)? else { return Ok(None); };
        evidence["runtime"] = proof;
        evidence["runtime_file"] = json!(runtime);
        Ok(Some(evidence))
    }));
    Ok(None)
}

fn runtime_path(directory: &std::path::Path, key: (u32, u64, u64, u64)) -> std::path::PathBuf {
    directory.join("runtime").join(format!("{}-{}-{}.json", key.0, key.1, key.2))
}

fn runtime_sample(runtime: &std::path::Path, key: (u32, u64, u64, u64)) -> Result<Option<Value>, String> {
    let file = match fs::File::open(runtime) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    let mut bytes = Vec::new();
    file.take(8193).read_to_end(&mut bytes).map_err(|error| error.to_string())?;
    if bytes.len() > 8192 { return Err("实际组件取证超过8KiB预算".into()); }
    let Ok(proof) = serde_json::from_slice::<Value>(&bytes) else { return Ok(None); };
    if proof["source"] != "actual-primary-scene-FreeCamera-component"
        || proof["pid"] != key.0 || proof["world_id"] != key.1 || proof["revision"] != key.2
        || proof["entity"].as_u64().is_none()
    { return Err("实际相机组件取证与运行实例/World/修订不一致".into()); }
    Ok(Some(proof))
}

/// 失败或撤下不会触发新截图。以事后首读为界，等同一实例再次发布实际行为，不能沿用原帧。
pub(super) fn resample(world: &World, plan: &mut Plan, behavior: f64) -> Result<Option<Value>, String> {
    let status = world.resource::<EmbeddedStatus>();
    if !status.ready || status.playing { return Ok(None); }
    let key = (status.pid, status.world_id, status.applied_revision, status.patch_epoch);
    if plan.resample.is_none() {
        plan.evidence = None;
        plan.evidence_key = Some(key);
        plan.resample = Some((status.frames, Value::Null, None));
    }
    if plan.evidence_key != Some(key) { return Err("运行复采期间实例、修订或采用代次发生变化".into()); }
    if let Some(result) = plan.evidence_task.as_mut().and_then(check_ready) {
        plan.evidence_task = None;
        plan.retry = Instant::now() + Duration::from_millis(150);
        let Some(sample) = result? else { return Ok(None); };
        let (frame, first, intermediate) = plan.resample.as_mut().unwrap();
        if sample["walk_speed"].as_f64() != Some(12.) || sample["behavior"].as_f64() != Some(behavior) {
            return Err(format!("原有效行为应为 {behavior}，实际为 {sample}"));
        }
        let time = sample["sample_ms"].as_u64().ok_or("缺少实际运行取样时间")?;
        if first.is_null() { *first = sample; return Ok(None); }
        if sample["entity"] != first["entity"] { return Err("复采期间相机实体改变".into()); }
        // 单槽至多有一件事件前取样、事件后才写完的文件，故再跨一次不同的真实运行时间。
        if intermediate.is_none() && Some(time) > first["sample_ms"].as_u64() { *intermediate = Some(time); }
        if status.frames > *frame && intermediate.is_some_and(|next| time > next) {
            let proof = json!({"event_frame":frame,"new_frame":status.frames,"epoch":key.3,
                "first":first,"intermediate_ms":intermediate,"confirmed":sample});
            plan.resample = None;
            return Ok(Some(proof));
        }
    }
    if plan.evidence_task.is_none() && Instant::now() >= plan.retry {
        let path = runtime_path(&plan.directory, key);
        plan.evidence_task = Some(IoTaskPool::get().spawn(async move { runtime_sample(&path, key) }));
    }
    Ok(None)
}

pub(super) fn screenshot(world: &mut World, plan: &mut Plan, name: &str) -> Result<bool, String> {
    if plan.screenshot_name.as_deref() == Some(name) && plan.screenshot.is_none() { return Ok(true); }
    if let Some(receiver) = &plan.screenshot {
        match receiver.try_recv() {
            Ok(result) => { result?; plan.screenshot = None; return Ok(true); }
            Err(async_channel::TryRecvError::Closed) => return Err("作者GPU截图任务未返回结果".into()),
            Err(async_channel::TryRecvError::Empty) => return Ok(false),
        }
    }
    let path = plan.directory.join(name);
    let (sender, receiver) = async_channel::bounded(1);
    plan.screenshot = Some(receiver);
    plan.screenshot_name = Some(name.into());
    world.spawn(Screenshot::primary_window()).observe(move |captured: On<ScreenshotCaptured>| {
        let image = captured.image.clone();
        let path = path.clone();
        let sender = sender.clone();
        IoTaskPool::get().spawn(async move {
            let result = image.try_into_dynamic().map_err(|error| error.to_string())
                .and_then(|image| image.to_rgb8().save(path).map_err(|error| error.to_string()));
            let _ = sender.try_send(result);
        }).detach();
    });
    Ok(false)
}
