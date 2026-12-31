//! 窗口退出后核对阶段证据。对照真实来宾实例、宿主版本投影与不可变帧，拒绝复用旧截图。

use super::{CYAN, GRAY, ID, RED, SCOPE, saved_color};
use crate::embedded_viewport::validation::orchestration;
use serde_json::{Value, json};
use std::{fs, path::Path};

fn roof_instance(rows: &Value, expected: [u8; 3]) -> Result<&Value, String> {
    let mut roofs = rows.as_array().ok_or("缺少运行时实例")?
        .iter().filter(|row| row["id"] == ID);
    let actual = roofs.next().ok_or("运行场景没有屋顶")?;
    if roofs.next().is_some() || actual["asset_target"]["kind"] != "cuboid"
        || actual["asset_target"]["color_srgb"] != json!(expected)
        || actual["rendered_rgb"] != json!(expected)
    {
        return Err(format!("运行时屋顶不符，应为 {expected:?}，实际 {actual}"));
    }
    Ok(actual)
}

fn verify_entry(step: &Value, capture: &Value, expected: [u8; 3], changed: bool) -> Result<(), String> {
    if roof_instance(&capture["placements"], expected)?["scene_id"] != "M1-SAMPLE" {
        return Err("屋顶不属于当前来宾场景".into());
    }
    let version = &step["preview_version"];
    if step["stage"] == "editing_red" {
        return if capture["mode"] == "editing" && version.is_null() {
            Ok(())
        } else {
            Err("返回编辑仍显示旧预览身份".into())
        };
    }
    let draft = version["draft_revision"].as_u64().ok_or("缺少作者快照修订")?;
    let revision = version["revision"].as_u64().filter(|v| *v > 0).ok_or("缺少预览采用修订")?;
    if version["scene"] != "M1-SAMPLE" || version["draft_scene"] != version["scene"]
        || capture["mode"] != "playing" || capture["revision"] != revision
        || version["state"] != if changed { "Changed" } else { "Current" }
        || if changed { draft <= revision } else { draft != revision }
    {
        return Err(format!("屋顶预览采用身份不符：{version}"));
    }
    if changed && step["author_material_rgb"] != json!(RED) {
        return Err("草稿已改红，但编辑视口未采用红色屋顶材质".into());
    }
    if changed && (step["frame_before_resample"].as_u64().zip(capture["frame"].as_u64())
        .is_none_or(|(before, after)| before >= after) || capture["preview_toolbar"]["collision"] != true)
    {
        return Err("改红后缺少同一青色预览的新截图帧".into());
    }
    Ok(())
}

/// 主进程只从本轮目录读取预期文件名。按已核验的语言和尺寸分组，阶段间不能借用截图。
fn matrix(output: &Path, stage: &str, observed: &Value) -> Result<Value, String> {
    let names = crate::locale_validation::matrix_files(stage);
    if *observed != json!(names) { return Err(format!("{stage} 缺少双语布局截图清单")); }
    let mut hashes = json!({});
    for name in &names {
        let bytes = fs::read(output.join(name)).map_err(|error| format!("{name} 读取失败：{error}"))?;
        if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") { return Err(format!("{name} 不是作者截图")); }
        hashes[name.as_str()] = json!(crate::build_artifacts::digest(&bytes));
    }
    Ok(hashes)
}

/// 原始加载可以带迁移脏位。两次 RGB 修改各产生三笔真实历史，不能只靠脏位区分三个版本。
fn verify_author_history(step: &Value, initial: &Value, color: [u8; 3]) -> Result<(), String> {
    let author = &step["author"];
    let dirty = author["dirty"].as_bool().ok_or("缺少作者脏位")?;
    let undo = match color {
        GRAY => 0,
        CYAN => 3,
        RED => 6,
        _ => return Err("未知屋顶颜色".into()),
    };
    if author["undo_len"] != undo || author["redo_len"] != 0 || author["save_sequence"] != initial["save_sequence"]
        || if color == GRAY { author != initial || dirty && step["load_migration"] != true } else { !dirty }
    {
        return Err(format!("{} 作者历史或保存点不符，纯加载迁移 {}，初始 {initial}，当前 {author}",
            step["stage"], step["load_migration"]));
    }
    Ok(())
}

fn verify(output: &Path, root: &Path, report: &Value) -> Result<Vec<Value>, String> {
    let saved = saved_color(&root.join("assets"))?;
    if report["scope"] != SCOPE || saved != GRAY || report["all_author_asset_bytes_preserved"] != true {
        return Err("预览版本验收范围不符或改写了原灰屋顶工程".into());
    }
    let steps = report["steps"].as_array().ok_or("预览版本缺少阶段")?;
    let initial = steps.first().filter(|step| step["stage"] == "original_editor_3d_ready")
        .map(|step| &step["author"]).ok_or("缺少初始作者加载回执")?;
    let mut evidence = vec![json!({"saved_rgb":saved})];
    for (before, key, stage) in [
        ("resident_game_3d_ready", "tooltip.launch_preview", "f3-preview"),
        ("back_to_original_editor_3d_with_same_author", "tooltip.launch_run", "f3-run"),
    ] {
        let hint = steps.iter().find(|step| step["stage"] == before).map(|step| &step["launch_hint"])
            .filter(|hint| hint["key"] == key && hint["entity"].is_u64())
            .ok_or_else(|| format!("{stage} 没有在原按钮悬停取证"))?;
        evidence.push(json!({"stage":stage, "screenshots":matrix(output, stage, &hint["screenshots"])?}));
    }
    let mut session = None;
    let mut before = 0;
    let mut cyan = 0;
    let mut red = 0;
    let mut next = steps.iter();
    for (stage, author_color, guest_color) in [
        ("saved_gray", GRAY, None),
        ("draft_cyan", CYAN, None),
        ("playing_cyan", CYAN, Some(CYAN)),
        ("playing_cyan_after_red", RED, Some(CYAN)),
        ("editing_red", RED, Some(RED)),
        ("playing_red", RED, Some(RED)),
    ] {
        let step = next.find(|step| step["stage"] == stage).ok_or_else(|| format!("缺少有序阶段 {stage}"))?;
        let file = format!("author-{stage}.png");
        let bytes = fs::read(output.join(&file)).map_err(|error| error.to_string())?;
        verify_author_history(step, initial, author_color)?;
        if step["author_rgb"] != json!(author_color) || step["author_png"] != file
            || !bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        {
            return Err(format!("{stage} 作者草稿或实际作者截图不符"));
        }
        let mut proof = json!({"stage":stage,"author_png":file,"author_png_sha256":crate::build_artifacts::digest(&bytes)});
        if matches!(stage, "playing_cyan" | "playing_cyan_after_red") {
            proof["status_bar_screenshots"] = matrix(output, &format!("author-{stage}"), &step["status_bar_screenshots"])?;
        }
        if let Some(expected) = guest_color {
            let capture = orchestration::capture_for_step(output, step, &report["host_pid"])?;
            let identity = (capture["pid"].as_u64(), capture["world_id"].as_u64());
            let frame = capture["frame"].as_u64().ok_or("来宾缺少帧号")?;
            let revision = capture["revision"].as_u64().ok_or("来宾缺少采用修订")?;
            if session.is_some_and(|previous| identity != previous) || frame <= before {
                return Err(format!("{stage} 的来宾进程、World 或帧顺序不符"));
            }
            session = Some(identity);
            before = frame;
            verify_entry(step, &capture, expected, expected != author_color)?;
            if stage == "editing_red" {
                if revision <= cyan {
                    return Err("返回编辑未在原 World 采用新草稿".into());
                }
                red = revision;
            } else {
                if stage == "playing_cyan" { cyan = revision; }
                if revision != if expected == CYAN { cyan } else { red } {
                    return Err("试玩中串入新修订，或重入未使用编辑模式确认的红色修订".into());
                }
            }
            let path = output.join("game").join(capture["screenshot"].as_str().ok_or("来宾未记录截图路径")?);
            let bytes = fs::read(path).map_err(|error| error.to_string())?;
            proof["pixels"] = crate::window_chrome::preview_validation::snapshot_pixel_identity(&bytes, &capture)?
                .ok_or_else(|| format!("{stage} 图片像素与来宾 GPU 回执不符"))?;
            proof["capture"] = capture;
        }
        evidence.push(proof);
    }
    Ok(evidence)
}

/// 两次独立进程都从 SDK 已采用的活动根读取颜色。游戏回执中的资产根已经由原验收核实。
fn saved_game(game: &Value, input: &str, assets: &Path) -> Result<Value, String> {
    if game["return_input"] != input || game["scene_id"] != "M1-SAMPLE"
        || game["placements"]["phase"] != "Ready" || game["source"]["asset_roots"][0] != json!(assets)
        || saved_color(assets)? != GRAY
    {
        return Err("启动或导出没有采用本轮已保存的灰屋顶场景".into());
    }
    let row = roof_instance(&game["placement_instances"], GRAY)?;
    Ok(json!({"assets":assets,"saved_rgb":GRAY,"instance":row,"input":input}))
}

pub(crate) fn verify_run(
    output: &Path, root: &Path, files: usize, preserved: bool, exit: u32,
) -> Result<Value, String> {
    let mut report: Value = serde_json::from_slice(
        &fs::read(output.join("embedded-editor.json")).map_err(|error| format!("预览阶段缺少回执：{error}"))?,
    ).map_err(|error| error.to_string())?;
    if report["passed"] != true || report["project_root"] != json!(root) || report["owner_checked"] != true {
        return Err(format!("预览版本阶段未完整完成：{}", report["error"]));
    }
    report["asset_files_checked"] = json!(files);
    report["all_author_asset_bytes_preserved"] = json!(preserved);
    report["process_exit"] = json!(exit);
    report["game_gpu_evidence"] = json!(verify(output, root, &report)?);
    let game = crate::native_validation::verify_game(root, &output.join("saved-game"))?;
    report["standalone_roof"] = saved_game(
        &game, "official KeyboardInput F12 through exit_saved_play", &root.join("assets"),
    )?;
    report["standalone_game"] = game;
    Ok(report)
}

pub(crate) fn verify_delivery(output: &Path, preview: &Value, child: &Value, game: &Value) -> Result<Value, String> {
    let at_return = preview["steps"].as_array().and_then(|steps| steps.last())
        .filter(|step| step["stage"] == "standalone_returned_to_red_draft")
        .ok_or("独立启动没有返回原作者草稿")?;
    if preview["project_id"] != child["project_id"] || preview["project_id"] != game["source"]["project_id"]
        || preview["project_root"] != child["project_root"] || at_return["author"]["dirty"] != true
    {
        return Err("启动、预览和导出未使用同一工程或未保留脏草稿".into());
    }
    let owner = &child["stages"][0];
    if owner["stage"] != "owned_editor_window" || owner["process_id"] != preview["host_pid"]
        || owner["project_root"] != preview["project_root"]
    {
        return Err("没有在首个操作前核对本轮作者进程和窗口".into());
    }
    for stage in ["unsaved_author_draft_prepared", "red_roof_preserved_after_export"] {
        let observed = child["stages"].as_array().and_then(|steps| steps.iter().find(|step| step["stage"] == stage))
            .ok_or_else(|| format!("缺少红色屋顶交付阶段 {stage}"))?;
        if observed["process_id"] != preview["host_pid"] || observed["roof_rgb"] != json!(RED)
            || observed["author"] != at_return["author"]
            || stage == "unsaved_author_draft_prepared" && observed["saved_author"] != preview["steps"][0]["author"]
        {
            return Err(format!("{stage} 丢失原作者进程、红色草稿或历史"));
        }
    }
    let assets = Path::new(game["source"]["asset_roots"][0].as_str().ok_or("独立包没有实际资产根")?);
    let mut evidence = saved_game(game, "finite standalone fixture AppExit", assets)?;
    let stage = child["stages"].as_array().and_then(|steps| steps.iter().find(|step| step["stage"] == "f3-export"))
        .ok_or("导出前没有核对已保存版本说明")?;
    evidence["screenshots"] = matrix(output, "f3-export", &stage["screenshots"])?;
    Ok(evidence)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_version_gray_requires_unedited_load_and_preserves_real_dirty_flag() {
        let initial = json!({"dirty":true,"undo_len":0,"redo_len":0,"save_sequence":0});
        let mut step = json!({"author":initial,"load_migration":true});
        assert!(verify_author_history(&step, &initial, GRAY).is_ok());
        step["load_migration"] = json!(false);
        assert!(verify_author_history(&step, &initial, GRAY).is_err(), "零历史不能单独证明纯迁移");
        step["author"]["dirty"] = json!(false);
        assert!(verify_author_history(&step, &initial, GRAY).is_err(), "不能清除原脏位");
        assert!(verify_author_history(&step, &step["author"], GRAY).is_ok());
        step["author"] = initial.clone();
        step["load_migration"] = json!(true);
        step["author"]["redo_len"] = json!(1);
        assert!(verify_author_history(&step, &step["author"], GRAY).is_err());
        step["author"]["redo_len"] = json!(0);
        step["author"]["undo_len"] = json!(3);
        assert!(verify_author_history(&step, &step["author"], GRAY).is_err());
        assert!(verify_author_history(&step, &initial, CYAN).is_ok());
        assert!(verify_author_history(&step, &initial, RED).is_err());
        step["author"]["undo_len"] = json!(6);
        assert!(verify_author_history(&step, &initial, RED).is_ok());
        step["author"]["save_sequence"] = json!(1);
        assert!(verify_author_history(&step, &initial, RED).is_err());
    }

    #[test]
    fn preview_version_rejects_reused_cyan_frame_and_premature_red_adoption() {
        let mut step = json!({"author_material_rgb":CYAN,"preview_version":{"scene":"M1-SAMPLE","draft_scene":"M1-SAMPLE",
            "revision":7,"draft_revision":10,"state":"Changed"},"frame_before_resample":103});
        let mut capture = json!({"mode":"playing","frame":105,"revision":7,"preview_toolbar":{"collision":true},
            "placements":[{"id":ID,"scene_id":"M1-SAMPLE","rendered_rgb":CYAN,"asset_target":{"kind":"cuboid","color_srgb":CYAN}}]});
        assert!(verify_entry(&step, &capture, CYAN, true).is_err(), "作者材质仍是青色");
        step["author_material_rgb"] = json!(RED);
        assert!(verify_entry(&step, &capture, CYAN, true).is_ok());
        capture["frame"] = json!(103);
        assert!(verify_entry(&step, &capture, CYAN, true).is_err());
        capture["frame"] = json!(106);
        capture["placements"][0]["asset_target"]["color_srgb"] = json!(RED);
        assert!(verify_entry(&step, &capture, CYAN, true).is_err());
        capture["revision"] = json!(10);
        assert!(verify_entry(&step, &capture, RED, false).is_err());
    }

    #[test]
    fn preview_version_requires_one_saved_gray_runtime_instance() {
        let gray = json!({"id":ID,"rendered_rgb":GRAY,"asset_target":{"kind":"cuboid","color_srgb":GRAY}});
        let mut rows = json!([gray]);
        assert!(roof_instance(&rows, GRAY).is_ok());
        rows[0]["rendered_rgb"] = json!(CYAN);
        assert!(roof_instance(&rows, GRAY).is_err(), "实例记录未变但实际网格材质不符");
        rows[0]["rendered_rgb"] = json!(GRAY);
        rows[0]["asset_target"]["color_srgb"] = json!(RED);
        assert!(roof_instance(&rows, GRAY).is_err());
        assert!(roof_instance(&json!([gray,gray]), GRAY).is_err());
        assert!(roof_instance(&json!([]), GRAY).is_err());
    }
}
