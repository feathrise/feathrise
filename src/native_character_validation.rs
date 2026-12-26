//! 从正式空模板启动两个独立的编辑器进程。角色制作与重开共用绑骨夹具的归属核验。
use super::*;

pub(super) fn run(work: &Path, repository: &Path, target: &Path, report: &Path) -> Result<(), String> {
    fn exercise(work: &Path, repository: &Path, target: &Path) -> Result<Value, String> {
        let transfer = matches!(std::env::var("FEATHRISE_RIG_VALIDATION_MORPH_TRANSFER").as_deref(), Ok("1" | "motion"));
        let collections = std::env::var("FEATHRISE_CHARACTER_VALIDATION").as_deref() == Ok("collections");
        let name = fixture_project_name(if transfer { "形态与服装传递验收" }
            else if collections { "骨骼集合验收" } else { "角色制作验收" });
        let control = BuildControl::default();
        let project = project_template::create_with_control(&work.join("project"), &name, repository, &control)?;
        if project != work.join("project") { return Err("角色制作工程路径与本轮目录不符".into()); }
        fs::write(work.join(".rigging-owner"), b"feathrise-rigging-validation-v1").map_err(|e| e.to_string())?;
        let mut command = Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
        isolate_author_command(&mut command, work)?;
        command.arg("--native-editor").arg("--project").arg(&project).arg("--target-dir").arg(target)
            .env("FEATHRISE_RIG_VALIDATION_DIR", work).env_remove("FEATHRISE_RIG_VALIDATION_REOPEN")
            .env_remove("FEATHRISE_RIG_VALIDATION_WEIGHTS");
        let mut proof = json!({"project":project,"name":name,"os_input_verified":false});
        // 两个专项都由同一空工程模板和隔离启动器驱动，各自检查对应业务的正式保存与重开回执。
        let (prefix, digest) = if transfer {
            command.env("FEATHRISE_RIG_VALIDATION_WEIGHTS", "1");
            ("large-skeleton-", "saved_sha256")
        } else { ("", "model_sha256") };
        for phase in ["exercise", "reopen"] {
            if phase == "reopen" { command.env("FEATHRISE_RIG_VALIDATION_REOPEN","1"); }
            if transfer { command.env("FEATHRISE_RIG_VALIDATION_LARGE_SKELETON", phase); }
            let child = build_process::run(&command, &control, Some(Duration::from_secs(300)), tail)?;
            fs::write(work.join(format!("{phase}.log")), format!("{}\n{}",child.stdout,child.stderr)).map_err(|e| e.to_string())?;
            if child.exit_code != 0 { return Err(format!("角色制作 {phase} 窗口失败，退出码 {}，详见 {phase}.log", child.exit_code)); }
            let bytes = fs::read(work.join(format!("{prefix}{phase}.json"))).map_err(|e| e.to_string())?;
            let data: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
            if data["passed"] != true { return Err(format!("角色制作 {phase} 没有通过")); }
            if collections && (data["pid"].as_u64().is_none() || data["window"].as_str().is_none_or(|s| !s.contains(&name))) {
                return Err(format!("骨骼集合 {phase} 缺少本轮工程的窗口归属记录"));
            }
            proof[phase] = data;
        }
        if !proof["exercise"][digest].is_string() || proof["exercise"][digest] != proof["reopen"][digest] {
            return Err("重开后的角色不是本轮制作版本".into());
        }
        if collections { proof["disk"] = verify_collections(work, &project, &proof)?; }
        Ok(proof)
    }
    let result = exercise(work, repository, target);
    let proof = json!({"passed":result.is_ok(),"editor":result.as_ref().ok(),"error":result.as_ref().err()});
    std::io::Write::write_all(&mut File::create_new(report).map_err(|e| e.to_string())?, proof.to_string().as_bytes())
        .map_err(|e| e.to_string())?;
    result.map(|_| ())
}

/// 集合只应改动模型级 extras。两窗退出后从真实 GLB 逐项核对，防止保存改写权重、骨架或动作通道。
fn verify_collections(work: &Path, project: &Path, proof: &Value) -> Result<Value, String> {
    use bevy::gltf::gltf::binary::Glb;
    let before = fs::read(work.join("collections-before.glb")).map_err(|e| e.to_string())?;
    let saved = fs::read(project.join("assets/人形_已绑骨.glb")).map_err(|e| e.to_string())?;
    let old = Glb::from_slice(&before).map_err(|e| e.to_string())?;
    let new = Glb::from_slice(&saved).map_err(|e| e.to_string())?;
    let a: Value = serde_json::from_slice(&old.json).map_err(|e| e.to_string())?;
    let b: Value = serde_json::from_slice(&new.json).map_err(|e| e.to_string())?;
    let key = "feathriseBoneCollections";
    let groups = &b["extras"][key];
    if !a["extras"][key].is_null() || !groups.is_object()
        || groups != &proof["exercise"]["collections"] || groups != &proof["reopen"]["collections"]
        || proof["exercise"]["model_sha256"] != digest(&saved)
    { return Err("窗口中的集合与本轮角色文件不一致".into()); }
    if old.bin.is_none() || old.bin != new.bin
        || ["nodes", "skins", "meshes", "accessors", "bufferViews", "buffers", "animations"]
            .iter().any(|&key| a[key] != b[key])
    { return Err("仅编辑集合却改变了角色节点、蒙皮、动作或原二进制内容".into()); }
    let playback = proof["reopen"]["playback"].as_object().ok_or("重开后缺少动作试播回执")?;
    if playback.len() != 3 || playback.values().any(|p| p["changed_joints"].as_u64().unwrap_or(0) == 0) {
        return Err("重开后没有在集合单显状态下实际播放全部三段动作".into());
    }
    let mut screenshots = json!({});
    for name in ["collections-color.png", "collections-hidden.png", "collections-skirt.png",
        "collections-saved.png", "collections-reopen.png"] {
        screenshots[name] = read_author_screenshot(&work.join(name))?;
    }
    Ok(json!({"original_sha256":digest(&before),
        "binary_sha256":digest(old.bin.as_deref().unwrap()), "screenshots":screenshots}))
}
