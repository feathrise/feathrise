//! 工程导出专项验收：只在显式validation和本轮独占夹具中驱动原菜单、真实后台组包与独立运行。

mod driver;
mod evidence;
mod fixture;
mod package_evidence;
mod resources;
mod standalone;
mod custom;

pub(crate) use fixture::{run, run_owned_project, run_preview_version, verify_delivery};

use self::resources::{Phase, Plan, Scenario};
pub(crate) use self::resources::Completion;
use bevy::prelude::*;
use serde_json::{Value, json};
use std::{io::{Read, Write}, path::{Path, PathBuf}, time::Instant};

const OWNER_FILE: &str = ".export-validation-owner.json";
const PURPOSE: &str = "owned-project-folder-export";

pub(crate) fn install(app: &mut App, project: &crate::project::Project, _target: &Path) -> Result<Option<Completion>, String> {
    let Some(report) = std::env::var_os("FEATHRISE_EXPORT_VALIDATION_REPORT").map(PathBuf::from) else { return Ok(None); };
    if !report.is_absolute() || report.exists() { return Err("工程导出验收要求本轮未存在的绝对报告路径".into()); }
    if crate::embedded_viewport::validation::code_iteration_owner(&project.root)? != *project {
        return Err("工程导出验收的中性工程来源不一致".into());
    }
    let owner = read_json(&project.root.join(OWNER_FILE), 16 * 1024)?;
    let scenario = Scenario::from_environment()?;
    let assets = resources::asset_mode()?;
    if owner["schema"] != 1 || owner["purpose"] != PURPOSE || owner["project_id"] != project.id
        || owner["project_root"] != json!(project.root) || owner["report"] != json!(report)
        || owner["scenario"] != scenario.label() || owner["assets"] != json!(assets)
    { return Err("导出验收归属与当前工程或报告不一致，未安装自动操作".into()); }
    // 仅显式自建工程允许内部按钮驱动；保持真实窗口连续更新，不要求OS恰好把焦点交给它。
    app.insert_resource(bevy::winit::WinitSettings::continuous());
    let preview_version = crate::embedded_viewport::validation::roof::installed(app.world());
    if preview_version != (owner["preview_version"] == true) {
        return Err("导出与预览版本验收的作者归属不符".into());
    }
    if !preview_version {
        feathrise_editor_scene::standalone::embedded_validation::install(app);
    }
    let completion = Completion::new(project.clone(), report.clone());
    app.insert_resource(Plan {
        project: project.clone(), report, phase: Phase::OpenScene, changed: Instant::now(), frames: 0,
        pulse: None, baseline: None, receipt: None, proofs: Vec::new(), error: None,
        screenshot: None, scroll_baseline: None, writer: None, completion: completion.clone(), scenario, assets,
        feature_choice: owner["feature_choice"] == true,
        custom: (scenario == Scenario::CustomCancelRetry).then(|| custom::State::new(&project.root)),
    }).add_systems(Last, (driver::drive, driver::observe_lifecycle).chain());
    Ok(Some(completion))
}

/// F3 从同一作者首次切换场景开始取证，后续跳过普通导出再次打开场景的步骤。
pub(crate) fn record_preview_window(world: &mut World) -> Result<(), String> {
    world.try_resource_scope(|world, mut plan: Mut<Plan>| driver::record_window(world, &mut plan))
        .ok_or("预览版本未安装配套导出驱动")?
}

/// F3 在同一作者内直接沿用未保存的红屋顶。导出前不重新打开场景，也不额外创建立方体。
pub(crate) fn resume_preview_version(
    world: &mut World, saved: &feathrise_editor_scene::standalone::embedded_validation::AuthorProbe,
) -> Result<(), String> {
    let author = feathrise_editor_scene::standalone::embedded_validation::probe(world)?;
    let color = crate::embedded_viewport::validation::roof::check_red(world)?;
    let mut plan = world.get_resource_mut::<Plan>().ok_or("预览版本未安装配套导出驱动")?;
    // 灰色起点已在作者场景中排除用户编辑，旧模板的纯加载迁移仍保留真实脏位。
    if plan.phase != Phase::OpenScene || saved.undo_len != 0 || saved.redo_len != 0
        || !author.dirty || author.save_sequence != saved.save_sequence
    {
        return Err("导出接手前作者草稿或保存点已经变化".into());
    }
    plan.proofs.push(json!({"stage":"unsaved_author_draft_prepared","saved_author":saved,"author":author,
        "roof_rgb":color,"process_id":std::process::id()}));
    plan.baseline = Some(json!(author));
    plan.advance(Phase::OpenMenu);
    Ok(())
}

fn read_json(path: &Path, limit: usize) -> Result<Value, String> {
    let mut bytes = Vec::new();
    std::fs::File::open(path).map_err(|error| format!("验收证据不可读{}：{error}", path.display()))?
        .take(limit as u64 + 1).read_to_end(&mut bytes).map_err(|error| error.to_string())?;
    if bytes.len() > limit { return Err(format!("验收JSON超过{limit}字节预算")); }
    serde_json::from_slice(&bytes).map_err(|error| error.to_string())
}

fn write_new(path: &Path, bytes: &[u8]) -> Result<(), String> {
    std::fs::OpenOptions::new().write(true).create_new(true).open(path)
        .and_then(|mut file| file.write_all(bytes))
        .map_err(|error| format!("本轮证据不能独占写入{}：{error}", path.display()))
}
