//! 宿主只启动本轮独占工程，退出后从磁盘复核控制器和两次 GPU 截图。

use super::*;

pub(super) const SCENARIO: &str = "FEATHRISE_ANIMATION_CONTROLLER_AUTHOR_VALIDATION";
pub(super) const MARKER: &str = ".animation-controller-fixture";

pub(super) fn exercise(target: &Path, work: &Path, proof: &mut Value) -> Result<(), String> {
    let root = crate::project_template::create_with_control(
        &work.join("project"), "动画控制器验收", &crate::project_template_root(), &BuildControl::default(),
    )?;
    let project = crate::project::open(&root)?;
    if project.root != work.join("project") || project.context.asset_roots != [root.join("assets")] {
        return Err("动画控制器验收夹具归属无效".into());
    }
    write_new(&work.join(OWNER), &serde_json::to_vec(&owner(&project, work)).map_err(|error| error.to_string())?)?;
    // 公共宿主也要独立核对普通作者窗口的隔离偏好与插件目录。
    write_new(
        &work.join(".feathrise-native-validation-owner.json"),
        &serde_json::to_vec(&json!({
            "schema": 1, "purpose": "ordinary-author-boundary-validation", "work_root": work,
        })).map_err(|error| error.to_string())?,
    )?;
    write_new(&work.join(MARKER), b"animation-controller-v1")?;
    crate::native_validation::prepare_workspace_fixture(&root, "动画控制器验收")?;
    let mut child = Command::new(std::env::current_exe().map_err(|error| error.to_string())?);
    for (key, _) in std::env::vars_os() {
        let name = key.to_string_lossy();
        if name.contains("_VALIDATION") || name.contains("_SMOKE_") || name.starts_with("FEATHRISE_WORKSPACE_") {
            child.env_remove(key);
        }
    }
    child.args(["--native-editor", "--project"]).arg(&root)
        .arg("--target-dir").arg(target).env(ENV, work);
    crate::native_validation::isolate_author_command(&mut child, work)?;
    let mut saved_digest = None;
    for phase in ["edit", "reopen"] {
        child.env(SCENARIO, phase);
        let result = build_process::run(&child, &BuildControl::default(), Some(Duration::from_secs(170)), tail)?;
        write_new(&work.join(format!("controller-{phase}.log")), format!("{}\n{}", result.stdout, result.stderr).as_bytes())?;
        let window = read_json(&work.join(format!("controller-{phase}.json")))?;
        proof[phase] = window.clone();
        if result.exit_code != 0 || window["passed"] != true {
            return Err(format!("控制器窗口 {phase} 未完成：{}", window["error"]));
        }
        let bytes = fs::read(root.join("assets/状态图验收.animation_controller.json")).map_err(|error| error.to_string())?;
        let definition: feathrise_scene::character_animation::ControllerDefinition =
            serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
        definition.validate()?;
        let layer = definition.layers.first().ok_or("落盘缺少移动层")?;
        let state = layer.states.iter().find(|state| state.id.starts_with("state_"))
            .ok_or("落盘缺少窗口新增的状态")?;
        if !layer.transitions.iter().any(|edge| edge.from == "walk" && edge.to == state.id) {
            return Err("落盘缺少窗口连接的过渡".into());
        }
        let digest = sha256(&bytes);
        if saved_digest.as_ref().is_some_and(|prior| prior != &digest) {
            return Err("只读重开改变了控制器文件字节".into());
        }
        saved_digest = Some(digest);
        let image = fs::read(work.join(format!("controller-{phase}.png"))).map_err(|error| error.to_string())?;
        if !image.starts_with(b"\x89PNG\r\n\x1a\n") || window["screenshot"]["sha256"] != sha256(&image) {
            return Err("控制器截图回执或字节不符".into());
        }
    }
    proof["asset_sha256"] = json!(saved_digest);
    Ok(())
}
