//! 不同World首版的自有工程窗口验收；只在显式--native-report时运行，不操作作者工程或桌面输入。
#[path = "native_author_tools_validation.rs"]
mod author_tools;
#[cfg(windows)]
#[path = "native_character_validation.rs"]
mod character;
#[cfg(windows)]
#[path = "native_animation_workspaces.rs"]
pub(crate) mod animation_workspaces;
#[path = "native_boundary_validation.rs"]
mod boundary;
#[path = "native_validation_fixture.rs"]
mod fixture;
mod placement_copy;
#[cfg(windows)]
#[path = "native_save_list.rs"]
pub(crate) mod save_list;
#[cfg(windows)]
pub(crate) mod save_safety;
#[path = "native_validation_history.rs"]
mod history;
#[cfg(windows)]
#[path = "native_material_import.rs"]
mod material_import;
#[path = "native_validation_geometry.rs"]
mod geometry;
#[cfg(windows)]
#[path = "native_validation_blender.rs"]
mod blender;
#[cfg(windows)]
#[path = "native_validation_scene_mesh.rs"]
mod scene_mesh;
#[path = "native_validation_environment.rs"]
mod environment;
#[cfg(windows)]
#[path = "native_grass_preset_validation.rs"]
pub(crate) mod grass_preset;
pub(crate) use environment::{fixture_project_name, isolate_author_command};
pub(crate) use fixture::seed_sample_assets;
use crate::{
    build_process::{self, BuildControl},
    project, project_template,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

pub(crate) const CLOSE_SCENE_MANIFEST_PATH: &str = "scenes/M1-SAMPLE/scene.scene_manifest.json";
pub(crate) const SCENE_BEFORE_CLOSE_FILENAME: &str = "map-before-close.json";
const SCENE_TREE_STARTUP: &str = "FEATHRISE_SCENE_TREE_STARTUP_VALIDATION";
const SCENE_RIG_DIR: &str = "FEATHRISE_SCENE_RIG_VALIDATION_DIR";
const SCENE_TREE_REOPEN: &str = "FEATHRISE_SCENE_TREE_REOPEN_VALIDATION";
const SCENE_MESH_STRESS: &str = "FEATHRISE_SCENE_MESH_STRESS";
const STRESS_INSTANCES: usize = 100;
pub(crate) const SCENE_MESH_DENSE_SOURCE: &str = "FEATHRISE_SCENE_MESH_DENSE_SOURCE";
#[cfg(windows)]
const SCENE_MESH_RELOAD_VALIDATION: &str = "FEATHRISE_SCENE_MESH_RELOAD_VALIDATION";
const SCENE_TREE_RECT_LIGHT: &str = "rect-light";
pub(crate) const SCENE_TREE_WIND_ZONE: &str = "wind-zone";

pub(crate) fn scene_tree_validation_mode() -> Option<String> {
    std::env::var(SCENE_TREE_STARTUP).ok()
        .filter(|mode| matches!(mode.as_str(), "1" | "loose" | "materials" | "lights" | "environment" | "follow" | placement_copy::MODE | "history" | SCENE_TREE_RECT_LIGHT | SCENE_TREE_WIND_ZONE | "air-wall" | "mesh-drag" | "mesh-drag-save" | "mesh-subdivision")
            || is_scene_tree_mesh_mode(mode) || is_scene_tree_glb_mode(mode))
}

fn is_scene_tree_mesh_mode(mode: &str) -> bool {
    matches!(mode, "mesh" | "mesh-single" | "mesh-recipe" | "main-mesh" | "mesh-dense" | "mesh-blender")
}

fn is_scene_tree_glb_mode(mode: &str) -> bool {
    matches!(mode, "glb" | "skinned-glb" | "glb-roundtrip")
}

fn uses_scene_tree_fixture() -> bool {
    scene_tree_validation_mode().is_some()
}

pub(crate) fn scene_mesh_stress(mode: &str) -> bool {
    mode == "mesh" && std::env::var(SCENE_MESH_STRESS).as_deref() == Ok("1")
}

pub(crate) fn expects_saved_scene_reopened() -> bool {
    if std::env::var("FEATHRISE_PLANE_VALIDATION").as_deref() == Ok("surface") {
        // 重开时等待物理世界就绪，再核对内嵌网格的实际射线命中。
        return std::env::var("NEW_EDITOR_NATIVE_SMOKE_SAVE").as_deref() != Ok("1");
    }
    scene_tree_validation_mode().is_some_and(|mode| is_scene_tree_glb_mode(&mode) || is_scene_tree_mesh_mode(&mode)
        || matches!(mode.as_str(), "loose" | "materials" | "environment" | "follow" | placement_copy::MODE | "history" | SCENE_TREE_RECT_LIGHT | SCENE_TREE_WIND_ZONE | "air-wall" | "mesh-drag" | "mesh-drag-save" | "mesh-subdivision"))
        && std::env::var(SCENE_TREE_REOPEN).as_deref() == Ok("1")
}
pub(crate) const ANIMATION_EDIT_VALIDATION: &str = "FEATHRISE_ANIMATION_EDIT_VALIDATION";

/// 同窗口验收复用相同中性资产，父级独占标记和新空骨架仍由夹具内部严格核验。
pub(crate) fn prepare_workspace_fixture(root: &Path, label: &str) -> Result<(), String> {
    fixture::prepare(root, label)
}

pub(crate) fn prepare_cinematic_workspace_fixture(root: &Path, label: &str) -> Result<String, String> {
    fixture::prepare(root, label)?;
    let assets = root.join("assets");
    let mut placements = fixture::read_sample_placements(&assets)?;
    let (bytes, clip) = feathrise_editor_scene::standalone::seed_cinematic_animation(
        &mut placements, fixture::SAMPLE_SCENE_GLB,
    )?;
    fixture::write_sample_scene_glb(&assets, &placements, Some(&bytes))?;
    Ok(clip)
}

/// 调用方先核验夹具归属。需要 DX 的专项用工程共享配置声明前提。
#[cfg(windows)]
pub(crate) fn seed_dx_launch_for_fixture(project: &crate::project::Project) -> Result<(), String> {
    use std::io::Write;
    let launch = project.context.ensure_launch_settings_file()?;
    fs::OpenOptions::new().write(true).create_new(true).open(launch)
        .and_then(|mut file| file.write_all(br#"{"format":1,"backend":"dx"}"#))
        .map_err(|error| format!("不能为自有夹具创建 DX 启动预设：{error}"))
}

// 此历史专项包含Win32工程子窗口对比，Unix实现不能据此冒充已通过双视口验收。
#[cfg(windows)]
pub(crate) fn run(target: PathBuf, report: PathBuf) -> Result<(), String> {
    let report = if report.is_absolute() {
        report
    } else {
        std::env::current_dir()
            .map_err(|e| e.to_string())?
            .join(report)
    };
    if report.exists() {
        return Err("验收报告已存在，请为新一轮选择不同文件名；历史证据不覆盖".into());
    }
    let parent = report.parent().ok_or("验收报告缺少父目录")?;
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let work = report.with_extension("work");
    fs::create_dir(&work).map_err(|e| format!("验收自有目录不可创建（不会覆盖既有工程）：{e}"))?;
    let work = work.canonicalize().map_err(|e| e.to_string())?;
    // 夹具只改本轮create_dir独占的工程；显式租约不能由正常新建工程或作者目录隐式获得。
    {
        use std::io::Write;
        let mut owner = fs::OpenOptions::new().write(true).create_new(true)
            .open(work.join(".feathrise-native-validation-owner.json"))
            .map_err(|error| format!("无法独占标记验收目录：{error}"))?;
        owner.write_all(&serde_json::to_vec_pretty(&json!({
            "schema":1,"purpose":"ordinary-author-boundary-validation","work_root":work
        })).map_err(|error| error.to_string())?).map_err(|error| error.to_string())?;
    }
    let repository = crate::project_template_root()
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let control = BuildControl::default();
    if matches!(std::env::var("FEATHRISE_CHARACTER_VALIDATION").as_deref(), Ok("1" | "humanoid" | "motion" | "outfit" | "collections")) {
        return character::run(&work, &repository, &target, &report);
    }
    let before = protected_files(&repository)?;
    let started = Instant::now();
    let scene_tree_mode = scene_tree_validation_mode();
    let scene_tree_startup = scene_tree_mode.is_some();
    let scene_tree_glb = scene_tree_mode.as_deref().is_some_and(is_scene_tree_glb_mode);
    let scene_tree_rect_light = scene_tree_mode.as_deref() == Some(SCENE_TREE_RECT_LIGHT);
    let scene_tree_wind_zone = scene_tree_mode.as_deref() == Some(SCENE_TREE_WIND_ZONE);
    let animation_edit = std::env::var(ANIMATION_EDIT_VALIDATION).as_deref() == Ok("1");
    let animation_workspaces = std::env::var(animation_workspaces::ENABLE).as_deref() == Ok("1");
    let glb_tree_pose = animation_workspaces && std::env::var(animation_workspaces::GLB_TREE_POSE).as_deref() == Ok("1");
    let scene_clip = animation_workspaces && std::env::var(animation_workspaces::GLB_TREE_POSE).as_deref() == Ok("scene");
    let motion_triggers = animation_workspaces && std::env::var("FEATHRISE_MOTION_TRIGGER_VALIDATION").as_deref() == Ok("1");
    let wall_line = animation_workspaces && std::env::var("FEATHRISE_WALL_LINE_VALIDATION").as_deref() == Ok("1");
    let shared_timeline = animation_workspaces && !wall_line && !motion_triggers
        && std::env::var(animation_workspaces::SHARED_TIMELINE).as_deref() == Ok("1");
    let export_lifecycle = std::env::var_os("FEATHRISE_NATIVE_EXPORT").as_deref() == Some(std::ffi::OsStr::new("1"));
    let blender_mesh = std::env::var("FEATHRISE_BLENDER_MESH_VALIDATION").as_deref() == Ok("1");
    let plane_surface = std::env::var("FEATHRISE_PLANE_VALIDATION").as_deref() == Ok("surface");
    // 两个网格专项保留场景保存、F12 和重开。地形、河流、建筑及动画由完整作者验收独立操作。
    let mesh_roundtrip = blender_mesh || plane_surface;
    let water_preset = std::env::var(feathrise_editor_scene::standalone::WATER_PRESET_VALIDATION).as_deref() == Ok("1");
    let grass_preset = std::env::var(grass_preset::SCENARIO).as_deref() == Ok("1");
    let model_preset = std::env::var(grass_preset::MESH_SCENARIO).as_deref() == Ok("1");
    let layer_mode = std::env::var(grass_preset::LAYER_SCENARIO);
    let batch_preset = layer_mode.as_deref() == Ok("batch");
    let layer_preset = matches!(layer_mode.as_deref(), Ok("1" | "batch"));
    let material_fill = std::env::var(grass_preset::FILL_SCENARIO).as_deref() == Ok("1");
    let safety = std::env::var(save_safety::MODE).ok();
    let mut steps = Vec::new();
    let save_list = std::env::var(save_list::ENABLE).as_deref() == Ok("1");
    let result = (|| -> Result<(), String> {
        if save_list {
            return save_list::run(&work, &repository, &target, &control, &mut steps);
        }
        if let Some(mode) = safety.as_deref() {
            return save_safety::run(&work, &repository, &target, &control, &mut steps, mode);
        }
        if water_preset || material_fill || layer_preset || grass_preset || model_preset {
            let scenario = if water_preset { grass_preset::Scenario::Water }
                else if material_fill { grass_preset::Scenario::MaterialFill }
                else if layer_preset { grass_preset::Scenario::Layer { batch: batch_preset } }
                else if model_preset { grass_preset::Scenario::Mesh }
                else { grass_preset::Scenario::Grass };
            return grass_preset::run(&work, &repository, &target, &control, &mut steps, scenario);
        }
        if animation_workspaces {
            return animation_workspaces::run(&work, &repository, &target, &control, &mut steps);
        }
        if animation_edit {
            return run_animation_edit(&work, &repository, &target, &control, &mut steps);
        }
        if let Some(mode) = scene_tree_mode.as_deref() {
            return run_scene_tree_startup(&work, &repository, &target, &control, &mut steps, mode);
        }
        // 旧分离管理器已随原型归档。本轮只验证当前作者实例和保存后普通游戏，
        // 不再以历史管理器的截图冒充正式同窗口工程管理验收。
        let mut roots = Vec::new();
        let validation_name = std::env::var("FEATHRISE_VALIDATION_PROJECT_NAME").ok();
        for (label, suffix) in [("独立工程 A", "A"), ("独立工程 B", "B")] {
            // 双工程保留各自的名称后缀，方便用窗口标题确认本轮夹具。
            let name = validation_name
                .as_ref()
                .map_or_else(|| label.to_owned(), |name| format!("{name}-{suffix}"));
            let root = project_template::create_with_control(
                &work.join(label),
                &name,
                &repository,
                &control,
            )?;
            fixture::prepare(&root, label)?;
            roots.push(root);
        }
        steps.push(json!({"stage":"create_empty_projects_and_install_owned_neutral_fixtures","passed":true,"roots":roots,"default_template_contains_sample_content":false}));
        for (index, root) in roots.iter().enumerate() {
            // A/B来源由真实工程根、资产根、场景和保存后的实例证明，不再制造原RPG开局文件。
            let dependencies = boundary::verify(root, &control)?;
            steps.push(json!({"stage":"production_template_dependency_boundary","index":index,"passed":true,"report":dependencies}));
        }
        let recovery_project = project::open(&roots[0])?;
        // 平面专项使用同一保存、失败恢复和 F12 流程。专业动画、河流和建筑另由整套验收驱动。
        // 关闭和保存冲突验收也要用到这里创建的独占文本。
        author_tools::prepare(&roots[0])?;
        write_author_fixture_owner(&recovery_project)?;
        let mut saved_edit = None;
        let mut saved_presets = None;
        // A真实编辑保存/工程运行，B独立来源，再重开A核对保存后的新对象仍由原作者视口还原。
        for (index, root) in roots.iter().chain(std::iter::once(&roots[0])).enumerate() {
            let output = work.join(format!("editor-{}", index + 1));
            let mut command = author_window_command(root, &target, &output, false)?;
            if index == 0 {
                command
                    .env("NEW_EDITOR_NATIVE_SMOKE_PLAY", "1")
                    .env("NEW_EDITOR_NATIVE_SMOKE_SAVE", "1")
                    .env("NEW_EDITOR_NATIVE_SMOKE_AUTHORING", "1")
                    .env("NEW_EDITOR_NATIVE_SMOKE_RECOVERY", "1")
                    .env("NEW_EDITOR_NATIVE_SMOKE_CLOSE", "1")
                    .env("NEW_EDITOR_NATIVE_SMOKE_SCENE_TOOLS", "1")
                    .env("NEW_EDITOR_GAME_SMOKE_DIR", work.join("game-f12"));
                if !mesh_roundtrip { command.env("NEW_EDITOR_NATIVE_SMOKE_AUTHOR_TOOLS", "1"); }
            }
            let (project, observed) = run_author_window(&command, &control, root, &output)?;
            if index == 0 {
                let presets = &observed["preset_authoring"];
                verify_preset_edits(presets)?;
                let recovery = &observed["saved_play_recovery"]["Ok"];
                if recovery["schema"] != 2 || recovery["scope"] != "ordinary_surface_session_and_existing_scene_history_metadata" {
                    return Err("失败恢复报告不是当前普通作者范围，旧领域报告不能计为通过".into());
                }
                for field in [
                    "complete",
                    "failure_observed",
                    "descriptor_restored",
                    "same_world_marker",
                    "original_save_proof_preserved",
                    "scene_history_metadata_preserved",
                    "surface_session_preserved",
                    "owner_marker_checked",
                ] {
                    if recovery[field] != true {
                        return Err(format!("F12失败恢复缺少真实回执：{field}，{recovery}"));
                    }
                }
                let close: Value = serde_json::from_slice(
                    &fs::read(output.join("project-close.json"))
                        .map_err(|error| format!("缺少关闭工程回执 project-close.json：{error}"))?,
                )
                .map_err(|error| error.to_string())?;
                if close["schema"] != 3 || close["scope"] != "ordinary_document_close_cancel_conflict_retry" {
                    return Err("关闭报告未验证当前普通文本的真实冲突和重试".into());
                }
                for field in [
                    "passed",
                    "cancel_kept_same_world_and_dirty_draft",
                    "clean_prompt_waited_without_choice_and_cancel_kept_same_world",
                    "injected_save_failure_kept_draft",
                    "retry_used_original_document_writer",
                    "save_completed_before_app_exit",
                    "app_run_returned",
                ] {
                    if close[field] != true {
                        return Err(format!("工程关闭流程缺少真实回执：{field}，{close}"));
                    }
                }
                let manifest = project.context.asset_roots[0].join(CLOSE_SCENE_MANIFEST_PATH);
                let saved: feathrise_scene_content::SceneManifestAsset = serde_json::from_slice(
                    &fs::read(&manifest).map_err(|error| error.to_string())?,
                ).map_err(|error| error.to_string())?;
                if saved.environment.skybox_yaw_degrees != feathrise_editor_scene::standalone::validation_fixture::CLOSE_SCENE_SKYBOX_YAW
                    || close["scene_save_sequence_after"].as_u64().zip(close["scene_save_sequence_before"].as_u64())
                        .is_none_or(|(after, before)| after != before.wrapping_add(1)) {
                    return Err("退出保存未完整写入界面标记已清零的场景环境草稿".into());
                }
                steps.push(json!({"stage":"project_close_cancel_failure_retry_and_save","passed":true,"report":close}));
                saved_presets = Some(presets.clone());
                let proof = &observed["author_save"];
                let project = project::open(root)?;
                if proof["complete"] != true
                    || proof["draft_clean"] != true
                    || proof["handoff_complete"] != true
                    || !proof["error"].is_null()
                    || proof["source_project_root"] != json!(project.root)
                    || proof["source_asset_root"] != json!(project.context.asset_roots[0])
                    || proof["successful_save_sequence"] == proof["original_save_sequence"]
                    || proof["final_save_sequence_before"].as_u64().is_none()
                    || proof["successful_save_sequence"] == proof["final_save_sequence_before"]
                {
                    return Err(format!("原作者真实编辑保存缺少完整成功回执：{proof}"));
                }
                verify_subdivision(&output, proof)?;
                verify_model_lod_preview(&output, proof)?;
                let game = verify_game_with_prior_manifest(
                    root,
                    &work.join("game-f12"),
                    Some(&output.join(SCENE_BEFORE_CLOSE_FILENAME)),
                )?;
                if game["return_input"] != "official KeyboardInput F12 through exit_saved_play" {
                    return Err("工程运行未通过原F12返回处理器完成回程".into());
                }
                verify_placement(&game, proof)?;
                if blender_mesh {
                    let evidence = blender::visible_step(&output, &work.join("game-f12"), &proof["blender_mesh"], &game)?;
                    steps.push(json!({"stage":"blender_visible_step","passed":true,"report":evidence}));
                }
                verify_game_presets(&game, presets)?;
                verify_scene_tools(root, &game, &proof["scene_tools"])?;
                if !mesh_roundtrip { author_tools::verify(root, &game, &proof["author_tools"])?; }
                geometry::verify_saved(root,&output,&game,&proof["geometry_unification"])?;
                saved_edit = Some(proof.clone());
                steps.push(
                    json!({"stage":"saved_game_in_separate_world","passed":true,"report":game}),
                );
            } else if index == 2 {
                if observed["current_author_document"]["skybox_yaw_degrees"]
                    != json!(feathrise_editor_scene::standalone::validation_fixture::CLOSE_SCENE_SKYBOX_YAW) {
                    return Err("重开原场景没有采用退出时保存的环境参数".into());
                }
                verify_placement(&observed, saved_edit.as_ref().ok_or("缺少A保存证据")?)?;
                geometry::verify_reopen(root,&observed["current_author_document"],&saved_edit.as_ref().ok_or("缺少A保存证据")?["geometry_unification"],true)?;
                verify_preset_reopen(
                    &observed["preset_authoring"],
                    saved_presets.as_ref().ok_or("缺少A预设保存证据")?,
                    true,
                )?;
            } else {
                geometry::verify_reopen(root,&observed["current_author_document"],&saved_edit.as_ref().ok_or("缺少A保存证据")?["geometry_unification"],false)?;
                verify_preset_reopen(
                    &observed["preset_authoring"],
                    saved_presets.as_ref().ok_or("缺少A预设保存证据")?,
                    false,
                )?;
            }
            if index != 0 && !mesh_roundtrip {
                author_tools::verify_reopen(root, &observed["current_author_document"],
                    &saved_edit.as_ref().ok_or("缺少A保存证据")?["author_tools"], index == 2)?;
            }
            steps.push(json!({"stage":if index == 2 { "saved_scene_reopened_in_original_editor" } else { "original_editor_world" },"index":index,"passed":true,"report":observed}));
        }
        // 往返专项已核对原场景保存、F12 和新进程重开。常驻视口及额外发行分支由原整套验收负责。
        if mesh_roundtrip { return Ok(()); }
        // 独立cargo run从工程cwd启动相同正式game；不设置EDITOR_SAVED_PLAY，避免仅验证开发专用入口。
        let other = project::open(&roots[1])?;
        let mut command = Command::new(
            std::env::var_os("EDITOR_HOST_CARGO")
                .or_else(|| std::env::var_os("CARGO"))
                .unwrap_or_else(|| "cargo".into()),
        );
        command
            .args(["run", "--offline", "--locked", "--manifest-path"])
            .arg(&other.manifest)
            .current_dir(&other.root)
            .env("CARGO_TARGET_DIR", &target)
            .env("NEW_EDITOR_GAME_SMOKE_DIR", work.join("game-independent"))
            .env_remove("EDITOR_SAVED_PLAY")
            .env_remove("EDITOR_SAVED_PLAY_SCENE")
            .env_remove("NEW_EDITOR_NATIVE_SMOKE_DIR")
            .env_remove("NEW_EDITOR_NATIVE_SMOKE_PLAY");
        command
            .env_remove("NEW_EDITOR_NATIVE_SMOKE_AUTHORING")
            .env_remove("NEW_EDITOR_NATIVE_SMOKE_RECOVERY");
        command.env_remove("NEW_EDITOR_NATIVE_SMOKE_SAVE");
        command
            .env_remove("NEW_EDITOR_NATIVE_SMOKE_CLOSE")
            .env_remove("NEW_EDITOR_NATIVE_SMOKE_SCENE_TOOLS")
            .env_remove("NEW_EDITOR_NATIVE_SMOKE_AUTHOR_TOOLS");
        let game = build_process::run(&command, &control, Some(Duration::from_secs(1900)), tail)?;
        fs::write(
            work.join("independent-game.log"),
            format!("{}\n{}", game.stdout, game.stderr),
        )
        .map_err(|e| e.to_string())?;
        if game.exit_code != 0 {
            return Err(format!(
                "工程普通cargo run失败{}：{}\n{}",
                game.exit_code, game.stdout, game.stderr
            ));
        }
        let observed = verify_game(&other.root, &work.join("game-independent"))?;
        steps.push(json!({"stage":"independent_cargo_run","passed":true,"root":other.root,"report":observed}));
        let ordinary = author_tools::independent(
            &roots[0],
            &target,
            &work.join("game-independent-a"),
            &control,
        )?;
        let proof = saved_edit.as_ref().ok_or("缺少A原作者保存证据")?;
        verify_placement(&ordinary, proof)?;
        verify_scene_tools(&roots[0], &ordinary, &proof["scene_tools"])?;
        author_tools::verify(&roots[0], &ordinary, &proof["author_tools"])?;
        steps.push(json!({"stage":"edited_author_content_in_ordinary_cargo_run","passed":true,"report":ordinary}));
        // 发布后连续链选择保存后F12与同工程导出；额外常驻/原生交接仍由原无开关专项独立证明。
        if export_lifecycle {
            let exported = crate::project_export::validation::run_owned_project(&target, &work, &roots[0], &control)?;
            let game = &exported["independent"]["game"];
            verify_placement(game, proof)?;
            verify_scene_tools(&roots[0], game, &proof["scene_tools"])?;
            author_tools::verify(&roots[0], game, &proof["author_tools"])?;
            steps.push(json!({"stage":"saved_reopened_project_exported_and_run_without_source","passed":true,"report":exported}));
        } else {
            let embedded = crate::embedded_viewport::validation::run_owned_project(
                &roots[0], &target, &work.join("embedded-comparison"),
            )?;
            steps.push(json!({"stage":"embedded_resident_world_comparison","passed":true,"report":embedded}));
        }
        Ok(())
    })();
    let after = protected_files(&repository)?;
    let unchanged = before == after;
    let passed = result.is_ok() && unchanged && !control.cleanup_failed();
    // 以真实子阶段的回执判定重开与双模式比较。新增单项或前序失败不能被归为完成整套试玩。
    let completed = |stage: &str| steps.iter().any(|step| step["stage"] == stage && step["passed"] == true);
    let material_reopened = completed("glb_material_import");
    let animation_reopened = material_reopened || completed("glb_dependencies_reopened")
        || completed("clip_timing_in_original_editor");
    let resident_compared = completed("embedded_resident_world_comparison");
    let scope = if save_list { "current_and_project_save_files_conflict_and_reopen" }
        else if safety.is_some() { "save_interruption_and_independent_reopen" }
        else if water_preset { "water_preset_live_preview_save_reopen" }
        else if material_fill { "surface_layer_vegetation_fill_save_reopen" }
        else if batch_preset { "vegetation_batch_preset_change_undo_save_reopen" }
        else if layer_preset { "vegetation_layer_preset_change_undo_save_reopen" }
        else if model_preset { "mesh_preset_lod_parts_collision_save_reopen" }
        else if grass_preset { "grass_preset_primitive_coverage_save_reopen" }
        else if glb_tree_pose { "glb_tree_inspector_and_viewport_pose_reopen" }
        else if scene_clip { "scene_reference_glb_animation_edit_and_save" }
        else if wall_line { "wall_line_authoring_and_reopen" }
        else if motion_triggers { "scene_motion_trigger_authoring_and_reopen" }
        else if shared_timeline { "shared_timeline_scene_authoring_save_and_reopen" }
        else if animation_workspaces { "animation_workspaces_edit_reopen_and_gameplay" }
        else if material_reopened { "glb_material_import_save_reopen" }
        else if animation_edit { "native_editor_animation_edit_mode" }
        else if scene_tree_glb { "scene_tree_choose_existing_glb_save_and_reopen" }
        else if scene_tree_rect_light { "scene_tree_rect_light_save_and_reopen" }
        else if scene_tree_wind_zone { "scene_tree_wind_zone_save_and_reopen" }
        else if scene_tree_mode.as_deref() == Some(placement_copy::MODE) { "placement_copy_save_and_reopen" }
        else if scene_tree_startup { "native_editor_scene_tree_startup" }
        else if blender_mesh { "blender_mesh_roundtrip_saved_play_and_reopened_editor" }
        else if plane_surface { "plane_uv_material_saved_play_and_reopened_editor" }
        else if export_lifecycle { "saved_project_lifecycle_with_same_project_export" }
        else { "dual_world_modes_neutral_scene_and_ordinary_authoring" };
    let mut not_verified = vec!["same-window project-manager UI flow", "physical keyboard and system folder dialog",
        "game-private RPG author extensions", "every original professional author tool"];
    if mesh_roundtrip {
        not_verified.push("terrain, river, building and animation author workflow");
    }
    if shared_timeline {
        not_verified.extend(["role animation authoring and reopen", "independent game runtime"]);
    }
    fs::write(&report, serde_json::to_vec_pretty(&json!({
        "schema":4,"scope":scope,"passed":passed,
        "resident_mode_comparison_included":resident_compared,
        "excluded_scope":if save_list { "resident viewport comparison, saved play, independent game, packaged export, save-and-quit completion, physical input" }
            else if safety.is_some() { "power loss, cross-machine recovery, resident preview, physical input" }
            else if water_preset || material_fill || layer_preset || model_preset || grass_preset || glb_tree_pose || scene_clip || wall_line || motion_triggers { "independent game, packaged export, physical input" }
            else if shared_timeline { "role animation authoring, independent game, packaged export, physical keyboard and mouse, private RPG project" }
            else if animation_workspaces { "packaged export, physical keyboard and mouse, private RPG project" }
            else if scene_tree_startup { "saved play, independent game and export" }
            else if animation_reopened { "saved play, independent game, physical input and export" }
            else if animation_edit { "saved play, independent game, project reopening and export" }
            else if mesh_roundtrip { "independent cargo runs, resident viewport comparison, export and gameplay" }
            else { "player initialization, movement, inventory, skills and combat" },
        "elapsed_seconds":started.elapsed().as_secs_f64(),"work_directory":work,
        // 移动程序验收必须记录实际绑定的资源根，不能只凭窗口成功推定使用了安装资源。
        "editor_resource_root":repository,"executable":std::env::current_exe().ok(),"build_target":target,
        "steps":steps,"error":result.as_ref().err(),
        "protected_unchanged":unchanged,"protected_before":before,"protected_after":after,
        "cleanup_confirmed":!control.cleanup_failed(),
        "not_verified":not_verified
    })).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    if !unchanged {
        return Err("原资产/设置/Cargo保护文件发生变化，请检查报告".into());
    }
    result?;
    if control.cleanup_failed() {
        return Err("验收进程收口未确认".into());
    }
    let label = if save_list { "保存清单、外改冲突和重开验收完成" }
        else if safety.is_some() { "退出与保存中断核验完成" }
        else if water_preset { "静水预设实时预览与保存重开验收完成" }
        else if material_fill { "按地表图层填充植被、保存与重开验收完成" }
        else if batch_preset { "批量更换植被预设、撤销、保存重开验收完成" }
        else if layer_preset { "植被图层更换预设、撤销、保存重开验收完成" }
        else if model_preset { "模型预设距离档、部件与碰撞预览保存重开验收完成" }
        else if grass_preset { "草预设图元、覆盖范围与保存重开验收完成" }
        else if glb_tree_pose { "场景与 GLB 共用工作台的树、属性与骨骼姿势保存重开验收完成" }
        else if scene_clip { "场景内编辑引用 GLB 动画、源文件保存与场景恢复验收完成" }
        else if wall_line { "沿线围墙铺设、撤销和保存重开验收完成" }
        else if motion_triggers { "动画触发区域绘制、保存与重开验收完成" }
        else if shared_timeline { "共用时间轴场景编辑、保存与重开验收完成" }
        else if animation_workspaces { "双动画工作区保存、重开与游戏验收完成" }
        else if animation_edit { "动画编辑模式窗口验收完成" }
        else if scene_tree_glb { "场景树添加已有 GLB、保存与重开验收完成" }
        else if scene_tree_rect_light { "矩形面光源保存与重开验收完成" }
        else if scene_tree_wind_zone { "局部风区保存与重开验收完成" }
        else if scene_tree_startup { "首次打开场景树窗口验收完成" }
        else if plane_surface { "内置平面 UV 和材质窗口验收完成" }
        else if blender_mesh { "Blender 网格往返窗口验收完成" } else { "双模式窗口验收完成" };
    println!("{label}：{}", report.display());
    Ok(())
}

#[cfg(windows)]
fn author_window_command(root: &Path, target: &Path, output: &Path, startup_only: bool) -> Result<Command, String> {
    fs::create_dir(output).map_err(|error| format!("作者验收输出不能独占创建：{error}"))?;
    let mut command = Command::new(std::env::current_exe().map_err(|error| error.to_string())?);
    for name in [
        "NEW_EDITOR_NATIVE_SMOKE_PLAY", "NEW_EDITOR_NATIVE_SMOKE_SAVE", "NEW_EDITOR_NATIVE_SMOKE_AUTHORING",
        "NEW_EDITOR_NATIVE_SMOKE_RECOVERY", "NEW_EDITOR_NATIVE_SMOKE_CLOSE", "NEW_EDITOR_NATIVE_SMOKE_SCENE_TOOLS",
        "NEW_EDITOR_NATIVE_SMOKE_AUTHOR_TOOLS", "NEW_EDITOR_GAME_SMOKE_DIR",
    ] {
        command.env_remove(name);
    }
    if startup_only {
        command.env_remove(SCENE_MESH_STRESS);
        // 首次打开专项不继承外层其他验收计划，作者偏好与插件另由同一隔离入口设置。
        for (key, _) in std::env::vars_os() {
            let name = key.to_string_lossy();
            if name.starts_with("NEW_EDITOR_") || name.starts_with("FEATHRISE_WORKSPACE_")
                || name.starts_with("FEATHRISE_EMBEDDED_") || name.contains("_VALIDATION")
                || name.contains("_SMOKE_") || name.starts_with("FEATHRISE_EXPORT_")
                || name.starts_with("FEATHRISE_CODE_ITERATION_") || name.starts_with("FEATHRISE_FILE_MANAGER_")
                || name.starts_with("FEATHRISE_PROJECT_BROWSER_")
            {
                command.env_remove(key);
            }
        }
    }
    isolate_author_command(&mut command, output)?;
    command.arg("--native-editor").arg("--project").arg(root).arg("--target-dir").arg(target)
        .env("NEW_EDITOR_NATIVE_SMOKE_DIR", output);
    Ok(command)
}

#[cfg(windows)]
fn run_author_window(command: &Command, control: &BuildControl, root: &Path, output: &Path) -> Result<(project::Project, Value), String> {
    let run = build_process::run(command, control, Some(Duration::from_secs(1900)), tail)?;
    fs::write(output.join("process.log"), format!("{}\n{}", run.stdout, run.stderr))
        .map_err(|error| error.to_string())?;
    if run.exit_code != 0 {
        return Err(format!("原生编辑器验收退出{}：{}\n{}", run.exit_code, run.stdout, run.stderr));
    }
    let observed: Value = serde_json::from_slice(&fs::read(output.join("native-editor.json"))
        .map_err(|error| error.to_string())?).map_err(|error| error.to_string())?;
    if observed["passed"] != true {
        return Err(format!("原生编辑器验收未通过：{observed}"));
    }
    let project = project::open(root)?;
    if observed["schema"] != 2 || observed["project_root"] != json!(project.root)
        || observed["asset_root"] != json!(project.context.asset_roots[0])
        || observed["camera_3d_count"].as_u64().unwrap_or(0) == 0
    {
        return Err("编辑器没有确认当前工程来源及实际3D视图".into());
    }
    Ok((project, observed))
}

#[cfg(windows)]
fn write_author_fixture_owner(project: &project::Project) -> Result<(), String> {
    use std::io::Write;

    // 这份租约只写入父验收独占创建的工程，允许动画夹具核对后写入自有资产。
    let bytes = serde_json::to_vec_pretty(&json!({
        "schema":1,"purpose":"native-play-recovery",
        "project_id":project.id,"project_root":project.root,
        "descriptor_sha256":digest(&fs::read(project.root.join(project::TOML_DESCRIPTOR)).map_err(|e| e.to_string())?),
    })).map_err(|error| error.to_string())?;
    fs::OpenOptions::new().write(true).create_new(true)
        .open(project.root.join(".new-editor-recovery-owner.json"))
        .and_then(|mut file| file.write_all(&bytes)).map_err(|error| error.to_string())
}

#[cfg(windows)]
fn run_animation_edit(work: &Path, repository: &Path, target: &Path, control: &BuildControl, steps: &mut Vec<Value>) -> Result<(), String> {
    let label = "独立工程 A";
    let name = std::env::var("FEATHRISE_VALIDATION_PROJECT_NAME").unwrap_or_else(|_| label.into());
    let root = project_template::create_with_control(&work.join(label), &name, repository, control)?;
    fixture::prepare(&root, label)?;
    write_author_fixture_owner(&project::open(&root)?)?;
    let output = work.join("editor-1");
    let mut command = author_window_command(&root, target, &output, true)?;
    command.env("NEW_EDITOR_NATIVE_SMOKE_SAVE", "1").env("NEW_EDITOR_NATIVE_SMOKE_AUTHOR_TOOLS", "1")
        .env(ANIMATION_EDIT_VALIDATION, "1");
    let timeline_mode = std::env::var("FEATHRISE_TIMELINE_TREE_VALIDATION").unwrap_or_default();
    if matches!(timeline_mode.as_str(), "1" | "pose-weights") {
        command.env("FEATHRISE_TIMELINE_TREE_VALIDATION", &timeline_mode);
    }
    for option in ["FEATHRISE_CURVE_VALIDATION", "FEATHRISE_GLB_COMPOSITION_VALIDATION", "FEATHRISE_MATERIAL_SLOT_VALIDATION", "FEATHRISE_CLIP_TIMING_VALIDATION"] {
        if std::env::var(option).as_deref() == Ok("1") {
            command.env(option, "1");
        }
    }
    if let Ok(mode) = std::env::var(material_import::MODE) && matches!(mode.as_str(), "1" | "default" | "texture") {
        return material_import::run(work, &root, target, control, steps, command, &mode);
    }
    let (project, observed) = run_author_window(&command, control, &root, &output)?;
    let workflow = &observed["animation_edit"];
    // 动画编辑与片段变速都通过同一个时间轴，统一核对父级、选中、滚动和修权往返的实窗回执。
    let mut timeline_screenshots = Vec::new();
    if matches!(timeline_mode.as_str(), "1" | "pose-weights") {
        let tree = &workflow["animation_assets"]["timeline_tree"];
        let repair = &tree["pose_weight_repair"];
        if repair["bone"] != "LeftUpperArm" || repair["assigned_vertices"].as_u64().unwrap_or(0) == 0
            || repair["draft_preserved"] != true || repair["draft_mesh_drawn"] != true || repair["editable_on_return"] != true
            || repair["inserted_and_undid_key"] != true || repair["position"] != repair["published_time"]
            || repair["camera_restored"] != true || repair["before_extent"] == repair["zoomed_extent"]
            || repair["before_extent"] != repair["returned_extent"]
        { return Err(format!("左上臂修权及同帧继续编辑回执不完整：{repair}")); }
        // 此夹具仅在 JSON 中增加父对象和滚动测试用节点。权重和动画都没有请求保存，二进制数据应保持源样。
        let original = include_bytes!("../crates/feathrise_editor_animation/tests/fixtures/animation_preview/skinned_animated_rig.glb");
        let saved = fs::read(project.context.asset_roots[0].join("scene/timeline-validation.glb")).map_err(|e| e.to_string())?;
        let original = bevy::gltf::gltf::binary::Glb::from_slice(original).map_err(|e| e.to_string())?;
        let saved = bevy::gltf::gltf::binary::Glb::from_slice(&saved).map_err(|e| e.to_string())?;
        if original.bin != saved.bin { return Err("修权往返覆盖了夹具源 GLB".into()); }
        let screenshot = read_author_screenshot(&output.join("animation-pose-weight-return.png"))?;
        if timeline_mode == "pose-weights" {
            if workflow["complete"] != true || workflow["animation_assets"]["timeline_tree"]["fixture_tab_closed"] != true {
                return Err("修权结束后角色夹具未完成关闭".into());
            }
            steps.push(json!({"stage":"pose_weight_repair_in_original_editor","passed":true,
                "window":repair,"screenshot":screenshot,"source_binary_unchanged":true}));
            return Ok(());
        }
        let edit = &tree["edit_mode"];
        if tree["skeleton_parent"] != "Player" || tree["node_groups"] != 12 || tree["tree_rows"] != 23
            || tree["skin_joints"] != 5 || tree["parent_fold_preserved_bone_state"] != true
            || tree["collapsed_and_expanded"] != true || tree["disclosure_preserved_selection"] != true
            || tree["all_groups_buttons_preserved_selection"] != true
            || tree["bone_name_selected"] == tree["track_name_selected"] || tree["selection_playhead"].as_f64().is_none_or(|v| v <= 0.0)
            || edit["disclosure_preserved_selection"] != true || edit["two_highlighted_rows_visible"] != true
            || edit["pose_toolbar_visible"] != true || edit["bone_property"] != "骨骼 Root" || edit["track_name"] != "位置"
        { return Err(format!("角色时间轴缺少父对象、平级骨骼或通道选择回执：{tree}")); }
        if tree["divider_released_and_layout_preserved"] != true
            || tree["visible_rows_after"].as_u64().unwrap_or(0) <= tree["visible_rows_before"].as_u64().unwrap_or(0)
            || tree["scroll_after"].as_u64().unwrap_or(0) <= tree["scroll_before"].as_u64().unwrap_or(0)
            || tree["native_scrollbar"]["first_row"] != tree["skeleton_parent"] || tree["native_scrollbar"]["released"] != true
            || tree["span_zoomed"].as_f64().is_none_or(|span| span >= tree["span_before"].as_f64().unwrap_or(0.0))
            || tree["fit_start"] != 0.0 || tree["fit_span"] != tree["clip_duration"]
        { return Err(format!("时间轴通道树缺少滚动、缩放或适配回执：{tree}")); }
        timeline_screenshots.push(screenshot);
        timeline_screenshots.push(read_author_screenshot(&output.join("animation-timeline-tree.png"))?);
        timeline_screenshots.push(read_author_screenshot(&output.join("animation-role-edit-selection.png"))?);
    }
    if std::env::var("FEATHRISE_CLIP_TIMING_VALIDATION").as_deref() == Ok("1") {
        let assets = &workflow["animation_assets"];
        let timing = &assets["clip_timing"];
        let path = project.context.asset_roots[0].join("scene/animation.glb");
        let bytes = fs::read(&path).map_err(|e| e.to_string())?;
        let sha256 = digest(&bytes);
        let history = timing["history"].as_array().ok_or("缺少裁剪和缩放的历史游标记录")?;
        if workflow["complete"] != true || assets["passed"] != true || assets["sha256_on_open"] == sha256
            || timing["save_receipt"] != json!({"Ok":null}) || timing["saved_cursor"] != 2
            || history.iter().map(|s| s["cursor"].as_u64()).ne([0,1,0,1,2,1,2].map(Some))
        { return Err(format!("实际编辑器未完成裁剪、缩放或保存：{assets}")); }
        // 独立从写回后的标准 glTF 访问器读数据，随后另起编辑器进程检查干净会话。
        let gltf = bevy::gltf::gltf::Gltf::from_slice(&bytes).map_err(|e| e.to_string())?;
        let samples = [("中性平移动画", 1.0, [0.0, 0.1]), ("中性平移动画-裁剪", 1.5, [0.025, 0.075])];
        if gltf.animations().count() != samples.len() { return Err("写回 GLB 的动作数量错误".into()); }
        for (clip, (name, end, ys)) in gltf.animations().zip(samples) {
            let mut channels = clip.channels();
            let channel = channels.next().ok_or("写回 GLB 缺少动画通道")?;
            let reader = channel.reader(|_| gltf.blob.as_deref());
            let Some(bevy::gltf::gltf::animation::util::ReadOutputs::Translations(translations)) = reader.read_outputs()
                else { return Err("写回 GLB 的通道类型错误".into()); };
            let positions = translations.collect::<Vec<_>>();
            let times = reader.read_inputs().ok_or("写回 GLB 缺少时间访问器")?.collect::<Vec<_>>();
            if clip.name() != Some(name) || channels.next().is_some() || times != [0.0, end] || positions.len() != 2
                || positions.iter().zip(ys).any(|(p, y)| p[0] != 0.0 || (p[1] - y).abs() > 1e-5 || p[2] != 0.0)
            { return Err(format!("写回 GLB 的 {name} 曲线不符：{times:?}、{positions:?}")); }
        }
        let mut screenshots = ["animation-clip-trim.png", "animation-clip-scale.png"].into_iter()
            .map(|file| read_author_screenshot(&output.join(file))).collect::<Result<Vec<_>, _>>()?;
        screenshots.extend(timeline_screenshots);
        let reopened_output = work.join("editor-reopen");
        let mut reopen = author_window_command(&root, target, &reopened_output, true)?;
        reopen.env("NEW_EDITOR_NATIVE_SMOKE_SAVE", "1").env("NEW_EDITOR_NATIVE_SMOKE_AUTHOR_TOOLS", "1")
            .env(ANIMATION_EDIT_VALIDATION, "1").env("FEATHRISE_CLIP_TIMING_VALIDATION", "reopen");
        let (_, reopened) = run_author_window(&reopen, control, &root, &reopened_output)?;
        let clean = &reopened["animation_edit"]["animation_assets"]["clip_timing"]["reopened"];
        if clean["dirty"] != false || clean["cursor"] != 0 || clean["clips"] != history.last().unwrap()["clips"]
            || digest(&fs::read(path).map_err(|e| e.to_string())?) != sha256
        { return Err(format!("重开后的 GLB 与保存结果不一致：{clean}")); }
        steps.push(json!({"stage":"clip_timing_in_original_editor","passed":true,"sha256":sha256,
            "window":assets,"reopened":clean,"screenshots":screenshots}));
        return Ok(());
    }
    let animation = &workflow["animation_assets"]["animation"];
    let gate = &animation["edit_gate"];
    let toolbar = &animation["pose_toolbar"];
    if workflow["complete"] != true || workflow["animation_assets"]["passed"] != true
        || workflow["animation_assets"]["scene_preview_restored"] != true
        || workflow["animation_assets"]["source_asset_root"] != json!(project.context.asset_roots[0])
        || ["opened_read_only", "selected_read_only", "read_only_insert_rejected", "entered_edit_mode", "inserted_key"]
            .into_iter().any(|key| gate[key] != true)
        || ["hidden_in_preview", "rotate_selected", "move_selected", "history_unchanged", "hidden_after_exit"]
            .into_iter().any(|key| toolbar[key] != true)
        || animation["saved"]["save_receipt"] != json!({"Ok": null})
        || animation["saved"]["dirty"] != false || animation["saved"]["key"] != animation["disk_key"]
    {
        return Err(format!("动画模式缺少原窗口、历史或磁盘回执：{workflow}"));
    }
    let path = project.context.asset_roots[0].join("scene/animation.glb");
    let bytes = fs::read(&path).map_err(|error| error.to_string())?;
    if animation["sha256_after"] != digest(&bytes) || animation["sha256_before"] == animation["sha256_after"] {
        return Err("作者保存回执未对应本轮写入的动画 GLB".into());
    }
    let created = &workflow["animation_assets"]["created_clip"];
    let model = fs::read(project.context.asset_roots[0].join("scene/probe.glb")).map_err(|error| error.to_string())?;
    if created["asset_path"] != "scene/probe.glb" || created["disk_clip_count_before"] != 0
        || created["disk_clip_count_after"] != 2 || created["created_read_only"] != true
        || created["duplicate_via_toolbar"] != true || created["disk_clip_names"] != json!(["动画 1", "动画 1 副本"])
        || created["entered_edit_mode"] != true || created["save_receipt"] != json!({"Ok": null})
        || created["sha256_after"] != digest(&model) || created["sha256_before"] == created["sha256_after"]
    {
        return Err(format!("零动画 GLB 缺少新建、显式编辑或磁盘回执：{created}"));
    }
    let mut screenshots = ["animation-read-only.png", "animation-edit-mode.png"].into_iter()
        .map(|filename| read_author_screenshot(&output.join(filename)))
        .collect::<Result<Vec<_>, _>>()?;
    screenshots.extend(timeline_screenshots);
    if std::env::var("FEATHRISE_CURVE_VALIDATION").as_deref() == Ok("1") {
        let curve = &workflow["animation_assets"]["curve_tangent"];
        if curve["key"].is_null() || curve["key"] != animation["disk_key"] {
            return Err("曲线手柄的重做结果与独立从磁盘读取的关键帧不一致".into());
        }
        screenshots.push(read_author_screenshot(&output.join("curve-tangents.png"))?);
    }
    if std::env::var_os("FEATHRISE_GLB_COMPOSITION_VALIDATION").is_some_and(|value| value == "1") {
        let pick = &created["composition_pick"];
        if pick["highlighted"] != true || pick["playing"] != true || pick["published_time"].as_f64().is_none() {
            return Err("GLB 内容行缺少选中高亮和实际发布的播放帧".into());
        }
        let composition = &created["composition"];
        if composition["published_clip_times"].as_array().is_none_or(|times| times.len() != 2 || times[0] == times[1]) {
            return Err("导入的角色动作缺少两个不同已发布姿态的时间回执".into());
        }
        for (file, key) in [("actor.glb", "saved_clips"), ("actor_所选.glb", "exported_clips")] {
            let bytes = fs::read(project.context.asset_roots[0].join("scene").join(file)).map_err(|e| e.to_string())?;
            let document = bevy::gltf::gltf::Gltf::from_slice(&bytes).map_err(|e| e.to_string())?;
            let names: Vec<_> = document.animations().map(|a| a.name().unwrap_or_default()).collect();
            if composition[key] != json!(names) || composition["source_count"] != 2 {
                return Err(format!("跨 GLB 磁盘内容与编辑器回执不符：{file}"));
            }
        }
        screenshots.push(read_author_screenshot(&output.join("glb-content-picked.png"))?);
        if !created["dependency_selection"].as_str().is_some_and(|s| s.contains("主动选择 · animations[1] FixtureMotion_2"))
            || !created["dependency_user"].as_str().is_some_and(|s| s.contains("accessors[")
                && s.contains("animations[1] FixtureMotion_2") && s.contains("/samplers/")) {
            return Err("GLB 所选资源和依赖的实际使用者回执缺失".into());
        }
        screenshots.push(read_author_screenshot(&output.join("glb-dependencies.png"))?);
        let located = &created["health_location"];
        if !created["health_first"].as_str().is_some_and(|s| s.contains("materials[1]") && s.contains("VENDOR_health_first"))
            || !created["health_second"].as_str().is_some_and(|s| s.contains("materials[2]") && s.contains("VENDOR_health_second"))
            || located["kind"] != "materials" || located["index"] != 2 || located["name"] != "FixtureMaterial"
            || located["highlighted"] != true || located["history"] != 0 || located["cursor"] != 0 || located["dirty"] != false {
            return Err(format!("整份 GLB 体检未按编号定位同名未挂接材质，或改变了历史：{located}"));
        }
        let health = project.context.asset_roots[0].join("scene/asset-health.glb");
        if fs::read(health).map_err(|e| e.to_string())? != fixture::asset_health_fixture()? {
            return Err("资产体检改写了来源 GLB".into());
        }
        for name in ["glb-health.png", "glb-health-located.png"] {
            screenshots.push(read_author_screenshot(&output.join(name))?);
        }
        screenshots.push(read_author_screenshot(&output.join("glb-content-composition.png"))?);
        // 只移动本次夹具创建、字节仍与源样一致的动作文件。新进程不能沿用前一个窗口的冻结快照。
        let assets = &project.context.asset_roots[0];
        let source = include_bytes!("../crates/feathrise_editor_animation/tests/fixtures/animation_preview/skinned_animated_rig.glb");
        let saved = fs::read(assets.join("scene/actor.glb")).map_err(|e| e.to_string())?;
        let isolated = assets.join("independent/actor.glb");
        if fs::read(&isolated).map_err(|e| e.to_string())? != saved { return Err("独立副本与保存回执不符".into()); }
        for file in ["motion-a.glb", "motion-b.glb"] {
            let path = assets.join("scene").join(file);
            if fs::read(&path).map_err(|e| e.to_string())? != source.as_slice() { return Err(format!("动作来源已改变：{file}")); }
            fs::rename(path, work.join(file)).map_err(|e| e.to_string())?;
        }
        let directory = work.join("dependencies-reopen");
        let mut reopen = author_window_command(&root, target, &directory, true)?;
        reopen.env("NEW_EDITOR_NATIVE_SMOKE_SAVE", "1").env("NEW_EDITOR_NATIVE_SMOKE_AUTHOR_TOOLS", "1")
            .env(ANIMATION_EDIT_VALIDATION, "1").env("FEATHRISE_GLB_COMPOSITION_VALIDATION", "reopen");
        let (_, observed) = run_author_window(&reopen, control, &root, &directory)?;
        let proof = &observed["animation_edit"]["animation_assets"]["reopened"];
        if proof["dependency_selection"] != created["dependency_selection"] || proof["dependency_user"] != created["dependency_user"]
            || fs::read(&isolated).map_err(|e| e.to_string())? != saved {
            return Err(format!("移开来源后新进程重开，选区或依赖使用者不符：{proof}"));
        }
        screenshots.push(read_author_screenshot(&directory.join("glb-dependencies.png"))?);
        steps.push(json!({"stage":"glb_dependencies_reopened","passed":true,"proof":proof,"sha256":digest(&saved)}));
    }
    if std::env::var("FEATHRISE_MATERIAL_SLOT_VALIDATION").as_deref() == Ok("1") {
        let slots = &created["material_slots"];
        if slots["preview"] != json!([1,0,0,0]) || slots["undo"] != json!([0,0,0,0]) ||
            slots["redo"] != slots["preview"] || slots["reopened"] != slots["preview"] || slots["saved_clips"] != 2 || slots["meshes"] != 2 {
            return Err(format!("原窗口材质槽替换、撤销、共享实例或独立重开结果缺失：{slots}"));
        }
        screenshots.push(read_author_screenshot(&output.join("glb-material-draft.png"))?);
        screenshots.push(read_author_screenshot(&output.join("glb-material-slots.png"))?);
        let bytes = fs::read(project.context.asset_roots[0].join("independent-material/material-slots.glb"))
            .map_err(|e| e.to_string())?;
        let glb = bevy::gltf::gltf::Glb::from_slice(&bytes).map_err(|e| e.to_string())?;
        let doc: Value = serde_json::from_slice(&glb.json).map_err(|e| e.to_string())?;
        if slots["animation_preview"] != json!([2,2,0,0]) || slots["animation_reopened"] != slots["animation_preview"]
            || slots["animation_restored"] != slots["reopened"]
            || slots["animation_saved"] != doc["animations"][0]["extras"]["feathrise_material_tracks"]
            || slots["animation_saved"]["node:0"]["color"][0]["value"] != json!([0.125,0.75,0.25])
            || slots["animation_saved"]["node:0"]["roughness"][0]["value"][0] != 0.375
        { return Err(format!("材质动画的窗口、保存、重开或切换片段回执不符：{slots}")); }
        screenshots.push(read_author_screenshot(&output.join("glb-material-motion.png"))?);
        screenshots.push(read_author_screenshot(&output.join("glb-material-motion-reopened.png"))?);
    }
    steps.push(json!({"stage":"animation_edit_mode_in_original_editor","passed":true,
        "report":observed,"screenshots":screenshots}));
    Ok(())
}

#[cfg(windows)]
fn run_scene_tree_startup(work: &Path, repository: &Path, target: &Path, control: &BuildControl, steps: &mut Vec<Value>, mode: &str) -> Result<(), String> {
    let label = "独立工程 A";
    let name = fixture_project_name(label);
    let root = project_template::create_with_control(&work.join(label), &name, repository, control)?;
    fixture::prepare(&root, label)?;
    steps.push(json!({"stage":"create_owned_scene_tree_startup_fixture","passed":true,"root":root}));
    if is_scene_tree_glb_mode(mode) {
        return run_scene_tree_glb(&root, work, target, control, steps, mode);
    }
    if mode == "follow" {
        return run_scene_tree_follow(&root, work, target, control, steps);
    }
    if mode == placement_copy::MODE {
        return placement_copy::run(&root, work, target, control, steps);
    }
    if mode == "history" {
        return history::run(&root, work, target, control, steps);
    }
    let loose_source = (mode == "loose").then(|| fs::read(root.join("assets/scene/probe.glb")))
        .transpose().map_err(|error| error.to_string())?;
    let original_mesh = if is_scene_tree_mesh_mode(mode) {
        let relative = if mode == "main-mesh" { fixture::SAMPLE_SCENE_GLB } else { "scene/probe.glb" };
        Some(fs::read(root.join("assets").join(relative)).map_err(|error| error.to_string())?)
    } else { None };
    let output = work.join("editor-1");
    let (project, observed) = save_scene_tree(&root, target, &output, control, mode)?;
    if let Some(original) = original_mesh {
        if mode == "mesh-blender" {
            return scene_mesh::verify_blender_handoff(&root, work, target, control, steps, &observed, &original, &name);
        }
        if mode == "mesh-dense" {
            return scene_mesh::verify_dense(&root, work, target, control, steps, &observed, &original);
        }
        return scene_mesh::verify(&root, work, target, control, steps, &observed, &original, mode);
    }
    let proof = &observed["author_save"];
    if matches!(mode, "mesh-drag" | "mesh-drag-save") {
        let startup = &proof["scene_tree"]["startup"];
        let vertex = startup["history_vertex"].as_u64().ok_or("缺少立方体拖动选点")?;
        let frames = startup["wire_frames"].as_u64().ok_or("缺少松手后的逐帧线框记录")?;
        let confirming = startup["wire_confirming"].as_u64().ok_or("缺少确认期间的线框记录")?;
        let lines = startup["wire_lines"].as_u64().ok_or("缺少实际提交的线段记录")?;
        if confirming == 0 || confirming > frames || lines < frames {
            return Err(format!("顶点 {vertex} 松手后仅采到 {frames} 帧、{confirming} 帧确认、{lines} 条相邻边"));
        }
        steps.push(json!({"stage":"keep_vertex_wire_on_release","passed":true,"vertex":vertex,
            "target":startup["wire_target"],"frames":frames,"confirming_frames":confirming,"lines":lines}));
        let handles = startup["handle_frames"].as_u64().ok_or("缺少逐帧变换轴记录")?;
        let drawn = startup["drawn_axes"].as_u64().ok_or("缺少实际绘制的移动轴记录")?;
        if drawn != 0b111 || handles != frames + 1 || !startup["handle_before"].is_array() || !startup["handle_handoff"].is_array() {
            return Err("三色变换轴未覆盖松手前预览、确认和正式网格接手".into());
        }
        steps.push(json!({"stage":"keep_vertex_axes_on_release","passed":true,"vertex":vertex,
            "frames_including_preview":handles,"drawn_axes":drawn,"preview":startup["handle_before"],"handoff":startup["handle_handoff"]}));
        let body = startup["body_frames"].as_array().ok_or("缺少逐帧可见立方体图元记录")?;
        let wire_target: [f32; 3] = serde_json::from_value(startup["wire_target"].clone()).map_err(|e| e.to_string())?;
        let first = body.first().and_then(|sample| sample["frame"].as_u64()).ok_or("松手前未检查立方体本体")?;
        for (index, sample) in body.iter().enumerate() {
            let actual: [f32; 3] = serde_json::from_value(sample["world"].clone()).map_err(|e| e.to_string())?;
            if sample["frame"] != first + index as u64 || sample["corners"] != 36
                || actual.into_iter().zip(wire_target).any(|(a, b)| (a - b).abs() > 0.001) {
                return Err(format!("立方体本体第 {index} 帧不连续或错位，实际记录 {sample}"));
            }
        }
        if body.len() as u64 != handles || body.len() < 4 || !body.iter().rev().take(3).all(|sample|
            sample["adopted"] == true && sample["entity"] == body[body.len() - 1]["entity"]) {
            return Err("可见立方体未覆盖松手前、确认和工作网格接手后的连续三帧".into());
        }
        steps.push(json!({"stage":"keep_vertex_body_on_release","passed":true,"vertex":vertex,
            "frames_including_preview":body.len(),"samples":body}));
        if mode == "mesh-drag-save" && (startup["shortcut_sequence"] != proof["original_save_sequence"]
            || startup["shortcut_sequence"].as_u64().and_then(|n| n.checked_add(1)) != proof["successful_save_sequence"].as_u64())
        {
            return Err("首次松手后 Ctrl+S 必须独立产生且只产生一次成功回执".into());
        }
    }
    if matches!(mode, "mesh-drag" | "mesh-drag-save" | "mesh-subdivision") {
        let startup = &proof["scene_tree"]["startup"];
        let reopened = reopen_tree(&root, target, &work.join("editor-2"), control, Some(mode))?;
        let document = &reopened["current_author_document"];
        // 立方体拖动与连续细分都须对照同一摆放的实际 GLB 和新进程读取的网格。
        let expected = &startup["vertex_preview"];
        let id = proof["new_placement_id"].as_str().ok_or("缺少本轮立方体身份")?;
        let scene = fixture::SAMPLE_SCENE_GLB;
        let saved = fs::read(project.context.asset_roots[0].join(scene)).map_err(|e| e.to_string())?;
        let placements = feathrise_scene_content::read_scene_placements(&saved, scene)?;
        let cube = placements.placements.iter().find(|record| record.id == id).ok_or("保存后缺少立方体")?;
        let node = document["reopened_source_node"]["node"].as_u64().ok_or("重开后没有绑定原生网格节点")? as usize;
        let gltf = bevy::gltf::gltf::Gltf::from_slice(&saved).map_err(|e| e.to_string())?;
        let mesh = gltf.nodes().nth(node).and_then(|node| node.mesh()).ok_or("原节点没有落盘网格")?;
        let mut positions = Vec::new();
        for primitive in mesh.primitives() {
            positions.extend(primitive.reader(|_| gltf.blob.as_deref()).read_positions().ok_or("立方体没有顶点")?);
        }
        if reopened["author_save_requested"] != false || document["scene_id"] != "M1-SAMPLE"
            || document["reopened_source_node"]["cube"] != id || cube.asset_path != scene
            || cube.asset_target.is_builtin_mesh() || json!(positions) != *expected
            || !document["placements"].as_array().is_some_and(|rows| rows.iter().any(|row|
                row["id"] == id && row["asset_target"] == json!(cube.asset_target)))
        {
            return Err("保存或重开后立方体没有保留编辑后的顶点".into());
        }
        if mode == "mesh-subdivision" {
            if proof["original_save_sequence"] != 0 || startup["before"] != 1 || proof["successful_save_sequence"] != 2 {
                return Err("立方体两次 Ctrl+S 没有各产生一次保存回执".into());
            }
            if startup["after_save"] != 150 || startup["reentered"] != true || positions.len() != 150
                || document["reopened_source_node"]["visible"] != *expected
            {
                return Err("细分立方体按 Tab 前、同窗重入或新进程画面与保存结果不符".into());
            }
            if startup["row_controls"] != id || document["reopened_source_node"]["row_controls"] != id {
                return Err("网格编辑或重开后场景树三开关未绑定原立方体".into());
            }
            let controls = crate::locale_validation::matrix_files("edited-cube").map(|name|
                read_author_screenshot(&work.join("editor-2").join(name))).into_iter().collect::<Result<Vec<_>, _>>()?;
            steps.push(json!({"stage":"edited_cube_tree_controls","passed":true,"placement_id":id,"screenshots":controls}));
            let screenshot = read_author_screenshot(&output.join("mesh-subdivision-reentered.png"))?;
            steps.push(json!({"stage":"subdivide_cube_save_reenter","passed":true,"placement_id":id,
                "positions":positions.len(),"after_save":startup["after_save"],"screenshot":screenshot}));
            return Ok(());
        }
        let vertex = startup["history_vertex"].as_u64().ok_or("缺少立方体拖动选点")?;
        let released = read_author_screenshot(&output.join("mesh-vertex-released.png"))?;
        steps.push(json!({"stage":"retain_crossed_vertex_on_release","passed":true,"placement_id":id,
            "positions":positions,"screenshot":released}));
        if mode == "mesh-drag-save" {
            steps.push(json!({"stage":"save_first_drag_during_confirmation","passed":true,"vertex":vertex,
                "before":startup["shortcut_sequence"],"after":proof["successful_save_sequence"]}));
        } else {
            let redone = read_author_screenshot(&output.join("mesh-vertex-redone.png"))?;
            steps.push(json!({"stage":"keep_vertex_selected_on_undo_redo","passed":true,"vertex":vertex,"screenshot":redone}));
        }
        return Ok(());
    }
    if mode == "air-wall" {
        let walls = &proof["scene_tree"]["startup"]["air_walls"];
        let path = project.context.asset_roots[0].join("scenes/M1-SAMPLE").join(feathrise_scene_content::SCENE_BOUNDARIES_FILE_NAME);
        let bytes = fs::read(&path).map_err(|e| e.to_string())?;
        let stored: feathrise_scene_content::SceneBoundariesAsset = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        if stored.paths.len() != 2 || serde_json::to_value(&stored.paths).map_err(|e| e.to_string())? != *walls {
            return Err("保存的空气墙与视口实际落下的轮廓不符".into());
        }
        let preview = read_author_screenshot(&output.join("air-wall-placement.png"))?;
        let movement = read_author_screenshot(&output.join("air-wall-move.png"))?;
        let editing = read_author_screenshot(&output.join("air-wall-edit.png"))?;
        let placed = read_author_screenshot(&output.join("air-wall-placed.png"))?;
        let edge = read_author_screenshot(&output.join("air-wall-edge.png"))?;
        let mesh_outline = read_author_screenshot(&output.join("mesh-object-outline.png"))?;
        let palette_outside = read_author_screenshot(&output.join("selection-color-pointer-outside.png"))?;
        let cyan_outline = read_author_screenshot(&output.join("mesh-object-outline-cyan.png"))?;
        let terrain_outline = read_author_screenshot(&output.join("height-terrain-outline.png"))?;
        let face = read_author_screenshot(&output.join("air-wall-face.png"))?;
        let collision_row = read_author_screenshot(&output.join("mesh-collision-row.png"))?;
        let vertex_markers = read_author_screenshot(&output.join("mesh-vertex-markers.png"))?;
        let face_outline = read_author_screenshot(&output.join("mesh-face-outline.png"))?;
        // 父进程独立回读夹具个人偏好，确认实际选择已通过原偏好写者落盘。
        let preferences = fs::read(output.join("isolated-preferences.author.json"))
            .map_err(|error| format!("无法读取本轮的作者偏好：{error}"))?;
        let preferences: Value = serde_json::from_slice(&preferences).map_err(|error| error.to_string())?;
        if preferences["editor"]["selection_color"] != "cyan" {
            return Err("工具栏选择的青色未保存到隔离的作者偏好".into());
        }
        if stored.paths.iter().any(|path| path.surface.is_none()) || walls[0].get("thickness").is_some() {
            return Err("保存后应保留点与面修改的网格数据".into());
        }
        steps.push(json!({"stage":"place_and_save_air_walls","passed":true,"preview":preview,"movement":movement,"editing":editing,"face":face,"placed":placed,"walls":walls}));
        steps.push(json!({"stage":"pick_individual_wall_edges","passed":true,"picked_edges":2,"screenshot":edge}));
        steps.push(json!({"stage":"mesh_object_selection_outline","passed":true,"mesh":mesh_outline,
            "palette_pointer_outside":palette_outside,"cyan_mesh":cyan_outline,
            "wall":placed,"height_terrain":terrain_outline,"stored_color":"cyan"}));
        steps.push(json!({"stage":"mesh_edit_feedback_and_window_focus","passed":true,
            "collision_row":collision_row,"vertex_markers":vertex_markers,"face_outline":face_outline,
            "focus_events":"injected"}));
        let reopened = reopen_tree(&root, target, &work.join("editor-2"), control, Some(mode))?;
        let document = &reopened["current_author_document"];
        if reopened["author_save_requested"] != false || document["scene_id"] != "M1-SAMPLE"
            || document["reopened_source_node"]["air_walls"] != *walls || fs::read(path).map_err(|e| e.to_string())? != bytes {
            return Err("重开未恢复同一组空气墙".into());
        }
        steps.push(json!({"stage":"reopen_saved_air_walls","passed":true,"walls":walls}));
        return Ok(());
    }
    if mode == "environment" {
        let environment = &proof["scene_tree"]["startup"]["environment"];
        let id = environment["profile_id"].as_str().ok_or("环境验收缺少新建方案身份")?;
        let name = environment["profile_name"].as_str().ok_or("环境验收缺少新建方案名称")?;
        let diffuse = environment["diffuse"].as_f64().ok_or("缺少全局补光拖动的实际松手值")? as f32;
        let simulation: feathrise_scene_content::EnvironmentSimulation =
            serde_json::from_value(environment["simulation"].clone()).map_err(|error| error.to_string())?;
        let local_simulation: feathrise_scene_content::EnvironmentSimulation =
            serde_json::from_value(environment["local_simulation"].clone()).map_err(|error| error.to_string())?;
        // 独立重算四分之一和四分之三落点。取整后的实际像素、轨道和最终分钟必须全部匹配。
        let clicked_hour = |hit: &Value, fraction: f64| -> Option<f32> {
            let width = hit["width"].as_f64().filter(|w| *w > 0.)?;
            let center = hit["center"].as_f64()?;
            let pixel = hit["pixel"].as_f64()?;
            if pixel != (center + ((7. + 246. * fraction) / 260. - 0.5) * width).round() { return None; }
            let ratio = (((pixel - center) / width + 0.5) * 260. - 7.) / 246.;
            Some((ratio * 1440.).round() as f32 / 60.)
        };
        if clicked_hour(&environment["global_click"], 0.25) != Some(simulation.hour) || simulation.month != 9 || !simulation.paused
            || simulation.weather_mode_index != 3 || (simulation.weather_transition - 0.5).abs() > 0.01
            || simulation.wind_grade != Some(12.34)
            || clicked_hour(&environment["local_click"], 0.75) != Some(local_simulation.hour)
            || local_simulation.wind_grade != Some(0.0)
            || environment["inherited_default_verified"] != true
            || environment["shared_controls_hidden"] != true
            || environment["runtime_adopted"] != true
            || environment["local_zero_wind_adopted"] != true
            || environment["follow_weather_adopted"] != true
            || environment["undo_redo_verified"] != true
            || environment["local_restored"] != true
            || environment["skybox_picker_cancelled"] != true
            || environment["drag_save_verified"] != true
            || environment["linked_profile_opened"] != true
        { return Err("原环境控件未完成全局配置、独立副本和继承只读验收".into()); }
        // 原 Save 完成后，宿主独立读回两个正式文件，不能用窗口草稿冒充落盘。
        let assets = &project.context.asset_roots[0];
        let library_path = assets.join(feathrise_scene_content::WORLD_ENVIRONMENT_ASSET_PATH);
        let manifest_path = assets.join(CLOSE_SCENE_MANIFEST_PATH);
        let library_bytes = fs::read(&library_path).map_err(|error| error.to_string())?;
        let manifest_bytes = fs::read(&manifest_path).map_err(|error| error.to_string())?;
        let library: feathrise_scene_content::WorldEnvironmentAsset =
            serde_json::from_slice(&library_bytes).map_err(|error| error.to_string())?;
        let manifest: feathrise_scene_content::SceneManifestAsset =
            serde_json::from_slice(&manifest_bytes).map_err(|error| error.to_string())?;
        library.validate()?;
        manifest.environment.validate()?;
        let resolved = feathrise_scene_content::resolve_scene_environment(
            &manifest.environment, &library.celestial_lighting, &library.library,
        );
        if library.library.default_profile_id != id
            || library.library.profiles.get(id).is_none_or(|profile| profile.name != name)
            || manifest.environment.source != feathrise_scene_content::SceneEnvironmentSource::Shared(id.to_owned())
            || resolved.profile_id.as_deref() != Some(id) || resolved.missing_profile.is_some()
            || library.library.profiles.get(id).is_none_or(|profile| profile.appearance.simulation != simulation)
            || resolved.environment.simulation != Some(simulation)
            || resolved.environment.environment_diffuse_intensity != diffuse
            || manifest.environment.environment_diffuse_intensity != diffuse
            || manifest.environment.simulation != Some(local_simulation)
            || resolved.environment.skybox_path.as_deref() != Some("00-sky/day.ktx2")
            || manifest.environment.skybox_path.as_deref() != Some("00-sky/night.ktx2")
        {
            return Err("工程默认、场景引用和保存后的生效环境必须同属界面新建的方案".into());
        }
        let screenshot = read_author_screenshot(&output.join("scene-tree-environment.png"))?;
        let local_screenshot = read_author_screenshot(&output.join("scene-tree-environment-local.png"))?;
        let library_screenshot = read_author_screenshot(&output.join("scene-tree-environment-library.png"))?;
        let original_screenshot = read_author_screenshot(&output.join("scene-tree-environment-original.png"))?;
        let default_screenshot = read_author_screenshot(&output.join("scene-tree-environment-default.png"))?;
        let (id, name) = (id.to_owned(), name.to_owned());
        steps.push(json!({"stage":"create_share_and_save_environment","passed":true,
            "profile_id":id,"profile_name":name,"simulation":simulation,"local_simulation":local_simulation,
            "screenshot":screenshot,"local_screenshot":local_screenshot,"library_screenshot":library_screenshot,
            "original_screenshot":original_screenshot,"default_screenshot":default_screenshot,"report":observed}));
        let output = work.join("editor-2");
        let reopened = reopen_tree(&root, target, &output, control, Some(mode))?;
        let document = &reopened["current_author_document"];
        let environment = &document["reopened_source_node"]["reopened_environment"];
        if reopened["author_save_requested"] != false || document["scene_id"] != "M1-SAMPLE"
            || environment["profile_id"] != id || environment["profile_name"] != name
            || environment["scene_source"] != "shared"
            || environment["visible_source"] != "当前使用：引用方案"
            || environment["diffuse"].as_f64().map(|v| v as f32) != Some(diffuse)
            || environment["simulation"] != serde_json::to_value(simulation).map_err(|error| error.to_string())?
            || environment["local_simulation"] != serde_json::to_value(local_simulation).map_err(|error| error.to_string())?
            || environment["shared_controls_hidden"] != true
            || environment["runtime_adopted"] != true
            || fs::read(&library_path).map_err(|error| error.to_string())? != library_bytes
            || fs::read(&manifest_path).map_err(|error| error.to_string())? != manifest_bytes
        {
            return Err("重开必须只读取已保存的共享方案，并在场景环境页显示同一方案".into());
        }
        let screenshot = read_author_screenshot(&output.join("native-editor.png"))?;
        steps.push(json!({"stage":"reopen_saved_environment","passed":true,
            "profile_id":id,"profile_name":name,"screenshot":screenshot,"report":reopened}));
        return Ok(());
    }
    let placement_path = fixture::SAMPLE_SCENE_GLB; // 场景树种子和保存均使用 M1-SAMPLE 私有 scene.glb。
    let glb_path = project.context.asset_roots[0].join(placement_path);
    let saved = fs::read(&glb_path).map_err(|error| error.to_string())?;
    let folder_glb = bevy::gltf::gltf::Glb::from_slice(&saved).map_err(|error| error.to_string())?;
    let folder_document: Value = serde_json::from_slice(&folder_glb.json).map_err(|error| error.to_string())?;
    let startup = &proof["scene_tree"]["startup"];
    if mode == "materials" {
        let source = project.context.asset_roots[0].join("scene/probe.glb");
        let model = fs::read(&source).map_err(|e| e.to_string())?;
        for bytes in [&saved, &model] {
            let glb = bevy::gltf::gltf::Gltf::from_slice(bytes).map_err(|e| e.to_string())?;
            if glb.materials().any(|m| m.name() == Some("验收闲置材质"))
                || !glb.meshes().flat_map(|m| m.primitives()).any(|p| p.material().index() == Some(0))
            { return Err("材质清理未写盘或图元引用未重排".into()); }
        }
        let source_menu = read_author_screenshot(&output.join("source-material-menu.png"))?;
        let main_menu = read_author_screenshot(&output.join("main-material-menu.png"))?;
        steps.push(json!({"stage":"scene_tree_material_cleanup","passed":true,"source":source_menu,"main":main_menu,"report":observed}));
        let reopened = reopen_tree(&root, target, &work.join("editor-2"), control, Some(mode))?;
        if reopened["current_author_document"]["reopened_source_node"]["placement"] != "sample-model"
            || fs::read(glb_path).map_err(|e| e.to_string())? != saved || fs::read(source).map_err(|e| e.to_string())? != model
        { return Err("重开后材质清理结果或引用实例不符".into()); }
        steps.push(json!({"stage":"reopen_scene_materials","passed":true,"report":reopened}));
        return Ok(());
    }
    if let Some(source) = loose_source {
        // 正常摆放回读只遍历场景根，不能据此断言移除后节点表已经清空。
        let nodes = folder_document["nodes"].as_array().ok_or("移除后主 GLB 缺少节点表")?;
        let source_path = project.context.asset_roots[0].join("scene/probe.glb");
        if startup["removed"] != json!(["scene-tree-group-0", "scene-tree-group-1"])
            || nodes.iter().any(|node| matches!(node["extras"]["feathrise_id"].as_str(),
                Some("scene-tree-group-0" | "scene-tree-group-1" | "detached-placement")) || node["name"] == "123")
            || !nodes.iter().any(|node| node["name"] == "验收独立节点")
            || fs::read(&source_path).map_err(|e| e.to_string())? != source
        { return Err("连续移除同名摆放后留下空节点或改变了独立节点和源文件".into()); }
        let menu = read_author_screenshot(&output.join("scene-tree-loose-menu.png"))?;
        steps.push(json!({"stage":"remove_saved_glb_instances","passed":true,"menu":menu,"report":observed}));
        let output = work.join("editor-2");
        let reopened = reopen_tree(&root, target, &output, control, Some(mode))?;
        let tree = &reopened["current_author_document"]["reopened_source_node"];
        if reopened["author_save_requested"] != false || tree["placement"] != "sample-model"
            || tree["loose_removed_visible"] != false || fs::read(glb_path).map_err(|e| e.to_string())? != saved
            || fs::read(source_path).map_err(|e| e.to_string())? != source
        { return Err(format!("重开后存在残留摆放或同源实例不符：{tree}")); }
        let screenshot = read_author_screenshot(&output.join("native-editor.png"))?;
        steps.push(json!({"stage":"reopen_after_glb_removals","passed":true,"screenshot":screenshot,"report":reopened}));
        return Ok(());
    }
    if mode == SCENE_TREE_RECT_LIGHT {
        use bevy::math::Quat;

        // 宿主按实窗返回的摆放身份直接读原 GLB，独立核对面光扩展数据和标准节点变换。
        let id = startup["rect_light"].as_str().filter(|id| !id.is_empty()).ok_or("窗口未报告矩形面光源身份")?;
        let node = folder_document["nodes"].as_array()
            .and_then(|nodes| nodes.iter().find(|node| node["extras"]["feathrise_id"].as_str() == Some(id)))
            .ok_or("主 GLB 未保存本轮矩形面光源节点")?;
        let optics = &node["extras"]["feathrise_rect_light"];
        let expected_rotation = Quat::from_rotation_x((-70.0_f32).to_radians());
        let rotation = serde_json::from_value::<[f32; 4]>(node["rotation"].clone())
            .map(Quat::from_array)
            .is_ok_and(|rotation| rotation.abs_diff_eq(expected_rotation, 0.0001)
                || rotation.abs_diff_eq(-expected_rotation, 0.0001));
        let color = optics["color"].as_array().is_some_and(|color| {
            color.iter().map(Value::as_f64).eq([Some(0.5), Some(1.0), Some(1.0)])
        });
        // 射程通过视口拖动，采用和点光/聚光拖动相同的浮点容差。
        if !color || optics["intensity"].as_f64() != Some(1600.0)
            || optics["range"].as_f64().is_none_or(|range| (range - 8.0).abs() >= 0.08)
            || optics["width"].as_f64() != Some(2.5) || optics["height"].as_f64() != Some(1.5)
            || node["translation"][1].as_f64() != Some(4.75) || !rotation
            || node["extensions"].get("KHR_lights_punctual").is_some()
        {
            return Err(format!("落盘矩形面光的参数、节点变换或编码不符：{node}"));
        }
        let screenshot = read_author_screenshot(&output.join("scene-tree-rect-light.png"))?;
        steps.push(json!({"stage":"create_edit_and_save_rect_light","passed":true,"placement_id":id,
            "saved_node":node,"screenshot":screenshot,"report":observed}));
        let output = work.join("editor-2");
        let reopened = reopen_tree(&root, target, &output, control, Some(mode))?;
        let document = &reopened["current_author_document"];
        if reopened["author_save_requested"] != false || document["scene_id"] != "M1-SAMPLE"
            || document["reopened_source_node"]["reopened_rect_light"].as_str() != Some(id)
            || fs::read(&glb_path).map_err(|error| error.to_string())? != saved
        {
            return Err("重开未从已保存的 GLB 恢复同一个矩形面光源组件".into());
        }
        let screenshot = read_author_screenshot(&output.join("native-editor.png"))?;
        steps.push(json!({"stage":"reopen_saved_rect_light","passed":true,"placement_id":id,
            "screenshot":screenshot,"report":reopened}));
        return Ok(());
    }
    if mode == SCENE_TREE_WIND_ZONE {
        // 宿主从独立文件读回普通摆放节点。对照包含位姿和尺寸的标准 TRS 与风区数值。
        let wind = &startup["wind_zone"];
        let id = wind["id"].as_str().ok_or("窗口未报告局部风区的摆放身份")?;
        let node = folder_document["nodes"].as_array()
            .and_then(|nodes| nodes.iter().find(|node| node["extras"]["feathrise_id"].as_str() == Some(id)))
            .ok_or("主 GLB 未保存本轮局部风区节点")?;
        let parameters = &node["extras"]["feathrise_wind_zone"];
        if parameters["wind_grade"] != wind["wind_grade"] || parameters["edge_fade"] != wind["edge_fade"]
            || !same_wind_zone_pose(node, wind) || node.get("mesh").is_some()
        {
            return Err(format!("局部风区的落盘参数或节点变换不符：{node}"));
        }
        let screenshot = read_author_screenshot(&output.join("scene-tree-wind-zone.png"))?;
        steps.push(json!({"stage":"create_edit_and_save_wind_zone","passed":true,
            "placement_id":id,"saved_node":node,"screenshot":screenshot,"report":observed}));
        let output = work.join("editor-2");
        let reopened = reopen_tree(&root, target, &output, control, Some(mode))?;
        let document = &reopened["current_author_document"];
        let restored = &document["reopened_source_node"]["reopened_wind_zone"];
        if reopened["author_save_requested"] != false || document["scene_id"] != "M1-SAMPLE"
            || restored["id"].as_str() != Some(id)
            || restored["wind_grade"] != wind["wind_grade"] || restored["edge_fade"] != wind["edge_fade"]
            || !same_wind_zone_pose(restored, wind)
            || fs::read(&glb_path).map_err(|error| error.to_string())? != saved
        {
            return Err(format!("重开未从已保存的 GLB 还原同一个风区：{restored}"));
        }
        let screenshot = read_author_screenshot(&output.join("native-editor.png"))?;
        steps.push(json!({"stage":"reopen_saved_wind_zone","passed":true,"placement_id":id,
            "screenshot":screenshot,"report":reopened}));
        return Ok(());
    }
    let placement = proof["new_placement_id"].as_str().ok_or("保存报告缺少本轮新增摆放 ID")?;
    let saved = feathrise_scene_content::read_scene_placements(&saved, placement_path)?;
    if saved.scene_id.as_str() != "M1-SAMPLE" || !saved.placements.iter().any(|record| record.id == placement) {
        return Err("本轮立方体未随原保存写入该场景的 GLB".into());
    }
    let mut saved_light_ids = Value::Null;
    let mut saved_light_optics = Value::Null;
    if startup["glb_menu"]["local_lights_supported"] == true {
        let definitions = folder_document["extensions"]["KHR_lights_punctual"]["lights"].as_array().ok_or("主 GLB 缺少标准灯光表")?;
        let nodes = folder_document["nodes"].as_array().ok_or("主 GLB 缺少节点")?;
        let id = |kind: &str, cd: f64, range: f64| nodes.iter().find_map(|node| {
            let index = node["extensions"]["KHR_lights_punctual"]["light"].as_u64()? as usize;
            let light = definitions.get(index)?;
            (light["type"] == kind && light["intensity"].as_f64() == Some(cd) && light["range"].as_f64().is_some_and(|r| (r - range).abs() < 0.08))
                .then(|| Some((node["extras"]["feathrise_id"].as_str()?, light))).flatten()
        });
        let (point_id, point) = id("point",650.0,9.0).ok_or("已保存点光源缺少编辑后的光强或范围")?;
        let (spot_id, spot) = id("spot",850.0,14.0).ok_or("已保存聚光灯缺少编辑后的光强或范围")?;
        let cone = &spot["spot"];
        let inner = cone["innerConeAngle"].as_f64().ok_or("保存的聚光灯缺少内锥角")?.to_degrees();
        let outer = cone["outerConeAngle"].as_f64().ok_or("保存的聚光灯缺少外锥角")?.to_degrees();
        if (inner - 15.0).abs() >= 0.08 || (outer - 32.0).abs() >= 0.08 { return Err("落盘的聚光半角与视口拖动不一致".into()); }
        saved_light_ids = json!({"point":point_id, "spot":spot_id});
        saved_light_optics = json!({"point_range_m":point["range"], "spot_range_m":spot["range"], "spot_inner_deg":inner, "spot_outer_deg":outer});
    }
    if mode == "lights" {
        if saved_light_ids.is_null() || startup["dragged_local_lights"] != saved_light_ids { return Err("已保存的灯具身份与实拖不符".into()); }
        let point = read_author_screenshot(&output.join("scene-tree-point-light-range.png"))?;
        let spot = read_author_screenshot(&output.join("scene-tree-local-lights.png"))?;
        steps.push(json!({"stage":"drag_local_light_handles_and_save","passed":true,"optics":saved_light_optics,
            "point_screenshot":point,"spot_screenshot":spot,"report":observed}));
        let output = work.join("editor-2");
        let reopened = reopen_tree(&root, target, &output, control, Some(mode))?;
        if reopened["author_save_requested"] != false || reopened["current_author_document"]["reopened_source_node"]["reopened_local_lights"] != saved_light_ids {
            return Err("重开的实际灯光组件、姿态或身份与已保存节点不符".into());
        }
        steps.push(json!({"stage":"reopen_saved_local_light_handles","passed":true,"saved_local_lights":saved_light_ids,"report":reopened}));
        return Ok(());
    }
    let parents = &folder_document["extras"]["feathrise_object_folder_parents"];
    if parents["验收文件夹"] != "验收目标" || parents["验收子文件夹"] != "验收文件夹" {
        return Err("场景 GLB 未保存新建子文件夹或整夹移动的父级关系".into());
    }
    if ["main_glb_icons_indented_14_px", "terrain_and_object_icons_aligned", "height_terrain_has_one_caption",
        "source_mesh_indented_14_px", "initial_glb_arrows_visible"]
        .into_iter().any(|key| startup["layout"][key] != true)
        || startup["glb_menu"]["creation_submenu_beside_unchanged_main"] != true
    {
        return Err("场景树层级、小箭头或侧开新建子菜单缺少实际布局回执".into());
    }
    let [water_target, water_neighbor] = fixture::SCENE_TREE_WATER_IDS;
    let mut expected_water = json!({
        "target":{"id":water_target,"enabled":false,"hidden":true,"locked":true},
        "neighbor":{"id":water_neighbor,"enabled":true,"hidden":false,"locked":false},
    });
    let manifest: Value = serde_json::from_slice(&fs::read(project.context.asset_roots[0].join(CLOSE_SCENE_MANIFEST_PATH))
        .map_err(|error| error.to_string())?).map_err(|error| error.to_string())?;
    let stored_water = &manifest["scene_layers"]["still_water"]["root"];
    if startup["still_water"] != expected_water
        || stored_water != &json!({"disabled":[water_target],"locked":[water_target]})
    {
        return Err("静水子行未分别改变目标状态，或工程清单未只保存目标的参与与锁定".into());
    }
    let new_folder = startup["root_folder_from_blank"].as_str().ok_or("缺少空白处新建目录的回执")?;
    let deleted = startup["glb_menu"]["source_staged_for_permanent_deletion"].as_str().ok_or("缺少永久删除 GLB 的菜单回执")?;
    let deleted_path = format!("scenes/M1-SAMPLE/models/{deleted}.glb");
    if project.context.asset_roots[0].join(&deleted_path).try_exists().map_err(|error| error.to_string())?
        || saved.placements.iter().any(|record| record.asset_path == deleted_path)
    {
        return Err("永久删除后，源 GLB 与摆放记录应同时离开已保存的场景".into());
    }
    if !saved.placements.iter().any(|record|
        matches!(&record.asset_target, feathrise_scene_content::ScenePlacementAssetTarget::EditableMesh { geometry, .. } if geometry.is_open()))
    {
        return Err("从主 GLB 新建的平面未经过原保存链写入".into());
    }
    if startup["glb_menu"]["created_main_cuboid_at_local_origin"] != true
        || startup["glb_menu"]["created_source_cuboid_at_local_origin"] != true
        || !saved.placements.iter().any(|record| record.id != placement
            && matches!(&record.asset_target, feathrise_scene_content::ScenePlacementAssetTarget::Cuboid { .. })
            && record.translation == [0.0; 3] && record.terrain_offset == 0.0
            && record.height_mode == feathrise_scene_content::ScenePlacementHeightMode::FixedHeight)
    {
        return Err("右键新建立方体缺少当前 GLB 本地原点或主场景固定高度的落盘证据".into());
    }
    if !saved.placements.iter().any(|record| record.asset_path == "scene/probe.glb" && record.editor.group == new_folder) {
        return Err("从活动选择窗口添加的 GLB 没有保存在右键指向的文件夹".into());
    }
    for (index, group) in ["", new_folder].into_iter().enumerate() {
        let name = startup["empty_glbs"][index].as_str().ok_or("缺少空 GLB 创建回执")?;
        let relative = format!("scenes/M1-SAMPLE/models/{name}.glb");
        if !saved.placements.iter().any(|record| record.asset_path == relative && record.editor.group == group) {
            return Err(format!("新建空 GLB 未按场景树归属保存：{relative}"));
        }
        let bytes = fs::read(project.context.asset_roots[0].join(&relative)).map_err(|error| error.to_string())?;
        let model = bevy::gltf::gltf::Gltf::from_slice(&bytes).map_err(|error| error.to_string())?;
        if model.default_scene().is_none_or(|scene| scene.nodes().next().is_some()) || model.meshes().next().is_some() {
            return Err(format!("新建 GLB 没有保存为可独立读取的空场景：{relative}"));
        }
    }
    for (id, x) in [("scene-tree-group-0", 24.0), ("scene-tree-group-1", 36.0)] {
        if !saved.placements.iter().any(|record| record.id == id && record.editor.group == "验收文件夹"
            && record.asset_path == "scene/probe.glb" && record.translation == [x, 2.0, 12.0]) {
            return Err("改名后的文件夹未与原成员一起写入场景 GLB".into());
        }
    }
    let source = fs::read(project.context.asset_roots[0].join("scene/probe.glb")).map_err(|error| error.to_string())?;
    let source = bevy::gltf::gltf::Glb::from_slice(&source).map_err(|error| error.to_string())?;
    let source: Value = serde_json::from_slice(&source.json).map_err(|error| error.to_string())?;
    let local_x = source["nodes"][0]["translation"][0].as_f64();
    // 世界 7.5 米扣除整件 5 米和父节点 1.25 米，只有网格的源局部位置应改变。
    if local_x != Some(1.25) || source["nodes"][0]["name"] != "验收网格"
        || source["nodes"][1]["translation"][0].as_f64() != Some(1.25)
        || !saved.placements.iter().any(|record| record.id == "sample-model" && record.translation[0] == 5.0)
    {
        return Err("保存的源 GLB 节点名称或局部 X 未正确写回".into());
    }
    let baseline = bevy::gltf::gltf::Glb::from_slice(include_bytes!("../tests/fixtures/scene/probe.glb"))
        .map_err(|error| error.to_string())?;
    let baseline: Value = serde_json::from_slice(&baseline.json).map_err(|error| error.to_string())?;
    let position = |doc: &Value| doc["meshes"][0]["primitives"][0]["attributes"]["POSITION"].as_u64().map(|index| index as usize);
    let original = position(&baseline).ok_or("原夹具位置访问器缺失")?;
    let applied = position(&source).ok_or("保存的网格位置访问器缺失")?;
    if original == applied || source["nodes"][0]["scale"][0].as_f64() != Some(1.0)
        || source["accessors"][applied]["max"][0].as_f64() != baseline["accessors"][original]["max"][0].as_f64().map(|x| x * 2.0)
    { return Err("应用缩放后没有归一姿态并写入二倍的真实源网格几何".into()); }
    let nodes = folder_document["nodes"].as_array().ok_or("清理后主 GLB 缺少节点表")?;
    if nodes.iter().any(|node| node["extras"]["feathrise_id"] == "detached-placement" || node["name"] == "验收已移除摆放")
        || !nodes.iter().any(|node| node["name"] == "验收独立节点") {
        return Err("清理未移除旧摆放数据或误删了独立节点".into());
    }
    let loose_menu = read_author_screenshot(&output.join("scene-tree-loose-menu.png"))?;
    let screenshot = read_author_screenshot(&output.join("scene-tree-startup.png"))?;
    let coordinates = read_author_screenshot(&output.join("scene-tree-glb-coordinates.png"))?;
    let cube_properties = read_author_screenshot(&output.join("scene-tree-cube-properties.png"))?;
    let drag_preview = read_author_screenshot(&output.join("scene-tree-drag-preview.png"))?;
    let nested_folder = read_author_screenshot(&output.join("scene-tree-nested-folder.png"))?;
    let creation_submenu = read_author_screenshot(&output.join("scene-tree-new-glb-submenu.png"))?;
    let still_water = read_author_screenshot(&output.join("scene-tree-still-water-toggles.png"))?;
    let local_lights = (!saved_light_ids.is_null()).then(|| read_author_screenshot(&output.join("scene-tree-local-lights.png"))).transpose()?;
    let point_range = (!saved_light_ids.is_null()).then(|| read_author_screenshot(&output.join("scene-tree-point-light-range.png"))).transpose()?;
    steps.push(json!({"stage":"scene_tree_startup_in_original_editor","passed":true,"report":observed,"saved_placement_id":placement,
        "loose_cleanup_menu":loose_menu,"startup_screenshot":screenshot,"source_coordinates_screenshot":coordinates,"mesh_properties_screenshot":cube_properties,
        "drag_preview_screenshot":drag_preview,"nested_folder_screenshot":nested_folder,"creation_submenu_screenshot":creation_submenu,
        "still_water_screenshot":still_water,"saved_still_water":stored_water,
        "local_lights_screenshot":local_lights,"point_range_screenshot":point_range,"saved_local_lights":saved_light_ids,"saved_light_optics":saved_light_optics,
        "renamed_folder":"验收文件夹",
        "saved_source_local_x":local_x,"saved_source_name":"验收网格","applied_scale_x":1.0}));

    let output = work.join("editor-2");
    let reopened = reopen_tree(&root, target, &output, control, None)?;
    let node = &reopened["current_author_document"]["reopened_source_node"];
    if node["reopened_local_lights"] != saved_light_ids {
        return Err(format!("重开后的真实灯光组件或变换与已保存节点不符：{}", node["reopened_local_lights"]));
    }
    expected_water["target"]["hidden"] = json!(false); // 眼睛只作用于作者进程，重开恢复可见偏好。
    if node["reopened_still_water"] != expected_water {
        return Err(format!("重开工程后静水子行参与、锁定或临时显隐不符：{}", node["reopened_still_water"]));
    }
    if reopened["author_save_requested"] != false || node["placement"] != "sample-model"
        || node["reopened_loose_visible"] != true
        || node["local_x"].as_f64() != Some(1.25) || node["world_x"].as_f64() != Some(7.5)
        || node["reopened_folder_parent"] != "验收目标" || node["reopened_folder_members"] != 2
        || node["reopened_created_child_parent"] != "验收文件夹"
        || node["reopened_empty_glbs"] != true || node["reopened_picked_glb"] != true
    {
        return Err(format!("重开工程后未采用已保存的源节点变换：{node}"));
    }
    let screenshot = read_author_screenshot(&output.join("native-editor.png"))?;
    steps.push(json!({"stage":"saved_source_node_reopened_in_original_editor","passed":true,"report":reopened,"screenshot":screenshot}));
    Ok(())
}

#[cfg(windows)]
fn run_scene_tree_follow(root: &Path, work: &Path, target: &Path, control: &BuildControl, steps: &mut Vec<Value>) -> Result<(), String> {
    use feathrise_scene_content::read_scene_placements;

    const BATCH_MEMBERS: [&str; 2] = ["scene-tree-group-0", "scene-tree-group-2"];
    const BATCH_GROUP: &str = "定位父文件夹";
    let assets = root.join("assets");
    let relative = fixture::SAMPLE_SCENE_GLB;
    let scene = assets.join(relative);
    let source = assets.join("scene/probe.glb");
    let original = fs::read(&source).map_err(|error| error.to_string())?;
    let before = fs::read(&scene).map_err(|error| error.to_string())?;
    let output = work.join("editor-1");
    let (project, observed) = save_scene_tree(root, target, &output, control, "follow")?;
    let proof = &observed["author_save"]["scene_tree"]["startup"]["follow"];
    if ["off_did_not_expand", "parents_expanded_and_scrolled", "off_preserved_scroll", "viewport_mesh_edit",
        "magnifier_opened", "ctrl_f_opened_same_dialog"].into_iter().any(|key| proof[key] != true)
        || proof["search_revealed_placement"] != "sample-model"
        || proof["asset"]["disabled_kept_collapsed"] != true || proof["asset"]["mesh_selected"] != "ProjectAssetQuad"
        || proof["asset"]["compact_pick_without_follow"] != true || proof["asset"]["selected_object"] != "ProjectAssetNode"
    { return Err(format!("场景树跟随与查找缺少原窗口回执：{proof}")); }
    let eyes = &proof["scene_root_eye"];
    if ["hide_all", "individual_show", "right_eye_isolate", "restore_all"]
        .into_iter().any(|key| eyes[key] != true)
    { return Err(format!("场景树全隐、复显或独显缺少原窗口回执：{eyes}")); }
    if proof["asset"]["scene0_eye"] != true || proof["asset"]["search_selected_node"] != "CoordinateParent" {
        return Err(format!("普通 GLB 缺少公共树查找、眼睛或正式网格显隐回执：{}", proof["asset"]));
    }
    let tree_scope = &proof["asset"]["tree_document_scope"];
    if *tree_scope != json!({"scene_label":"场景树", "glb_label":"GLB树",
        "returned_scene_label":"场景树", "main_metadata_hidden":true, "source_metadata_visible":true})
    { return Err(format!("切换文档后的树页签或元数据显隐不符：{tree_scope}")); }
    let expected_settings = json!({"follow_selection": true, "compact": true});
    if proof["scene_tree_settings"] != expected_settings {
        return Err(format!("原窗口未通过实际按钮开启两项场景树设置：{}", proof["scene_tree_settings"]));
    }
    // 首窗退出后独立回读工程偏好；场景作者保存回执不能证明这两项设置已经落盘。
    let launch_path = project.context.checked_launch_settings_file()?;
    let launch_bytes = fs::read(&launch_path).map_err(|error| format!("无法读取夹具工程启动配置：{error}"))?;
    let launch: Value = serde_json::from_slice(&launch_bytes).map_err(|error| error.to_string())?;
    if launch["format"] != 1 || launch["scene_tree"] != expected_settings {
        return Err(format!("夹具工程启动配置里的场景树设置不符：{}", launch["scene_tree"]));
    }
    let sidebar = &proof["asset"]["sidebar"];
    if ["file_glb_preview", "file_glb_tools_hidden", "main_glb_preview_hidden"]
        .into_iter().any(|key| sidebar[key] != true)
    { return Err(format!("GLB 属性栏缺少原窗口回执：{sidebar}")); }
    let management = &proof["management"];
    if ["expanded_descendants", "collapsed_other_branches", "ctrl_toggle_and_shift_range", "undo_and_redo"]
        .into_iter().any(|key| management[key] != true)
        || management["batch_transactions"] != 5 || management["batch_group"] != BATCH_GROUP
        || management["batch_members"] != json!(BATCH_MEMBERS)
    { return Err(format!("场景树分支操作或批量管理缺少原窗口回执：{management}")); }
    let saved = fs::read(&scene).map_err(|error| error.to_string())?;
    let before = read_scene_placements(&before, relative)?;
    let after = read_scene_placements(&saved, relative)?;
    // 预计只保存两份摆放的目标归属，逐条回读正式 GLB 验证其它记录和字段。
    let expected = before.placements.iter().cloned().map(|mut record| {
        if BATCH_MEMBERS.contains(&record.id.as_str()) {
            std::sync::Arc::make_mut(&mut record.editor).group = BATCH_GROUP.to_owned();
        }
        record
    });
    if after.placements.len() != before.placements.len() + 1
        || expected.into_iter().any(|record| !after.placements.contains(&record))
        || fs::read(&source).map_err(|error| error.to_string())? != original
    { return Err("实窗保存结果缺少批量归属，或意外改动了既有摆放及源 GLB".into()); }
    let follow = read_author_screenshot(&output.join("scene-tree-follow.png"))?;
    let mesh = read_author_screenshot(&output.join("scene-tree-viewport-mesh.png"))?;
    let search = read_author_screenshot(&output.join("scene-tree-search.png"))?;
    let pick = read_author_screenshot(&output.join("scene-tree-asset-pick.png"))?;
    let asset = read_author_screenshot(&output.join("scene-tree-asset-follow.png"))?;
    let batch = read_author_screenshot(&output.join("scene-tree-batch-menu.png"))?;
    let file_sidebar = read_author_screenshot(&output.join("scene-tree-file-glb-sidebar.png"))?;
    let main_sidebar = read_author_screenshot(&output.join("scene-tree-main-glb-sidebar.png"))?;
    steps.push(json!({"stage":"scene_tree_follow_and_search_in_original_editor","passed":true,
        "report":observed,"follow_screenshot":follow,"viewport_mesh_screenshot":mesh,"search_screenshot":search,
        "asset_pick_screenshot":pick,"asset_follow_screenshot":asset,"batch_menu_screenshot":batch,
        "file_glb_sidebar_screenshot":file_sidebar,"main_glb_sidebar_screenshot":main_sidebar,
        "tree_document_scope":tree_scope,"saved_scene_tree_settings":launch["scene_tree"]}));

    let reopened = reopen_tree(root, target, &work.join("editor-2"), control, Some("follow"))?;
    let proof = &reopened["current_author_document"]["reopened_source_node"];
    if proof["scene_tree_settings"] != expected_settings || proof["nested_parent"] != BATCH_GROUP
        || proof["batch_group"] != BATCH_GROUP || proof["batch_members"] != json!(BATCH_MEMBERS)
        || reopened["author_save_requested"] != false
        || fs::read(&scene).map_err(|error| error.to_string())? != saved
        || fs::read(&launch_path).map_err(|error| error.to_string())? != launch_bytes
    { return Err(format!("重开后场景树设置、文件夹层级或批量移动的网格状态不符：{proof}")); }
    steps.push(json!({"stage":"reopen_scene_tree_follow_fixture","passed":true,"report":reopened}));
    Ok(())
}

#[cfg(windows)]
fn run_scene_tree_glb(
    root: &Path,
    work: &Path,
    target: &Path,
    control: &BuildControl,
    steps: &mut Vec<Value>,
    mode: &str,
) -> Result<(), String> {
    const GROUP: &str = "验收根目录";
    let skinned = mode == "skinned-glb";
    let humanoid = mode == "glb" && std::env::var_os(SCENE_RIG_DIR).is_some();
    let source = if skinned { "scene/skinned_animated_rig.glb" } else if humanoid { "scene/actor.glb" } else { "scene/probe.glb" };
    let fixture = project::open(root)?;
    let asset_root = &fixture.context.asset_roots[0];
    let source_path = asset_root.join(source);
    // 仅向本次自建工程复制两份输入，首次打开与重开都不向子进程传递外部文件路径。
    let reference = if humanoid {
        if std::env::var("FEATHRISE_SCENE_TREE_OPEN_GLB_VALIDATION").as_deref() != Ok("1") {
            return Err("人形绑骨专项须同时开启源 GLB 入口验收".into());
        }
        let folder = std::path::PathBuf::from(std::env::var_os(SCENE_RIG_DIR).unwrap());
        for (input, relative) in [("人形.glb", source), ("01-待机.glb", "01-待机.glb")] {
            let mut file = fs::File::open(folder.join(input)).map_err(|e| e.to_string())?;
            let mut own = fs::File::create_new(asset_root.join(relative)).map_err(|e| e.to_string())?;
            std::io::copy(&mut file, &mut own).map_err(|e| e.to_string())?;
        }
        Some(fs::read(asset_root.join("01-待机.glb")).map_err(|e| e.to_string())?)
    } else { None };
    if skinned {
        use std::io::Write;
        // 复用动画预览的蒙皮夹具，保留普通场景验收使用的静态探针。
        fs::OpenOptions::new().write(true).create_new(true).open(&source_path)
            .and_then(|mut file| file.write_all(include_bytes!(
                "../crates/feathrise_editor_animation/tests/fixtures/animation_preview/skinned_animated_rig.glb"
            )))
            .map_err(|error| error.to_string())?;
    }
    let scene_path = asset_root.join(fixture::SAMPLE_SCENE_GLB);
    let source_before = fs::read(&source_path).map_err(|error| error.to_string())?;
    let before = feathrise_scene_content::read_scene_placements(
        &fs::read(&scene_path).map_err(|error| error.to_string())?,
        fixture::SAMPLE_SCENE_GLB,
    )?;
    // 夹具已有同源摆放，必须通过新增稳定 ID 区分这次选择和原场景里的引用。
    let existing: Vec<_> = before.placements.iter().filter(|record| record.asset_path == source).collect();
    if (!skinned && !humanoid && existing.is_empty()) || existing.iter().any(|record| record.editor.group == GROUP) {
        return Err("场景树夹具缺少原同源引用，或目标文件夹已包含源模型".into());
    }

    let output = work.join("editor-1");
    let (_, observed) = save_scene_tree(root, target, &output, control, mode)?;
    let proof = &observed["author_save"];
    if proof["original_save_sequence"].as_u64().and_then(|sequence| sequence.checked_add(1))
        != proof["successful_save_sequence"].as_u64()
    {
        return Err("添加已有 GLB 专项应由标准保存按钮产生且只产生一次成功保存回执".into());
    }
    let startup = &proof["scene_tree"]["startup"];
    let chosen = &startup["chosen_glb"];
    let id = chosen["id"].as_str().filter(|id| !id.is_empty()).ok_or("缺少文件窗口添加的 GLB ID")?;
    let identity = json!({"id":id,"asset_path":source,"group":GROUP});
    if chosen != &identity || proof["new_placement_id"] != id
        || startup["visible_tree_row"] != true || startup["rendered_instance"] != true
        || (skinned && startup["skinned_selection_border"] != true)
        || before.placements.iter().any(|record| record.id == id)
    {
        return Err(format!("首窗未将新 GLB 放到目标树行：{chosen}"));
    }

    let roundtrip = mode == "glb-roundtrip";
    let check_source = roundtrip || std::env::var("FEATHRISE_SCENE_TREE_OPEN_GLB_VALIDATION").as_deref() == Ok("1");
    let mounted_mesh = skinned && check_source;
    if check_source {
        let entry = &startup["source_glb_entry"];
        if ["dirty_blocked", "opened_without_timeline", "closed_and_reopened"]
            .into_iter().any(|key| entry[key] != true)
            || entry["saved_sequence_before"].as_u64().zip(entry["saved_sequence_after"].as_u64())
                .is_none_or(|(before, after)| after <= before)
            || entry["open_screenshot"] != "scene-tree-source-glb-open.png"
            || entry["reopen_screenshot"] != "scene-tree-source-glb-reopen.png"
        {
            return Err(format!("场景树源 GLB 入口缺少保存门、打开或重开回执：{entry}"));
        }
        let open = read_author_screenshot(&output.join("scene-tree-source-glb-open.png"))?;
        let reopen = read_author_screenshot(&output.join("scene-tree-source-glb-reopen.png"))?;
        // 蒙皮夹具的网格 0 挂在节点 5 上，不能把 Mesh 号当成 Node 号，也不能落到根骨骼。
        let actor = if humanoid { Some(bevy::gltf::gltf::Gltf::from_slice(&source_before).map_err(|e| e.to_string())?) } else { None };
        let (node, name) = if let Some(actor) = &actor {
            let node = actor.nodes().find(|n| n.mesh().is_some()).ok_or("人形夹具没有网格")?;
            (node.index(), node.name().ok_or("人形夹具没有对象名")?)
        } else if skinned { (5, "FixtureSurface") } else { (0, "ProjectAssetNode") };
        let mesh = &entry["mesh_node"];
        if mesh["placement"] != id || mesh["path"] != source || mesh["node"] != node || mesh["mesh"] != 0
            || mesh["visible_selected"] != true || mesh["timeline_closed"] != true || entry["returned_to_scene"] != true
            || mesh["screenshot"] != "scene-tree-source-glb-node.png"
            || mesh["source_glb_axes"].as_array().is_none_or(|axes| axes.len() != 9 || !axes.iter().all(Value::is_number))
            || mesh["fields"].as_array().is_none_or(|fields| {
                // 公共对象面板把文件元数据收在「来源信息」，九轴由上方可编辑控件回读。
                fields.first().and_then(Value::as_str) != Some("来源信息")
                    || fields.get(1).and_then(Value::as_str) != Some(name)
                    || !fields.contains(&json!(format!("Node{node}"))) || !fields.contains(&json!("Mesh0"))
                    || (skinned && !fields.contains(&json!("Skin0")))
            })
        {
            return Err(format!("源 GLB 网格对象未自动定位到正确节点或未能返回场景：{entry}"));
        }
        let located = read_author_screenshot(&output.join("scene-tree-source-glb-node.png"))?;
        if !roundtrip {
            if entry["same_scene_view_and_tabs"] != true { return Err("工具切换期间没有保留场景和镜头".into()); }
            let tools: &[&str] = if skinned { &["morph", "weights"] } else { &["rig"] };
            for &tool in tools {
                let receipt = &entry[tool];
                let screenshot = format!("scene-tree-source-glb-{tool}.png");
                if receipt["source"] != source || receipt["placement"] != id || receipt["screenshot"] != screenshot
                    || (skinned && (receipt["node"] != node || receipt["mesh"] != 0 || receipt["primitive"] != 0))
                    || (tool == "weights" && (receipt["heat_covers_skin"] != true || receipt["brush"] != "add"
                        || receipt["before"] != json!([0.0, 0.0, 0.0, 0.0])
                        || receipt["painted"][2].as_f64().is_none_or(|w| w <= 0.0 || w > 1.0)
                        || receipt["restored"] != receipt["before"]))
                    || (tool == "rig" && !receipt["inspection"]["landmarks"].is_u64())
                    || (tool == "morph" && (receipt["created"] != json!([0.0]) || receipt["restored"] != true))
                    || (skinned && (receipt["visible_mesh"]["pixel_check"] != true
                        || receipt["visible_mesh"]["vertices"] != 4))
                { return Err(format!("场景中打开 {tool} 未定位至原模型：{receipt}")); }
                if let Some(original) = &reference {
                    let product = "scene/actor_已绑骨.glb";
                    if receipt["output"] != product || receipt["reference"] != "01-待机.glb"
                        || fs::read(asset_root.join("01-待机.glb")).map_err(|e| e.to_string())? != *original
                    { return Err(format!("绑骨参考或输出文件不符：{receipt}")); }
                    let model = bevy::gltf::gltf::Gltf::open(asset_root.join(product)).map_err(|e| e.to_string())?;
                    let joints = model.skins().next().map_or(0, |skin| skin.joints().count());
                    if joints != 65 || !model.nodes().any(|node| node.mesh().is_some() && node.skin().is_some()) {
                        return Err("场景原位绑骨输出缺少预期骨架或蒙皮网格".into());
                    }
                    let result = read_author_screenshot(&output.join("scene-tree-source-glb-rig-result.png"))?;
                    steps.push(json!({"stage":"scene_rig_generated","passed":true,"joints":joints,"screenshot":result}));
                }
                let capture = read_author_screenshot(&output.join(screenshot))?;
                steps.push(json!({"stage":"scene_source_tool","passed":true,"tool":tool,"receipt":receipt,"screenshot":capture}));
            }
        }
        steps.push(json!({"stage":"open_source_glb_from_saved_scene","passed":true,
            "receipt":entry,"open_screenshot":open,"reopen_screenshot":reopen,"mesh_node_screenshot":located}));
    }

    // 编辑器已退出，宿主独立读取正式 scene.glb 和源 GLB，不能用窗口草稿冒充落盘。
    let saved_bytes = fs::read(&scene_path).map_err(|error| error.to_string())?;
    let saved = feathrise_scene_content::read_scene_placements(&saved_bytes, fixture::SAMPLE_SCENE_GLB)?;
    let added = saved.placements.iter().find(|record| record.id == id).ok_or("新增 GLB 未写入场景")?;
    let glb = bevy::gltf::gltf::Glb::from_slice(&saved_bytes).map_err(|error| error.to_string())?;
    let document: Value = serde_json::from_slice(&glb.json).map_err(|error| error.to_string())?;
    let extras = &document["extras"];
    if before.scene_id.as_str() != "M1-SAMPLE" || saved.scene_id != before.scene_id
        || saved.placements.len() != before.placements.len() + 1
        || added.asset_path != source || added.editor.group != GROUP || !added.asset_target.is_scene0()
        || saved.placements.iter().filter(|record| record.asset_path == source).count() != existing.len() + 1
        || !existing.iter().all(|old| saved.placements.iter().any(|record| record.id == old.id
            && record.asset_path == old.asset_path && record.asset_target == old.asset_target
            && record.editor.group == old.editor.group))
        || !extras["feathrise_object_folders"].as_array().is_some_and(|folders| folders.iter().any(|folder| folder == GROUP))
        || extras["feathrise_object_folder_parents"].get(GROUP).is_some()
    {
        return Err("磁盘上的完整 GLB 引用或根级文件夹不符合预期".into());
    }
    let saved_source = fs::read(&source_path).map_err(|error| error.to_string())?;
    let entry = &startup["source_glb_entry"];
    if roundtrip {
        let mut ids: Vec<_> = saved.placements.iter().filter(|p| p.asset_path == source)
            .map(|p| p.id.as_str()).collect();
        ids.sort_unstable();
        let before: Vec<[f32; 3]> = serde_json::from_value(entry["before"]["positions"].clone())
            .map_err(|e| e.to_string())?;
        let after: Vec<[f32; 3]> = serde_json::from_value(entry["after"]["positions"].clone())
            .map_err(|e| e.to_string())?;
        // 独立 GLB 的两次提交必须依次改变全部源角，最后的画面应与所有实例及落盘文件一致。
        let edit = &entry["mesh_edit"];
        let motion = &edit["drag"];
        let versions: [Vec<[f32; 3]>; 3] = serde_json::from_value(edit["versions"].clone())
            .map_err(|e| format!("独立文件缺少初始网格与两次确认后的可见位置：{e}"))?;
        if edit["cancel_restored"] != true || edit["undo_redo"] != true || edit["deferred_geometry"] != true
            || motion["samples"].as_u64().unwrap_or_default() < 2 || motion["updates"] != motion["samples"]
            || versions[0] != before || versions[2] != after || versions[1].len() != before.len()
            || versions.windows(2).any(|pair| pair[0].iter().zip(&pair[1]).any(|(a, b)| a == b))
        { return Err(format!("独立 GLB 的连续预览、延迟编码或逐笔历史与返回场景的网格不符：{edit}")); }
        if ids.len() != 4 || entry["before"]["ids"] != json!(ids) || entry["after"]["ids"] != json!(ids)
            || before.len() != 8 || after.len() != before.len()
            || before.iter().zip(&after).any(|(a, b)| a == b)
            || entry["saved_sha256"] != digest(&saved_source)
        { return Err(format!("往返验收的源文件、两种材质或同源摆放没有全部更新：{entry}")); }
        scene_mesh::verify_geometry(&source_before, &saved_source, &before, &after, mode, None)?;
        let drag = read_author_screenshot(&output.join("scene-glb-roundtrip-drag.png"))?;
        let returned = read_author_screenshot(&output.join("scene-glb-roundtrip-return.png"))?;
        steps.push(json!({"stage":"edit_source_glb_and_return_to_scene","passed":true,
            "drag":drag,"returned":returned,"source_before_sha256":digest(&source_before),
            "source_after_sha256":digest(&saved_source),"instances":ids}));
    } else if mounted_mesh {
        let edit = &entry["mesh_edit"];
        let before: Vec<[f32; 3]> = serde_json::from_value(edit["before"].clone()).map_err(|e| e.to_string())?;
        let after: Vec<[f32; 3]> = serde_json::from_value(edit["after"].clone()).map_err(|e| e.to_string())?;
        if edit["placement"] != id || edit["undo_redo"] != true || edit["handles"] != true || edit["before"] != startup["skinned_positions"]
            || before.len() != 4 || after.len() != before.len() || before.iter().zip(&after).any(|(a, b)| a == b)
            || entry["saved_sha256"] != digest(&saved_source) || edit["screenshot"] != "scene-tree-source-glb-mesh.png"
        { return Err(format!("场景蒙皮网格建模、撤销重做或源文件保存缺少回执：{edit}")); }
        let painted = fs::read(output.join("before-mesh.glb")).map_err(|e| e.to_string())?;
        if entry["weights"]["saved_sha256"] != digest(&painted)
            || entry["morph"]["saved_sha256"].as_str().is_none_or(|hash| hash == digest(&source_before) || hash == digest(&painted))
        { return Err("缺少场景内形态键或权重的独立保存回执".into()); }
        scene_mesh::verify_geometry(&painted, &saved_source, &before, &after, mode, None)?;
        let capture = read_author_screenshot(&output.join("scene-tree-source-glb-mesh.png"))?;
        steps.push(json!({"stage":"scene_source_tool","passed":true,"tool":"mesh","receipt":edit,"screenshot":capture}));
    } else if saved_source != source_before {
        return Err("只读打开 GLB 改写了源文件".into());
    }
    let screenshot = read_author_screenshot(&output.join("native-editor.png"))?;
    steps.push(json!({"stage":"choose_existing_glb_and_save","passed":true,
        "placement":identity,"scene_glb":scene_path,"scene_glb_sha256":digest(&saved_bytes),
        "source_glb_sha256":digest(&saved_source),"existing_source_references":existing.len(),
        "screenshot":screenshot,"report":observed}));

    let output = work.join("editor-2");
    let reopened = reopen_tree(root, target, &output, control, Some(mode))?;
    let document = &reopened["current_author_document"];
    let tree = &document["reopened_source_node"];
    if reopened["author_save_requested"] != false || document["scene_id"] != "M1-SAMPLE"
        || tree["chosen_glb"] != identity || tree["visible_tree_row"] != true || tree["rendered_instance"] != true
        || (skinned && tree["skinned_selection_border"] != true)
        || fs::read(&scene_path).map_err(|error| error.to_string())? != saved_bytes
        || fs::read(&source_path).map_err(|error| error.to_string())? != saved_source
        || (roundtrip && tree["instances"] != entry["after"])
        || (mounted_mesh && tree["skinned_positions"] != entry["mesh_edit"]["after"])
    {
        return Err(format!("独立窗口没有从已保存的场景回读同一 GLB、树行和渲染实例：{tree}"));
    }
    if mounted_mesh {
        scene_mesh::verify_skin_tools(&saved_source, &entry["weights"]["painted"])?;
    }
    let screenshot = read_author_screenshot(&output.join("native-editor.png"))?;
    steps.push(json!({"stage":"reopen_chosen_glb_in_scene_tree","passed":true,
        "placement":identity,"screenshot":screenshot,"report":reopened}));
    Ok(())
}

/// 旧单图元专项仍要求逐帧连续，recover 专项允许短暂滞后并核对最终恢复。
#[cfg(windows)]
fn scene_mesh_reload_mode(mode: &str, requested: Option<&str>) -> Option<&'static str> {
    match (mode, requested) {
        ("mesh-single", Some("1")) => Some("1"),
        ("mesh" | "mesh-single", Some("recover")) => Some("recover"),
        _ => None,
    }
}

#[cfg(windows)]
fn configure_scene_mesh_reload(command: &mut Command, mode: &str, requested: Option<&str>) {
    command.env_remove(SCENE_MESH_RELOAD_VALIDATION);
    if let Some(value) = scene_mesh_reload_mode(mode, requested) {
        command.env(SCENE_MESH_RELOAD_VALIDATION, value);
    }
}

#[cfg(windows)]
fn save_scene_tree(root: &Path, target: &Path, output: &Path, control: &BuildControl, mode: &str) -> Result<(project::Project, Value), String> {
    let mut command = author_window_command(root, target, output, true)?;
    command.env("NEW_EDITOR_NATIVE_SMOKE_SAVE", "1")
        .env("FEATHRISE_SCENE_TREE_VALIDATION", "1")
        .env(SCENE_TREE_STARTUP, mode);
    if mode == "glb" && std::env::var_os(SCENE_RIG_DIR).is_some() { command.env("FEATHRISE_SCENE_RIG_VALIDATION", "1"); }
    if scene_mesh_stress(mode) { command.env(SCENE_MESH_STRESS, "1"); }
    if mode == "mesh-dense" { configure_dense_mesh(&mut command, root, None)?; }
    if mode == "mesh-blender" || mode == placement_copy::MODE && placement_copy::with_blender() {
        // 只在本轮启动器需要时转交真实程序、驱动和随包脚本的来源。
        for name in ["FEATHRISE_VALIDATION_REAL_BLENDER", "FEATHRISE_VALIDATION_BLENDER_DRIVER", "FEATHRISE_VALIDATION_BUNDLED_EXPORTER"] {
            let value = std::env::var_os(name).ok_or_else(|| format!("Blender 交接验收缺少 {name}"))?;
            command.env(name, value);
        }
        command.env_remove("FEATHRISE_BLENDER_TOOLS_DIR");
    }
    let reload = std::env::var(SCENE_MESH_RELOAD_VALIDATION).ok();
    configure_scene_mesh_reload(&mut command, mode, reload.as_deref());
    if is_scene_tree_mesh_mode(mode)
        && let Ok(seconds) = std::env::var("FEATHRISE_SCENE_MESH_DIAGNOSTIC_SECONDS") {
        command.env("FEATHRISE_SCENE_MESH_DIAGNOSTIC_SECONDS", seconds);
    }
    // 首次打开入口会清除外层验收开关；只将本次显式选择的源文件专项传给独占作者窗口。
    if std::env::var("FEATHRISE_SCENE_TREE_OPEN_GLB_VALIDATION").as_deref() == Ok("1") {
        command.env("FEATHRISE_SCENE_TREE_OPEN_GLB_VALIDATION", "1");
    }
    let (project, observed) = run_author_window(&command, control, root, output)?;
    let proof = &observed["author_save"];
    if observed["author_save_requested"] != true
        || proof["complete"] != true || proof["draft_clean"] != true || proof["handoff_complete"] != true
        || !proof["error"].is_null() || proof["source_project_root"] != json!(project.root)
        || proof["source_asset_root"] != json!(project.context.asset_roots[0])
        || proof["successful_save_sequence"].as_u64().zip(proof["original_save_sequence"].as_u64())
            .is_none_or(|(after, before)| after <= before)
        || !proof["scene_tree"]["startup"].is_object()
    {
        return Err(format!("首次打开场景树或原保存缺少真实回执：{proof}"));
    }
    Ok((project, observed))
}

#[cfg(windows)]
fn reopen_tree(root: &Path, target: &Path, output: &Path, control: &BuildControl, mode: Option<&str>) -> Result<Value, String> {
    let mut command = author_window_command(root, target, output, true)?;
    command.env(SCENE_TREE_REOPEN, "1");
    if let Some(mode) = mode {
        command.env(SCENE_TREE_STARTUP, mode);
        if mode == "glb" && std::env::var_os(SCENE_RIG_DIR).is_some() { command.env("FEATHRISE_SCENE_RIG_VALIDATION", "1"); }
        if scene_mesh_stress(mode) { command.env(SCENE_MESH_STRESS, "1"); }
    }
    run_author_window(&command, control, root, output).map(|(_, observed)| observed)
}

/// 密集网格只向窗口转发当前自有副本的尺寸和常数个取样位置，不传原始用户路径。
#[cfg(windows)]
fn configure_dense_mesh(command: &mut Command, root: &Path, samples: Option<&[usize]>) -> Result<(), String> {
    command.env_remove(SCENE_MESH_DENSE_SOURCE);
    let bytes = fs::read(root.join("assets/scene/probe.glb")).map_err(|error| error.to_string())?;
    let (vertices, _) = scene_mesh::dense_metrics(&bytes)?;
    command.env("FEATHRISE_SCENE_MESH_DENSE_COUNT", vertices.to_string());
    command.env_remove("FEATHRISE_SCENE_MESH_DENSE_SAMPLES");
    if let Some(samples) = samples {
        command.env("FEATHRISE_SCENE_MESH_DENSE_SAMPLES", samples.iter().map(usize::to_string).collect::<Vec<_>>().join(","));
    }
    Ok(())
}

#[cfg(windows)]
fn reopen_dense_tree(root: &Path, target: &Path, output: &Path, control: &BuildControl,
    samples: &[usize]) -> Result<Value, String> {
    let mut command = author_window_command(root, target, output, true)?;
    command.env(SCENE_TREE_REOPEN, "1").env(SCENE_TREE_STARTUP, "mesh-dense");
    configure_dense_mesh(&mut command, root, Some(samples))?;
    run_author_window(&command, control, root, output).map(|(_, observed)| observed)
}

#[cfg(windows)]
fn same_wind_zone_pose(a: &Value, b: &Value) -> bool {
    use bevy::math::{Quat, Vec3};

    let read_pose = |node: &Value| -> Option<(Vec3, Quat, Vec3)> {
        Some((
            Vec3::from_array(serde_json::from_value(node["translation"].clone()).ok()?),
            Quat::from_array(serde_json::from_value(node["rotation"].clone()).ok()?),
            Vec3::from_array(serde_json::from_value(node["scale"].clone()).ok()?),
        ))
    };
    let Some(((position, rotation, scale), (expected_position, expected_rotation, expected_scale))) =
        read_pose(a).zip(read_pose(b)) else { return false; };
    // GLB 读回走通用矩阵分解，允许米制与四元数的浮点舍入。
    let epsilon = 0.0001;
    position.abs_diff_eq(expected_position, epsilon) && scale.abs_diff_eq(expected_scale, epsilon)
        && (rotation.abs_diff_eq(expected_rotation, epsilon) || rotation.abs_diff_eq(-expected_rotation, epsilon))
}

#[cfg(windows)]
fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(windows)]
fn read_author_screenshot(path: &Path) -> Result<Value, String> {
    let bytes = fs::read(path).map_err(|error| format!("无法读取GPU截图：{error}"))?;
    let image = decode_png(&bytes)?;
    Ok(json!({"path":path,"width":image.width(),"height":image.height(),"sha256":digest(&bytes)}))
}

fn decode_png(bytes: &[u8]) -> Result<bevy::prelude::Image, String> {
    use bevy::{
        asset::RenderAssetUsages,
        image::{CompressedImageFormats, ImageSampler, ImageType},
        prelude::Image,
    };

    Image::from_buffer(bytes, ImageType::Extension("png"), CompressedImageFormats::NONE,
        true, ImageSampler::nearest(), RenderAssetUsages::default())
        .map_err(|error| format!("PNG 无法解码：{error}"))
}

fn verify_preset_edits(report: &Value) -> Result<(), String> {
    let presets = report["presets"].as_array().ok_or("缺少普通地表编辑报告")?;
    if report["schema"] != 2
        || report["scope"] != "ordinary_surface_text_edit_save_close_reopen"
        || report["complete"] != true
        || !report["error"].is_null()
        || presets.len() != 1
        || presets[0]["domain"] != "surface"
    {
        return Err(format!(
            "普通地表作者流程未完成，历史RPG报告不能代替当前验收：{report}"
        ));
    }
    for preset in presets {
        if preset["original_text_field_used"] != true
            || preset["original_save_button_used"] != true
            || preset["write_confirmed"] != true
            || preset["tab_closed"] != true
            || preset["name_after"] != preset["expected_name"]
            || preset["catalog_hash_before"] == preset["catalog_hash_after"]
        {
            return Err(format!("预设缺少原控件、真实写入与目录采用证据：{preset}"));
        }
    }
    Ok(())
}

fn verify_preset_reopen(observed: &Value, saved: &Value, same_project: bool) -> Result<(), String> {
    if observed["schema"] != 2
        || saved["schema"] != 2
        || observed["complete"] != true
        || !observed["error"].is_null()
    {
        return Err("普通地表重开报告缺少当前协议或成功回执".into());
    }
    let observed = observed["presets"].as_array().ok_or("重开缺少预设目录")?;
    let expected = saved["presets"].as_array().ok_or("缺少已保存预设目录")?;
    for preset in expected {
        let current = observed
            .iter()
            .find(|item| item["domain"] == preset["domain"])
            .ok_or("重开预设域不完整")?;
        if current["stable_id"] != preset["stable_id"]
            || (current["name_after"] == preset["expected_name"]) != same_project
            || same_project && current["catalog_hash_after"] != preset["catalog_hash_after"]
        {
            return Err(format!("预设保存重开或跨工程隔离不一致：{current}"));
        }
    }
    Ok(())
}

fn verify_game_presets(game: &Value, saved: &Value) -> Result<(), String> {
    for preset in saved["presets"].as_array().ok_or("没有预设保存证据")? {
        let domain = preset["domain"].as_str().ok_or("预设域无效")?;
        if domain != "surface" {
            return Err("本轮仅验收普通地表，不复用历史RPG预设通过结论".into());
        }
        let actual = &game["preset_catalogs"][domain];
        if actual["first"]["stable_id"] != preset["stable_id"]
            || actual["first"]["name"] != preset["expected_name"]
            || actual["first"]["descriptor_sha256"] != preset["catalog_hash_after"]
            || actual["revision"].as_u64().unwrap_or(0) == 0
            || !actual["error"].is_null()
        {
            return Err(format!("工程运行没有采用刚保存的{domain}预设：{actual}"));
        }
    }
    Ok(())
}

fn verify_scene_tools(root: &Path, game: &Value, proof: &Value) -> Result<(), String> {
    let terrains = game["terrain_objects"]
        .as_array()
        .ok_or("缺少活动地形实例证据")?;
    let matching = terrains
        .iter()
        .filter(|terrain| {
            terrain["terrain_id"] == proof["terrain_id"] && terrain["source_scene_id"] == game["scene_id"]
        })
        .collect::<Vec<_>>();
    let terrain = matching
        .first()
        .copied()
        .filter(|_| matching.len() == 1)
        .ok_or("笔划地形没有唯一活动来源实例，拒绝借用根或候选状态")?;
    let vegetation = &terrain["vegetation"];
    if proof["complete"] != true
        || !proof["error"].is_null()
        || vegetation["phase"] != "Ready"
        || vegetation["scene_id"] != game["scene_id"]
        || vegetation["layers"].as_u64().unwrap_or(0) == 0
        || vegetation["mesh_instances"].as_u64().unwrap_or(0) == 0
        || vegetation["mesh_batches"].as_u64().unwrap_or(0) == 0
        || vegetation["mesh_render_nodes"].as_u64().unwrap_or(0) == 0
        || game["water"]["triangles"].as_u64().unwrap_or(0) == 0
    {
        return Err(format!(
            "植被/水域原轨迹未保存并被运行实例采用：{proof}；活动地形：{terrain}"
        ));
    }
    if !game["source"]["files"].as_array().is_some_and(|files| {
        files
            .iter()
            .any(|file| file["path"] == terrain["vegetation_path"])
    }) {
        return Err("原笔划地形的正式植被源未通过工程文件指纹核对".into());
    }
    let assets = root
        .join("assets")
        .canonicalize()
        .map_err(|error| error.to_string())?;
    for domain in ["vegetation", "water"] {
        let item = &proof[domain];
        let relative = item["source_path"].as_str().ok_or("笔划缺少正式源路径")?;
        let path = assets
            .join(relative)
            .canonicalize()
            .map_err(|error| error.to_string())?;
        if !path.starts_with(&assets) {
            return Err("笔划源文件越出本验收工程".into());
        }
        let bytes = fs::read(path).map_err(|error| error.to_string())?;
        let hash: String = Sha256::digest(&bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        if item["undo_records"] != 1
            || item["source_nonzero"].as_u64().unwrap_or(0) == 0
            || item["source_sha256"] != hash
            || item["source_bytes"].as_u64() != Some(bytes.len() as u64)
        {
            return Err(format!(
                "{domain}原笔划、唯一撤销与正式源字节不一致：{item}"
            ));
        }
    }
    Ok(())
}

fn verify_subdivision(output: &Path, proof: &Value) -> Result<(), String> {
    if std::env::var("FEATHRISE_SUBDIVIDE_VALIDATION").as_deref() != Ok("1") {
        return Ok(());
    }
    let subdivision = &proof["chunk_lod"]["subdivision"];
    for (key, expected) in [
        ("source", json!([8, 12, 6])),
        ("one_cut", json!([26, 48, 24])),
        ("two_cuts", json!([56, 108, 54])),
        ("three_cuts", json!([98, 192, 96])),
        ("object_mode_visible", json!(true)),
        ("preview_history_unchanged", json!(true)),
        ("recomputed_exact", json!(true)),
        ("confirmed_one_undo", json!(true)),
    ] {
        if subdivision[key] != expected {
            return Err(format!("细分正式参数控件缺少有效证据：{key}，{subdivision}"));
        }
    }
    let name = "mesh-subdivide-two-cuts.png";
    if subdivision["screenshot"] != name
        || !fs::metadata(output.join(name)).is_ok_and(|file| file.is_file() && file.len() > 0)
    {
        return Err("细分两刀实时预览缺少本轮独占窗口截图".into());
    }
    let name = "mesh-subdivide-object-mode.png";
    if subdivision["object_screenshot"] != name
        || !fs::metadata(output.join(name)).is_ok_and(|file| file.is_file() && file.len() > 0)
    {
        return Err("细分后的对象模式缺少本轮独占窗口截图".into());
    }
    Ok(())
}

fn verify_model_lod_preview(output: &Path, proof: &Value) -> Result<(), String> {
    if std::env::var("FEATHRISE_MODEL_LOD_PREVIEW_VALIDATION").as_deref() != Ok("1") {
        return Ok(());
    }
    let preview = &proof["chunk_lod"]["model_lod_preview"];
    if preview["complete"] != true || preview["source_triangles"] != 122_412
        || !preview["lod_triangles"].as_u64().is_some_and(|count| count > 0 && count < 122_412)
    {
        return Err(format!("模型LOD预览缺少同一真实密集来源的减面回执：{preview}"));
    }
    for phase in ["original", "lod", "original_repeat"] {
        if preview[phase]["frames"] != 90 || preview[phase]["continuous_no_vsync"] != true
            || !preview[phase]["median_ms"].as_f64().is_some_and(|value| value > 0.0) {
            return Err(format!("模型LOD对照缺少有效实际帧样本：{phase}"));
        }
    }
    for name in ["model-lod-simplified.png", "model-lod-original.png"] {
        if !fs::metadata(output.join(name)).is_ok_and(|file| file.is_file() && file.len() > 0) {
            return Err(format!("缺少本轮窗口三角线截图：{name}"));
        }
    }
    Ok(())
}

fn verify_placement(observed: &Value, proof: &Value) -> Result<(), String> {
    if std::env::var("FEATHRISE_BLENDER_MESH_VALIDATION").as_deref() == Ok("1") {
        verify_blender_mesh(observed, proof)?;
    }
    let plane_mode = std::env::var("FEATHRISE_PLANE_VALIDATION");
    if matches!(plane_mode.as_deref(), Ok("1" | "surface")) && proof["plane"].is_null() {
        return Err("平面专项缺少原创建与建模证据".into());
    }
    if !proof["plane"].is_null() {
        let plane = &proof["plane"];
        if plane["complete"] != true || plane["undo_exact"] != true || plane["redo_exact"] != true {
            return Err("平面专项未完成真实建模和历史恢复".into());
        }
        let assets = PathBuf::from(proof["source_asset_root"].as_str().ok_or("平面缺少自有资产根")?)
            .canonicalize().map_err(|e| e.to_string())?;
        let relative = plane["placements_path"].as_str().ok_or("平面没有冻结摆放源")?;
        let path = assets.join(relative).canonicalize().map_err(|e| e.to_string())?;
        if !path.starts_with(&assets) { return Err("平面摆放源越出自有工程".into()); }
        let bytes = fs::read(path).map_err(|e| e.to_string())?;
        let saved = feathrise_scene_content::read_scene_placements(&bytes, relative)?;
        let expected: feathrise_scene_content::ScenePlacementRecord = serde_json::from_value(plane["saved_record"].clone()).map_err(|e| e.to_string())?;
        if plane_mode.as_deref() == Ok("surface") {
            let feathrise_scene_content::ScenePlacementAssetTarget::Primitive { mesh, primitive, material: Some(material), collision: true }
                = expected.asset_target else { return Err("展开后缺少内嵌图元、材质或碰撞".into()); };
            if plane["surface_edit"] != true || expected.asset_path != relative { return Err("内嵌网格未正确归属原场景".into()); }
            if observed["current_author_document"].is_object() &&
                observed["current_author_document"]["plane_collision"]["id"] != expected.id {
                return Err("重开后没有命中内嵌平面的四个碰撞区域".into());
            }
            let glb = bevy::gltf::gltf::binary::Glb::from_slice(&bytes).map_err(|e| e.to_string())?;
            let json: Value = serde_json::from_slice(&glb.json).map_err(|e| e.to_string())?;
            let mesh_index = mesh as usize;
            let mesh = &json["meshes"][mesh_index];
            let part = &mesh["primitives"][primitive as usize];
            let topology = &mesh["extras"]["feathriseTopology"];
            let seams = &mesh["extras"]["feathriseUvSeams"];
            if std::env::var("FEATHRISE_MESH_MODELING_VALIDATION").as_deref() == Ok("1") {
                let m = &mesh["extras"]["feathriseModifiers"];
                if plane["modeling"]["screenshot"] != "plane-stack.png" || m["version"] != 2 || m["showBase"] != true
                    || m["solidifyMm"] != 10 || m["bevelMm"] != 1 || m["bevelSegments"] != 4
                    || m["arrayCount"] != 2 || m["arrayAxis"] != 1 || m["spacingMm"] != 2000 || !m["result"].is_object() {
                    return Err("缺少分离合并验收证据，或重开后实体化、倒角和阵列配方不完整".into());
                }
            }
            if seams["version"] != 1 || seams["edges"].as_array().is_none_or(|e| e.len() != 8) {
                return Err("重开后中央四条接缝没有保留双侧角映射".into());
            }
            if topology["version"] != 1 || !topology["faces"].as_array().is_some_and(|faces| faces.len() == 4
                && faces.iter().all(|f| f["boundary"].as_array().is_some_and(|r| r.len() == 4)
                    && f["triangles"].as_array().is_some_and(|r| r.len() == 2)))
                || !part["attributes"]["TEXCOORD_0"].is_number() || part["material"] != material {
                return Err("主场景 GLB 未保留四个四边面、UV 或选定的材质".into());
            }
            // 画笔把线性基础色乘入 PNG。沿实际材质引用取图，检查底色及局部笔触。
            let doc = bevy::gltf::gltf::Gltf::from_slice(&bytes).map_err(|e| e.to_string())?;
            // 检查实际引用的坐标。只验证属性存在或场景修订增加会漏掉把排列点击当成拖动的问题。
            let geometry = doc.meshes().nth(mesh_index).and_then(|m| m.primitives().nth(primitive as usize))
                .ok_or("排列后的网格图元不存在")?;
            let mut uv = geometry.reader(|_| doc.blob.as_deref()).read_tex_coords(0)
                .ok_or("无法读取保存的 UV0")?.into_f32();
            if uv.len() == 0 || uv.any(|[u, v]| !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v)) {
                return Err("自动排列后的 UV 岛超出单位方格".into());
            }
            let pbr = doc.materials().nth(material as usize).ok_or("绘制后材质缺失")?.pbr_metallic_roughness();
            let image = pbr.base_color_texture().ok_or("绘制后基础色贴图缺失")?.texture().source();
            let bevy::gltf::gltf::image::Source::View { view, mime_type: "image/png" } = image.source()
                else { return Err("笔触没有内嵌为 PNG".into()); };
            let png = doc.blob.as_deref().and_then(|bin| bin.get(view.offset()..view.offset()+view.length())).ok_or("贴图引用越界")?;
            let rgba = decode_png(png)?.try_into_dynamic().map_err(|e| e.to_string())?.to_rgba8();
            if pbr.base_color_factor() != [1.; 4] || !rgba.pixels().any(|p| p.0 == [182, 66, 56, 255])
                || !rgba.pixels().any(|p| p.0 == [68, 125, 199, 255]) {
                return Err("保存后的基础色贴图缺少原红色或蓝色笔触".into());
            }
        } else {
            let feathrise_scene_content::ScenePlacementAssetTarget::Primitive { mesh, .. } = expected.asset_target
                else { return Err("细分平面没有转换为内嵌图元".into()); };
            let glb = bevy::gltf::gltf::binary::Glb::from_slice(&bytes).map_err(|e| e.to_string())?;
            let json: Value = serde_json::from_slice(&glb.json).map_err(|e| e.to_string())?;
            let topology = &json["meshes"][mesh as usize]["extras"]["feathriseTopology"];
            if !topology["faces"].as_array().is_some_and(|f| f.len() == 4 && f.iter().all(|face|
                face["boundary"].as_array().is_some_and(|r| r.len() == 4))) {
                return Err("原保存没有保留平面的四个四边面".into());
            }
        }
        if saved.placements.iter().find(|record| record.id == expected.id) != Some(&expected) {
            return Err("原保存未保留完整细分平面".into());
        }
        if let Some(records) = observed["current_author_document"]["placements"].as_array()
            && !records.iter().any(|record| record == &plane["saved_record"]) {
            return Err("新进程作者重开未恢复细分平面".into());
        }
    }
    if !proof["chunk_lod"].is_null() {
        let chunks = &proof["chunk_lod"];
        if chunks["complete"] != true || chunks["undo_exact"] != true || chunks["redo_exact"] != true
            || chunks["lod_properties_ui"] != true || chunks["lod_undo_exact"] != true
            || chunks["lod_redo_exact"] != true || chunks["lod_original_restored"] != true
            || chunks["lod_fields_visible"] != true
            || !chunks["mixed_levels"].as_array().is_some_and(|levels|
                levels.iter().any(|level| level == 0) && levels.iter().any(|level| level.as_u64().is_some_and(|level| level > 0))) {
            return Err(format!("分块LOD缺少真实混合显示或原建模历史证据：{chunks}"));
        }
        let assets = PathBuf::from(proof["source_asset_root"].as_str().ok_or("分块LOD缺少自有资产根")?)
            .canonicalize().map_err(|error| error.to_string())?;
        let relative = chunks["placements_path"].as_str().ok_or("分块LOD没有冻结摆放源")?;
        let path = assets.join(relative).canonicalize().map_err(|error| error.to_string())?;
        if !path.starts_with(&assets) { return Err("分块LOD摆放源越出自有工程".into()); }
        let saved = feathrise_scene_content::read_scene_placements(&fs::read(path).map_err(|error| error.to_string())?, relative)?;
        let expected: feathrise_scene_content::ScenePlacementRecord = serde_json::from_value(chunks["saved_record"].clone())
            .map_err(|error| error.to_string())?;
        if saved.placements.iter().find(|record| record.id == expected.id) != Some(&expected) {
            return Err("原保存未保留完整细分作者网格或LOD策略".into());
        }
        if let Some(records) = observed["current_author_document"]["placements"].as_array()
            && !records.iter().any(|record| record == &chunks["saved_record"]) {
            return Err("新进程作者重开未恢复完整细分网格".into());
        }
    }
    let id = proof["new_placement_id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or("原编辑保存没有新增对象稳定ID")?;
    let expected = proof["translation"]
        .as_array()
        .filter(|value| value.len() == 3)
        .ok_or("原编辑保存没有新增对象位置")?;
    let present = observed["placement_instances"]
        .as_array()
        .is_some_and(|instances| {
            instances.iter().any(|instance| {
                instance["id"] == id
                    && instance["position"].as_array().is_some_and(|position| {
                        position.len() == 3
                            && position.iter().zip(expected).all(|(left, right)| {
                                left.as_f64()
                                    .zip(right.as_f64())
                                    .is_some_and(|(left, right)| (left - right).abs() < 0.001)
                            })
                    })
            })
        });
    if !present {
        return Err(format!("新保存对象{id}未在真实World按相同位置还原"));
    }
    Ok(())
}

fn verify_blender_mesh(observed: &Value, proof: &Value) -> Result<(), String> {
    let roundtrip = &proof["blender_mesh"];
    if roundtrip["complete"] != true || roundtrip["undo_exact"] != true || roundtrip["redo_exact"] != true
        || roundtrip["peer_unchanged"] != true || roundtrip["preview_step_shown"] != true
        || roundtrip["repeat_save_exact"] != true || roundtrip["blender"]["second"]["step_restored"] != true
        || roundtrip["collision_inherited"] != true || roundtrip["collision_toggled_via_properties"] != true
    {
        return Err(format!("缺少真实 Blender 导出、原作者往返或历史回执：{roundtrip}"));
    }
    let assets = PathBuf::from(proof["source_asset_root"].as_str().ok_or("缺少 Blender 自有资产根")?)
        .canonicalize().map_err(|error| error.to_string())?;
    let relative = roundtrip["placements_path"].as_str().ok_or("缺少 Blender 正式摆放路径")?;
    let path = assets.join(relative).canonicalize().map_err(|error| error.to_string())?;
    if !path.starts_with(&assets) || relative != fixture::SAMPLE_SCENE_GLB {
        return Err("单件 Blender 验收只读取本轮示例场景的主 GLB".into());
    }
    let saved = feathrise_scene_content::read_scene_placements(&fs::read(path).map_err(|error| error.to_string())?, relative)?;
    if saved.placements.iter().filter(|record| record.id.starts_with("blender-count-probe-")).count() != 8_193
        || roundtrip["peer_record"]["id"] != proof["new_placement_id"]
        || roundtrip["saved_collision"]["additional_collision_hits"] != 130
        || (observed["entry"] != "production-SceneRuntimePlugin"
            && (observed["placement_instances"].as_array().map(Vec::len) != Some(saved.placements.len())
                || observed["current_author_document"]["blender_mesh_collision"]["additional_collision_hits"] != 130))
    {
        return Err("真实保存或重开未完整覆盖大场景摆放和碰撞".into());
    }
    for key in ["saved_record", "peer_record"] {
        let expected: feathrise_scene_content::ScenePlacementRecord = serde_json::from_value(roundtrip[key].clone())
            .map_err(|error| error.to_string())?;
        if saved.placements.iter().find(|record| record.id == expected.id) != Some(&expected) {
            return Err(format!("正式摆放文件未保存完整对象记录 {key}"));
        }
        if observed["entry"] != "production-SceneRuntimePlugin"
            && !observed["current_author_document"]["placements"].as_array()
                .is_some_and(|records| records.iter().any(|record| record == &roundtrip[key]))
        {
            return Err(format!("新进程重开后的作者草稿未恢复对象记录 {key}"));
        }
        if !observed["placement_instances"].as_array().is_some_and(|instances| {
            instances.iter().any(|instance| instance["id"] == expected.id
                && instance["asset_target"] == json!(expected.asset_target)
                && instance["position"].as_array().is_some_and(|position| position.len() == 3
                    && position.iter().zip(expected.translation).all(|(actual, expected)|
                        actual.as_f64().is_some_and(|actual| (actual - f64::from(expected)).abs() < 0.001))))
        }) {
            return Err(format!("相同场景的正式运行实例未加载对象 {key}"));
        }
        if key == "saved_record" {
            if observed["entry"] == "production-SceneRuntimePlugin"
                && !observed["blender_mesh_colors"].as_array().is_some_and(|colors| colors.iter().any(|color| {
                    color.as_array().is_some_and(|rgb| rgb.len() == 3 && rgb.iter().zip([0.8, 0.05, 0.125])
                        .all(|(value, expected)| value.as_f64().is_some_and(|c| (c - expected).abs() < 0.001)))
                }))
            {
                return Err(format!("F12 游戏的台阶材质颜色不符：{}", observed["blender_mesh_colors"]));
            }
            if saved.placements.iter().position(|record| record.id == expected.id).is_none_or(|index| index < 8_192) {
                return Err("Blender 目标未覆盖旧场景树索引上限以后的摆放".into());
            }
            let collision_matches = |proof: &Value| proof["placement_id"] == expected.id
                && proof["lower_step_distances"].as_array().is_some_and(|values| values.len() == 2
                    && values.iter().zip([0.125, 0.09375]).all(|(value, expected)|
                        value.as_f64().is_some_and(|actual| (actual - expected).abs() < 0.001)));
            if roundtrip[key]["asset_target"]["collision"] != true || !collision_matches(&roundtrip["saved_collision"])
                || (observed["entry"] != "production-SceneRuntimePlugin"
                    && !collision_matches(&observed["current_author_document"]["blender_mesh_collision"]))
            {
                return Err("保存或重开时没有采用 Blender 模型的真实台阶碰撞".into());
            }
            // 摆放文件持久化模型外链。核对模型字节仍与 Blender 实际出件相同，且位于场景自有资产目录。
            let model = assets.join(&expected.asset_path).canonicalize().map_err(|error| error.to_string())?;
            let models = assets.join(relative).parent().ok_or("缺少场景自有目录")?.join("models");
            if !expected.asset_target.is_scene0() || model.parent() != Some(models.as_path()) {
                return Err("保存的 Blender GLB 不在场景自有 models 目录".into());
            }
            // 回填只替换目标摆放的模型引用。原始方块仍在原路径，撤销不能依赖 Blender 临时目录。
            let source = fs::read(models.join("roundtrip-source.glb")).map_err(|error| error.to_string())?;
            if roundtrip["blender"]["first"]["source_sha256"] != feathrise_scene_content::authoring_io::bytes_hash(&source) {
                return Err("外链立方体原件被 Blender 回填覆盖".into());
            }
            let bytes = fs::read(model).map_err(|error| error.to_string())?;
            if !bytes.starts_with(b"glTF") || roundtrip["blender"]["first"]["glb_sha256"]
                != feathrise_scene_content::authoring_io::bytes_hash(&bytes)
            {
                return Err("保存后正式 GLB 与 Blender 出件摘要不一致".into());
            }
        }
    }
    for phase in ["first", "second"] {
        let session = roundtrip["blender"][phase]["session"].as_str().ok_or("缺少 Blender 会话身份")?;
        if Path::new(session).exists() {
            return Err(format!("正式保存且 Blender 退出后，会话缓存仍存在：{session}"));
        }
    }
    Ok(())
}

fn tail(mut file: File) -> Result<String, String> {
    let mut tail = Vec::new();
    let mut bytes = [0u8; 8192];
    loop {
        let count = file.read(&mut bytes).map_err(|e| e.to_string())?;
        if count == 0 {
            break;
        }
        let excess = (tail.len() + count).saturating_sub(16 * 1024);
        if excess > 0 {
            tail.drain(..excess);
        }
        tail.extend_from_slice(&bytes[..count]);
    }
    Ok(String::from_utf8_lossy(&tail).into_owned())
}

/// 不以退出码代替内容证据；核对真实生产门、GPU回读和游戏读到的当前工程文件字节。
pub(crate) fn verify_game(root: &Path, output: &Path) -> Result<Value, String> {
    verify_game_with_prior_manifest(root, output, None)
}

fn verify_game_with_prior_manifest(
    root: &Path,
    output: &Path,
    manifest_before_close: Option<&Path>,
) -> Result<Value, String> {
    let report: Value = serde_json::from_slice(
        &fs::read(output.join("game.json")).map_err(|e| format!("运行就绪报告缺失：{e}"))?,
    )
    .map_err(|e| e.to_string())?;
    verify_scene_view(&report)?;
    let project = project::open(root)?;
    if report["passed"] != true
        || report["schema"] != 2
        || report["entry"] != "production-SceneRuntimePlugin"
        || report["primary_scene_view_count"] != 1
        || report["primary_scene_views"][0]["active"] != true
        || report["mesh_entities"].as_u64().unwrap_or(0) == 0
        || report["source"]["project_root"] != json!(project.root)
        || report["source"]["project_id"] != project.id
        || report["capture"]["bytes"].as_u64().unwrap_or_default() == 0
        || report["render_readiness"]["ready"] != true
        || !output.join("game.png").is_file()
    {
        return Err(format!(
            "运行报告未通过完整来源/生产门/GPU回读检查：{report}"
        ));
    }
    let files = report["source"]["files"]
        .as_array()
        .ok_or("运行报告没有源文件指纹")?;
    if files.is_empty() || files.len() > 64 {
        return Err("工程源文件指纹集合为空或超出验收上限".into());
    }
    if manifest_before_close.is_some()
        && !files.iter().any(|file| file["path"] == CLOSE_SCENE_MANIFEST_PATH)
    {
        return Err("退出前的工程运行缺少样例场景清单指纹".into());
    }
    for file in files {
        let relative = Path::new(file["path"].as_str().ok_or("工程源文件路径缺失")?);
        if relative
            .components()
            .any(|part| !matches!(part, std::path::Component::Normal(_)))
        {
            return Err("运行报告源文件路径无效".into());
        }
        // F12 已经返回，关闭验收随后又保存了一次场景。样例清单用关闭前的真实磁盘字节核对。
        let source = match manifest_before_close {
            Some(before) if relative == Path::new(CLOSE_SCENE_MANIFEST_PATH) => before.to_path_buf(),
            _ => project.context.asset_roots[0].join(relative),
        };
        let bytes = fs::read(source).map_err(|e| e.to_string())?;
        let hash: String = Sha256::digest(&bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        if file["sha256"] != hash || file["bytes"] != bytes.len() {
            return Err(format!(
                "运行实例读到的已保存文件不是本工程最新字节：{}",
                relative.display()
            ));
        }
    }
    Ok(report)
}

/// 新入口必须给出实际相机与几何证据；旧玩家报告或只有passed布尔值不能冒充新边界验收。
pub(crate) fn verify_scene_view(report: &Value) -> Result<(), String> {
    let view = &report["primary_scene_views"][0];
    let position_valid = view["position"].as_array().is_some_and(|value| value.len() == 3
        && value.iter().all(|component| component.as_f64().is_some_and(f64::is_finite)));
    let projection = &view["projection"];
    let clip_valid = projection["near"].as_f64().zip(projection["far"].as_f64())
        .is_some_and(|(near, far)| near.is_finite() && far.is_finite() && far > near);
    let projection_valid = match projection["kind"].as_str() {
        Some("perspective") => projection["fov"].as_f64().is_some_and(|fov| fov.is_finite() && fov > 0.)
            && projection["near"].as_f64().is_some_and(|near| near > 0.),
        Some("orthographic") => projection["scale"].as_f64().is_some_and(|scale| scale.is_finite() && scale > 0.),
        _ => false,
    };
    if report["schema"] != 2 || report["entry"] != "production-SceneRuntimePlugin"
        || report["primary_scene_view_count"] != 1
        || !report["primary_scene_views"].as_array().is_some_and(|views| views.len() == 1)
        || view["active"] != true || view["window_target"] != true
        || !position_valid || !clip_valid || !projection_valid
        || report["mesh_entities"].as_u64().unwrap_or(0) == 0 {
        return Err("场景报告缺少唯一真实窗口视图、有效投影/姿态或已采用几何".into());
    }
    Ok(())
}

fn protected_files(repository: &Path) -> Result<Value, String> {
    let mut observed = Vec::new();
    // 同时适用于源码开发和仅含运行资源的组包目录；校验真实资源清单，不能要求包带 host 源码。
    // 读取只发生在显式验收前后，不进入作者或游戏的帧循环。
    let mut files = crate::resource_paths::required_resource_files()?;
    for optional in ["sdk-source.toml", "build/runtime_resources.json", "Cargo.toml", ".cargo/config.toml"] {
        if repository.join(optional).try_exists().map_err(|error| error.to_string())? {
            files.push(optional.into());
        }
    }
    for relative in files {
        let path = repository.join(&relative);
        let bytes = fs::read(&path).map_err(|e| format!("验收保护文件{}不可读：{e}", path.display()))?;
        let sha256: String = Sha256::digest(&bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        observed.push(json!({"path":relative,"sha256":sha256}));
    }
    Ok(json!(observed))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ordinary_surface_report() -> Value {
        json!({
            "schema":2,"scope":"ordinary_surface_text_edit_save_close_reopen","complete":true,"error":null,
            "presets":[{"domain":"surface","stable_id":"surface","name_before":"旧","name_after":"新","expected_name":"新",
                "catalog_hash_before":"old","catalog_hash_after":"new","original_text_field_used":true,
                "original_save_button_used":true,"write_confirmed":true,"tab_closed":true}]
        })
    }

    #[cfg(windows)]
    #[test]
    fn scene_reload_flag_only_reaches_the_requested_mesh_validation() {
        for (mode, requested, expected) in [
            ("mesh-single", Some("1"), Some("1")),
            ("mesh-single", Some("0"), None),
            ("mesh-single", None, None),
            ("mesh", Some("1"), None),
            ("mesh", Some("recover"), Some("recover")),
            ("mesh-single", Some("recover"), Some("recover")),
            ("main-mesh", Some("recover"), None),
            ("mesh-dense", Some("recover"), None),
            ("main-mesh", Some("1"), None),
            ("follow", Some("1"), None),
        ] {
            let mut command = Command::new("unused-validation-child");
            configure_scene_mesh_reload(&mut command, mode, requested);
            let value = command.get_envs().find(|(name, _)| *name == SCENE_MESH_RELOAD_VALIDATION)
                .expect("开关必须显式设置或清除").1.and_then(|value| value.to_str());
            assert_eq!(value, expected, "{mode} / {requested:?}");
            assert_eq!(scene_mesh_reload_mode(mode, requested), expected);
        }
    }

    #[test]
    fn current_surface_acceptance_cannot_reuse_historical_rpg_success() {
        let report = ordinary_surface_report();
        assert!(verify_preset_edits(&report).is_ok());
        let mut old = report.clone();
        old["schema"] = 1.into();
        old["presets"][0]["domain"] = "equipment".into();
        assert!(verify_preset_edits(&old).is_err());
        let mut missing_write = report;
        missing_write["presets"][0]["write_confirmed"] = false.into();
        assert!(verify_preset_edits(&missing_write).is_err());
    }

    #[test]
    fn saved_surface_requires_actual_runtime_adoption_and_matching_descriptor() {
        let report = ordinary_surface_report();
        let mut game = json!({"preset_catalogs":{"surface":{"revision":1,"error":null,
            "first":{"stable_id":"surface","name":"新","descriptor_sha256":"new"}}}});
        assert!(verify_game_presets(&game, &report).is_ok());
        game["preset_catalogs"]["surface"]["first"]["descriptor_sha256"] = "old".into();
        assert!(verify_game_presets(&game, &report).is_err());
        game["preset_catalogs"]["surface"] = Value::Null;
        assert!(verify_game_presets(&game, &report).is_err());
    }

    #[test]
    fn neutral_scene_acceptance_rejects_old_player_report_and_missing_real_geometry() {
        let mut report = json!({"schema":2,"entry":"production-SceneRuntimePlugin","mesh_entities":1,
            "primary_scene_view_count":1,"primary_scene_views":[{"active":true,"window_target":true,
                "position":[0,4,8],"projection":{"kind":"perspective","fov":0.8,"near":0.1,"far":1000.}}]});
        assert!(verify_scene_view(&report).is_ok());
        let mut old = report.clone();
        old["entry"] = "production-GamePlugin".into();
        old["actual_player"] = json!({"name":"旧玩家"});
        assert!(verify_scene_view(&old).is_err());
        report["mesh_entities"] = 0.into();
        assert!(verify_scene_view(&report).is_err());
        report["mesh_entities"] = 1.into();
        report["primary_scene_views"][0]["projection"]["near"] = 0.into();
        assert!(verify_scene_view(&report).is_err());
    }
}
