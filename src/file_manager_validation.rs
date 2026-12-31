//! 桌面文件管理真窗口验收；协调器只创建并操作本轮独占的中性工程和夹具文件。

use crate::{build_process::{self, BuildControl}, project::Project};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

const ENV: &str = "FEATHRISE_FILE_MANAGER_VALIDATION";
const INPUT_REOPEN_ENV: &str = "FEATHRISE_FILE_INPUT_REOPEN_VALIDATION";
const OWNER: &str = ".file-manager-owner.json";
const PURPOSE: &str = "owned-file-manager-validation";
const COPY_BYTES: &[u8] = b"feathrise-file-manager-copy-v1\n";
const REFERENCE_SCENES: [(&str, &str); 2] = [("SCENE-reference-a", "引用场景甲"), ("SCENE-reference-b", "引用场景乙")];
const MOVED_ASSET: &str = "整理目标/move-me.glb";
const NESTED_BYTES: &[u8] = b"feathrise-file-manager-nested-v1\n";
const CANCEL_ITEMS: usize = 4097;
mod project_rules;
mod cinematic;
mod ui_bsn;
mod animation_controller;

pub(crate) fn run(target: PathBuf, report: PathBuf) -> Result<(), String> {
    run_report(target, report, PURPOSE, exercise)
}

pub(crate) fn run_rules(target: PathBuf, report: PathBuf) -> Result<(), String> {
    run_report(target, report, "owned-project-rules-validation", project_rules::exercise)
}

pub(crate) fn run_cinematic(target: PathBuf, report: PathBuf) -> Result<(), String> {
    run_report(target, report, "owned-cinematic-author-validation", cinematic::exercise)
}

pub(crate) fn run_ui_bsn(target: PathBuf, report: PathBuf) -> Result<(), String> {
    run_report(target, report, "owned-ui-bsn-validation", ui_bsn::exercise)
}

pub(crate) fn run_animation_controller(target: PathBuf, report: PathBuf) -> Result<(), String> {
    run_report(target, report, "owned-animation-controller-author-validation", animation_controller::exercise)
}

fn run_report(target: PathBuf, report: PathBuf, purpose: &str, exercise: fn(&Path, &Path, &mut Value) -> Result<(), String>) -> Result<(), String> {
    if !report.is_absolute() || report.exists() {
        return Err("文件管理验收报告须为本轮新的绝对路径".into());
    }
    fs::create_dir_all(report.parent().ok_or("文件管理报告缺少父目录")?)
        .map_err(|error| error.to_string())?;
    let work = report.with_extension("work");
    fs::create_dir(&work).map_err(|error| format!("文件管理工作目录必须独占新建：{error}"))?;
    let work = work.canonicalize().map_err(|error| error.to_string())?;
    let mut proof = json!({"schema":1,"purpose":purpose,"work":work,"os_input_verified":false});
    let result = exercise(&target, &work, &mut proof);
    proof["passed"] = json!(result.is_ok());
    proof["error"] = json!(result.as_ref().err());
    write_new(&report, &serde_json::to_vec_pretty(&proof).map_err(|error| error.to_string())?)?;
    result
}

fn exercise(target: &Path, work: &Path, proof: &mut Value) -> Result<(), String> {
    let issues = std::env::var("FEATHRISE_FILE_MANAGER_ISSUES_PROBE").as_deref() == Ok("1");
    let name = crate::native_validation::fixture_project_name("文件桌面验收");
    let root = crate::project_template::create_with_control(
        &work.join("project"), &name, &crate::project_template_root(), &BuildControl::default(),
    )?;
    let project = crate::project::open(&root)?;
    if project.root != work.join("project") || project.context.asset_roots != [root.join("assets")] {
        return Err("文件管理夹具工程路径与资产根不符".into());
    }
    proof["project"] = json!({"path":project.root,"name":project.name});
    let source = root.join("assets/整理来源");
    let destination = root.join("assets/整理目标");
    fs::create_dir(&source).and_then(|_| fs::create_dir(&destination))
        .and_then(|_| fs::create_dir(source.join("嵌套"))).map_err(|error| error.to_string())?;
    for (name, bytes) in [
        ("copy-me.txt", COPY_BYTES),
        ("remove-me.txt", b"feathrise-file-manager-recycle-v1\n".as_slice()),
        ("嵌套/inside.txt", NESTED_BYTES),
    ] {
        write_new(&source.join(name), bytes)?;
    }
    // 首项仍是原长目录复制，以可回收暂存的实际 IO 留出取消时间。其余同级文件使全选跨过旧上限。
    let cancel_source = root.join("file-cancel-fixture");
    let cancel_target = root.join("file-cancel-target");
    let cancel_first = cancel_source.join("0000");
    fs::create_dir(&cancel_source).and_then(|_| fs::create_dir(&cancel_target)).map_err(|error| error.to_string())?;
    fs::create_dir(&cancel_first).map_err(|error| error.to_string())?;
    if !issues {
        for index in 1..CANCEL_ITEMS {
            fs::write(cancel_first.join(format!("{index:04}.txt")), COPY_BYTES).map_err(|error| error.to_string())?;
            fs::write(cancel_source.join(format!("{index:04}.txt")), COPY_BYTES).map_err(|error| error.to_string())?;
        }
    }
    let browser_assets = root.join("assets/浏览一致性");
    fs::create_dir(&browser_assets).map_err(|error| error.to_string())?;
    let browser_original = crate::project_browser_validation::fixture::prepare(&browser_assets)?;
    write_new(&browser_assets.join("notes.md"), b"FILE_MANAGER_SEARCH_TOKEN\n")?;
    // 明确的缺失模型引用只放在本轮自建工程的原检查范围内，供唯一搜索 worker 回报真实命中。
    let config = root.join("assets/config");
    fs::create_dir_all(&config).map_err(|error| error.to_string())?;
    let model = fs::read(browser_assets.join("roles/nested/static.glb")).map_err(|e| e.to_string())?;
    write_new(&source.join("move-me.glb"), &model)?;
    let assets = root.join("assets");
    let catalog_path = assets.join(feathrise_scene_content::SCENE_CATALOG_ASSET_PATH);
    let mut scene_catalog = read_json(&catalog_path)?;
    let entries = scene_catalog["scenes"].as_array_mut().filter(|entries| entries.is_empty()).ok_or("验收工程不是零场景的空模板")?;
    let mut originals = std::collections::BTreeMap::new();
    for (id, name) in REFERENCE_SCENES {
        let relative = format!("scenes/{name}");
        let folder = assets.join(&relative);
        fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
        let mut entry = json!({"id":id,"display_name":name,"folder":relative,"published":false,"placements_glb":true});
        if issues {
            // 与新建空场景一致。旧场景首次保存要补登记根水，不能让迁移写项混入本次摆放验收。
            use feathrise_scene_content::{SCENE_WATER_FILE_NAME, SceneId};
            let water = feathrise_editor_scene_model::io::water_defaults::default_water_asset(&SceneId::parse(id)?);
            entry["water_path"] = json!(format!("{relative}/{SCENE_WATER_FILE_NAME}"));
            write_new(&folder.join(SCENE_WATER_FILE_NAME), &serde_json::to_vec(&water).map_err(|e| e.to_string())?)?;
        }
        entries.push(entry);
        let manifest = json!({"schema_version":2,"id":id,"display_name":name,"runtime_scene":"data_driven",
            "world_min":[-32,-32],"world_max":[32,32],"default_spawn":[0,2,6],"terrains":[],"asset_roots":["整理目标","整理来源"]});
        let portals = json!({"schema_version":2,"scene_id":id,"portals":[]});
        for (file, value) in [(feathrise_scene_content::SCENE_MANIFEST_FILE_NAME, &manifest), (feathrise_scene_content::SCENE_PORTALS_FILE_NAME, &portals)] {
            write_new(&folder.join(file), &serde_json::to_vec(value).map_err(|e| e.to_string())?)?;
        }
        let placements = serde_json::from_value(json!({"schema_version":2,"scene_id":id,"placements":[{
            "id":"fixture-model","asset_path":"整理来源/move-me.glb","translation":[0,0,0],"yaw_degrees":0,"scale":[1,1,1]
        },{
            "id":"fixture-missing","asset_path":"损坏/原模型.glb","translation":[3,0,0],"yaw_degrees":0,"scale":[1,1,1]
        }]})).map_err(|e| e.to_string())?;
        let bytes = feathrise_scene_content::write_scene_placements_glb(&placements, &format!("scenes/{name}/scene.glb"), None)?;
        write_new(&folder.join("scene.glb"), &bytes)?;
        if issues { originals.insert(id, (bytes, manifest, portals)); }
    }
    fs::write(&catalog_path, serde_json::to_vec(&scene_catalog).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    let preset = config.join("引用预设.building_presets.json");
    let relink_preset = config.join("00待关联.preset.json");
    write_new(&relink_preset, serde_json::to_string(&json!({"model_paths":["损坏/原模型.glb#Scene0","损坏/原模型.glb#Mesh0/Primitive0"],"label":"损坏/原模型.glb"})).unwrap().as_bytes())?;
    let catalog = feathrise_scene_content::BuildingPresetCatalogAsset {
        schema_version: feathrise_scene_content::BUILDING_PRESET_SCHEMA_VERSION,
        presets: vec![feathrise_scene_content::BuildingPresetDescriptor::from_asset(
            "reference-building".into(), "引用预设".into(), "整理来源/move-me.glb".into(), Default::default())],
    };
    let preset_bytes = serde_json::to_vec(&catalog).map_err(|e| e.to_string())?;
    write_new(&preset, &preset_bytes)?;
    let missing_fixture = config.join("文件管理验收缺失.json");
    let missing_bytes = b"{\"model_path\":\"file-manager-validation/absent.glb\"}\n";
    write_new(&missing_fixture, missing_bytes)?;
    // 定位和复查不得批改引用。只有最后定位的一处摆放将经原保存更新 X。
    let issue_inputs = || [relink_preset.clone(), missing_fixture.clone(), preset.clone(), source.join("move-me.glb"), catalog_path.clone()]
        .into_iter().chain(REFERENCE_SCENES.into_iter().flat_map(|(_, name)| {
            let folder = assets.join("scenes").join(name);
            ["scene.glb", feathrise_scene_content::SCENE_MANIFEST_FILE_NAME, feathrise_scene_content::SCENE_PORTALS_FILE_NAME,
                feathrise_scene_content::SCENE_WATER_FILE_NAME]
                .map(|file| folder.join(file))
        }))
        .map(|path| fs::read(&path).map(|bytes| (path, sha256(&bytes))).map_err(|e| e.to_string()))
        .collect::<Result<std::collections::BTreeMap<_, _>, _>>();
    let before = issues.then(&issue_inputs).transpose()?;
    proof["asset_fixtures_before_sha256"] = json!(browser_original);
    write_new(&work.join(OWNER), &serde_json::to_vec(&owner(&project, work)).map_err(|error| error.to_string())?)?;
    let mut command = Command::new(std::env::current_exe().map_err(|error| error.to_string())?);
    // 每轮自动操作只接受独占夹具；旧验收变量不可意外启动另一条作者自动流程。
    for (key, _) in std::env::vars_os() {
        let name = key.to_string_lossy();
        if name.contains("_VALIDATION") || name.contains("_SMOKE_") || name.starts_with("FEATHRISE_WORKSPACE_") {
            command.env_remove(key);
        }
    }
    command.args(["--native-editor", "--project"]).arg(&root)
        .arg("--target-dir").arg(target).env(ENV, work);
    crate::native_validation::isolate_author_command(&mut command, work)?;
    let child = build_process::run(&command, &BuildControl::default(), Some(Duration::from_secs(270)), tail)?;
    write_new(&work.join("process.log"), format!("{}\n{}", child.stdout, child.stderr).as_bytes())?;
    proof["exit_code"] = json!(child.exit_code);
    proof["window"] = read_json(&work.join("window.json"))?;
    if child.exit_code != 0 || proof["window"]["passed"] != true {
        return Err(format!("文件桌面窗口退出码 {}：{}", child.exit_code, proof["window"]["error"]));
    }
    if proof["window"]["title"] != format!("{} · Feathrise（羽立）", project.name) {
        return Err("文件桌面窗口标题与本轮夹具工程名称不符".into());
    }
    if let Some(mut expected) = before {
        proof["original_sha256"] = json!(expected);
        let steps = &proof["window"]["steps"];
        check_court_locations(steps)?;
        if steps["before"]["ticket"] == steps["after"]["ticket"] || steps["before"]["shared"] != 4 || steps["before"]["other"] != 1
            || steps["after"]["shared"] != 0 || steps["after"]["other"] != 1
            || steps["save"]["invalidated"] != steps["before"]["ticket"]
            || steps["old_location_rejected"]["ticket"] != steps["before"]["ticket"]
        { return Err(format!("两处院落定位、复查或旧定位失效证据不完整：{steps}")); }
        let save = &steps["save"];
        let (id, name) = REFERENCE_SCENES.into_iter().find(|(id, _)| save["scene"] == *id).ok_or("没有实际保存的院落")?;
        if steps["old_location_rejected"]["retained"] != id { return Err("旧定位切离了保存的院落".into()); }
        let folder = assets.join("scenes").join(name);
        check_court_save(save, id, &folder)?;
        let path = format!("scenes/{name}/scene.glb");
        let saved = fs::read(assets.join(&path)).map_err(|e| e.to_string())?;
        let (original, manifest, portals) = &originals[id];
        let mut draft = feathrise_scene_content::read_scene_placements(original, &path)?;
        let gate = draft.placements.iter_mut().find(|p| p.id == "fixture-missing" && p.translation[0] == 3.)
            .ok_or("原场景缺少待修复的同名摆放")?;
        gate.translation[0] = 4.;
        let actual = feathrise_scene_content::read_scene_placements(&saved, &path)?;
        if draft.scene_id != actual.scene_id || draft.placements != actual.placements {
            return Err("本次保存应仅改变当前院落一处摆放的 X，其他记录及原引用应保留".into());
        }
        expected.insert(assets.join(&path), sha256(&saved));
        // 保存事务还会用正式字段重编码当前清单与传送门。先核对完整语义，再锁定重开应保留的真实字节。
        let scene = folder.join(feathrise_scene_content::SCENE_MANIFEST_FILE_NAME);
        let links = folder.join(feathrise_scene_content::SCENE_PORTALS_FILE_NAME);
        expected.insert(scene.clone(), checked_document::<feathrise_scene_content::SceneManifestAsset>(manifest, &scene)?);
        expected.insert(links.clone(), checked_document::<feathrise_scene_content::ScenePortalsAsset>(portals, &links)?);
        let shots = &proof["window"]["screenshots"];
        for name in ["issues-zh-wide.png", "issues-en-wide.png", "issues-zh-narrow.png", "issues-en-narrow.png",
            "issues-located-a.png", "issues-located-b.png", "issues-placement-a.png", "issues-placement-b.png", "issues-rechecked.png"] {
            verify_screenshot(work, &shots[name], name)?;
        }
        let restored = || -> Result<(), String> {
            if issue_inputs()? != expected || fs::read(assets.join("损坏/原模型.glb")).map_err(|e| e.to_string())? != model {
                return Err("定位和复查改写了原件，或缺失模型未按原字节恢复".into());
            }
            Ok(())
        };
        restored()?;
        command.env("FEATHRISE_ISSUES_SAVED_SCENE", id);
        let output = reopen_input(&mut command, work, proof)?;
        let reopened = &proof["input_reopen"];
        if reopened["steps"]["after"]["shared"] != 0 || reopened["steps"]["after"]["other"] != 1
            || reopened["steps"]["reopened"]["scene"] != id || reopened["steps"]["reopened"]["x"].as_f64() != Some(4.) {
            return Err("新进程未读回保存位置或复查未保留独立缺失问题".into());
        }
        verify_screenshot(&output, &reopened["screenshots"]["issues-rechecked.png"], "issues-rechecked.png")?;
        restored()?;
        proof["saved_court"] = json!({"scene":id, "before":sha256(original), "after":sha256(&saved)});
        proof["verified_sha256"] = json!(expected);
        return Ok(());
    }
    if let Ok(mode @ ("1" | "glb-root")) = std::env::var("FEATHRISE_FILE_MANAGER_BLENDER_PROBE").as_deref() {
        let evidence = proof["window"]["steps"]["blender_file_import"].clone();
        let fixture = source.join("move-me.glb");
        let expected = fs::canonicalize(&fixture).map_err(|error| error.to_string())?;
        let log = fs::read_to_string(work.join("blender-import.log")).map_err(|error| error.to_string())?;
        if evidence["imported"] != true || evidence["child_closed"] != true || evidence["log_written"] != true
            || evidence["child_pid"].as_u64().is_none()
            || evidence["target"].as_str().and_then(|path| fs::canonicalize(path).ok()).as_ref() != Some(&expected)
            || !log.lines().filter_map(|line| line.split_once("已导入 GLB：").map(|(_, path)| path.trim()))
                .any(|path| fs::canonicalize(path).ok().as_ref() == Some(&expected))
        { return Err("Blender 右键导入日志、夹具路径或子进程回收证据不符".into()); }
        if fs::read(&fixture).map_err(|error| error.to_string())? != model || source.join("move-me.blend").exists() {
            return Err("打开 Blender 改变了源 GLB 或创建了同名 Blend".into());
        }
        let menu = if mode == "glb-root" {
            let action = &proof["window"]["steps"]["glb_root_blender_menu"];
            if action["path"] != "整理来源/move-me.glb" || !action["label"].as_str().is_some_and(|s| s.contains("在 Blender 编辑")) {
                return Err("未通过当前 GLB 的树根右键菜单启动 Blender".into());
            }
            "glb-root-blender-menu.png"
        } else { "files-blender-menu.png" };
        verify_screenshot(work, &proof["window"]["screenshots"][menu], menu)?;
        proof["blender_import"] = evidence;
        proof["source_unchanged"] = json!(true);
        return Ok(());
    }
    let original_path = "整理来源/move-me.glb";
    let mut reference_files = vec!["config/引用预设.building_presets.json".to_string()];
    reference_files.extend(REFERENCE_SCENES.map(|(_, name)| format!("scenes/{name}/scene.glb")));
    reference_files.sort();
    for step in ["fixed_asset_references", "floating_asset_references"] {
        let evidence = &proof["window"]["steps"][step];
        if evidence["hits"] != 3 || evidence["files"] != json!(reference_files) || evidence["target"] != original_path {
            return Err(format!("{step} 的右键查询与本轮三份夹具的直接引用不符"));
        }
    }
    let empty = &proof["window"]["steps"]["unused_asset_references"];
    if empty["hits"] != 0 || empty["files"] != json!([]) || empty["target"] != "整理来源/copy-me.txt" {
        return Err("未引用夹具的实际显示结果错误".into());
    }
    if std::env::var("FEATHRISE_FILE_MANAGER_REFERENCES_PROBE").as_deref() == Ok("1") {
        for name in ["files-fixed-asset-references.png", "files-floating-asset-references.png", "files-unused-asset-references.png"] {
            verify_screenshot(work, &proof["window"]["screenshots"][name], name)?;
        }
        if fs::read(assets.join(original_path)).map_err(|e| e.to_string())? != model
            || fs::read(&preset).map_err(|e| e.to_string())? != preset_bytes {
            return Err("引用查询改变了夹具模型或引用预设".into());
        }
        for (_, name) in REFERENCE_SCENES {
            let path = format!("scenes/{name}/scene.glb");
            let bytes = fs::read(assets.join(&path)).map_err(|e| e.to_string())?;
            let placements = feathrise_scene_content::read_scene_placements(&bytes, &path)?;
            if placements.placements.iter().filter(|p| p.asset_path == original_path).count() != 1 {
                return Err(format!("退出后回读场景引用与窗口结果不符：{name}"));
            }
        }
        proof["references_verified"] = json!(true);
        return Ok(());
    }
    if proof["window"]["context_menu_verified"] != true || proof["window"]["new_file_types_verified"] != true
        || proof["window"]["menu_width_verified"] != true
        || proof["window"]["steps"]["fixed_sidebar_toolbar_removed"] != true
        || proof["window"]["steps"]["fixed_blank_cancel_keeps_empty_selection"].is_null()
    {
        return Err("右键、新建子菜单或固定栏空白选择没有实际窗口证据".into());
    }
    // 从已退出的真实作者进程外重新读取磁盘；内存回执本身不能替代文件操作完成。
    for (path, expected) in [
        (source.join("copy-me.txt"), COPY_BYTES),
        (source.join("嵌套/inside.txt"), NESTED_BYTES),
        (destination.join("renamed.txt"), COPY_BYTES),
        (destination.join("move-me.glb"), model.as_slice()),
        (destination.join("嵌套/inside.txt"), NESTED_BYTES),
    ] {
        let bytes = fs::read(&path).map_err(|error| format!("文件管理磁盘回读 {}：{error}", path.display()))?;
        if bytes != expected { return Err(format!("文件管理磁盘字节不符：{}", path.display())); }
    }
    if source.join("move-me.glb").exists() || source.join("remove-me.txt").exists()
        || destination.join("copy-me.txt").exists()
        || !destination.join("新建整理目录").is_dir()
    {
        return Err("移动、回收删除或新建目录的最终磁盘结构不符".into());
    }
    let steps = &proof["window"]["steps"];
    let default_wheel = &steps["floating_list_wheel_100"];
    let double_wheel = &steps["floating_list_wheel_200"];
    // 单独修改个人步幅不会创建工程启动配置；若其他操作创建了它，也不得含旧倍率。
    let launch = root.join(".feathrise/launch.json");
    let saved = if launch.exists() { read_json(&launch)? } else { Value::Null };
    let personal = work.join("isolated-preferences.author.json");
    let personal = if personal.exists() { read_json(&personal)? } else { Value::Null };
    if default_wheel["window"].as_u64().is_none() || default_wheel["window"] != double_wheel["window"]
        || default_wheel["rows_per_notch"] != 3 || double_wheel["rows_per_notch"] != 6
        || default_wheel["returned_first"] != 0 || double_wheel["returned_first"] != 0
        || steps["wheel_scroll_preference"]["multiplier"] != 2.0
        || saved["input"].get("wheel_scroll_multiplier").is_some()
        || personal["editor"]["wheel_scroll_multiplier"] != 2.75
    {
        return Err("浮窗一档滚动、返回首行或设置档位的实际落盘证据不符".into());
    }
    if proof["window"]["steps"]["single_window_status_restore"] != true
        || proof["window"]["steps"]["compressed_file_buttons"].as_array().is_none_or(|buttons| buttons.len() != 8)
        || proof["window"]["steps"]["file_cancel_receipt"]["cancelled"] != true
        || proof["window"]["steps"]["bulk_all_selected"]["count"] != CANCEL_ITEMS
        || proof["window"]["steps"]["file_cancel_receipt"]["unprocessed"] != CANCEL_ITEMS
        || proof["window"]["steps"]["file_receipt_page"]["page"] != 2
        || proof["window"]["steps"]["file_receipt_page"]["first_item"].is_null()
        || fs::read_dir(&cancel_source).map_err(|error| error.to_string())?.count() != CANCEL_ITEMS
        || fs::read_dir(&cancel_first).map_err(|error| error.to_string())?.count() != CANCEL_ITEMS - 1
        || fs::read_dir(&cancel_target).map_err(|error| error.to_string())?.next().is_some()
    { return Err("状态栏、全选、取消后逐项回执或实际磁盘验证不符".into()); }
    proof["disk_reread_verified"] = json!(true);
    // 退出作者进程后使用正式场景读取器重开两份主 GLB，逐条验证指向的模型与移动前字节一致。
    for (id, name) in REFERENCE_SCENES {
        let path = format!("scenes/{name}/scene.glb");
        let bytes = fs::read(assets.join(&path)).map_err(|e| e.to_string())?;
        let data = feathrise_scene_content::read_scene_placements(&bytes, &path)?;
        if data.scene_id.as_str() != id || data.placements.len() != 2 || data.placements.iter().any(|p| p.asset_path != MOVED_ASSET)
            || fs::read(assets.join(&data.placements[0].asset_path)).map_err(|e| e.to_string())? != model {
            return Err(format!("重开场景 {name} 未找到移动后的原模型"));
        }
    }
    let reopened: feathrise_scene_content::BuildingPresetCatalogAsset = serde_json::from_value(read_json(&preset)?).map_err(|e| e.to_string())?;
    if REFERENCE_SCENES.iter().any(|(id, _)| proof["window"]["steps"]["reopened_reference_scenes"][id] != MOVED_ASSET)
        || reopened.presets.len() != 1 || reopened.presets[0].asset_path != MOVED_ASSET
        || reopened.presets[0].asset_target != catalog.presets[0].asset_target
        || proof["window"]["steps"]["cut_paste_move"]["repaired_documents"] != 3 {
        return Err("建筑预设模型路径、文件内对象目标或引用修复回执不正确".into());
    }
    proof["reopened_reference_scenes"] = json!(REFERENCE_SCENES);
    let preset_data = read_json(&relink_preset)?;
    if preset_data != json!({"model_paths":[format!("{MOVED_ASSET}#Scene0"),format!("{MOVED_ASSET}#Mesh0/Primitive0")],"label":"损坏/原模型.glb"})
        || assets.join("损坏/原模型.glb").exists() || proof["window"]["steps"]["relink_missing"]["repaired_documents"] != 3 {
        return Err("重新关联后的预设、子资源片段或事务回执与实际磁盘不符".into());
    }
    proof["relinked_preset"] = preset_data;
    let mut files = serde_json::Map::new();
    for name in ["中文笔记.txt", "中文说明.md", "中文空场景.glb"] {
        let path = destination.join(name);
        let bytes = fs::read(&path).map_err(|error| format!("宿主回读新建文件 {}：{error}", path.display()))?;
        let digest = sha256(&bytes);
        if proof["window"]["steps"]["new_files_reread"]["files"][name]["sha256"] != digest {
            return Err(format!("新建文件 {name} 的退出后字节与作者后台回读不符"));
        }
        let mut file = json!({"bytes":bytes.len(),"sha256":digest});
        if name.ends_with(".glb") {
            file["empty_scene"] = verify_empty_glb(&bytes)?;
        } else {
            std::str::from_utf8(&bytes).map_err(|error| format!("新建文档不是UTF-8：{error}"))?;
            if !bytes.is_empty() { return Err(format!("新建文档 {name} 不为空")); }
            file["utf8"] = json!(true);
        }
        files.insert(name.into(), file);
    }
    proof["new_file_types_reread_verified"] = json!(true);
    proof["new_files"] = Value::Object(files);
    let browser_after = crate::project_browser_validation::fixture::fingerprints(&browser_assets)?;
    if browser_after != browser_original
        || fs::read(browser_assets.join("notes.md")).map_err(|error| error.to_string())? != b"FILE_MANAGER_SEARCH_TOKEN\n"
        || fs::read(missing_fixture).map_err(|error| error.to_string())? != missing_bytes
    {
        return Err("浮窗资产浏览验收改变了中性素材的磁盘字节".into());
    }
    proof["asset_fixtures_after_sha256"] = json!(browser_after);
    proof["asset_fixture_bytes_preserved"] = json!(true);
    let grid = &proof["window"]["steps"]["floating_thumbnail_grid"];
    if grid["verified"] != true || grid["native_scrollbar_dragged_to_first_row_and_released"] != true {
        return Err("活动窗缩略图的实窗尺寸、滚轮、滑块拖动或目录标签证据缺失".into());
    }
    let isolation = &proof["window"]["steps"]["floating_toolbar_sidebar_isolation"];
    if isolation["fixed_sidebar_hidden"] != true || isolation["returned_search_closed"] != true {
        return Err("浮窗工具点击与固定栏隔离的实窗证据缺失".into());
    }
    let steps = &proof["window"]["steps"];
    let followed = &steps["moved_asset_preview_follows_receipt"];
    let copied = &steps["moved_asset_reference_copy"];
    if followed["selected_asset"] != MOVED_ASSET || followed["preview_ready"] != true
        || copied["clipboard_reread"] != true || copied["reference"] != format!("{MOVED_ASSET}#Scene0")
        || copied["receipt_id"] != proof["window"]["steps"]["cut_paste_move"]["id"]
    {
        return Err("缺少移动后的 Scene0 引用及系统剪贴板回读".into());
    }
    for name in ["files-context-menu.png", "files-new-submenu.png", "files-desktop.png", "files-maximized.png", "files-restored.png", "files-reference-preview.png", "files-relink-preview.png",
        "files-moved-asset-reference.png",
        "files-status-single.png", "files-status-crowded.png",
        "files-status-file-receipt.png",
        "files-assets-thumbnails.png", "files-assets-clips.png", "files-assets-services.png",
        "files-assets-grid-compact.png", "files-assets-grid-maximized.png"] {
        if proof["window"]["screenshots"][name].is_null() { return Err(format!("缺少本轮文件桌面截图 {name}")); }
    }
    let captures = proof["window"]["screenshots"].as_object().ok_or("文件窗口截图回执不是对象")?;
    for (name, capture) in captures {
        verify_screenshot(work, capture, name)?;
    }
    // 同一工程换用新进程，继续使用本轮隔离的个人偏好恢复输入框数值。
    reopen_wheel(&mut command, work, proof, &json!(2.75))?;
    proof["context_menu_verified"] = json!(true);
    Ok(())
}

fn reopen_wheel(command: &mut Command, work: &Path, proof: &mut Value, expected: &Value) -> Result<(), String> {
    let output = reopen_input(command, work, proof)?;
    let reopened = &proof["input_reopen"];
    if &reopened["steps"]["wheel_scroll_reopened"] != expected {
        return Err("独立进程没有恢复全局滚轮步幅".into());
    }
    let screenshot = "wheel-scroll-reopened.png";
    verify_screenshot(&output, &reopened["screenshots"][screenshot], screenshot)
}

/// 缺件时定位到具体源文件，补回后用同一检查行进入真实摆放。两院落同名，但不能共用一行。
fn check_court_locations(steps: &Value) -> Result<(), String> {
    let ticket = steps["before"]["ticket"].as_u64().ok_or("缺少初次检查票号")?;
    let requests = steps["location_requests"].as_object()
        .filter(|rows| rows.len() == 2 * REFERENCE_SCENES.len()).ok_or("缺少两院落的文件和摆放定位请求")?;
    let mut rows = std::collections::BTreeSet::new();
    for (id, name) in REFERENCE_SCENES {
        let request = requests.get(id).ok_or("缺少摆放定位请求")?;
        let row = request["row"].as_u64().ok_or("缺少实际定位行号")?;
        let source = &steps["source_locations"][id];
        // 夹具节点 0 为场景标记，1 为完好的模型，2 才是两院落共同缺失的模型。
        if request["ticket"] != ticket || !rows.insert(row) || requests.get(&format!("source-{id}")) != Some(request)
            || source["source"] != format!("scenes/{name}/scene.glb") || source["node"] != 2
            || source["field"] != "/asset_path" || source["path"] != "损坏/原模型.glb"
            || source["placement"] != "fixture-missing" || steps["locations"][id] != source["placement"]
        { return Err(format!("院落 {id} 的原始字段、定位请求或摆放不符：{source}，{requests:?}")); }
    }
    Ok(())
}

#[test]
fn court_locations_keep_both_rows_from_source_to_placement() {
    let mut steps = json!({"before":{"ticket":7}});
    for (row, (id, name)) in REFERENCE_SCENES.into_iter().enumerate() {
        for key in [id.to_owned(), format!("source-{id}")] {
            steps["location_requests"][key] = json!({"ticket":7, "row":row});
        }
        steps["source_locations"][id] = json!({"source":format!("scenes/{name}/scene.glb"), "node":2,
            "field":"/asset_path", "placement":"fixture-missing", "path":"损坏/原模型.glb"});
        steps["locations"][id] = json!("fixture-missing");
    }
    check_court_locations(&steps).unwrap();
    let [(a, _), (b, _)] = REFERENCE_SCENES;
    let mut duplicate = steps.clone();
    for key in [b.to_owned(), format!("source-{b}")] { duplicate["location_requests"][key]["row"] = json!(0); }
    assert!(check_court_locations(&duplicate).is_err());
    for (key, value) in [("source", steps["source_locations"][b]["source"].clone()), ("node", json!(1)),
        ("field", json!("/controller")), ("path", json!("整理来源/move-me.glb")), ("placement", json!("fixture-model"))] {
        let mut wrong = steps.clone();
        wrong["source_locations"][a][key] = value;
        assert!(check_court_locations(&wrong).is_err(), "{key}");
    }
    steps["location_requests"][format!("source-{a}")]["ticket"] = json!(6);
    assert!(check_court_locations(&steps).is_err());
}

/// 两座院落使用相同的摆放 ID。必须逐项核对目标院落，拒绝同名对象的另一份场景或补回的原模型。
fn check_court_save(save: &Value, id: &str, folder: &Path) -> Result<(), String> {
    use feathrise_scene_content::{SCENE_MANIFEST_FILE_NAME, SCENE_PORTALS_FILE_NAME, authoring_io::asset_path_collision_key as key};
    let before = save["before"].as_u64().ok_or("缺少修改前的保存序号")?;
    if save["after"] != before.wrapping_add(1) { return Err("当前院落应仅完成一次保存".into()); }
    let revision = save["author_revision_after"].as_u64().ok_or("缺少点击时的草稿修订")?;
    let ticket = save["ticket"].as_u64().ok_or("缺少本次保存票号")?;
    let mut expected = ["scene.glb", SCENE_MANIFEST_FILE_NAME, SCENE_PORTALS_FILE_NAME]
        .map(|name| key(&folder.join(name))).into_iter().collect::<std::collections::BTreeSet<_>>();
    for row in save["save_files"].as_array().ok_or("缺少院落保存清单")? {
        let path = Path::new(row["target"].as_str().ok_or("回执缺少目标文件")?);
        if row["document"] != id || row["kind"] != "Scene" || row["operation"] != "Write"
            || row["ticket"] != ticket || row["revision"] != revision || row["state"] != "Written"
            || !path.is_absolute() || !expected.remove(&key(path)) {
            return Err(format!("院落保存回执跨文档、重复、越界或未完成：{row}"));
        }
    }
    if !expected.is_empty() { return Err(format!("院落保存清单遗漏文件：{expected:?}")); }
    Ok(())
}

#[test]
fn court_save_accepts_only_the_three_files_of_this_revision_and_request() {
    let folder = std::env::temp_dir().join(REFERENCE_SCENES[0].1);
    let id = REFERENCE_SCENES[0].0;
    let files = ["scene.glb", feathrise_scene_content::SCENE_MANIFEST_FILE_NAME, feathrise_scene_content::SCENE_PORTALS_FILE_NAME]
        .map(|name| json!({"target":folder.join(name),"document":id,"kind":"Scene","operation":"Write",
            "revision":9,"ticket":4,"state":"Written"}));
    let valid = json!({"before":1,"after":2,"author_revision_after":9,"ticket":4,"save_files":files});
    let check = |save: &Value| check_court_save(save, id, &folder);
    check(&valid).unwrap();
    for (field, value) in [("document", json!(REFERENCE_SCENES[1].0)), ("ticket", json!(3)), ("revision", json!(8)),
        ("target", files[1]["target"].clone()), ("target", json!(folder.join("../损坏/原模型.glb"))),
        ("operation", json!("Delete")), ("state", json!("PendingAdoption")), ("state", json!("Failed"))] {
        let mut bad = valid.clone();
        bad["save_files"][0][field] = value;
        assert!(check(&bad).is_err(), "{field}");
    }
    let mut bad = valid;
    bad["save_files"].as_array_mut().unwrap().pop();
    assert!(check(&bad).is_err());
}

fn checked_document<T: serde::de::DeserializeOwned + serde::Serialize>(before: &Value, path: &Path) -> Result<String, String> {
    let bytes = fs::read(path).map_err(|e| e.to_string())?;
    let normalized = |value| serde_json::from_value::<T>(value).and_then(serde_json::to_value).map_err(|e| e.to_string());
    if normalized(before.clone())? != normalized(serde_json::from_slice(&bytes).map_err(|e| e.to_string())?)? {
        return Err(format!("修改摆放不应改变场景清单或传送门：{}", path.display()));
    }
    Ok(sha256(&bytes))
}

fn reopen_input(command: &mut Command, work: &Path, proof: &mut Value) -> Result<PathBuf, String> {
    let output = work.join("input-reopen");
    fs::create_dir(&output).map_err(|error| error.to_string())?;
    command.env(INPUT_REOPEN_ENV, "1");
    crate::native_validation::isolate_author_command(command, &output)?;
    command.env("FEATHRISE_PREFERENCES_FILE", work.join("isolated-preferences.json"));
    let child = build_process::run(command, &BuildControl::default(), Some(Duration::from_secs(45)), tail)?;
    write_new(&output.join("process.log"), format!("{}\n{}", child.stdout, child.stderr).as_bytes())?;
    proof["input_reopen"] = read_json(&output.join("window.json"))?;
    let reopened = &proof["input_reopen"];
    if child.exit_code != 0 || reopened["passed"] != true || reopened["title"] != proof["window"]["title"]
        || reopened["pid"] == proof["window"]["pid"]
    { return Err(format!("独立进程重开失败：{}", reopened["error"])); }
    Ok(output)
}

fn verify_screenshot(work: &Path, capture: &Value, name: &str) -> Result<(), String> {
    if Path::new(name).components().count() != 1 || !name.ends_with(".png") { return Err("文件窗口截图名称越出本轮工作目录".into()); }
    let bytes = fs::read(work.join(name)).map_err(|error| error.to_string())?;
    let header = bytes.get(..24).ok_or("文件窗口截图缺少 PNG 文件头")?;
    if &header[..8] != b"\x89PNG\r\n\x1a\n" || &header[12..16] != b"IHDR"
        || capture["width"] != u32::from_be_bytes(header[16..20].try_into().unwrap())
        || capture["height"] != u32::from_be_bytes(header[20..24].try_into().unwrap())
        || capture["sha256"] != sha256(&bytes)
    { return Err(format!("文件窗口截图 {name} 与 GPU 回执不符")); }
    Ok(())
}

fn verify_empty_glb(bytes: &[u8]) -> Result<Value, String> {
    if bytes.len() < 20 || bytes.len() > 4096 || &bytes[..4] != b"glTF"
        || u32::from_le_bytes(bytes[4..8].try_into().unwrap()) != 2
        || u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize != bytes.len()
        || &bytes[16..20] != b"JSON"
    {
        return Err("退出后新建GLB的二进制头、版本或总长度无效".into());
    }
    let length = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
    if !length.is_multiple_of(4) || length.checked_add(20) != Some(bytes.len()) { return Err("新建空GLB的JSON块长度无效".into()); }
    let document: Value = serde_json::from_slice(&bytes[20..]).map_err(|error| format!("退出后解析新建GLB JSON失败：{error}"))?;
    let scenes = document["scenes"].as_array().ok_or("新建GLB缺少场景数组")?;
    if document["asset"]["version"] != "2.0" || document["scene"] != 0 || scenes.len() != 1
        || scenes[0].get("nodes").is_some_and(|value| value.as_array().is_none_or(|nodes| !nodes.is_empty()))
        || ["nodes", "meshes", "skins", "animations"].into_iter().any(|key| document.get(key)
            .is_some_and(|value| value.as_array().is_none_or(|items| !items.is_empty())))
    {
        return Err("退出后新建GLB不是单个默认空场景".into());
    }
    Ok(json!({"version":2,"default_scene":0,"scenes":1,"nodes":0,"meshes":0,"skins":0,"animations":0}))
}

pub(crate) fn preflight(project: &Project) -> Result<Option<PathBuf>, String> {
    let Some(work) = std::env::var_os(ENV).map(PathBuf::from) else { return Ok(None); };
    let reopen = std::env::var(INPUT_REOPEN_ENV).as_deref() == Ok("1");
    let output = if reopen { work.join("input-reopen") } else { work.clone() };
    if !work.is_absolute() || work.canonicalize().ok().as_ref() != Some(&work)
        || project.root != work.join("project")
        || project.context.asset_roots != [project.root.join("assets")]
        || read_json(&work.join(OWNER))? != owner(project, &work)
        || output.canonicalize().ok().as_ref() != Some(&output) || output.join("window.json").exists()
        || (reopen && read_json(&work.join("window.json"))?["passed"] != true)
        // 重开时继续读取同一份本轮个人偏好；插件和证据仍隔离在重开目录。
        || std::env::var_os("FEATHRISE_PREFERENCES_FILE").as_deref()
            != Some(work.join("isolated-preferences.json").as_os_str())
        || std::env::var_os("FEATHRISE_VALIDATION_GLOBAL_PLUGINS").as_deref()
            != Some(output.join("isolated-global-plugins").as_os_str())
        || fs::read(output.join("isolated-global-plugins/.feathrise-plugin-fixture-owner")).ok().as_deref()
            != Some(b"feathrise-single-binary-validation-v1")
    {
        return Err("文件管理自动验收未通过工程、偏好与插件的夹具归属校验".into());
    }
    if let Some(phase) = std::env::var_os(project_rules::ENV) {
        if phase.to_str().is_some_and(|phase| feathrise_editor_scene::standalone::PROJECT_RULES_VALIDATION_PHASES.contains(&phase))
            && fs::read(work.join(".project-rules-fixture")).ok().as_deref() == Some(b"project-rules-v1")
            && !work.join(format!("rules-{}.json", phase.to_string_lossy())).exists() { return Ok(Some(work)); }
        return Err("工程规则验收阶段、归属或输出路径不匹配".into());
    }
    if let Some(phase) = std::env::var_os(ui_bsn::PHASE_ENV) {
        if matches!(phase.to_str(), Some("edit" | "reopen"))
            && fs::read(work.join(".ui-bsn-fixture")).ok().as_deref() == Some(b"feathrise-ui-bsn-v1")
            && !work.join(format!("ui-bsn-{}.json", phase.to_string_lossy())).exists()
        {
            return Ok(Some(work));
        }
        return Err("界面布局验收阶段、归属或输出路径不匹配".into());
    }
    if let Some(phase) = std::env::var_os("FEATHRISE_CINEMATIC_AUTHOR_VALIDATION") {
        if matches!(phase.to_str(), Some("edit" | "reopen"))
            && fs::read(work.join(".cinematic-author-fixture")).ok().as_deref() == Some(b"cinematic-author-v1")
            && !work.join(format!("cinematic-{}.json", phase.to_string_lossy())).exists() { return Ok(Some(work)); }
        return Err("剧情演出验收阶段、归属或输出路径不匹配".into());
    }
    if let Some(phase) = std::env::var_os(animation_controller::SCENARIO) {
        if phase.to_str().is_some_and(|phase| animation_controller::PHASES.contains(&phase))
            && fs::read(work.join(animation_controller::MARKER)).ok().as_deref() == Some(b"animation-controller-v2")
            && !work.join(format!("controller-{}.json", phase.to_string_lossy())).exists() { return Ok(Some(work)); }
        return Err("动画控制器验收阶段、归属或输出路径不匹配".into());
    }
    for name in ["整理来源", "整理目标"] {
        let path = project.root.join("assets").join(name);
        if path.canonicalize().ok().as_ref() != Some(&path) {
            return Err("文件管理自动验收目录缺失或含重定向".into());
        }
    }
    Ok(Some(work))
}

fn owner(project: &Project, work: &Path) -> Value {
    json!({"schema":1,"purpose":PURPOSE,"work":work,"project_id":project.id,"project":project.root})
}

fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

fn read_json(path: &Path) -> Result<Value, String> {
    let mut bytes = Vec::new();
    File::open(path).and_then(|file| file.take(256 * 1024 + 1).read_to_end(&mut bytes))
        .map_err(|error| format!("无法读取文件管理证据 {}：{error}", path.display()))?;
    if bytes.len() > 256 * 1024 { return Err("文件管理证据超过预算".into()); }
    serde_json::from_slice(&bytes).map_err(|error| error.to_string())
}

fn write_new(path: &Path, bytes: &[u8]) -> Result<(), String> {
    OpenOptions::new().write(true).create_new(true).open(path)
        .and_then(|mut file| file.write_all(bytes))
        .map_err(|error| format!("无法独占写入文件管理证据 {}：{error}", path.display()))
}

fn tail(mut file: File) -> Result<String, String> {
    let size = file.metadata().map_err(|error| error.to_string())?.len();
    file.seek(SeekFrom::Start(size.saturating_sub(128 * 1024))).map_err(|error| error.to_string())?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(|error| error.to_string())?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}
