//! 父进程对照源文件语义、首次退出留证和第二个作者实例。证据目录不参与应用的读取或恢复。
use super::*;
use feathrise_scene_content::{
    SceneManifestAsset, authoring_transaction::{PreparedWrite, commit_prepared_writes_checked},
    read_scene_placements,
};
use sha2::{Digest, Sha256};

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
    // verify_game 已逐文件复算来源。还要确认包含本轮的摆放文件，实际运行没有采用未保存立方体。
    if !game["source"]["files"].as_array().is_some_and(|files| files.iter().any(|f| f["path"] == PLACEMENTS))
        || !matches!(game["placement_instances"].as_array().map(Vec::as_slice), Some([p]) if p["id"] == "sample-model")
    {
        return Err("独立游戏没有从原始摆放文件运行唯一的已保存模型".into());
    }
    if game["interrupt"] != launch || game["scene_id"] != "M1-SAMPLE"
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

pub(super) fn drafts(first: &Value, second: &Value, mode: &str, before: &Hashes) -> Result<Value, String> {
    let pending = &first["current"];
    let loaded = &second["current"];
    let base = first["initial_scene"]["placements"].as_array().ok_or("缺少原始摆放")?;
    let placements: Vec<_> = base.iter().map(|p| json!({"id":p["id"],"translation":p["translation"]})).collect();
    let path = pending["scene"]["path"].as_str().ok_or("场景草稿没有文件身份")?;
    let original = before.get(Path::new(MODEL)).ok_or("缺少原独立 GLB")?;
    // 旧 JSON 入口没有 GLB 字节身份，按目录实读散列、原始摆放和当前所有者联合核对。
    if path != PLACEMENTS || !before.contains_key(Path::new(path))
        || loaded["scene"]["path"] != path || [pending, loaded].iter().any(|v|
            v["scene"]["scene_id"] != "M1-SAMPLE" || !v["scene"]["disk_sha256"].is_null()
            || v["scene"]["same_session"] != true || v["scene"]["save_advanced"] != false
            || v["scene"]["redo_len"] != 0 || v["glb"]["path"] != MODEL
            || v["glb"]["same_document"] != true || v["glb"]["source_changed"] != false
            || v["glb"]["saved_cursor"] != 0 || v["glb"]["disk_sha256"] != original.as_str())
        || pending["glb"]["cursor"] != 1 || pending["glb"]["history_len"] != 1
        || pending["text"]["can_undo"] != true || pending["text"]["can_redo"] != true
        || !pending["scene"]["placements"].as_array().is_some_and(|items| {
            items.starts_with(&placements) && items.len() == placements.len() + 1
                && items.last().is_some_and(|p| p["id"].is_string() && p["id"] == pending["scene"]["last_added_id"]
                    && p["translation"] == json!([7.,1.,-2.]))
        }) || pending["scene"]["dirty"] != true || pending["scene"]["undo_len"] != 1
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
        receipt
    };
    Ok(json!({"yaw":yaw,"placements":positions,"loaded_nodes":names,"editor_save":receipt,
        "interrupted":mode=="interrupt","power_loss_tested":false}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn require_live_drafts_and_the_exact_ended_game() {
        let first = json!({"launch":{"pid":7,"nonce":"n","project_id":"a","project_root":"r"},"current":{"undo":1}});
        let launch = json!({"parent_pid":7,"nonce":"n","project_id":"a","project_root":"r","scene_id":"M1-SAMPLE"});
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
