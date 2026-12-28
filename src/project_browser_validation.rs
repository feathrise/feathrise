//! 工程目录真实窗口专项入口。父进程独占新工程与证据目录，子进程只在通过归属核验后安装驱动。

pub(crate) mod fixture;
mod root_motion;
mod cleanup;
mod object_copy;
mod multi_source;

use bevy::prelude::Vec3;
use crate::{build_process::{self, BuildControl}, project::Project};
use feathrise_editor_animation::workflow_validation::contact::{self, Case};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

const ENV: &str = "FEATHRISE_PROJECT_BROWSER_VALIDATION";
const OWNER: &str = ".project-browser-owner.json";
const PURPOSE: &str = "owned-project-browser-validation";
const RIG_CONTROLS: &str = "FEATHRISE_RIG_CONTROLS_VALIDATION";
const CHARACTER: &str = "FEATHRISE_CHARACTER_AUTHOR_VALIDATION";

fn vector(value: &Value) -> Result<Vec3, String> {
    serde_json::from_value(value.clone())
        .map(Vec3::from_array)
        .map_err(|e| e.to_string())
}

pub(crate) fn run(target: PathBuf, report: PathBuf) -> Result<(), String> {
    if !report.is_absolute() || report.exists() {
        return Err("工程目录验收报告须使用本轮新的绝对路径".into());
    }
    fs::create_dir_all(report.parent().ok_or("验收报告缺少父目录")?)
        .map_err(|error| error.to_string())?;
    let work = report.with_extension("work");
    fs::create_dir(&work).map_err(|error| format!("验收工作目录必须为本轮独占：{error}"))?;
    let work = work.canonicalize().map_err(|error| error.to_string())?;
    let mut proof = json!({"schema":1,"purpose":PURPOSE,"work":work,"os_input_verified":false});
    let result = exercise(&target, &work, &mut proof);
    proof["passed"] = json!(result.is_ok());
    proof["error"] = json!(result.as_ref().err());
    write_new(&report, &serde_json::to_vec_pretty(&proof).map_err(|error| error.to_string())?)?;
    result
}

fn exercise(target: &Path, work: &Path, proof: &mut Value) -> Result<(), String> {
    let purpose = match std::env::var(CHARACTER).as_deref() {
        Ok("multi-source") => "多来源组合验收",
        Ok("object-copy") => "模型复制验收",
        Ok("rename") => "批量重命名验收",
        Ok("rename-en") => "批量重命名英文验收",
        Ok("copies") => "动画批量副本验收",
        Ok("copies-en") => "动画批量副本英文验收",
        Ok("root-motion") => "跨比例根运动验收",
        Ok("cleanup") => "GLB主动清理验收",
        Ok("root-in-place") => "原地动作验收",
        Ok(mode) if Case::read(mode).is_some() => "角色接触对照验收",
        _ => "工程目录验收",
    };
    let name = crate::native_validation::fixture_project_name(purpose);
    let root = crate::project_template::create_with_control(
        &work.join("project"), &name, &crate::project_template_root(), &BuildControl::default(),
    )?;
    let project = crate::project::open(&root)?;
    if project.root != work.join("project") || project.context.asset_roots != [root.join("assets")] {
        return Err("正式空工程路径或资产根与本轮夹具不一致".into());
    }
    let assets = root.join("assets");
    // 只有工程目录路径会把动作原子替换为共享网格。角色专项继续使用自己的静态模型基线。
    let mut original = if std::env::var_os(CHARACTER).is_some() {
        fixture::prepare(&assets)?
    } else {
        fixture::prepare_browser(&assets)?
    };
    original.insert(fixture::AUTHOR.into(), fixture::prepare_author(&assets)?);
    original.insert(fixture::QUADS.into(), fixture::prepare_quads(&assets)?);
    original.insert(fixture::SKIN_AUTHOR.into(), fixture::prepare_skin_author(&assets)?);
    write_new(&work.join(OWNER), &serde_json::to_vec(&owner(&project, work)).map_err(|error| error.to_string())?)?;
    let mut command = Command::new(std::env::current_exe().map_err(|error| error.to_string())?);
    // 只清除相互排斥的验证入口，保留当前设备、工具链、SDK 与缓存配置。
    for (key, _) in std::env::vars_os() {
        let name = key.to_string_lossy();
        if name.contains("_VALIDATION") || name.contains("_SMOKE_") || name.starts_with("FEATHRISE_WORKSPACE_") {
            command.env_remove(key);
        }
    }
    // 独立开关只增加同一自有夹具尾部的控制器与烘焙，不继承其他会话的验收入口。
    let rig_controls = std::env::var(RIG_CONTROLS).as_deref() == Ok("1");
    if rig_controls { command.env(RIG_CONTROLS, "1"); }
    command.args(["--native-editor", "--project"]).arg(&root)
        .arg("--target-dir").arg(target).env(ENV, work);
    crate::native_validation::isolate_author_command(&mut command, work)?;
    if let Ok(mode) = std::env::var(CHARACTER) {
        if mode == "cleanup" {
            command.env(CHARACTER, &mode);
            run_window(&command, work, proof)?;
            return cleanup::verify(command, work, &assets, original, proof);
        } else if matches!(mode.as_str(), "object-copy" | "multi-source") {
            proof["project_name"] = json!(name);
            command.env(CHARACTER, &mode);
            if mode == "multi-source" {
                return multi_source::exercise(command, work, &project, &assets, original, proof);
            }
            return object_copy::exercise(command, work, &project, &assets, original, proof);
        }
        let contact = Case::read(&mode);
        let batch = matches!(mode.as_str(), "rename" | "rename-en" | "copies" | "copies-en");
        if !batch && contact.is_none() && !matches!(mode.as_str(), "actions" | "retarget" | "garment" | "socket" | "humanoid" | "footlock" | "quality" | "root-motion" | "root-in-place") {
            return Err(format!("未知角色制作验收模式 {mode}"));
        }
        if batch { command.env_remove(RIG_CONTROLS); }
        if batch || contact.is_some() || matches!(mode.as_str(), "root-motion" | "root-in-place") { proof["project_name"] = json!(name); }
        command.env(CHARACTER, &mode);
        let source = assets.join(fixture::SKIN_AUTHOR);
        let baseline = (mode == "quality").then(||
            feathrise_editor_animation_model::data::AnimationDocument::load(&source)).transpose()?;
        run_window(&command, work, proof)?;
        if let Some(before) = baseline { fixture::verify_quality(&source, &before)?; }
        return verify_character(&mode, command, work, &assets, original, proof);
    }
    run_window(&command, work, proof)?;
    verify_browser(work, &root, original, rig_controls, proof)?;
    if rig_controls {
        reopen(&mut command, work, proof, "reopen")?;
        let saved = &proof["window"]["steps"]["secondary_saved"];
        let reopened = &proof["reopen"]["window"]["steps"]["secondary_reopened"];
        let bytes = fs::read(assets.join(fixture::SKIN_AUTHOR)).map_err(|e| e.to_string())?;
        if saved["sha256"] != reopened["sha256"] || saved["sha256"] != sha256(&bytes)
            || saved["clip"] != 1 || saved["clip"] != reopened["clip"]
            || saved["pid"] == reopened["pid"]
            || proof["reopen"]["window"]["steps"]["reopened_skin_weights"]
                != proof["window"]["steps"]["standalone_glb_skin_face_morph_saved"]["reloaded_weights"]
            || reopened["controller"] != proof["window"]["steps"]["standalone_glb_rig_controls"]["controller"]
            || reopened["contact_radius"].as_f64().is_none_or(|r| (r - 0.125).abs() > 1e-4) {
            return Err("独立重开的进程、形态权重、弹簧来源、控制器或碰撞距离不符".into());
        }
    }
    Ok(())
}

/// 复用同一自建工程和归属检查，但新进程拥有独立偏好、全局插件目录和截图回执。
fn run_window(command: &Command, work: &Path, proof: &mut Value) -> Result<(), String> {
    let child = build_process::run(command, &BuildControl::default(), Some(Duration::from_secs(150)), tail)?;
    write_new(&work.join("process.log"), format!("{}\n{}", child.stdout, child.stderr).as_bytes())?;
    proof["exit_code"] = json!(child.exit_code);
    let window = match read_json(&work.join("window.json")) {
        Ok(window) => window,
        Err(_) if child.exit_code != 0 => {
            // 启动阶段可能在写窗口回执前退出；保留实际退出码与日志位置供定位。
            return Err(format!("真实编辑器退出码 {}，未生成窗口回执；日志：{}",
                child.exit_code, work.join("process.log").display()));
        }
        Err(error) => return Err(error),
    };
    proof["window"] = window;
    if child.exit_code != 0 || proof["window"]["passed"] != true {
        return Err(format!("真实编辑器退出码 {}：{}", child.exit_code, proof["window"]["error"]));
    }
    Ok(())
}

/// 工程名来自本轮创建记录。重开验收须在同一工程的两个独立进程中取证。
fn verify_window_pair(proof: &Value) -> Result<(), String> {
    let name = proof["project_name"].as_str().filter(|n| !n.is_empty()).ok_or("缺少工程名")?;
    let first = &proof["window"];
    let again = &proof["reopen"]["window"];
    if [first, again].iter().any(|w| {
        w["pid"].as_u64().is_none_or(|id| id == 0)
            || w["window_title"].as_str().is_none_or(|title| !title.contains(name))
    }) || first["pid"] == again["pid"] {
        return Err("未在同一自建工程的两个独立编辑器进程中验收".into());
    }
    Ok(())
}

fn verify_browser(
    work: &Path, root: &Path, original: std::collections::BTreeMap<String, String>,
    rig_controls: bool, proof: &mut Value,
) -> Result<(), String> {
    let assets = root.join("assets");
    let steps = &proof["window"]["steps"];
    let standalone_tree = &steps["standalone_glb_scene_zero_tree"];
    if standalone_tree["path"] != fixture::HERO
        || standalone_tree["visible_rows"].as_array().is_none_or(|rows| {
            !rows.iter().any(|row| row == "HeroMesh")
        })
    {
        return Err("独立 GLB 场景树缺少只显示 Scene0 的实际行证据".into());
    }
    if steps["hero_edit_hidden_before_choice"] != true
        || steps["glb_file_information_toggled"] != true
        || steps["glb_more_keeps_view"] != true
    {
        return Err("紧凑 GLB 属性、文件信息折叠或更多菜单没有实际窗口证据".into());
    }
    // 独立按夹具的三角形和引用关系核对实际 UI 文本，不调用生产统计器计算期望值。
    let hero = &steps["hero-statistics.png"];
    let shared = &steps["shared-statistics.png"];
    let motion = &steps["ordinary_motion_properties"];
    for name in ["hero-statistics.png", "shared-statistics.png"] {
        let read = |field: &str| serde_json::from_value::<[[f32; 2]; 2]>(steps[name][field].clone())
            .map_err(|_| format!("{name} 缺少 {field} 实际像素范围"));
        let (tail, clip, last) = (read("tail_px")?, read("clip_px")?, read("last_line_px")?);
        let capture = &proof["window"]["screenshots"][name];
        // 末行像素只能来自末四行内、截图有效范围内的单行字形框，不能拿前几行代替。
        let size = [capture["width"].as_u64().unwrap_or(0), capture["height"].as_u64().unwrap_or(0)];
        if (0..2).any(|i| tail[0][i] < clip[0][i] || tail[1][i] > clip[1][i]
            || last[0][i] < tail[0][i] || last[0][i] >= last[1][i] || last[1][i] > tail[1][i]
            || last[0][i] < 0. || last[1][i] > size[i] as f32)
            || capture["last_line_px"] != steps[name]["last_line_px"]
            || capture["statistics_text_pixels"].as_u64().is_none_or(|n| n < 32) {
            return Err(format!("{name} 统计末行被裁切或没有实际文字像素"));
        }
    }
    let bytes = fs::metadata(assets.join(fixture::MOTIONS)).map_err(|e| e.to_string())?.len();
    let contains = |text: &Value, parts: &[&str]| text.as_str().is_some_and(|s| parts.iter().all(|part| s.contains(*part)));
    if hero["path"] != fixture::HERO || shared["path"] != fixture::MOTIONS
        || hero["model_tab"] != motion["model_tab"] || shared["model_tab"] != motion["model_tab"]
        || !contains(&hero["text"], &["场景 2 · 节点 51 · 网格 1", "蒙皮 1 · 动画 0", "关节 49 · 蒙皮节点 1",
            "图元定义 1 · 有索引 0 · 无索引 1", "按定义 · 顶点 12 · 索引 0 · 三角形 ≈4"])
        || !contains(&motion["statistics"], &["网格 0", "动画 2", "图元定义 0"])
        || !contains(&shared["text"], &[&format!("文件大小 · {bytes} B"), "场景 2 · 节点 2 · 网格 1",
            "蒙皮 0 · 动画 0", "网格节点 2 · 共享网格 1", "图元定义 2 · 有索引 1 · 无索引 1",
            "按定义 · 顶点 7 · 索引 6 · 三角形 ≈3", "按节点 · 图元 4 · 顶点 14 · 索引 12",
            "估算 · 三角形 6 · 线段 0 · 点 0", "材质 1 · 引用 2 次 · 涉及 1 · 多次引用 1",
            "纹理 2 · 引用 3 次 · 涉及 2 · 多次引用 1", "图像 1 · 引用 2 次 · 涉及 1 · 多次引用 1"])
    {
        return Err("独立 GLB、普通动作或同路径换模后的统计与夹具不一致".into());
    }
    if steps["right_sidebar_animation_picker"]["keeps_model_properties"] != true
        || steps["animation_picker_cancel_keeps_model"] != true
        || steps["animation_picker_reopened_clean"] != true
        || steps["animation_picker_confirms_clip_explicitly"] != true
        || steps["second_clip"]["clip_index"] != 1
        || steps["ordinary_motion_properties"]["path"] != fixture::MOTIONS
    {
        return Err("浮动动作选择窗、取消后重开、片段确认播放或固定栏普通选择没有实际窗口证据".into());
    }
    let edit = &steps["project_motion_edited_in_place"];
    let edited_path = work.join("edited-motion.glb");
    let edited = fs::read(&edited_path).map_err(|error| error.to_string())?;
    let disk_key = feathrise_editor_animation::workflow_validation::read_saved(
        &edited_path, feathrise_editor_animation::workflow_validation::KeyIdentity { clip: 1, channel: 0, key: 1 },
    )?;
    if edit["source"] != fixture::MOTIONS || edit["model"] != fixture::HERO
        || edit["same_model_tab"][0] != steps["second_clip"]["model_tab_id"]
        || edit["source_before_sha256"] != original[fixture::MOTIONS]
        || edit["source_after_sha256"] == edit["source_before_sha256"]
        || edit["source_after_sha256"] != sha256(&edited)
        || edit["key_identity"] != json!({"clip":1,"channel":0,"key":1})
        || edit["save_receipt"] != json!({"Ok":null}) || edit["disk_key"] != disk_key
        || disk_key["time"] != edit["edited_at_published_seconds"]
    {
        return Err("工程动作在原标签的编辑、插帧或原动画文件保存证据不完整".into());
    }
    let authored = &steps["standalone_glb_cuboid_saved"];
    let nav = &steps["standalone_glb_mesh_navigation"];
    if nav["orbit"] != true || nav["pan"] != true || nav["mode"] != "vertex" || nav["selected"] != 0 {
        return Err("网格编辑中旋转和平移后未保留零选点状态".into());
    }
    let quads = &steps["standalone_glb_join_triangles"];
    if quads["save_receipt"] != json!({"Ok":null}) || quads["source_before_sha256"] != original[fixture::QUADS]
        || quads["original_tab"] == quads["reopened_tab"] || quads["reopened_counts"] != json!([8,12,6])
        || quads["render_binary_unchanged"] != true || quads["history_delta"] != 1 {
        return Err("三角面转四边面的原始渲染数据、撤销重做、保存回执或重新打开结果不完整".into());
    }
    let modeling = &steps["standalone_glb_modeling"];
    if modeling["source_before_sha256"] != quads["source_after_sha256"] || modeling["save_receipt"] != json!({"Ok":null})
        || modeling["level"] != 1 || modeling["undo_remove"] != true || modeling["tab"] == quads["reopened_tab"]
        || modeling["counts"] != json!([26,48,24]) || modeling["base_quads_triangles"] != json!([6,12])
        || modeling["evaluated_quads_triangles"] != json!([24,48]) {
        return Err("法线修复、修改器基础网格、保存重开或移除撤销证据不完整".into());
    }
    let cleanup = &steps["standalone_glb_material_cleanup"];
    let cleaned = &cleanup["disk"];
    if cleanup["source_before_sha256"] != modeling["source_after_sha256"] || cleanup["undo_redo"] != true
        || cleanup["before_cleanup"] != 2 || cleanup["merged_primitives"] != 1
        || cleanup["save_receipt"] != json!({"Ok":null}) || cleanup["tab"] == cleanup["reopened_tab"]
        || cleanup["reopened_materials"] != 1 || cleaned["materials"] != 1 || cleaned["primitives"] != 1
        || cleaned["slot"] != 0 || cleaned["quads"] != 6 || cleaned["triangles"] != 12 {
        return Err("材质分配合并、分组清理、保存重开或拓扑回读证据不完整".into());
    }
    let authored_disk = &authored["disk"];
    if authored["path"] != fixture::AUTHOR || authored["source_untouched_before_save"] != true
        || authored["save_receipt"] != json!({"Ok":null})
        || authored["original_tab"].as_u64().is_none() || authored["reopened_tab"].as_u64().is_none()
        || authored["original_tab"] == authored["reopened_tab"]
        || ["draft_rows", "reopened_rows"].into_iter().any(|key| {
            authored[key].as_array().is_none_or(|rows| !rows.iter().any(|row| row == "立方体"))
        })
        || authored_disk["scene_index"] != 0 || authored_disk["corners"] != 8 || authored_disk["triangles"] != 12
        || authored_disk["original_geometry_preserved"] != true
        || authored_disk["original_attributes_preserved"] != json!(["NORMAL","TANGENT","TEXCOORD_0","COLOR_0","material"])
        || authored_disk["source_before_sha256"] != original[fixture::AUTHOR]
        || authored_disk["source_after_sha256"] == authored_disk["source_before_sha256"]
    {
        return Err("独立 GLB 立方体的真实新建、保存或重开证据不完整".into());
    }
    let verify_morph = |step: &Value, path: &str, previous: &Value, node: &str, defaults: &[f32]| -> Result<(), String> {
        let disk = &step["disk"];
        if step["path"] != path || step["source_untouched_before_save"] != true
            || previous.as_str().is_none() || step["source_before_sha256"] != *previous
            || step["save_receipt"] != json!({"Ok":null}) || step["reloaded_weights"] != json!(defaults)
            || step["original_tab"].as_u64().is_none() || step["reopened_tab"].as_u64().is_none()
            || step["original_tab"] == step["reopened_tab"]
            || step["model_generation"].as_array().is_none_or(|values| {
                values.len() != 2 || values.iter().any(|value| value.as_u64().is_none()) || values[0] == values[1]
            })
            || step["face_click_px"].as_array().is_none_or(|values| {
                values.len() != 2 || values.iter().any(|value| value.as_f64().is_none_or(|pixel| pixel <= 0.0))
            })
            || disk["source_after_sha256"].as_str().is_none() || disk["source_after_sha256"] == *previous
            || disk["node"] != node || disk["targets"] != defaults.len()
            || disk["offset"] != json!([0.25,0.0,0.0]) || disk["changed_vertices"] != json!([0,1,2])
            || disk["unchanged_vertices"] != 9
        { return Err(format!("{path} 的三角面拾取、形态键 POSITION 或保存重开证据不完整")); }
        Ok(())
    };
    let morph = &steps["standalone_glb_face_morph_saved"];
    verify_morph(morph, fixture::AUTHOR, &authored_disk["source_after_sha256"], "StaticMesh", &[0.0])?;
    let morph_disk = &morph["disk"];
    let mesh = &steps["standalone_glb_mesh_saved"];
    let mesh_disk = &mesh["disk"];
    let live_mesh = &steps["standalone_glb_mesh_live_preview"];
    let subdivision = &steps["standalone_glb_mesh_subdivision"];
    let surface = &steps["standalone_glb_surface"];
    let uv = &steps["standalone_glb_uv_check"];
    if [("overlap_faces","selected_overlap"), ("stretch_faces","selected_stretch"), ("collapsed_faces","selected_collapsed")]
        .into_iter().any(|(count, selected)| uv[count].as_u64().unwrap_or(0) == 0 || uv[count] != uv[selected])
        || uv["overlap_faces"] != 6 || uv["stretch_faces"] != 4 || uv["collapsed_faces"] != 4
        || uv["missing_faces"] != 0 || uv["after_unwrap_overlap"] != 0
        || uv["peak_ratio"].as_f64().is_none_or(|r| r < 2.) {
        return Err("UV 问题统计、按类别选面或展开后复查证据不完整".into());
    }
    let nodes = &steps["standalone_glb_material_nodes"];
    let sculpt = &steps["standalone_glb_sculpt"];
    let topology = &steps["standalone_glb_retopology"];
    if sculpt["moved_corners"].as_u64().unwrap_or_default() == 0 || sculpt["separate_arm_unchanged"] != true
        || topology["vertices"] != 40 || topology["triangles"] != 48 || topology["both_undone"] != true {
        return Err("独立 GLB 的雕刻、局部重拓扑或连续撤销证据不完整".into());
    }
    let paint = &steps["standalone_glb_texture_paint"];
    if paint["brush_pixels"].as_u64().unwrap_or_default() == 0 || paint["undo_restored_nodes"] != true {
        return Err("三维纹理绘制未验证笔刷颜色和撤销后恢复原节点".into());
    }
    if nodes["visible_base_and_metallic_roughness"] != true || nodes["undo_visible"] != true
        || proof["window"]["screenshots"]["standalone-glb-material-nodes.png"]["node_gold_pixels"].as_u64().unwrap_or(0) == 0
        || nodes["reloaded_recipe"]["nodes"][3]["inputs"] != json!([2,0]) {
        return Err("节点材质的接线、贴图、重读或撤销证据不完整".into());
    }
    if surface["uv_changed"] != true || surface["uv_count"].as_u64().is_none_or(|count| count == 0)
        || surface["picked_image"] != "swatch.png" || surface["texture_loaded"] != true
        || surface["history_offsets"] != json!([2, 1, 2, 1, 0]) || surface["undo_redo_visible"] != true
        || surface["restored_before_mesh_save"] != true
        || proof["window"]["screenshots"]["standalone-glb-surface.png"]["uv_selected_pixels"]
            .as_u64().is_none_or(|pixels| pixels == 0)
    {
        return Err("独立 GLB 的 UV 展开、选图、实际材质或撤销重做证据不完整".into());
    }
    if mesh["path"] != fixture::AUTHOR || mesh["source_untouched_before_save"] != true
        || mesh["save_receipt"] != json!({"Ok":null}) || mesh["reopened_geometry_matches_disk"] != true
        || live_mesh["visible_mesh_changed"] != true || live_mesh["escape_restored_mesh"] != true
        || live_mesh["escape_kept_history"] != true
        || mesh["selection_counts"].as_array().is_none_or(|values| {
            values.len() != 3 || values.iter().any(|value| value.as_u64().is_none_or(|count| count == 0))
        })
        || subdivision["visible_vertices_before"] != 12
        || subdivision["visible_vertices_after"].as_u64().is_none_or(|count| count <= 12)
        || subdivision["escape_restored_mesh"] != true || subdivision["escape_kept_history"] != true
        || subdivision["undo_redo_restored"] != true
        || mesh_disk["positions"].as_array().is_none_or(|values| values.len() <= 12)
        || mesh_disk["preserved"] != json!(["NORMAL","TANGENT","TEXCOORD_0","COLOR_0","material","morph"])
        || mesh_disk["source_after_sha256"] == morph_disk["source_after_sha256"]
    {
        return Err("独立 GLB 的点边面建模、撤销重做、保存或重开证据不完整".into());
    }
    let authored_hash = mesh_disk["source_after_sha256"].as_str().ok_or("已保存网格缺少文件摘要")?;
    let skin = &steps["standalone_glb_skin_mesh_saved"];
    let skin_disk = &skin["disk"];
    if skin["path"] != fixture::SKIN_AUTHOR || skin["source_untouched_before_save"] != true
        || skin["save_receipt"] != json!({"Ok":null}) || skin["preview_changed"] != true
        || skin["escape_restored"] != true || skin["undo_redo_restored"] != true
        || skin["skin_binding_restored"] != true
        || skin["reopened_skin_and_geometry"] != true
        || skin["reopened_morph_weight"].as_f64().is_none_or(|weight| (weight - 0.5).abs() > 1e-5)
        || skin_disk["preserved"] != json!(["JOINTS_0","WEIGHTS_0","inverse_bind","morph","morph_default","animation"])
        || skin_disk["default_morph"] != json!([0.5])
        || skin_disk["source_after_sha256"] == original[fixture::SKIN_AUTHOR]
    {
        return Err("蒙皮 GLB 的实时建模、取消、保存或重开证据不完整".into());
    }
    let playing = &steps["standalone_glb_playing_before_modeling"];
    let restored = &playing["restored"];
    let morph_pick = &restored["morph_pick"];
    let draft = &steps["standalone_glb_unsaved_draft_playback"];
    let reentered = &draft["reentered"];
    let moved = |proof: &Value| proof["times"].as_array().is_some_and(|values| {
        values.len() == 2 && values.iter().all(|value| value.as_f64().is_some()) && values[0] != values[1]
    }) && proof["rotations"].as_array().is_some_and(|values| values.len() == 2 && values[0] != values[1]);
    let morph_animated = |proof: &Value| {
        let Some(default) = proof["default_morph"].as_f64().filter(|value| (*value - 0.5).abs() < 1e-6) else { return false; };
        proof["morph_weights"].as_array().is_some_and(|weights| weights.len() == 2
            && weights.iter().all(|weight| weight.as_f64().is_some_and(|weight| (weight - default).abs() >= 0.01))
            && weights[0] != weights[1])
    };
    let morph_restored = |proof: &Value, restored: &Value| {
        proof["default_morph"].as_f64().zip(restored["morph_weight"].as_f64())
            .is_some_and(|(default, actual)| (default - actual).abs() < 1e-5)
    };
    if playing["source"] != fixture::SKIN_AUTHOR || playing["joint"] != 3
        || playing["visible_skinned"] != true || !moved(playing) || !morph_animated(playing)
        || restored["animation_stopped"] != true || restored["local_transform"] != true
        || restored["propagated_world_transform"] != true || !morph_restored(playing, restored)
        || restored["visible_modeling_surface"] != true
        || morph_pick["real_mouse_selected"] != true
        || morph_pick["source_vertex"].as_u64().is_none_or(|index| index >= 3)
        || morph_pick["displaced_logical_pixels"].as_f64().is_none_or(|pixels| pixels <= 12.0)
        || morph_pick["projection_error_pixels"].as_f64().is_none_or(|pixels| pixels > 1.5)
        || morph_pick["handle_error"].as_f64().is_none_or(|error| error > 1e-4)
        || draft["source"] != fixture::SKIN_AUTHOR || draft["joint"] != 3 || draft["dirty"] != true
        || draft["visible_skinned"] != true || !moved(draft) || !morph_animated(draft) || draft["source_unchanged"] != true
        || draft["draft_positions"] != skin_disk["positions"]
        || reentered["animation_stopped"] != true || reentered["restored_local_and_world"] != true
        || !morph_restored(draft, reentered)
        || reentered["draft_positions"] != true
    {
        return Err("播放中进入建模的原始姿态或未保存草稿继续播放证据不完整".into());
    }
    let added = &steps["standalone_glb_skin_face_morph_saved"];
    verify_morph(added, fixture::SKIN_AUTHOR, &skin_disk["source_after_sha256"], "HeroMesh", &[0.5,0.0])?;
    let final_skin = &added["disk"]["skin"];
    if final_skin["source_after_sha256"] != added["disk"]["source_after_sha256"]
        || final_skin["positions"] != skin_disk["positions"] || final_skin["preserved"] != skin_disk["preserved"]
        || final_skin["default_morph"] != added["reloaded_weights"] {
        return Err("新建形态键前后的蒙皮数据或默认权重不一致".into());
    }
    let skin_hash = final_skin["source_after_sha256"].as_str().ok_or("新建形态键后缺少蒙皮文件摘要")?;
    let pose = &steps["standalone_glb_pose_tools"];
    let saved_pose = &pose["disk"];
    if pose["path"] != fixture::SKIN_AUTHOR || pose["source_before_sha256"] != skin_hash
        || pose["history_commands"] != 4 || pose["save_receipt"] != json!({"Ok":null})
        || pose["hand_before"] == pose["ik_right_hand"] || pose["foot_before"] == pose["foot_displaced"]
        || pose["time"].as_f64().is_none_or(|time| time <= 0.)
        || saved_pose["source_after_sha256"] == skin_hash {
        return Err("原片段 IK、镜像和锁脚历史、保存或重载证据不完整".into());
    }
    let skin_hash = saved_pose["source_after_sha256"].as_str().ok_or("姿势保存后缺少蒙皮文件摘要")?;
    let library = &steps["standalone_glb_pose_library"];
    let poses = read_json(&root.join(".feathrise/poses.json"))?;
    if library["path"] != fixture::SKIN_AUTHOR || library["pose"] != "pose"
        || poses["version"] != 1 || poses["poses"][0][0] != library["pose"]
        || poses["poses"][0][1].as_array().is_none_or(Vec::is_empty)
        || library["path_points"].as_u64().is_none_or(|n| n < 3)
        || library["first"] == library["last"] || library["before"] == library["stored"]
        || library["history_commands"] != 6 || library["save_receipt"] != json!({"Ok":null})
        || library["disk"]["clips"] != 2 || library["disk"]["source_after_sha256"] == skin_hash {
        return Err("工程姿势库、关节轨迹或跨动作插帧落盘证据不完整".into());
    }
    let clipboard = &steps["standalone_glb_pose_clipboard"];
    // 手部世界坐标由多级 f32 姿态重新求得，与窗口粘贴、撤销检查使用相同的距离容差。
    let matches_hand = |action: &str, expected: &str| -> Result<bool, String> {
        Ok(vector(&clipboard[action])?.distance(vector(&library[expected])?) <= 1e-4)
    };
    if clipboard["records"].as_u64() != poses["poses"][0][1].as_array().map(|a| a.len() as u64)
        || !matches_hand("pasted", "stored")? || !matches_hand("undo", "before")? {
        return Err("姿势复制、跨动作粘贴或撤销后的手部位置不符".into());
    }
    let onion = &steps["standalone_glb_onion_skin"];
    let limit = &steps["standalone_glb_joint_limit"];
    if onion["start"][0] != 0 || onion["end"][1] != 0 || onion["gap"] != 10
        || [("start",1),("middle",0),("middle",1),("end",0)].into_iter()
            .any(|(phase, i)| onion[phase][i].as_u64().unwrap_or(0) == 0)
        || limit["onion_hidden"] != true || limit["history_commands"] != 9
        || limit["save_receipt"] != json!({"Ok":null}) || limit["disk"]["axis"] != 0
        || limit["disk"]["min"] != 25. || limit["disk"]["max"] != 180.
        || limit["inspector_x"].as_f64().is_none_or(|angle| (angle - 25.).abs() > 0.01)
        || limit["disk"]["source_after_sha256"] == library["disk"]["source_after_sha256"] {
        return Err("洋葱皮可见线带、关节限制或受限插帧保存证据不完整".into());
    }
    let skin_hash = limit["disk"]["source_after_sha256"].as_str().ok_or("限制插帧后缺少文件摘要")?;
    let skin_hash = if rig_controls {
        let rig = &steps["standalone_glb_rig_controls"];
        if rig["path"] != fixture::SKIN_AUTHOR || rig["source_before_sha256"] != skin_hash
            || rig["history_commands"] != 5 || rig["save_receipt"] != json!({"Ok":null})
            || rig["contact_radius"].as_f64().is_none_or(|r| (r - 0.125).abs() > 1e-4)
            || rig["disk"]["clips"] != 3 || rig["disk"]["keys"].as_u64().is_none_or(|n| n < 3)
            || rig["disk"]["source_hand"] == rig["disk"]["baked_hand"] {
            return Err("控制器创建、移动、添加约束、烘焙和保存证据不完整".into());
        }
        let doc = feathrise_editor_animation_model::data::AnimationDocument::load(&assets.join(fixture::SKIN_AUTHOR))?;
        if doc.clips.len() != 3 || doc.rig().constraints.len() != 1 || doc.rig().controllers.len() != 1
            || doc.rig().controllers[0] != doc.rig().constraints[0].target
            || doc.rig().colliders != [feathrise_editor_animation_model::data::BodyCollider {
                start: doc.rig().controllers[0], end: None, radius: 0.125,
            }] || rig["disk"]["colliders"] != json!(doc.rig().colliders)
            || rig["controller"] != doc.rig().controllers[0] || rig["driven"] != doc.rig().constraints[0].node
            || doc.rig_is_baked(1) || !doc.rig_is_baked(2) || rig["disk"]["name"] != doc.clips[2].name {
            return Err("磁盘上的控制器、约束目标或烘焙动作与原窗口回执不一致".into());
        }
        let baked_hash = rig["disk"]["source_after_sha256"].as_str().filter(|hash| *hash != skin_hash)
            .ok_or("烘焙后缺少新的蒙皮模型摘要")?;
        let saved = &steps["secondary_saved"];
        if saved["save_receipt"] != json!({"Ok":null})
            || !matches!(doc.rig().constraints[0].kind, feathrise_editor_animation_model::data::RigKind::Spring { .. }) {
            return Err("磁盘缺少弹簧约束或未收到保存回执".into());
        }
        saved["sha256"].as_str().filter(|hash| *hash != baked_hash).ok_or("未保存新的弹簧配方")?
    } else { skin_hash };
    let mut final_assets = fixture::fingerprints(&assets)?;
    let authored_bytes = fs::read(assets.join(fixture::AUTHOR)).map_err(|error| error.to_string())?;
    final_assets.insert(fixture::AUTHOR.into(), sha256(&authored_bytes));
    final_assets.insert(fixture::QUADS.into(), sha256(&fs::read(assets.join(fixture::QUADS)).map_err(|e| e.to_string())?));
    let skin_bytes = fs::read(assets.join(fixture::SKIN_AUTHOR)).map_err(|error| error.to_string())?;
    final_assets.insert(fixture::SKIN_AUTHOR.into(), sha256(&skin_bytes));
    for (name, initial) in &original {
        let expected = match name.as_str() {
            fixture::MOTIONS => original[fixture::STATIC].as_str(),
            fixture::AUTHOR => authored_hash,
            fixture::QUADS => cleaned["source_after_sha256"].as_str().ok_or("四边面夹具缺少落盘摘要")?,
            fixture::SKIN_AUTHOR => skin_hash,
            _ => initial,
        };
        if final_assets.get(name).map(String::as_str) != Some(expected) {
            return Err(format!("夹具资产 {name} 的最终摘要不符"));
        }
    }
    proof["before_sha256"] = json!(original);
    proof["after_sha256"] = json!(final_assets);
    for name in [
        "skeleton.png", "narrow-menu.png", "compact-browser.png", "asset-tools-help.png",
        "hero-statistics.png", "shared-statistics.png", "glb-inspector-more.png", "animation-picker.png",
        "clip-menu.png", "animation-picker-confirm.png", "second-clip.png",
        "project-motion-edit.png", "replaced.png", "standalone-glb-cuboid.png", "standalone-glb-morph-face.png",
        "standalone-glb-mesh-elements.png", "standalone-glb-mesh-drag.png",
        "standalone-glb-join-preview.png", "standalone-glb-join-reopened.png",
        "standalone-glb-mesh-check.png", "standalone-glb-modifier.png",
        "standalone-glb-mesh-navigation.png", "standalone-glb-clean-menu.png",
        "standalone-glb-mesh-subdivision.png", "standalone-glb-surface.png", "standalone-glb-mesh-reopened.png",
        "standalone-glb-material-nodes.png",
        "standalone-glb-uv-check.png",
        "standalone-glb-sculpt.png", "standalone-glb-retopology.png",
        "standalone-glb-texture-paint.png",
        "standalone-glb-skin-drag.png", "standalone-glb-skin-restored.png", "standalone-glb-skin-reopened.png",
        "standalone-glb-skin-playing.png", "standalone-glb-skin-modeling-rest.png", "standalone-glb-skin-morph-pick.png",
        "standalone-glb-skin-unsaved-rest.png", "standalone-glb-skin-unsaved-playing.png",
        "standalone-glb-skin-unsaved-reentered.png",
        "standalone-glb-skin-morph-face.png", "standalone-glb-skin-morph-reopened.png",
        "standalone-glb-kinematics.png",
        "standalone-glb-pose-library.png",
        "standalone-glb-onion.png", "standalone-glb-joint-limit.png",
        #[cfg(windows)]
        "title-fps.png",
    ].into_iter().chain(rig_controls.then_some([
        "standalone-glb-rig-controls.png", "standalone-glb-rig-collider.png", "standalone-glb-rig-contact.png",
    ]).into_iter().flatten()) {
        verify_capture(work, proof, name)?;
    }
    Ok(())
}

fn verify_capture(work: &Path, proof: &Value, name: &str) -> Result<(), String> {
    let capture = &proof["window"]["screenshots"][name];
    let bytes = fs::read(work.join(name)).map_err(|error| error.to_string())?;
    let header = bytes.get(..24).ok_or("GPU 截图缺少 PNG 文件头")?;
    if &header[..8] != b"\x89PNG\r\n\x1a\n" || &header[12..16] != b"IHDR"
        || capture["width"] != u32::from_be_bytes(header[16..20].try_into().unwrap())
        || capture["height"] != u32::from_be_bytes(header[20..24].try_into().unwrap())
        || capture["sha256"] != sha256(&bytes)
    {
        return Err(format!("GPU 截图 {name} 与窗口回执不一致"));
    }
    Ok(())
}

/// 同一自有工程再起一个编辑器，使用新的偏好和证据目录；不复用前一进程的内存或截图。
fn reopen(command: &mut Command, work: &Path, proof: &mut Value, mode: &str) -> Result<(), String> {
    let output = work.join("reopen");
    fs::create_dir(&output).map_err(|e| e.to_string())?;
    command.env(CHARACTER, mode);
    crate::native_validation::isolate_author_command(command, &output)?;
    proof["reopen"] = json!({});
    run_window(command, &output, &mut proof["reopen"])?;
    verify_capture(&output, &proof["reopen"], "reopen.png")
}

/// 只允许修改自建的蒙皮副本。父进程复读实际文件，再用独立偏好启动第二个编辑器。
fn verify_character(
    mode: &str, mut command: Command, work: &Path, assets: &Path,
    original: std::collections::BTreeMap<String, String>, proof: &mut Value,
) -> Result<(), String> {
    let source = assets.join(fixture::SKIN_AUTHOR);
    let digest = |path: &Path| fs::read(path).map(|b| sha256(&b)).map_err(|e| e.to_string());
    let saved = digest(&source)?;
    let steps = &proof["window"]["steps"];
    // 两种批量操作都核对同一份发布回执、实际历史游标和磁盘版本。语言仅改变界面文字。
    let batch = mode.strip_suffix("-en").unwrap_or(mode);
    if matches!(batch, "rename" | "copies") && (
        steps["adopted_save"]["request"].as_u64().is_none() || steps["adopted_save"]["sha256"] != saved
        || steps["adopted_save"]["publication"].as_u64().is_none_or(|n| n == 0)
        || steps[mode]["save"] != json!({"Ok":null}) || steps[format!("{batch}_cancel")] != 0
        || steps[format!("{batch}_edit")] != 1 || steps[format!("{batch}_undo")] != 0
        || steps[format!("{batch}_redo")] != 1 || steps[format!("{batch}_source_unchanged")] != true
    ) {
        return Err(format!("{mode} 缺少取消、整批撤销重做、原件保护或保存回执"));
    }
    // 绑定后标记和新建后移位都应是两次独立编辑。撤销后草稿仍有第一笔修改。
    if matches!(mode, "garment" | "socket") && (steps[mode]["save"] != json!({"Ok":null})
        || steps[format!("{mode}_edit")] != 2 || steps[format!("{mode}_undo")] != 1
        || steps[format!("{mode}_redo")] != 2) {
        return Err(format!("{mode} 未收到两次独立编辑的历史与保存回执"));
    }
    match mode {
        _ if Case::read(mode).is_some() || matches!(mode, "root-motion" | "root-in-place") => {
            let contact = Case::read(mode);
            let images = if contact.is_some() { ["contact-before.png", "contact-after.png"] }
                else { ["root-moving.png", "root-fixed.png"] };
            for name in images { verify_capture(work, proof, name)?; }
            if contact.is_some_and(Case::locate) { verify_capture(work, proof, "contact-miss.png")?; }
            proof["root_motion"] = root_motion::verify(assets, mode, &original[fixture::SKIN_AUTHOR], proof)?;
        }
        "retarget" => {
            if steps["second_clip"]["clip_index"] != 1 {
                return Err("没有在目标蒙皮上观察到异名骨架的抬臂动作".into());
            }
            verify_capture(work, proof, "second-clip.png")?;
        }
        "actions" => {
            for name in ["rotation.png", "event.png", "mix.png"] { verify_capture(work, proof, name)?; }
            let doc = feathrise_editor_animation_model::data::AnimationDocument::load(&source)?;
            let [base, overlay, baked] = doc.clips.as_slice() else { return Err("组合应只新增一个片段".into()); };
            if base.events.len() != 1 || base.events[0].name != "事件" || !overlay.events.is_empty()
                || baked.events != base.events || steps["actions"]["save"] != json!({"Ok":null})
                || steps["event_edit"].as_u64().is_none_or(|i| steps["event_undo"].as_u64().and_then(|n| n.checked_add(1)) != Some(i))
                || steps["event_redo"] != steps["event_edit"] {
                return Err("源事件、组合事件或历史和保存回执不符".into());
            }
            for (clip, node, path) in [(base, 3, "rotation"), (overlay, 6, "rotation"), (base, 49, "weights")] {
                let track = |c: &feathrise_editor_animation_model::data::Channel| c.node == node && c.path == path;
                let src = clip.channels.iter().find(|c| track(c)).ok_or("原动作丢失通道")?;
                let dst = baked.channels.iter().find(|c| track(c)).ok_or("组合结果缺少源通道")?;
                for time in [0., 0.25, 0.5, 0.75, 1.] {
                    let (a,b) = (src.sample(time), dst.sample(time));
                    if a.len() != b.len() || a.iter().zip(&b).any(|(x,y)| (x-y).abs() > 1e-4) {
                        return Err(format!("重读组合动作的 {node}/{path} 在 {time} 秒与来源不符"));
                    }
                }
            }
        }
        "garment" => {
            verify_capture(work, proof, "garment.png")?;
            verify_capture(work, proof, "garment-marked.png")?;
            proof["clothing"] = verify_clothing(assets, &source)?;
        }
        "socket" => {
            verify_capture(work, proof, "socket-menu.png")?;
            verify_capture(work, proof, "socket.png")?;
            proof["socket"] = fixture::verify_socket(&source)?;
        }
        "copies" | "copies-en" => {
            let english = mode == "copies-en";
            for (name, zh, en) in [
                ("copies-start.png", "为所选动画创建副本", "Duplicate Selected Clips"),
                ("copies-busy.png", "取消创建副本", "Cancel Duplication"),
                ("copies-retry.png", "重试创建副本", "Retry Duplication"),
            ] {
                verify_capture(work, proof, name)?;
                if steps[name]["text"] != (if english { en } else { zh })
                    || !steps[name]["bounds_px"].is_array()
                    || steps[name]["bounds_px"] != proof["window"]["screenshots"][name]["bounds_px"]
                    || !steps[name]["interior_px"].is_array()
                    || steps[name]["interior_px"] != proof["window"]["screenshots"][name]["interior_px"]
                    || proof["window"]["screenshots"][name]["button_text_pixels"].as_u64().is_none_or(|n| n < 32) {
                    return Err(format!("{name} 未显示正确语言的窄栏操作文字"));
                }
            }
            verify_capture(work, proof, "copies-result.png")?;
            if steps["copies_mixed_rejected"] != true || steps["copies_finished_before_cancel"] != true
                || steps["copies_applied"] != "已为所选动画创建副本，可撤销或保存"
                || steps["copies_result"] != json!([[0,"夹具动作",2],[1,"右臂",0],[2,"夹具动作 副本",0],
                    [3,"夹具动作 副本 2",2],[4,"右臂 副本",0]]) {
                return Err("动画副本未通过混选拦截、迟到取消、重试、单笔历史或保存核对".into());
            }
            proof["copies"] = fixture::verify_copies(&source)?;
        }
        "rename" | "rename-en" => {
            for name in ["rename-menu.png", "rename-conflict.png", "rename-preview.png", "rename-result.png"] {
                verify_capture(work, proof, name)?;
            }
            let expected = if mode == "rename-en" { "Batch Rename…" } else { "批量重命名…" };
            let conflict = if mode == "rename-en" { "Name already used by nodes[51]" } else { "与 nodes[51] 重名" };
            if steps["rename_menu"] != expected { return Err(format!("批量重命名菜单没有显示 {expected}")); }
            if steps["rename_conflict"] != conflict
                || steps["rename_preview"] != json!([[49,"HeroMesh","HeroTwin"],[51,"HeroTwin","HeroMesh"]])
                || steps["rename_result"] != json!([[49,"HeroTwin"],[51,"HeroMesh"]]) {
                return Err("缺少批量重命名冲突、取消、整批交换、单笔历史或保存回执".into());
            }
            proof["rename"] = fixture::verify_rename(&source)?;
        }
        "humanoid" => {
            for name in ["humanoid-before.png", "humanoid-mapped.png"] { verify_capture(work, proof, name)?; }
            if steps["humanoid"]["save"] != json!({"Ok":null}) || steps["humanoid_edit"] != 1
                || steps["humanoid_undo"] != 0 || steps["humanoid_redo"] != 1 {
                return Err("人形定义未形成独立、可撤销的已保存历史".into());
            }
            proof["humanoid"] = fixture::verify_humanoid(&source)?;
        }
        "quality" => {
            for name in ["quality-report.png", "quality-preview.png", "quality-cancel.png"] {
                verify_capture(work, proof, name)?;
            }
            for (node, time) in [(5, 0.5), (2, 1.), (11, 0.25)] {
                let observed = &steps[format!("quality_located_{node}")];
                if observed["node"] != node || observed["clip"] != 1 || observed["seconds"] != time
                    || observed["visible"] != (node == 5) || observed["locked"] != (node == 5)
                    || observed["cursor"] != 0 {
                    return Err(format!("未在保留集合与历史时定位受保护关节 {node}"));
                }
            }
            if steps["quality"]["save"] != json!({"Ok":null}) || steps["quality_edit"] != 1
                || steps["quality_undo"] != 0 || steps["quality_redo"] != 1
                || steps["quality_report"]["issues"] != 4 || steps["quality_source_unchanged"] != true
                || steps["quality_after"][1]["scale"] != json!([1., 1.25, 1.]) {
                return Err("缺少动作检查、单次修复、撤销重做或保存回执".into());
            }
        }
        "footlock" => {
            for name in ["footlock-before.png", "footlock-after.png"] { verify_capture(work, proof, name)?; }
            if steps["footlock"]["save"] != json!({"Ok":null}) || steps["footlock_edit"] != 1
                || !steps["footlock_feedback"].as_str().is_some_and(|s| s.contains("接地") && s.contains("Ctrl+Z"))
                || steps["footlock_undo"] != 0 || steps["footlock_redo"] != 1 {
                return Err("自动锁脚没有形成单次可撤销的保存事务".into());
            }
            let doc = feathrise_editor_animation_model::data::AnimationDocument::load(&source)?;
            let saved = feathrise_editor_animation::workflow_validation::foot_lock_probe(&doc)?;
            for side in 0..2 {
                let before = steps["footlock_before"][side]["drift_um"].as_u64().ok_or("未采到锁脚前支撑位移")?;
                let after = saved[side]["drift_um"].as_u64().ok_or("未采到锁脚后支撑位移")?;
                let draft = steps["footlock_after"][side]["drift_um"].as_u64().ok_or("缺少锁脚草稿")?;
                if after >= before || after.abs_diff(draft) > 10 {
                    return Err(format!("第 {side} 侧支撑脚未改善或保存不一致：{before} → {draft} → {after} 微米"));
                }
            }
            proof["footlock"] = saved;
        }
        _ => unreachable!(),
    }
    if mode != "retarget" {
        if original[fixture::SKIN_AUTHOR] == saved { return Err("保存后模型没有变化".into()); }
        reopen(&mut command, work, proof, "reopen")?;
        if mode == "humanoid" && proof["reopen"]["window"]["steps"]["humanoid_row"] != proof["window"]["steps"]["humanoid_row"] {
            return Err("重开人形定义后骨盆角色与原窗口不符".into());
        }
        if Case::read(mode).is_some() || matches!(mode, "root-motion" | "root-in-place") {
            root_motion::verify_reopen(proof)?;
        }
        let reopened = &proof["reopen"]["window"]["steps"];
        if matches!(batch, "rename" | "copies") {
            verify_window_pair(proof)?;
            if reopened[format!("{batch}_reopened_history")] != json!([0, 0])
                || reopened[format!("{batch}_reopened")] != proof["window"]["steps"][format!("{batch}_result")] {
                return Err(format!("{mode} 新进程历史未清空，或重开内容与保存前不符"));
            }
        }
        if mode == "quality" && (reopened["quality_report"]["issues"] != 7
            || reopened["quality_reopened"] != proof["window"]["steps"]["quality_after"]) {
            return Err("新进程中的动作报告或修复副本与保存前不符".into());
        }
        if mode == "footlock" && reopened["footlock_reopened"] != proof["footlock"] {
            return Err("新进程中的支撑脚姿势与实际落盘采样不符".into());
        }
        if mode == "garment" && (reopened["hide"] != "HeroMesh" || reopened["tint"] != "1,0.5,0.25,1") {
            return Err("重开服装的权重页后隐藏节点和染色字段未恢复".into());
        }
        if mode == "socket" && (reopened["socket_position"]["parent"] != 8
            || reopened["socket_position"] != proof["window"]["steps"]["socket_position"]) {
            return Err("右手挂点重开后父级或局部位置发生变化".into());
        }
    }
    for (path, before) in &original {
        let expected = if path == fixture::SKIN_AUTHOR && mode != "retarget" { &saved } else { before };
        if digest(&assets.join(path))? != *expected { return Err(format!("重开后资产意外变化 {path}")); }
    }
    proof["before_sha256"] = json!(original);
    proof["after_sha256"] = json!(saved);
    Ok(())
}

/// 对照复制来源的真实顶点与 UV，核对目标中的骨骼节点身份，而非仅统计 skin 数量。
fn verify_clothing(assets: &Path, saved: &Path) -> Result<Value, String> {
    use bevy::gltf::gltf::Gltf;
    let source = Gltf::open(assets.join(fixture::AUTHOR)).map_err(|e| e.to_string())?;
    let target = Gltf::open(saved).map_err(|e| e.to_string())?;
    let mut nodes = target.nodes().filter(|n| n.skin().is_some());
    let body = nodes.next().ok_or("缺少角色")?;
    let garment = nodes.next().ok_or("缺少新服装")?;
    let joints = |node: &bevy::gltf::gltf::Node<'_>| node.skin().unwrap().joints().map(|j| j.index()).collect::<Vec<_>>();
    let bones = joints(&body);
    if nodes.next().is_some() || bones != joints(&garment) { return Err("角色和服装没有共用关节".into()); }
    let doc = feathrise_editor_animation_model::data::AnimationDocument::load(saved)?;
    let metadata = doc.source_structure();
    let marker = metadata.garment(garment.index())?.ok_or("服装节点没有保存部件标记")?;
    if marker.hide != ["HeroMesh"] || marker.tint != Some([1., 0.5, 0.25, 1.])
        || metadata.garment(body.index())?.is_some() {
        return Err("部件隐藏或染色数据不符，或误标记了身体".into());
    }
    let src = source.meshes().next().and_then(|m| m.primitives().next()).ok_or("缺少来源网格")?;
    let dst = garment.mesh().and_then(|m| m.primitives().next()).ok_or("缺少服装网格")?;
    let original = src.reader(|_| source.blob.as_deref());
    let copy = dst.reader(|_| target.blob.as_deref());
    if !original.read_positions().zip(copy.read_positions()).is_some_and(|(a,b)| a.eq(b))
        || !original.read_tex_coords(0).zip(copy.read_tex_coords(0)).is_some_and(|(a,b)| a.into_f32().eq(b.into_f32()))
        || src.material().pbr_metallic_roughness().base_color_factor() != dst.material().pbr_metallic_roughness().base_color_factor()
    {
        return Err("服装原始顶点、UV 或材质颜色有变化".into());
    }
    let rows = copy.read_weights(0).ok_or("缺少服装权重")?.into_f32();
    let indices = copy.read_joints(0).ok_or("缺少服装关节")?.into_u16();
    let count = copy.read_positions().unwrap().len();
    if rows.len() != count || indices.len() != count || rows.zip(indices).any(|(w, j)|
        w.iter().any(|v| !v.is_finite() || *v < 0.) || (w.iter().sum::<f32>() - 1.).abs() > 1e-5
            || j.iter().any(|&i| usize::from(i) >= bones.len())) {
        return Err("服装关节索引、行数或归一化权重不正确".into());
    }
    Ok(json!({"joints":bones.len(),"vertices":count,"node":garment.index(),"marker":marker}))
}

pub(crate) fn preflight(project: &Project) -> Result<Option<PathBuf>, String> {
    let Some(work) = std::env::var_os(ENV).map(PathBuf::from) else { return Ok(None); };
    let output = if matches!(std::env::var(CHARACTER).as_deref(),
        Ok("reopen" | "cleanup-reopen" | "object-copy-reopen" | "multi-source-reopen")) {
        if read_json(&work.join("window.json"))?["passed"] != true {
            return Err("缺少同工程编辑进程的验收回执".into());
        }
        work.join("reopen")
    } else { work.clone() };
    if !work.is_absolute()
        || work.canonicalize().ok().as_ref() != Some(&work)
        || project.root != work.join("project")
        || project.context.asset_roots != [project.root.join("assets")]
        || read_json(&work.join(OWNER))? != owner(project, &work)
        || output.canonicalize().ok().as_ref() != Some(&output)
        || output.join("window.json").exists()
        || std::env::var_os("FEATHRISE_PREFERENCES_FILE").as_deref()
            != Some(output.join("isolated-preferences.json").as_os_str())
        || std::env::var_os("FEATHRISE_VALIDATION_GLOBAL_PLUGINS").as_deref()
            != Some(output.join("isolated-global-plugins").as_os_str())
        || fs::read(output.join("isolated-global-plugins/.feathrise-plugin-fixture-owner")).ok().as_deref()
            != Some(b"feathrise-single-binary-validation-v1")
    {
        return Err("工程目录验收工程、偏好与插件隔离未通过归属校验".into());
    }
    Ok(Some(output))
}

fn owner(project: &Project, work: &Path) -> Value {
    json!({"schema":1,"purpose":PURPOSE,"work":work,"project_id":project.id,"project":project.root})
}

fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

fn read_json(path: &Path) -> Result<Value, String> {
    let mut bytes = Vec::new();
    File::open(path).and_then(|file| file.take(128 * 1024).read_to_end(&mut bytes))
        .map_err(|error| format!("无法读取验收证据 {}：{error}", path.display()))?;
    serde_json::from_slice(&bytes).map_err(|error| error.to_string())
}

pub(super) fn write_new(path: &Path, bytes: &[u8]) -> Result<(), String> {
    OpenOptions::new().write(true).create_new(true).open(path)
        .and_then(|mut file| file.write_all(bytes))
        .map_err(|error| format!("无法独占写入 {}：{error}", path.display()))
}

fn tail(mut file: File) -> Result<String, String> {
    let size = file.metadata().map_err(|error| error.to_string())?.len();
    file.seek(SeekFrom::Start(size.saturating_sub(128 * 1024))).map_err(|error| error.to_string())?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(|error| error.to_string())?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}
