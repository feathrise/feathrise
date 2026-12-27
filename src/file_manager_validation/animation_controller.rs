//! 宿主只启动本轮独占工程，退出后从磁盘复核控制器和各阶段的 GPU 截图。

use super::*;
use feathrise_runtime::character_animation::{Condition, ControllerDefinition, LayerKind, Mask, GroupBlend, GroupMask};

pub(super) const SCENARIO: &str = "FEATHRISE_ANIMATION_CONTROLLER_AUTHOR_VALIDATION";
pub(super) const MARKER: &str = ".animation-controller-fixture";
pub(super) const PHASES: [&str; 11] = ["edit", "reopen", "preview", "delete", "player", "composition", "composition-reopen",
    "directional", "directional-reopen", "graph", "graph-reopen"];
const PREVIEW_MODEL: &str = "scene/controller-preview-rig.glb";
const PREVIEW_BLEND: f32 = 0.8;
const DOCUMENT: &str = "状态图验收.animation_controller.json";
const PLAYER_DOCUMENT: &str = "玩家组合点播.animation_controller.json";
const GRAPH_DOCUMENT: &str = "混合图验收.animation_controller.json";
const GRAPH_SOURCE: &[u8] = include_bytes!(
    "../../crates/feathrise_editor_animation_controller/tests/fixtures/blend_graph/motion.animation_controller.json"
);

fn verify_image(work: &Path, name: &str, receipt: &Value) -> Result<(), String> {
    let image = fs::read(work.join(name)).map_err(|error| error.to_string())?;
    if !image.starts_with(b"\x89PNG\r\n\x1a\n") || receipt["sha256"] != sha256(&image) {
        return Err(format!("控制器截图回执或字节不符：{name}"));
    }
    Ok(())
}

/// 只准备玩家点播的输入。混合规则仍由验收窗口逐项编辑、保存，再由新进程重开。
fn builtin_player_fixture(work: &Path) -> Result<PathBuf, String> {
    use feathrise_runtime::character_animation::ClipRef;
    let source = work.join("player-source");
    fs::create_dir(&source).map_err(|error| error.to_string())?;
    let model = "controller-player.glb";
    let actions = "controller-actions.glb";
    crate::project_browser_validation::fixture::prepare_controller_model(&source.join(model), &source.join(actions))?;
    let mut definition = ControllerDefinition::humanoid_template();
    definition.preview_model = Some(model.into());
    definition.layers.truncate(1);
    let base = &mut definition.layers[0];
    base.kind = LayerKind::Base;
    base.transitions.retain(|edge| matches!(edge.id.as_str(), "idle-walk" | "run-walk" | "walk-run"));
    // 同一主体层既能独占切换，也能按 Ctrl 组合。原腾空槽位用独立的抬臂片段检查上半身遮罩。
    for state in &mut base.states {
        let (path, name) = match state.id.as_str() {
            "idle" => (model, "Idle"),
            "walk" => (model, "Walk"),
            "run" => (model, "Run"),
            "jump" => {
                state.id = "attack".into();
                state.name = "普通攻击".into();
                (actions, "抬臂")
            }
            other => return Err(format!("人形模板出现未知状态 {other}")),
        };
        state.clip = Some(ClipRef { path: path.into(), name: name.into() });
    }
    write_new(&source.join(DOCUMENT), &serde_json::to_vec_pretty(&definition).map_err(|e| e.to_string())?)?;
    Ok(source)
}

fn copy_player_fixture(source: &Path, assets: &Path) -> Result<String, String> {
    let document = fs::read(source.join(DOCUMENT)).map_err(|error| error.to_string())?;
    let mut definition: ControllerDefinition = serde_json::from_slice(&document).map_err(|error| error.to_string())?;
    // 夹具显式指定攻击的覆盖范围，验证真实用户配置而不是播放器偷偷假定上半身。
    let attack = definition.layers.iter_mut().flat_map(|layer| &mut layer.states)
        .find(|state| state.name == "普通攻击").ok_or("玩家夹具缺少普通攻击")?;
    attack.mask = Mask::UpperBody;
    // 自有夹具使用循环动作，持续核对目标切换、组成员取样及停止重播。
    attack.looping = true;
    // 在自有夹具中复用两段真动作。只准备独立状态，二维规则、参数和标记必须从窗口创建。
    let base = definition.layers.iter_mut().find(|layer| layer.kind == LayerKind::Base).ok_or("玩家夹具缺少主体轨")?;
    for (ring, names) in [&["行走"][..], &["奔跑", "跑步"][..]].into_iter().enumerate() {
        let source = base.states.iter().find(|state| names.contains(&state.name.as_str()) && state.clip.is_some())
            .ok_or_else(|| format!("玩家夹具缺少有片段的{}", names[0]))?.clone();
        for i in 0..8 {
            let mut alias = source.clone();
            alias.id = format!("p15-{}", ring * 8 + i);
            alias.name = format!("{}{}°", if ring == 0 { "走" } else { "跑" }, i * 45);
            alias.mask = Mask::FullBody;
            alias.looping = true;
            base.states.push(alias);
        }
    }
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
    let document = serde_json::to_vec_pretty(&definition).map_err(|error| error.to_string())?;
    write_new(&assets.join(PLAYER_DOCUMENT), &document)?;
    Ok(sha256(&document))
}

fn verify_composition(bytes: &[u8]) -> Result<ControllerDefinition, String> {
    let definition: ControllerDefinition = serde_json::from_slice(bytes).map_err(|error| error.to_string())?;
    definition.validate()?;
    for (index, name) in ["上下身组合", "全身权重组合", "加法组合", "自定义骨骼组合", "一维移动"].into_iter().enumerate() {
        let group = definition.groups.iter().find(|group| group.name == name && group.layer == LayerKind::Base)
            .ok_or_else(|| format!("保存文件缺少状态组 {name}"))?;
        let [walk, second] = group.members.as_slice() else { return Err("保存文件的组成员数量不符".into()); };
        if definition.state(walk.layer, &walk.state).is_none_or(|state| state.name != "行走")
            || definition.state(second.layer, &second.state).is_none_or(|state| if index == 4 {
                !matches!(state.name.as_str(), "奔跑" | "跑步")
            } else { state.name != "普通攻击" })
            || walk.blend != GroupBlend::Blend || second.blend != if index == 2 { GroupBlend::Add } else { GroupBlend::Blend }
        { return Err(format!("{name} 的成员引用或混合模式未保留")); }
        if index == 4 && group.blend_space.as_ref().is_none_or(|space| space.parameter != "speed" || space.thresholds != [2., 6.]
            || space.direction.is_some() || space.sync.is_some()) {
            return Err("一维移动的浮点参数或采样阈值未保存".into());
        }
        let expected = match index { 1 => [0.63, 0.37], 2 => [1., 0.37], _ => [1., 1.] };
        if [walk.weight, second.weight].iter().zip(expected).any(|(actual, expected)| (*actual - expected).abs() > 0.001) {
            return Err(format!("{name} 的权重未保存"));
        }
        let masks = match index {
            0 => walk.mask == GroupMask::LowerBody && second.mask == GroupMask::UpperBody,
            1 | 4 => walk.mask == GroupMask::FullBody && second.mask == GroupMask::FullBody,
            2 => walk.mask == GroupMask::FullBody && second.mask == GroupMask::UpperBody,
            _ => matches!(&walk.mask, GroupMask::Custom { bones, descendants: true, invert: true } if !bones.is_empty())
                && matches!(&second.mask, GroupMask::Custom { bones, descendants: true, invert: false } if !bones.is_empty()),
        };
        if !masks { return Err(format!("{name} 的骨骼范围未保存")); }
    }
    Ok(definition)
}

fn verify_directional(bytes: &[u8], window: &Value) -> Result<(), String> {
    let definition = verify_composition(bytes)?;
    let group = definition.groups.iter().find(|g| g.layer == LayerKind::Base && g.name == "八方向走跑")
        .ok_or("落盘没有二维混合规则")?;
    let axis = group.blend_space.as_ref().ok_or("落盘没有速度轴")?;
    let direction = axis.direction.as_ref().ok_or("落盘没有方向轴")?;
    let sync = axis.sync.as_ref().ok_or("落盘没有同步组")?;
    // 先经 SDK validate 确认各数组与成员等长，再按作者保存顺序核对每个标记。
    if group.members.len() != 16 || axis.parameter != "speed" || direction.parameter != "p15_heading" || sync.group != "gait"
        || window["checks"]["directional_id"] != group.id || window["checks"]["disk_sha256"] != sha256(bytes)
    { return Err("落盘的二维身份、参数、同步组或回执摘要不符".into()); }
    for (i, member) in group.members.iter().enumerate() {
        let left = i as f32 / 16.;
        let right = (left + if i < 8 { 0.5 } else { 0.375 }).fract();
        if member.layer != LayerKind::Base || member.state != format!("p15-{i}") || member.mask != GroupMask::FullBody
            || !member.looping || member.blend != GroupBlend::Blend
            || axis.thresholds[i] != (if i < 8 { 2. } else { 6. }) || direction.degrees[i] != ((i % 8) * 45) as f32
            || !sync.markers[i].as_ref().is_some_and(|m| m.left == left && m.right == right)
        { return Err(format!("落盘第 {i} 个二维样本、循环或落脚相位不符")); }
    }
    Ok(())
}

fn verify_graph(bytes: &[u8], window: &Value) -> Result<(), String> {
    use feathrise_runtime::character_animation::{BlendOp, BlendPort};
    let mut doc: ControllerDefinition = serde_json::from_slice(bytes).map_err(|error| error.to_string())?;
    doc.validate()?;
    let original: ControllerDefinition = serde_json::from_slice(GRAPH_SOURCE).map_err(|error| error.to_string())?;
    let rule = doc.group(LayerKind::Base, "ensemble").ok_or("缺少原三成员规则")?;
    let graph = doc.blend_graph(rule).ok_or("三成员规则未绑定实际输出图")?;
    let node = |op: BlendOp| graph.nodes.iter().find(|n| n.op == op).map(|n| n.id.as_str()).ok_or("落盘图缺少预期节点或系数");
    let body = node(BlendOp::Subgraph { graph: "body".into() })?;
    let breath = node(BlendOp::Member { layer: LayerKind::Base, state: "breath".into() })?;
    let add = node(BlendOp::Mix { blend: GroupBlend::Add, factor: 0.25 })?;
    let output = node(BlendOp::Output)?;
    let checks = &window["checks"];
    if graph.nodes.len() != 4 || graph.links.len() != 3 || graph.name != "移动挥剑叠加呼吸"
        || graph.bindings.len() != 1 || checks["graph_id"] != graph.id || checks["disk_sha256"] != sha256(bytes)
        || checks["preview_unchanged"] != true {
        return Err("混合图落盘身份、节点、摘要或预览回执不一致".into());
    }
    for (from, to, port) in [(body, add, BlendPort::A), (breath, add, BlendPort::B), (add, output, BlendPort::Pose)] {
        if !graph.links.iter().any(|e| e.from == from && e.to == to && e.port == port) {
            return Err(format!("落盘缺少连线 {from} → {to}.{port:?}"));
        }
    }
    let id = graph.id.clone();
    doc.blend_graphs.retain(|g| g.id != id);
    if doc != original { return Err("原规则、往返过渡或共享子图被图编辑改写".into()); }
    let weights: [[f32; 3]; 3] = serde_json::from_value(checks["graph_weights"].clone()).map_err(|error| error.to_string())?;
    let delta: [f32; 3] = serde_json::from_value(checks["joint_deltas"].clone()).map_err(|error| error.to_string())?;
    let expected = [[1., 0., 0.], [0., 1., 0.25], [0., 1., 0.25]];
    if weights.into_iter().flatten().zip(expected.into_iter().flatten()).any(|(a,b)| (a-b).abs() > 0.001)
        || delta.iter().any(|angle| *angle < 0.002) {
        return Err("腿、挥剑前臂或呼吸脊柱缺少实播权重与旋转证据".into());
    }
    Ok(())
}

pub(super) fn exercise(target: &Path, work: &Path, proof: &mut Value) -> Result<(), String> {
    let project_name = crate::native_validation::fixture_project_name("状态机弹框实时预览验收");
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
        .map(|source| {
            let source = if source == "@builtin" { builtin_player_fixture(work)? } else { PathBuf::from(source) };
            copy_player_fixture(&source, &root.join("assets"))
        }).transpose()?;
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
    let mut composition_digest = None;
    let mut directional_digest = None;
    let mut graph_digest = None;
    for phase in PHASES {
        if phase == "delete" && !cfg!(windows) { continue; } // 可恢复回收只在接入系统回收站的平台验收。
        if matches!(phase, "player" | "composition" | "composition-reopen" | "directional" | "directional-reopen")
            && player_digest.is_none() { continue; }
        // 独立中性夹具只在原有阶段结束后注入，避免改变文件列表或选片验收。
        if phase == "graph" {
            write_new(&root.join("assets").join(GRAPH_DOCUMENT), GRAPH_SOURCE)?;
            write_new(&root.join("assets/scene/p18-rig.glb"), include_bytes!(
                "../../crates/feathrise_editor_animation_controller/tests/fixtures/blend_graph/p18-rig.glb"
            ))?;
        }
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
        if matches!(phase, "graph" | "graph-reopen") {
            let bytes = fs::read(root.join("assets").join(GRAPH_DOCUMENT)).map_err(|error| error.to_string())?;
            verify_graph(&bytes, &window)?;
            let digest = sha256(&bytes);
            if phase == "graph" {
                let checks = &window["checks"];
                if checks["graph_history"] != true || checks["clipped_release"] != true || checks["cycle_rejected"] != true
                    || checks["saved_content_revision"].as_u64().is_none() || digest == sha256(GRAPH_SOURCE) {
                    return Err("未验证裁剪、循环拒绝、单步历史或原保存回执".into());
                }
                for name in ["controller-graph-cycle.png", "controller-graph-dialog.png"] {
                    verify_image(work, name, &window["screenshots"][name])?;
                }
                graph_digest = Some(digest);
            } else if graph_digest.as_ref() != Some(&digest) {
                return Err("独立重开修改了混合图文件".into());
            }
            continue;
        }
        if matches!(phase, "directional" | "directional-reopen") {
            let bytes = fs::read(root.join("assets").join(PLAYER_DOCUMENT)).map_err(|error| error.to_string())?;
            verify_directional(&bytes, &window)?;
            let digest = sha256(&bytes);
            for check in ["directional_ring", "directional_seam", "support_motion", "directional_feedback", "preview_unchanged"] {
                if window["checks"][check] != true { return Err(format!("二维混合缺少验收证据：{check}")); }
            }
            let shot = format!("controller-{phase}-seam.png");
            verify_image(work, &shot, &window["screenshots"][&shot])?;
            if phase == "directional" {
                if window["checks"]["directional_history"] != true || composition_digest.as_ref() == Some(&digest) {
                    return Err("二维确认、撤销重做或保存未完成".into());
                }
                verify_image(work, "controller-directional-dialog.png", &window["screenshots"]["controller-directional-dialog.png"])?;
                directional_digest = Some(digest);
            } else if directional_digest.as_ref() != Some(&digest) {
                return Err("新进程重开后二维规则文件发生变化".into());
            }
            continue;
        }
        if phase == "player" {
            for check in ["selection_preserves_playback", "stopped_selection", "playback_toggle", "playback_clock", "playback_colors",
                "exclusive_live_switch", "single_target_stop", "global_playback_toggle", "stable_preview_layout",
                "transition_filter_all", "transition_filter_source", "transition_filter_target_stable", "transition_filter_empty"] {
                if window["checks"][check] != true { return Err(format!("实际玩家点播缺少验收证据：{check}")); }
            }
            verify_image(work, "controller-player-stopped.png", &window["screenshots"]["controller-player-stopped.png"])?;
            verify_image(work, "controller-player-exclusive.png", &window["screenshots"]["controller-player-exclusive.png"])?;
            verify_image(work, "controller-transition-filter-target.png", &window["screenshots"]["controller-transition-filter-target.png"])?;
            let bytes = fs::read(root.join("assets").join(PLAYER_DOCUMENT)).map_err(|error| error.to_string())?;
            if player_digest.as_deref() != Some(sha256(&bytes).as_str()) { return Err("组合点播改变玩家夹具".into()); }
            continue;
        }
        if matches!(phase, "composition" | "composition-reopen") {
            for check in ["authored_modes", "saved", "custom", "linear_space", "rules_are_not_targets", "rule_priority",
                "ctrl_add_preserves_time", "member_stop", "primary_stop_preserves_member", "fixed_toolbars_while_scrolling", "state_restart",
                "active_mixing_feedback", "inactive_mixing_feedback", "mix_filter_all", "mix_filter_contains_empty", "mix_filter_contains_stable"] {
                if window["checks"][check] != true { return Err(format!("混合规则缺少验收证据：{check}")); }
            }
            let bytes = fs::read(root.join("assets").join(PLAYER_DOCUMENT)).map_err(|error| error.to_string())?;
            verify_composition(&bytes)?;
            let prefix = if phase == "composition-reopen" { "reopen-" } else { "" };
            let file = format!("controller-group-{prefix}filter-contains.png");
            verify_image(work, &file, &window["screenshots"][&file])?;
            let modes: &[usize] = if phase == "composition" { &[0, 1, 2, 3, 4] } else { &[3, 4] };
            for index in modes {
                let file = format!("controller-group-{prefix}{index}.png");
                verify_image(work, &file, &window["screenshots"][&file])?;
            }
            let file = format!("controller-group-{prefix}stopped.png");
            verify_image(work, &file, &window["screenshots"][&file])?;
            let digest = sha256(&bytes);
            if phase == "composition" {
                for check in ["split", "weighted", "additive"] {
                    if window["checks"][check] != true { return Err(format!("混合方案缺少验收证据：{check}")); }
                }
                verify_image(work, "controller-group-dialog.png", &window["screenshots"]["controller-group-dialog.png"])?;
                verify_image(work, "controller-group-custom-dialog.png", &window["screenshots"]["controller-group-custom-dialog.png"])?;
                verify_image(work, "controller-space-dialog.png", &window["screenshots"]["controller-space-dialog.png"])?;
                if player_digest.as_deref() == Some(digest.as_str()) { return Err("全局保存没有写入状态组".into()); }
                composition_digest = Some(digest);
            } else if composition_digest.as_deref() != Some(digest.as_str()) { return Err("重开播放改写了状态组文件".into()); }
            continue;
        }
        if phase == "edit" {
            for check in ["empty_new", "cancel_state", "atomic_confirmation", "global_history", "cancel_rule", "rule_before_target", "existing_targets_only", "wrapped_target_choices", "single_target_commit", "cancel_retarget", "uniform_toolbars", "global_save"] {
                if window["checks"][check] != true { return Err(format!("作者交互没有完成验收：{check}")); }
            }
            for name in ["controller-state-dialog.png", "controller-rule-dialog.png", "controller-target-dialog.png"] {
                verify_image(work, name, &window["screenshots"][name])?;
            }
        }
        if phase == "preview" {
            for check in ["active_transition_feedback", "completed_transition_feedback", "stopped_transition_feedback", "inactive_transition_feedback"] {
                if window["checks"][check] != true { return Err(format!("实时切换规则提示缺少验收证据：{check}")); }
            }
            if window["checks"]["stable_preview_layout"] != true {
                return Err("实时预览切换时的画布布局未通过逐帧验收".into());
            }
            verify_image(work, "controller-waiting.png", &window["screenshots"]["controller-waiting.png"])?;
            verify_image(work, "controller-transition-completed.png", &window["screenshots"]["controller-transition-completed.png"])?;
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
        let _attack = layer.states.iter().find(|state| state.name == "普通攻击").ok_or("落盘缺少第二个规则目标")?;
        if layer.states.len() != 4 || layer.initial != source.id || !definition.parameters.is_empty()
            || definition.preview_model.as_deref() != Some(PREVIEW_MODEL) {
            return Err("取消的新建草稿泄漏，或预览模型没有由原界面保存".into());
        }
        for state in [source, destination] {
            if !state.clip.as_ref().is_some_and(|clip| clip.path == PREVIEW_MODEL && clip.name == "FixtureMotion") {
                return Err(format!("状态 {} 没有保存本轮选择的真实动画", state.name));
            }
        }
        let edge = layer.transitions.iter().find(|edge| edge.from == source.id && edge.targets == [destination.id.clone()])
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
    proof["composition_sha256"] = json!(composition_digest);
    proof["directional_sha256"] = json!(directional_digest);
    proof["graph_sha256"] = json!(graph_digest);
    Ok(())
}
