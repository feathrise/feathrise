//! 角色姿势组与场景电梯的独占工程编排。作者、重开和游戏均使用独立进程。

#[path = "native_wall_line_validation.rs"]
mod wall_line;
#[path = "native_glb_tree_validation.rs"]
mod tree_pose;

use super::{author_window_command, fixture, read_author_screenshot, tail};
use crate::{
    build_process::{self, BuildControl},
    project, project_template,
};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

pub(crate) const ENABLE: &str = "FEATHRISE_ANIMATION_WORKSPACES_VALIDATION";
const OUTPUT: &str = "FEATHRISE_ANIMATION_WORKSPACES_PROBE_DIR";
const GAME_SDK: &str = "FEATHRISE_ANIMATION_WORKSPACES_SDK";
const GAME_DIR: &str = "FEATHRISE_ANIMATION_WORKSPACES_GAME_DIR";
pub(super) const SHARED_TIMELINE: &str = "FEATHRISE_SHARED_TIMELINE_VALIDATION";
pub(super) const GLB_TREE_POSE: &str = "FEATHRISE_GLB_TREE_POSE_VALIDATION";
const TREE_ASSET: &str = "scene/tree-character.glb";
const OWNER: &str = ".animation-workspaces-owner.json";
const SCENE: &str = "M1-SAMPLE";
const HERO: &str = "roles/nested/hero.glb";
const ELEVATOR: &str = "validation-elevator";

pub(crate) fn install(
    app: &mut bevy::prelude::App,
    project: &project::Project,
) -> Result<(), String> {
    let Some(output) = std::env::var_os(OUTPUT).map(PathBuf::from) else {
        return Ok(());
    };
    if !output.is_absolute() {
        return Err("动画工作区验收输出须是本轮的绝对路径".into());
    }
    let output = output.canonicalize().map_err(|error| error.to_string())?;
    let parent = output.parent().ok_or("验收输出缺少独占父目录")?;
    if read_json(&parent.join(OWNER))? != owner(project) || project.root.parent() != Some(parent) {
        return Err("动画工作区验收未确认本轮工程归属".into());
    }
    app.insert_resource(bevy::winit::WinitSettings::continuous());
    use feathrise_editor_scene::standalone::{
        install_pose_group_validation, install_scene_motion_validation,
    };
    let model = if std::env::var(GLB_TREE_POSE).as_deref() == Ok("1") { TREE_ASSET } else { HERO };
    match output.file_name().and_then(|name| name.to_str()) {
        Some("glb-tree") => feathrise_editor_scene::standalone::install_glb_tree_validation(
            app, output, project.context.asset_roots[0].join(TREE_ASSET),
            std::env::var(GLB_TREE_POSE).as_deref() == Ok("scene"),
        ),
        Some(stage @ ("pose-author" | "pose-reopen")) => {
            let reopen = stage == "pose-reopen";
            install_pose_group_validation(app, output, project.context.asset_roots[0].clone(), model, reopen)
        }
        Some("scene-author") => install_scene_motion_validation(app, output, false),
        Some("scene-reopen") => install_scene_motion_validation(app, output, true),
        _ => return Err("未知的动画工作区验收阶段".into()),
    }
    Ok(())
}

fn owner(project: &project::Project) -> Value {
    json!({"schema":1,"purpose":"owned-animation-workspaces","project_root":project.root,"project_id":project.id})
}

pub(super) fn run(
    work: &Path,
    repository: &Path,
    target: &Path,
    control: &BuildControl,
    steps: &mut Vec<Value>,
) -> Result<(), String> {
    let label = "独立工程 A";
    let shared_timeline_only = std::env::var(SHARED_TIMELINE).as_deref() == Ok("1");
    // 固定标签仍用于选择夹具内容，工程名用于辨认本工作树启动的窗口。
    let project_name = super::fixture_project_name(label);
    let root =
        project_template::create_with_control(&work.join(label), &project_name, repository, control)?;
    fixture::prepare(&root, label)?;
    let project = project::open(&root)?;
    let assets = &project.context.asset_roots[0];
    crate::project_browser_validation::fixture::prepare(assets)?;
    write_json(&work.join(OWNER), &owner(&project))?;
    let tree_pose = std::env::var(GLB_TREE_POSE).as_deref() == Ok("1");
    let save_from_scene = std::env::var(GLB_TREE_POSE).as_deref() == Ok("scene");
    let tree_baseline = if tree_pose || save_from_scene {
        let baseline = tree_pose::prepare(assets)?;
        let report = editor_stage(&project, work, target, control, "glb-tree", "glb-tree", steps)?;
        // 专项在场景中写源片段。普通跨入口对照仍要求源文件原字节不变。
        if save_from_scene {
            let disk = tree_pose::verify_scene_clip(assets, &baseline, &report)?;
            steps.push(json!({"stage":"scene_reference_clip_disk","passed":true,"disk":disk}));
            return Ok(());
        }
        let sha = verify_preview_source(&assets.join(TREE_ASSET), &baseline.model)?;
        steps.push(json!({"stage":"source_tree_model_unchanged","sha256":sha,"passed":true}));
        Some(baseline)
    } else {
        seed_elevator(assets, shared_timeline_only)?;
        None
    };
    // 共用真实电梯、时间轴和保存流程。可选夹具先把内置物体转成只有标准图元的普通网格。
    let standard = if shared_timeline_only && std::env::var("FEATHRISE_NATIVE_MESH_MATERIAL_VALIDATION").as_deref() == Ok("1") {
        let path = assets.join("scenes").join(SCENE).join("scene.glb");
        let source = feathrise_editor_animation_model::data::GlbStructure::from_bytes(
            &fs::read(&path).map_err(|e| e.to_string())?)?;
        let node = source.json()["nodes"].as_array().ok_or("缺少验收节点")?.iter()
            .position(|n| n["extras"]["feathrise_id"] == ELEVATOR).ok_or("缺少验收电梯")?;
        let doc = source.edit_surface_transaction(node, |_| Ok(true))?.ok_or("无法将验收电梯转为标准网格")?;
        fs::write(&path, doc.encode()?).map_err(|e| e.to_string())?;
        Some((node, doc.json()["materials"].clone()))
    } else { None };
    // 预览设置只属于会话；保留独占动作文件原字节供作者及重开进程结束后逐字节核对。
    let preview_source = if shared_timeline_only {
        Some(fs::read(assets.join("motions.glb")).map_err(|error| error.to_string())?)
    } else { None };

    if wall_line::enabled() {
        return wall_line::run(assets, &project, work, target, control, steps);
    }

    // 区域专项从带轨道的主场景开始，两个窗口分别执行绘制保存和独立重开。
    if std::env::var("FEATHRISE_MOTION_TRIGGER_VALIDATION").as_deref() == Ok("1") {
        use feathrise_editor_scene::standalone::scene_motion_validation::{
            prepare_unbound_clip, read_saved_trigger_regions,
        };
        let glb = assets.join("scenes").join(SCENE).join("scene.glb");
        let id = prepare_unbound_clip(&glb)?;
        let authored = editor_stage(&project, work, target, control, "scene-author", "scene-motion", steps)?;
        let reopened = editor_stage(&project, work, target, control, "scene-reopen", "scene-motion", steps)?;
        let disk = read_saved_trigger_regions(&glb, &id)?;
        let trigger = &authored["motion_trigger"];
        if authored["save_sequence"].as_u64().unwrap_or_default() == 0
            || reopened["reopened"] != true
            || trigger["clip_id"].as_str() != Some(id.as_str())
            || reopened["motion_trigger"] != *trigger
            || disk != json!([trigger["region"]])
        {
            return Err("窗口绘制、保存回执、磁盘与独立进程重开的触发区域未能对齐".into());
        }
        steps.push(json!({"stage":"saved_scene_animation_trigger","passed":true,"path":glb,"clip_id":id,"regions":disk}));
        return Ok(());
    }
    // 时间轴专项复用原场景作者及重开夹具，不为界面回归重新构建独立游戏。
    let pose = if shared_timeline_only { None } else {
        let pose = editor_stage(
            &project, work, target, control, "pose-author", "pose-group", steps,
        )?;
        let current = editor_stage(
            &project, work, target, control, "pose-reopen", "pose-group", steps,
        )?;
        let model = if tree_pose { TREE_ASSET } else { HERO };
        if pose["asset"] != model
            || pose["bones"] != 2
            || pose["history_cursor"] != 2
            || pose["viewport_pick_and_drag"] != true
            || current["reopened"] != true
            || ["asset", "clip", "clip_name", "bones", "time", "hips_translation", "arm_rotation"]
                .into_iter()
                .any(|field| pose[field] != current[field])
        {
            return Err("同帧姿势保存前后缺少两根骨骼及单次历史证据".into());
        }
        if let Some(baseline) = tree_baseline {
            let disk = tree_pose::verify(assets, &baseline, &pose)?;
            steps.push(json!({"stage":"saved_character_glb","passed":true,"disk":disk}));
            return Ok(());
        }
        Some(pose)
    };
    let motion = editor_stage(
        &project,
        work,
        target,
        control,
        "scene-author",
        "scene-motion",
        steps,
    )?;
    let source_after_author = preview_source.as_ref().map(|bytes|
        verify_preview_source(&assets.join("motions.glb"), bytes)).transpose()?;
    let current = editor_stage(
        &project,
        work,
        target,
        control,
        "scene-reopen",
        "scene-motion",
        steps,
    )?;
    if let Some(bytes) = &preview_source {
        let after_reopen = verify_preview_source(&assets.join("motions.glb"), bytes)?;
        steps.push(json!({"stage":"preview_source_unchanged","passed":true,"path":"motions.glb",
            "bytes":bytes.len(),"sha256_before":super::digest(bytes),"sha256_after_author":source_after_author,
            "sha256_after_reopen":after_reopen,"byte_equal":true}));
    }
    let glb = assets.join("scenes").join(SCENE).join("scene.glb");
    let channels = feathrise_editor_scene::standalone::scene_motion_validation::inspect_saved_glb(&glb, ELEVATOR)?;
    if let Some((index, materials)) = standard {
        let saved = feathrise_editor_animation_model::data::GlbStructure::from_bytes(
            &fs::read(&glb).map_err(|e| e.to_string())?)?;
        let node = &saved.json()["nodes"][index];
        if node["extras"]["feathrise_id"] != ELEVATOR || !node["mesh"].is_number()
            || node["extras"].get("feathrise_builtin").is_some() || !node["extras"]["feathrise_builtin_source"].is_string()
            || saved.json()["materials"] != materials {
            return Err("普通网格材质插帧改变了静态材质、节点身份或创建来源".into());
        }
        steps.push(json!({"stage":"standard_mesh_base_material","node":index,"passed":true}));
    }
    let primary_clip = channels["primary_clip_id"].as_str().filter(|id| !id.is_empty());
    let secondary_clip = channels["secondary_clip_id"].as_str().filter(|id| !id.is_empty());
    if motion["placement_id"] != ELEVATOR
        || current["placement_id"] != ELEVATOR
        || current["reopened"] != true
        || (shared_timeline_only && (motion["shared_timeline"]["passed"] != true
            || motion["shared_timeline"]["scene_view_retained"] != true
            || motion["shared_timeline"]["group_state_retained"] != true
            || motion["shared_timeline"]["shared_scene_tree"]["passed"] != true
            || motion["shared_timeline"]["capture_released_before_tab_switch"] != true
            || ["asset_without_active_scene", "shared_canvas_camera", "scene_controls", "asset_controls",
                "asset_sidebar_and_center_retained", "scene_unaffected_by_asset_controls", "shared_workspace_layout"]
                .into_iter().any(|key| motion["shared_timeline"]["shared_viewport"][key] != true)))
        || channels["position_keys"] != 3 || channels["rotation_keys"] != 3
        || primary_clip.is_none()
        || secondary_clip.is_none()
        || primary_clip == secondary_clip
        || ["primary_clip_id", "secondary_clip_id"].into_iter()
            .any(|key| motion[key] != channels[key] || current[key] != channels[key])
        || glb.with_file_name("motion.scene_motion.json").exists()
    {
        return Err("主场景 GLB 的轨道或片段 ID 缺少一致的保存和重开证据".into());
    }
    steps.push(json!({"stage":"main_scene_glb_animation","passed":true,"path":glb,"channels":channels}));
    if let Some(pose) = pose {
        let game = play(&project, work, target, control, &pose, &motion)?;
        steps.push(json!({"stage":"independent_game","passed":true,"report":game}));
    }
    Ok(())
}

fn verify_preview_source(path: &Path, expected: &[u8]) -> Result<String, String> {
    let actual = fs::read(path).map_err(|error| error.to_string())?;
    if actual.as_slice() != expected { return Err("单 GLB 预览改变了动作夹具的源文件字节".into()); }
    Ok(super::digest(&actual))
}

fn seed_elevator(assets: &Path, shared_timeline_only: bool) -> Result<(), String> {
    let path = assets
        .join("scenes")
        .join(SCENE)
        .join("placements.scene_placements.json");
    let mut document = read_json(&path)?;
    let records = document["placements"]
        .as_array_mut()
        .ok_or("缺少独占场景的摆放列表")?;
    if records.len() != 1 || records[0]["id"] != "sample-model" {
        return Err("独占场景的原有几何与已确认夹具不一致".into());
    }
    // 中性模型留给镜头辨识，被测电梯和骑乘角色使用无其他摆放的原点。
    records[0]["translation"][0] = json!(8.0);
    if shared_timeline_only {
        // 保留模型引用供镜头辨识；普通摆放才能成为无关键帧的第二个动画目标。
        records[0]["building_preset_id"] = Value::Null;
    }
    records.push(json!({
        "id":ELEVATOR, "asset_path":"",
        "asset_target":{"kind":"cuboid","size_mm":[3000,500,3000],"color_srgb":[100,146,187],
            "roughness_milli":700,"collision":true},
        "translation":[0.0,0.25,0.0],"yaw_degrees":0.0,"scale":[1.0,1.0,1.0],
        "editor":{"name":"验收电梯"},
    }));
    let placements = serde_json::from_value(document).map_err(|error| error.to_string())?;
    fixture::write_sample_scene_glb(assets, &placements, None)
}


fn editor_stage(
    project: &project::Project,
    work: &Path,
    target: &Path,
    control: &BuildControl,
    stage: &str,
    evidence: &str,
    steps: &mut Vec<Value>,
) -> Result<Value, String> {
    let directory = work.join(stage);
    let mut command = author_window_command(&project.root, target, &directory, true)?;
    command
        .env_remove("NEW_EDITOR_NATIVE_SMOKE_DIR")
        .env(OUTPUT, &directory);
    if evidence == "pose-group" && std::env::var(GLB_TREE_POSE).as_deref() == Ok("1") {
        command.env(GLB_TREE_POSE, "1");
    }
    if stage == "glb-tree" && std::env::var(GLB_TREE_POSE).as_deref() == Ok("scene") {
        command.env(GLB_TREE_POSE, "scene");
    }
    if evidence == "scene-motion" && std::env::var("FEATHRISE_MOTION_TRIGGER_VALIDATION").as_deref() == Ok("1") {
        command.env("FEATHRISE_MOTION_TRIGGER_VALIDATION", "1");
    }
    if evidence == "scene-motion" && wall_line::enabled() {
        command.env("FEATHRISE_WALL_LINE_VALIDATION", "1");
    }
    if evidence == "scene-motion" && std::env::var(SHARED_TIMELINE).as_deref() == Ok("1") {
        command.env(SHARED_TIMELINE, "1");
    }
    let child = build_process::run(&command, control, Some(Duration::from_secs(170)), tail)?;
    fs::write(
        directory.join("process.log"),
        format!("{}\n{}", child.stdout, child.stderr),
    )
    .map_err(|error| error.to_string())?;
    let report = read_json(&directory.join(format!("{evidence}.json")));
    if child.exit_code != 0 || report.is_err() {
        return Err(format!(
            "{stage} 退出 {}：{}\n{}",
            child.exit_code,
            report.map_or_else(|error| error, |value| value.to_string()),
            child.stderr
        ));
    }
    let report = report?;
    if report["passed"] != true {
        return Err(format!("{stage} 缺少成功回执：{report}"));
    }
    let filename = if wall_line::enabled() {
        "wall-line.png".to_owned()
    } else if evidence == "scene-motion"
        && std::env::var("FEATHRISE_MOTION_TRIGGER_VALIDATION").as_deref() == Ok("1") {
        "motion-trigger-region.png".to_owned()
    } else { format!("{evidence}.png") };
    let screenshot = read_author_screenshot(&directory.join(filename))?;
    steps.push(json!({"stage":stage,"passed":true,"report":report,"screenshot":screenshot}));
    Ok(report)
}

fn play(
    project: &project::Project,
    work: &Path,
    target: &Path,
    control: &BuildControl,
    pose: &Value,
    motion: &Value,
) -> Result<Value, String> {
    let sdk = std::env::var_os(GAME_SDK)
        .map(PathBuf::from)
        .ok_or("缺少本轮实现的本地 SDK 路径")?;
    let sdk = sdk.canonicalize().map_err(|error| error.to_string())?;
    let output = work.join("game");
    fs::create_dir(&output).map_err(|error| error.to_string())?;
    write_json(
        &output.join("expected.json"),
        &json!({"pose":pose,"motion":motion}),
    )?;
    prepare_game(project, &sdk)?;
    // 游戏探针只补齐新增依赖。沿用创建工程时的锁定版本，避免全量重解丢弃已撤回的兼容版本。
    // 单独指定输出锁，夹具放在编辑器构建目录下时也不会写入祖先配置的锁。
    let game_lock = output.join("Cargo.lock");
    fs::copy(project.root.join("Cargo.lock"), &game_lock)
        .map_err(|error| format!("无法复制本轮游戏工程锁文件：{error}"))?;
    let mut lock = Command::new(crate::native_play::cargo_program());
    lock.args(["fetch", "--offline"])
        .env("CARGO_RESOLVER_LOCKFILE_PATH", &game_lock)
        .current_dir(&project.root);
    let locked = build_process::run(&lock, control, Some(Duration::from_secs(120)), tail)?;
    if locked.exit_code != 0 {
        return Err(format!("独立游戏夹具锁定失败：{}", locked.stderr));
    }
    let mut command = Command::new(crate::native_play::cargo_program());
    command
        .args([
            "run",
            "--locked",
            "--offline",
            "--no-default-features",
            "--features",
            "validation",
        ])
        .current_dir(&project.root)
        .env("CARGO_TARGET_DIR", target)
        .env("CARGO_RESOLVER_LOCKFILE_PATH", &game_lock)
        .env("EDITOR_SAVED_PLAY", "1")
        .env("EDITOR_SAVED_PLAY_SCENE", SCENE)
        .env_remove("NEW_EDITOR_GAME_SMOKE_DIR")
        .env(GAME_DIR, &output);
    let game = build_process::run(&command, control, Some(Duration::from_secs(1900)), tail)?;
    fs::write(
        output.join("process.log"),
        format!("{}\n{}", game.stdout, game.stderr),
    )
    .map_err(|error| error.to_string())?;
    let report = read_json(&output.join("game-motion.json"));
    if game.exit_code != 0 {
        return Err(format!(
            "独立游戏验收退出 {}：{}\n{}",
            game.exit_code,
            report.map_or_else(|error| error, |value| value.to_string()),
            game.stderr
        ));
    }
    let mut report = report?;
    if report["passed"] != true
        || report["animation"]["sampled_both_bones"] != true
        || report["platform"]["id"] != ELEVATOR
        || report["platform"]["up_and_down_with_rider"] != true
        || report["platform"]["jumped_off"] != true
        || report["platform"]["rotation_reached"] != true
    {
        return Err(format!("游戏未完整采用动画与可载人电梯：{report}"));
    }
    report["screenshot"] = read_author_screenshot(&output.join("game-motion.png"))?;
    Ok(report)
}

fn prepare_game(project: &project::Project, sdk: &Path) -> Result<(), String> {
    if !sdk.join("crates/feathrise_scene/Cargo.toml").is_file() || !sdk.join("Cargo.toml").is_file()
    {
        return Err("动画工作区验收须指向实现本轮电梯的 SDK 源码".into());
    }
    // 只有本轮生成的游戏增加观测插件与本地 SDK 绑定，公开模板及其锁不参与改写。
    let source = fs::read_to_string(&project.manifest).map_err(|error| error.to_string())?;
    let mut manifest: toml::Value = toml::from_str(&source).map_err(|error| error.to_string())?;
    let deps = manifest
        .get_mut("dependencies")
        .and_then(toml::Value::as_table_mut)
        .ok_or("本轮生成的游戏缺少依赖表")?;
    let runtime = deps
        .get_mut("feathrise_runtime")
        .and_then(toml::Value::as_table_mut)
        .ok_or("本轮生成的游戏缺少 SDK 依赖")?;
    for key in ["git", "rev", "tag", "branch", "version"] {
        runtime.remove(key);
    }
    runtime.insert("path".into(), sdk.to_string_lossy().into_owned().into());
    for (name, version) in [
        ("avian3d", "=0.8.0"),
        ("bevy-tnua", "=0.33.2"),
        ("bevy-tnua-avian3d", "=0.13.1"),
        ("serde_json", "1"),
    ] {
        deps.insert(name.into(), version.into());
    }
    let mut scene = toml::map::Map::new();
    scene.insert(
        "path".into(),
        sdk.join("crates/feathrise_scene")
            .to_string_lossy()
            .into_owned()
            .into(),
    );
    deps.insert("feathrise_scene".into(), toml::Value::Table(scene));
    fs::write(
        &project.manifest,
        toml::to_string_pretty(&manifest).map_err(|error| error.to_string())?,
    )
    .map_err(|error| error.to_string())?;
    let entry = project.root.join("src/main.rs");
    let generated = fs::read_to_string(&entry).map_err(|error| error.to_string())?;
    let original = "controller::ProjectScenePlugin { view },";
    if generated.matches(original).count() != 1 {
        return Err("本轮模板入口变更，无法安全安装游戏验收插件".into());
    }
    let generated = generated.replacen(
        original,
        "animation_workspaces_probe::ProbePlugin { view },",
        1,
    );
    fs::write(
        &entry,
        format!("{generated}\nmod animation_workspaces_probe;\n"),
    )
    .map_err(|error| error.to_string())?;
    fs::write(
        project.root.join("src/animation_workspaces_probe.rs"),
        include_str!("../tests/fixtures/animation_workspaces_game.rs"),
    )
    .map_err(|error| error.to_string())
}

fn read_json(path: &Path) -> Result<Value, String> {
    let bytes = fs::read(path).map_err(|error| format!("无法读取 {}：{error}", path.display()))?;
    serde_json::from_slice(&bytes).map_err(|error| error.to_string())
}

fn write_json(path: &Path, value: &Value) -> Result<(), String> {
    fs::write(
        path,
        serde_json::to_vec_pretty(value).map_err(|error| error.to_string())?,
    )
    .map_err(|error| error.to_string())
}
