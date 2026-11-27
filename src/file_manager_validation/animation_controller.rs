//! 宿主只启动本轮独占工程，退出后从磁盘复核控制器和各阶段的 GPU 截图。

use super::*;
use feathrise_scene::character_animation::{Condition, ControllerDefinition, LayerKind};

pub(super) const SCENARIO: &str = "FEATHRISE_ANIMATION_CONTROLLER_AUTHOR_VALIDATION";
pub(super) const MARKER: &str = ".animation-controller-fixture";
pub(super) const PHASES: [&str; 5] = ["edit", "reopen", "preview", "delete", "player"];
const PREVIEW_MODEL: &str = "scene/controller-preview-rig.glb";
const PREVIEW_BLEND: f32 = 0.8;
const DOCUMENT: &str = "状态图验收.animation_controller.json";
const PLAYER_DOCUMENT: &str = "玩家组合点播.animation_controller.json";

fn verify_image(work: &Path, name: &str, receipt: &Value) -> Result<(), String> {
    let image = fs::read(work.join(name)).map_err(|error| error.to_string())?;
    if !image.starts_with(b"\x89PNG\r\n\x1a\n") || receipt["sha256"] != sha256(&image) {
        return Err(format!("控制器截图回执或字节不符：{name}"));
    }
    Ok(())
}

fn copy_player_fixture(source: &Path, assets: &Path) -> Result<String, String> {
    let document = fs::read(source.join(DOCUMENT)).map_err(|error| error.to_string())?;
    let definition: ControllerDefinition = serde_json::from_slice(&document).map_err(|error| error.to_string())?;
    definition.validate()?;
    let model = definition.preview_model.as_deref().ok_or("玩家夹具未指定模型")?;
    let mut references = std::collections::HashSet::from([model]);
    references.extend(definition.layers.iter().flat_map(|layer| &layer.states)
        .filter_map(|state| state.clip.as_ref().map(|clip| clip.path.as_str())));
    for path in references {
        let bytes = fs::read(source.join(path)).map_err(|error| error.to_string())?;
        let destination = assets.join(path);
        if let Some(parent) = destination.parent() { fs::create_dir_all(parent).map_err(|error| error.to_string())?; }
        write_new(&destination, &bytes)?;
    }
    write_new(&assets.join(PLAYER_DOCUMENT), &document)?;
    Ok(sha256(&document))
}

pub(super) fn exercise(target: &Path, work: &Path, proof: &mut Value) -> Result<(), String> {
    let project_name = std::env::var("FEATHRISE_VALIDATION_PROJECT_NAME")
        .unwrap_or_else(|_| "状态机弹框实时预览验收".into());
    let root = crate::project_template::create_with_control(
        &work.join("project"), &project_name, &crate::project_template_root(), &BuildControl::default(),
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
    write_new(&work.join(MARKER), b"animation-controller-v2")?;
    crate::native_validation::prepare_workspace_fixture(&root, &project_name)?;
    // 宿主只提供中性蒙皮动画；状态机必须由原文件菜单从空白创建，四阶段都使用同一文件。
    write_new(&root.join("assets").join(PREVIEW_MODEL), include_bytes!(
        "../../crates/feathrise_editor_animation/tests/fixtures/animation_preview/skinned_animated_rig.glb"
    ))?;
    let player_digest = std::env::var_os("FEATHRISE_ANIMATION_CONTROLLER_PLAYER_ASSETS")
        .map(|source| copy_player_fixture(Path::new(&source), &root.join("assets"))).transpose()?;
    proof["project"] = json!({"path":root,"name":project.name,"document":DOCUMENT});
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
    for phase in PHASES {
        if phase == "delete" && !cfg!(windows) { continue; } // 可恢复回收只在接入系统回收站的平台验收。
        if phase == "player" && player_digest.is_none() { continue; }
        child.env(SCENARIO, phase);
        let result = build_process::run(&child, &BuildControl::default(), Some(Duration::from_secs(170)), tail)?;
        write_new(&work.join(format!("controller-{phase}.log")), format!("{}\n{}", result.stdout, result.stderr).as_bytes())?;
        let window = read_json(&work.join(format!("controller-{phase}.json")))?;
        proof[phase] = window.clone();
        if result.exit_code != 0 || window["passed"] != true {
            return Err(format!("控制器窗口 {phase} 未完成：{}", window["error"]));
        }
        if !window["window"]["title"].as_str().is_some_and(|title| title.contains(&project.name))
            || window["window"]["pid"].as_u64().is_none_or(|pid| pid == 0)
            || window["window"]["visible"] != false
        {
            return Err("验收进程、工程标题或后台窗口归属不符".into());
        }
        verify_image(work, &format!("controller-{phase}.png"), &window["screenshot"])?;
        if phase == "player" {
            for check in ["complementary_player_overlay", "player_overlay_removed_without_restart", "stable_preview_layout"] {
                if window["checks"][check] != true { return Err(format!("实际玩家组合点播缺少验收证据：{check}")); }
            }
            verify_image(work, "controller-player-layered.png", &window["screenshots"]["controller-player-layered.png"])?;
            let bytes = fs::read(root.join("assets").join(PLAYER_DOCUMENT)).map_err(|error| error.to_string())?;
            if player_digest.as_deref() != Some(sha256(&bytes).as_str()) { return Err("组合点播改变玩家夹具".into()); }
            continue;
        }
        if phase == "edit" {
            for check in ["empty_new", "cancel_state", "atomic_confirmation", "global_history", "cancel_rule", "rule_before_target", "existing_targets_only", "wrapped_target_choices", "multi_target_commit", "cancel_retarget", "uniform_toolbars", "global_save"] {
                if window["checks"][check] != true { return Err(format!("作者交互没有完成验收：{check}")); }
            }
            for name in ["controller-state-dialog.png", "controller-rule-dialog.png", "controller-target-dialog.png"] {
                verify_image(work, name, &window["screenshots"][name])?;
            }
        }
        if phase == "preview" {
            if window["checks"]["stable_preview_layout"] != true {
                return Err("实时预览切换时的画布布局未通过逐帧验收".into());
            }
            verify_image(work, "controller-waiting.png", &window["screenshots"]["controller-waiting.png"])?;
            for field in ["direct", "condition_wait", "condition_resume", "document_unchanged"] {
                if window[field] != true {
                    return Err(format!("实时预览缺少完整行为证据：{field}"));
                }
            }
            if window["blend"]["observed_seconds"].as_f64()
                .is_none_or(|seconds| (seconds - f64::from(PREVIEW_BLEND)).abs() > 0.05)
            {
                return Err(format!("直接预览未按 {:.2} 秒的作者过渡完成混合：{}", PREVIEW_BLEND, window["blend"]));
            }
            if window["pose"]["translation_y_delta"].as_f64().is_none_or(|delta| delta <= 0.02) {
                return Err("直接预览缺少已采用的真实关节位移".into());
            }
        }
        let created = root.join("assets").join(DOCUMENT);
        if phase == "delete" {
            if created.exists() { return Err("动画控制器回收后仍位于原路径".into()); }
            continue;
        }
        let bytes = fs::read(created).map_err(|error| error.to_string())?;
        let definition: ControllerDefinition = serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
        definition.validate()?;
        let layer = definition.layers.first().filter(|layer| definition.layers.len() == 1 && layer.kind == LayerKind::Base)
            .ok_or("新建通用状态机不能包含固定移动层或动作层")?;
        let source = layer.states.iter().find(|state| state.name == "待机").ok_or("落盘缺少窗口创建的待机状态")?;
        let destination = layer.states.iter().find(|state| state.name == "走路").ok_or("落盘缺少窗口创建的走路状态")?;
        let attack = layer.states.iter().find(|state| state.name == "普通攻击").ok_or("落盘缺少第二个规则目标")?;
        if layer.states.len() != 4 || layer.initial != source.id || !definition.parameters.is_empty()
            || definition.preview_model.as_deref() != Some(PREVIEW_MODEL) {
            return Err("取消的新建草稿泄漏，或预览模型没有由原界面保存".into());
        }
        for state in [source, destination] {
            if !state.clip.as_ref().is_some_and(|clip| clip.path == PREVIEW_MODEL && clip.name == "FixtureMotion") {
                return Err(format!("状态 {} 没有保存本轮选择的真实动画", state.name));
            }
        }
        let edge = layer.transitions.iter().find(|edge| edge.from == source.id && edge.targets == [destination.id.clone(), attack.id.clone()])
            .ok_or("落盘缺少窗口连接的过渡")?;
        if !matches!(edge.conditions.as_slice(),
            [Condition::State { layer: LayerKind::Base, state, active: false }] if state == &source.id)
            || (edge.blend_seconds - PREVIEW_BLEND).abs() > f32::EPSILON
        {
            return Err("落盘缺少作者创建的同文件状态条件或混合时间".into());
        }
        let digest = sha256(&bytes);
        if saved_digest.as_ref().is_some_and(|prior| prior != &digest) {
            return Err("只读重开改变了控制器文件字节".into());
        }
        saved_digest = Some(digest);
        proof["authored"] = json!({"source_id":source.id,"target_ids":edge.targets,"rule_id":edge.id});
    }
    proof["asset_sha256"] = json!(saved_digest);
    Ok(())
}
