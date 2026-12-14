//! 从正式空模板启动两个独立的编辑器进程。角色制作与重开共用绑骨夹具的归属核验。
use super::*;

pub(super) fn run(work: &Path, repository: &Path, target: &Path, report: &Path) -> Result<(), String> {
    fn exercise(work: &Path, repository: &Path, target: &Path) -> Result<Value, String> {
        let transfer = matches!(std::env::var("FEATHRISE_RIG_VALIDATION_MORPH_TRANSFER").as_deref(), Ok("1" | "motion"));
        let name = fixture_project_name(if transfer { "形态与服装传递验收" } else { "角色制作验收" });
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
            proof[phase] = data;
        }
        if !proof["exercise"][digest].is_string() || proof["exercise"][digest] != proof["reopen"][digest] {
            return Err("重开后的角色不是本轮制作版本".into());
        }
        Ok(proof)
    }
    let result = exercise(work, repository, target);
    let proof = json!({"passed":result.is_ok(),"editor":result.as_ref().ok(),"error":result.as_ref().err()});
    std::io::Write::write_all(&mut File::create_new(report).map_err(|e| e.to_string())?, proof.to_string().as_bytes())
        .map_err(|e| e.to_string())?;
    result.map(|_| ())
}
