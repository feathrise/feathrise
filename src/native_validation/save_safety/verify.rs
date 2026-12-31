//! 父进程对照源文件语义、首次退出留证和第二个作者实例。证据目录不参与应用的读取或恢复。
use super::*;
use feathrise_scene_content::{
    SceneManifestAsset, authoring_transaction::{PreparedWrite, commit_prepared_writes_checked},
    read_scene_placements,
};
use sha2::{Digest, Sha256};

const FIXTURE_IDS: [&str; 4] = ["sample-model", "chest-0", "chest-1", "chest-2"];
const PLACEMENTS: &str = "scenes/M1-SAMPLE/placements.scene_placements.json";

/// 父进程作为外部编辑者，只替换本轮文本。复用已存在的写入许可复核，不能截断或跟随链接改写原件。
pub(super) fn external_change(project: &project::Project, before: &Hashes) -> Result<(), String> {
    let path = project.root.join("assets").join(TEXT);
    if before.get(Path::new(TEXT)) != Some(&digest(INITIAL.as_bytes())) {
        return Err("外改前文本已偏离本轮起点".into());
    }
    commit_prepared_writes_checked(vec![PreparedWrite::new(path, EXTERNAL.as_bytes().to_vec())], |_, current| {
        check_owner(project)?;
        if current.canonicalize().map_err(|e| e.to_string())? != current
            || fs::read(current).map_err(|e| e.to_string())? != INITIAL.as_bytes() {
            return Err("外改前目标已变化".into());
        }
        Ok(())
    }).map_err(|error| error.message().into())
}

fn text_matches(text: &Value, source: &str, disk: &str, dirty: bool) -> bool {
    text["path"] == TEXT && text["source"] == source && text["dirty"] == dirty
        && text["disk_digest"] == json!(Sha256::digest(disk.as_bytes()).as_slice())
}

/// 退出码或运行时的就绪截图单独都不够，必须是原作者进程在本次游戏退出后重读的草稿。
pub(super) fn live_after_game(first: &Value, live: &Value, game: &Value, mut launch: Value) -> Result<(), String> {
    let author = &first["launch"];
    // V1 的未保存立方体不能进游戏；T7 的三只宝箱已在主 GLB 中，运行时实例顺序不固定。
    let batch = author["batch_lod"].as_bool().ok_or("缺少本轮场景编辑类型")?;
    let ids = if batch { &FIXTURE_IDS[..] } else { &FIXTURE_IDS[..1] };
    let path = if batch { fixture::SAMPLE_SCENE_GLB } else { PLACEMENTS };
    let files = game["source"]["files"].as_array().ok_or("独立游戏缺少源文件指纹")?;
    let mut sources = files.iter().filter(|f| f["path"] == PLACEMENTS || f["path"] == fixture::SAMPLE_SCENE_GLB);
    let source = sources.next().ok_or("独立游戏没有读取本轮摆放文件")?;
    if source["path"] != path || sources.next().is_some()
        || batch && (!source["sha256"].is_string() || source["sha256"] != first["current"]["scene"]["disk_sha256"])
        || !game["placement_instances"].as_array().is_some_and(|rows| rows.len() == ids.len()
            && ids.iter().all(|&id| rows.iter().any(|row| row["id"] == id))) {
        return Err("独立游戏的摆放来源或实际实例与已保存夹具不符".into());
    }
    // Job 可能含控制台宿主。身份沿用启动时的根进程记录，退出后才要求活动计数为零。
    if author["mode"] != "game-exit" || author["reopen"] != false
        || launch["pid"].as_u64().is_none_or(|pid| pid == 0 || author["pid"] == pid)
        || launch["created_filetime"].as_u64().is_none_or(|time| time == 0)
        || launch["executable"].as_str().is_none_or(str::is_empty)
        || game["interrupt"] != launch || game["scene_id"] != "M1-SAMPLE"
        || launch["scene_id"] != game["scene_id"] || launch["parent_pid"] != author["pid"]
        || ["project_id", "project_root", "nonce"].iter().any(|&key| launch[key] != author[key])
        || live["launch"] != *author || live["drafts"] != first["current"] {
        return Err("游戏退场后的进程身份或实际草稿不符".into());
    }
    launch["exit_code"] = json!(build_process::native_save_game::EXIT_CODE);
    launch["active_processes"] = json!(0);
    if live["game"] != launch { return Err("游戏退出码或进程清退记录不一致".into()); }
    Ok(())
}

/// 由父进程独立从初值推导应有结果，逐字段核对未选民居、锁定宝箱、碰撞和组件。
fn batch_lod(first: &Value, second: &Value, before: &Hashes) -> Result<(), String> {
    use feathrise_scene_content::{MeshLodMode, ScenePlacementRecord};
    let baseline = &first["initial_scene"]["placements"];
    let mut expected: Vec<ScenePlacementRecord> = serde_json::from_value(baseline.clone()).map_err(|e| e.to_string())?;
    if expected.iter().map(|r| r.id.as_str()).ne(FIXTURE_IDS)
        || !expected[3].editor.locked {
        return Err("多选退出缺少原始民居和三只宝箱".into());
    }
    for record in &mut expected[1..=2] {
        let lod = record.mesh_lod.get_or_insert_default();
        if record.editor.locked || lod.display == MeshLodMode::Disabled {
            return Err("两只可写宝箱必须都发生显示 LOD 变更".into());
        }
        lod.display = MeshLodMode::Disabled;
    }
    let hash = before.get(Path::new(fixture::SAMPLE_SCENE_GLB)).ok_or("缺少原始场景 GLB")?;
    let pending = &first["current"]["scene"];
    let loaded = &second["current"]["scene"];
    if [pending, loaded].iter().any(|s| s["path"] != fixture::SAMPLE_SCENE_GLB || s["disk_sha256"] != hash.as_str()
        || ["revision", "undo_len", "redo_len"].iter().any(|&key| s["recovery"][key] != s[key]))
        || pending["recovery"]["author"]["placements"] != json!(expected)
        || !pending["recovery"]["undo_tail"]["kind"].is_string()
        || second["initial_scene"]["placements"] != *baseline
        || loaded["recovery"]["author"]["placements"] != *baseline {
        return Err("多选草稿或重开后的完整摆放与原场景 GLB 不符".into());
    }
    Ok(())
}

pub(super) fn drafts(first: &Value, second: &Value, mode: &str, before: &Hashes) -> Result<Value, String> {
    let pending = &first["current"];
    let loaded = &second["current"];
    let base = first["initial_scene"]["placements"].as_array().ok_or("缺少原始摆放")?;
    let placements: Vec<_> = base.iter().map(|p| json!({"id":p["id"],"translation":p["translation"]})).collect();
    let path = pending["scene"]["path"].as_str().ok_or("场景草稿没有文件身份")?;
    let original = before.get(Path::new(MODEL)).ok_or("缺少原独立 GLB")?;
    let batch = first["launch"]["batch_lod"].as_bool().ok_or("缺少场景编辑类型")?;
    if second["launch"]["batch_lod"] != batch || first["launch"]["reopen"] != false || second["launch"]["reopen"] != true
        || first["launch"]["mode"] != mode || second["launch"]["mode"] != mode {
        return Err("首次编辑和重开没有使用同一工况".into());
    }
    if batch {
        batch_lod(first, second, before)?;
    } else if path != PLACEMENTS || !before.contains_key(Path::new(path)) || loaded["scene"]["path"] != path
        || [pending, loaded].iter().any(|v| !v["scene"]["disk_sha256"].is_null())
        || !pending["scene"]["placements"].as_array().is_some_and(|items| {
            items.starts_with(&placements) && items.len() == placements.len() + 1
                && items.last().is_some_and(|p| p["id"].is_string() && p["id"] == pending["scene"]["last_added_id"]
                    && p["translation"] == json!([7.,1.,-2.]))
        }) {
        return Err("旧 JSON 场景来源不符或未在指定坐标追加一次摆放".into());
    }
    if [pending, loaded].iter().any(|v| v["scene"]["scene_id"] != "M1-SAMPLE"
            || v["scene"]["same_session"] != true || v["scene"]["save_advanced"] != false
            || v["scene"]["redo_len"] != 0 || v["glb"]["path"] != MODEL
            || v["glb"]["same_document"] != true || v["glb"]["source_changed"] != false
            || v["glb"]["saved_cursor"] != 0 || v["glb"]["disk_sha256"] != original.as_str())
        || pending["glb"]["cursor"] != 1 || pending["glb"]["history_len"] != 1
        || pending["text"]["can_undo"] != true || pending["text"]["can_redo"] != true
        || pending["scene"]["dirty"] != true || pending["scene"]["undo_len"] != 1
        || pending["glb"]["dirty"] != true || pending["glb"]["channels"] != json!([1,3])
        || pending["glb"]["material_rows"] != json!([2,2])
        || pending["glb"]["clips"].as_array().map(Vec::len) != Some(2)
        || !text_matches(&pending["text"], &format!("{INITIAL}关闭前未保存的修改\n"), INITIAL, true) {
        return Err(format!("未确认共同起点及三份真实草稿：{pending}"));
    }
    if loaded["scene"]["placements"] != json!(placements) || loaded["scene"]["undo_len"] != 0
        || (loaded["scene"]["dirty"] != false && loaded["scene"]["load_migration"] != true)
        || loaded["text"]["can_undo"] != false || loaded["text"]["can_redo"] != false
        || loaded["glb"]["history_len"] != 0 || loaded["glb"]["cursor"] != 0
        || loaded["glb"]["material_rows"] != json!([2]) || loaded["glb"]["dirty"] != false
        || loaded["glb"]["clips"] != json!(["中性平移动画"]) || loaded["glb"]["channels"] != json!([1])
        || !text_matches(&loaded["text"], EXTERNAL, EXTERNAL, false) {
        return Err(format!("重开未读到原摆放、原 GLB 或外部文本，保留现场核查：{loaded}"));
    }
    Ok(json!({"scene_source":path,"scene_sha256":before[Path::new(path)],"glb_sha256":original,
        "external_text_sha256":digest(EXTERNAL.as_bytes()),"retained_in_live_editor":mode == "game-exit",
        "reopened":{"scene":"saved","glb":"saved","text":"external"},
        "scope":"observed reopened content only, no manual recovery attempted"}))
}

fn read_bytes(assets: &Path, path: &str) -> Result<Vec<u8>, String> {
    fs::read(assets.join(path)).map_err(|e| format!("{path}：{e}"))
}

fn source_name(bytes: &[u8]) -> Result<String, String> {
    let gltf = bevy::gltf::gltf::Gltf::from_slice(bytes).map_err(|e| e.to_string())?;
    let node = gltf.nodes().next().ok_or("源文件无节点")?;
    if node.mesh().is_none() || gltf.animations().count() != 1 { return Err("源网格或动画丢失".into()); }
    node.name().map(str::to_owned).ok_or_else(|| "源节点名称丢失".into())
}

fn check_receipt(desired: &Value, receipt: &Value, success: bool) -> Result<(), String> {
    let before = desired["sequence"].as_u64().ok_or("未采集保存序号")?;
    if receipt["sequence"] != before.wrapping_add(u64::from(success)) || receipt["dirty"] != !success
        || receipt["placements"] != desired["placements"] || receipt["yaw"] != desired["yaw"]
        || (success && receipt["sources"] != json!([null,null]))
        || (!success && (!receipt["status"].as_str().is_some_and(|v| v.contains("保存失败"))
            || receipt["revision"] != desired["revision"]
            || receipt["undo"] != desired["undo"] || receipt["sources"] != desired["sources"])) {
        return Err(format!("发布后的作者回执与草稿不一致：{receipt}"));
    }
    Ok(())
}

/// SDK 登记顺序才是替换顺序。暂存失败没有 entries，仍按真实 targets 逐件对照作者清单。
fn check_files(mode: &str, assets: &Path, first: &Value, batch: &Value, result: &Value, receipt: &Value) -> Result<(), String> {
    use feathrise_editor_assets::files::safe_asset_path;
    use feathrise_scene_content::authoring_io::asset_path_collision_key as key;
    let launch = &first["launch"];
    let desired = &first["current"];
    let ticket = desired["save_ticket"].as_u64().ok_or("缺少保存前票号")?.wrapping_add(1);
    let revision = desired["revision"].as_u64().ok_or("缺少保存前修订")?;
    if batch["mode"] != mode || result["mode"] != mode || receipt["save_ticket"] != ticket
        || [batch, result, receipt].iter().any(|v| v["pid"] != launch["pid"] || v["nonce"] != launch["nonce"])
    {
        return Err("作者清单与本次首窗或 SDK 事务身份不符".into());
    }
    let failure = match mode {
        "control" if result["success"] == true && result.get("error") == Some(&Value::Null) => None,
        "stage-error" | "replace-error" if result["success"] == false => {
            let cause = result["error"].as_str().filter(|s| !s.trim().is_empty()).ok_or("缺少 SDK 故障原文")?;
            let phase = if mode == "stage-error" { "暂存" } else { "替换" };
            Some(format!("{phase}失败：{cause}"))
        }
        _ => return Err(format!("{mode} 不应收到此事务结果或作者清单")),
    };
    let targets = batch["targets"].as_array().ok_or("缺少 SDK 批次目标")?;
    let fault = targets.iter().position(|path| path == joint::SOURCES[1]).ok_or("批次缺少第二份源")?;
    let mut files = BTreeMap::new();
    for row in receipt["files"].as_array().ok_or("缺少作者逐文件回执")? {
        let raw = row["target"].as_str().ok_or("作者回执缺少目标路径")?;
        let path = Path::new(raw);
        if !path.is_absolute() || raw.split(['/', '\\']).any(|part| matches!(part, "." | ".."))
            || row["document"] != "M1-SAMPLE" || row["kind"] != "Scene" || row["operation"] != "Write"
            || row["revision"] != revision || row["ticket"] != ticket
            || row["reason"].as_str().is_none_or(|s| s.trim().is_empty()) || files.insert(key(path), row).is_some()
        {
            return Err(format!("作者清单路径、文档、原因、修订或票号不符：{row}"));
        }
    }
    for (index, target) in targets.iter().enumerate() {
        let path = safe_asset_path(assets, target.as_str().ok_or("SDK 批次路径非文本")?)?;
        let row = files.remove(&key(&path)).ok_or_else(|| format!("作者清单漏列 {target}"))?;
        // Windows 可能残留未发布的硬链接备份。正式目标的回滚状态与残件身份由原 audit 分别核账。
        let state = if failure.is_none() { "Written" } else if index == fault { "Failed" }
            else if mode == "replace-error" && index < fault { "RolledBack" } else { "Skipped" };
        let detail = if state == "Failed" { failure.as_deref() } else { None };
        if row["state"] != state || row["detail"] != json!(detail) {
            return Err(format!("{mode} 的 {target} 应为 {state}，实收 {row}"));
        }
    }
    if !files.is_empty() { return Err("作者清单存在批次之外的目标".into()); }
    Ok(())
}

pub(super) fn batch(project: &project::Project, first: &Value, second: &Value, mode: &str) -> Result<Value, String> {
    let assets = project.root.join("assets");
    let output = project.root.parent().unwrap().join("editor-1");
    let initial = &first["before"];
    let desired = &first["current"];
    let loaded = &second["current"];
    let manifest = super::super::CLOSE_SCENE_MANIFEST_PATH;
    let main = fixture::SAMPLE_SCENE_GLB;
    let record = read(&output.join("v2-batch.json"))?;
    let published = |path: &str| mode == "control" || mode == "interrupt" && record["targets"][0] == path;
    let chosen = |path: &str| if published(path) { desired } else { initial };
    let header: SceneManifestAsset = serde_json::from_slice(&read_bytes(&assets, manifest)?).map_err(|e| e.to_string())?;
    let yaw = header.environment.skybox_yaw_degrees;
    let scene = read_scene_placements(&read_bytes(&assets, main)?, main)?;
    let positions: Vec<_> = scene.placements.iter().map(|p| (&p.id, p.translation)).collect();
    let mut names = Vec::new();
    for (i, path) in joint::SOURCES.iter().enumerate() {
        // 暂存报错时尚未生成整批条目。进入发布阶段的源必须与首窗实际待写的两版字节一致。
        if mode != "stage-error" && !record["entries"].as_array().is_some_and(|entries|
            entries.iter().any(|e| e["path"] == *path && desired["sources"][i] == json!([e["old"],e["new"]])))
        {
            return Err(format!("源草稿与发布条目不一致：{path}"));
        }
        let name = source_name(&read_bytes(&assets, path)?)?;
        let expected = if published(path) { joint::EDITED[i] } else { joint::ORIGINAL[i] };
        if name != expected || !scene.placements.iter().any(|p| p.asset_path == *path) {
            return Err(format!("源节点名或主场景引用不符：{path} {name}"));
        }
        names.push(name);
    }
    if initial["yaw"] == desired["yaw"] || initial["placements"] == desired["placements"]
        || loaded["undo"] != 0 || loaded["sources"] != json!([null, null])
        || chosen(manifest)["yaw"] != yaw || chosen(main)["placements"] != json!(positions)
        || loaded["yaw"] != yaw || loaded["placements"] != json!(positions) || loaded["loaded_names"] != json!(names) {
        return Err(format!("主清单、摆放和源 GLB 的实读与替换边界不符：{loaded}"));
    }
    let path = output.join("editor-save.json");
    let receipt = if mode == "interrupt" {
        if path.try_exists().map_err(|e| e.to_string())? { return Err("进程中断后出现了作者保存回执".into()); }
        Value::Null
    } else {
        let receipt = read(&path)?;
        check_receipt(desired, &receipt, mode == "control")?;
        check_files(mode, &assets, first, &record, &read(&output.join("v2-result.json"))?, &receipt)?;
        receipt
    };
    Ok(json!({"yaw":yaw,"placements":positions,"loaded_nodes":names,"editor_save":receipt,
        "interrupted":mode=="interrupt","power_loss_tested":false}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joint_files_use_sdk_order_and_the_original_failure() {
        let root = std::env::temp_dir().join("T3-联合保存").join("assets");
        let first = json!({"launch":{"pid":9,"nonce":"run"},"current":{"save_ticket":6,"revision":4}});
        let targets = [fixture::SAMPLE_SCENE_GLB, joint::SOURCES[0], joint::SOURCES[1], "tail.json"];
        let row = |i: usize, state: &str| json!({"target":root.join(targets[i]),"reason":"场景联动",
            "document":"M1-SAMPLE","kind":"Scene","ticket":7,"revision":4,"operation":"Write","state":state,"detail":null});
        // 故意让作者行逆序。第一份源和主场景都在故障项之前，末项尚未尝试。
        let mut receipt = json!({"pid":9,"nonce":"run","save_ticket":7,
            "files":[row(3,"Skipped"),row(2,"Failed"),row(1,"RolledBack"),row(0,"RolledBack")]});
        let check = |mode: &str, r: &Value| {
            let batch = json!({"pid":9,"nonce":"run","mode":mode,"targets":targets});
            let result = json!({"pid":9,"nonce":"run","mode":mode,"success":mode=="control",
                "error":(mode!="control").then_some("原始故障")});
            check_files(mode, &root, &first, &batch, &result, r)
        };
        receipt["files"][1]["detail"] = json!("替换失败：原始故障");
        check("replace-error", &receipt).unwrap();
        assert!(check("stage-error", &receipt).is_err());
        assert!(check("interrupt", &receipt).is_err());
        for (field, wrong) in [("pid",json!(8)), ("nonce",json!("old")), ("save_ticket",json!(6))] {
            let mut stale = receipt.clone();
            stale[field] = wrong;
            assert!(check("replace-error", &stale).is_err(), "{field}");
        }
        for (field, wrong) in [("ticket",json!(6)), ("revision",json!(3)), ("document",json!("other")),
            ("kind",json!("Global")), ("operation",json!("Delete")), ("reason",json!(" ")),
            ("state",json!("PendingAdoption")), ("state",json!("Uncertain")), ("detail",Value::Null),
            ("detail",json!("替换失败：另一事务")), ("target",json!(root.join("SCENE/SAFETY-A.GLB"))),
            ("target",json!(format!("{}/../assets/{}", root.display(), joint::SOURCES[1]))), ("target",json!(joint::SOURCES[1]))] {
            let mut stale = receipt.clone();
            stale["files"][1][field] = wrong;
            assert!(check("replace-error", &stale).is_err(), "{field}");
        }
        receipt["files"][1]["detail"] = json!("暂存失败：原始故障");
        assert!(check("stage-error", &receipt).is_err());
        for i in [2usize, 3] { receipt["files"][i]["state"] = json!("Skipped"); }
        check("stage-error", &receipt).unwrap();
        assert!(check("control", &receipt).is_err());
        for file in receipt["files"].as_array_mut().unwrap() {
            file["state"] = json!("Written");
            file["detail"] = Value::Null;
        }
        check("control", &receipt).unwrap();
        let mut extra = row(0, "Written");
        extra["target"] = json!(root.join("other.glb"));
        receipt["files"].as_array_mut().unwrap().push(extra);
        assert!(check("control", &receipt).is_err());
        receipt["files"].as_array_mut().unwrap().truncate(3);
        assert!(check("control", &receipt).is_err());
    }

    #[test]
    fn require_live_drafts_and_the_exact_ended_game() {
        let first = json!({"launch":{"pid":7,"nonce":"n","project_id":"a","project_root":"r",
            "mode":"game-exit","reopen":false,"batch_lod":false},"current":{"undo":1}});
        let launch = json!({"parent_pid":7,"nonce":"n","project_id":"a","project_root":"r","scene_id":"M1-SAMPLE",
            "pid":8,"created_filetime":100,"executable":"game.exe"});
        let game = json!({"interrupt":launch,"scene_id":"M1-SAMPLE","source":{"files":[{"path":PLACEMENTS}]},
            "placement_instances":[{"id":"sample-model"}]});
        let mut live = json!({"launch":first["launch"],"drafts":first["current"],"game":launch});
        live["game"]["exit_code"] = json!(build_process::native_save_game::EXIT_CODE);
        live["game"]["active_processes"] = json!(0);
        let accepts = |v: &Value| live_after_game(&first, v, &game, launch.clone()).is_ok();
        assert!(accepts(&live));
        assert!(!accepts(&Value::Null));
        for field in ["source","placement_instances"] {
            let mut stale = game.clone();
            stale[field] = Value::Null;
            assert!(live_after_game(&first, &live, &stale, launch.clone()).is_err());
        }
        for (field, key) in [("launch", "nonce"), ("game", "exit_code"), ("game", "active_processes"), ("drafts", "undo")] {
            let mut stale = live.clone();
            stale[field][key] = json!(99);
            assert!(!accepts(&stale));
        }
    }

    #[test]
    fn lod_game_requires_saved_glb_four_distinct_instances_and_original_process() {
        let first = json!({"launch":{"pid":7,"nonce":"n","project_id":"a","project_root":"r",
            "mode":"game-exit","reopen":false,"batch_lod":true},"current":{"scene":{"disk_sha256":"saved"}}});
        let launch = json!({"parent_pid":7,"nonce":"n","project_id":"a","project_root":"r","scene_id":"M1-SAMPLE",
            "pid":8,"created_filetime":100,"executable":"game.exe"});
        let game = json!({"interrupt":launch,"scene_id":"M1-SAMPLE",
            "source":{"files":[{"path":fixture::SAMPLE_SCENE_GLB,"sha256":"saved"}]},
            "placement_instances":[{"id":"chest-2"},{"id":"sample-model"},{"id":"chest-0"},{"id":"chest-1"}]});
        let mut live = json!({"launch":first["launch"],"drafts":first["current"],"game":launch});
        live["game"]["exit_code"] = json!(build_process::native_save_game::EXIT_CODE);
        live["game"]["active_processes"] = json!(0);
        let accepts = |v: &Value| live_after_game(&first, &live, v, launch.clone()).is_ok();
        assert!(accepts(&game));
        for (path, wrong) in [
            ("/source/files/0/path", json!(PLACEMENTS)), ("/source/files/0/sha256", json!("old")),
            ("/placement_instances/0/id", json!("chest-0")), ("/placement_instances", json!([{"id":"sample-model"}])),
            ("/interrupt/parent_pid", json!(8)), ("/interrupt/pid", json!(9)), ("/interrupt/nonce", json!("stale")),
        ] {
            let mut stale = game.clone();
            *stale.pointer_mut(path).unwrap() = wrong;
            assert!(!accepts(&stale), "{path}");
        }
    }

    #[test]
    fn failed_batch_must_keep_the_same_unsaved_draft() {
        let draft = json!({"sequence":12,"revision":5,"dirty":true,"undo":4,"sources":["a","b"],"placements":[1],"yaw":47});
        let mut receipt = draft.clone();
        receipt["status"] = json!("场景保存失败");
        assert!(check_receipt(&draft, &receipt, false).is_ok());
        for field in ["sources","revision","dirty","undo","sequence","placements","yaw","status"] {
            let mut stale = receipt.clone();
            stale[field] = Value::Null;
            assert!(check_receipt(&draft, &stale, false).is_err());
        }
        receipt["sequence"] = json!(13);
        receipt["dirty"] = json!(false);
        receipt["status"] = json!("保存完成");
        assert!(check_receipt(&draft, &receipt, true).is_err());
        receipt["sources"] = json!([null,null]);
        assert!(check_receipt(&draft, &receipt, true).is_ok());
        assert!(check_receipt(&draft, &receipt, false).is_err());
    }

    #[test]
    fn same_length_external_change_requires_content_and_read_identity() {
        let mut seen = json!({"path":TEXT,"source":"new","dirty":false,
            "disk_digest":Sha256::digest(b"old").as_slice()});
        assert!(!text_matches(&seen, "new", "new", false));
        seen["disk_digest"] = json!(Sha256::digest(b"new").as_slice());
        assert!(text_matches(&seen, "new", "new", false));
        seen["dirty"] = json!(true);
        assert!(!text_matches(&seen, "new", "new", false));
    }
}
