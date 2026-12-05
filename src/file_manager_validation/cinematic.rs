//! 中性工程和两个独立的真实编辑器分别验证作者制作与重开，再从文件系统独立核对数据和截图。
use super::*;

pub(super) fn exercise(target: &Path, work: &Path, proof: &mut Value) -> Result<(), String> {
    let name = crate::native_validation::fixture_project_name("剧情演出验收");
    let root = crate::project_template::create_with_control(
        &work.join("project"),
        &name,
        &crate::project_template_root(),
        &BuildControl::default(),
    )?;
    let project = crate::project::open(&root)?;
    if project.root != work.join("project") || project.context.asset_roots != [root.join("assets")]
    {
        return Err("演出验收夹具归属无效".into());
    }
    for (filename, value) in [
        (OWNER, owner(&project, work)),
        (
            ".feathrise-native-validation-owner.json",
            json!({"schema":1,"purpose":"ordinary-author-boundary-validation","work_root":work}),
        ),
    ] {
        write_new(
            &work.join(filename),
            &serde_json::to_vec(&value).map_err(|e| e.to_string())?,
        )?;
    }
    write_new(
        &work.join(".cinematic-author-fixture"),
        b"cinematic-author-v1",
    )?;
    let clip = crate::native_validation::prepare_cinematic_workspace_fixture(&root, &name)?;
    let tree_probe = root.join("assets/scenes/M1-EMPTY/场景切换验收.cinematic.json");
    let probe = feathrise_cinematic::Cinematic::new("scene_tree_scope_probe", "场景切换验收");
    write_new(&tree_probe, &serde_json::to_vec(&probe).map_err(|e| e.to_string())?)?;
    let menu_probe_path = tree_probe.with_file_name("演出菜单验收.cinematic.json");
    let menu_probe = feathrise_cinematic::Cinematic::new("scene_tree_menu_probe", "演出菜单验收");
    write_new(&menu_probe_path, &serde_json::to_vec(&menu_probe).map_err(|e| e.to_string())?)?;
    // 预置一条不同的事件，使“打开规则页”与“定位新绑定”在真窗口中可区分。
    let existing_rule = json!({"id":"existing_watch","when":{"event":"quest.completed","target":"old_watch"},
        "actions":[{"request":"quest.start","target":"next_watch"}]});
    let rules_path = root.join("assets/project_rules.json");
    write_new(
        &rules_path,
        json!({"version":1,"variables":{},"rules":[existing_rule]})
            .to_string()
            .as_bytes(),
    )?;
    let mut command = Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
    for (key, _) in std::env::vars_os() {
        let name = key.to_string_lossy();
        if name.contains("_VALIDATION")
            || name.contains("_SMOKE_")
            || name.starts_with("FEATHRISE_WORKSPACE_")
        {
            command.env_remove(key);
        }
    }
    command
        .args(["--native-editor", "--project"])
        .arg(&root)
        .arg("--target-dir")
        .arg(target)
        .env(super::ENV, work);
    crate::native_validation::isolate_author_command(&mut command, work)?;
    let asset = root.join("assets").join(crate::native_validation::CLOSE_SCENE_MANIFEST_PATH)
        .with_file_name("交付验收.cinematic.json");
    for phase in ["edit", "reopen"] {
        command.env("FEATHRISE_CINEMATIC_AUTHOR_VALIDATION", phase);
        let child = build_process::run(
            &command,
            &BuildControl::default(),
            Some(Duration::from_secs(240)),
            tail,
        )?;
        write_new(
            &work.join(format!("cinematic-{phase}.log")),
            format!("{}\n{}", child.stdout, child.stderr).as_bytes(),
        )?;
        let window = read_json(&work.join(format!("cinematic-{phase}.json")))?;
        proof[phase] = window.clone();
        if child.exit_code != 0 || window["passed"] != true {
            return Err(format!("演出窗口 {phase} 未通过：{}", window["error"]));
        }
        let bytes = fs::read(&asset).map_err(|e| e.to_string())?;
        let f = feathrise_cinematic::Cinematic::from_slice(&bytes).map_err(|e| e.to_string())?;
        use feathrise_cinematic::SceneAnimationAction::{Play, Pause, Resume};
        if window["scene_animation_verified"] != true
            || !matches!(f.scene_animations.as_slice(), [track] if track.clip_id == clip
                && track.instance.is_none() && track.cues.len() == 3
                && track.cues.iter().zip([(0.5, Play), (1.25, Pause), (2.5, Resume)])
                    .all(|(cue, (time, action))| cue.time == time && cue.action == action))
        {
            return Err("独立回读的场景动画片段或播放、暂停、继续时刻不符".into());
        }
        let actor = f.actors.first().filter(|t| {
            t.target == "guard_point#0"
                && t.keys.len() == 1
                && t.clips.len() == 1
                && t.clips[0].name == "Walk"
        });
        if f.camera.len() != 2
            || f.camera[1].smooth
            || f.camera[0].pose.translation == f.camera[1].pose.translation
            || (f.camera[1].time - 4.).abs() > 0.02
            || proof["edit"]["captured_time"].as_f64().is_none_or(|time|
                (time - f64::from(f.camera[1].time)).abs() > 0.0001)
            || f.actors.len() != 1
            || actor.is_none()
            || f.objects.len() != 1
            || f.objects[0].target != "sword_rack"
            || f.objects[0].keys.len() != 1
            || f.dialogue.len() != 2
            || f.dialogue[0].time != 0.125
            || f.dialogue[0].text.as_deref() != Some("守卫接过剑")
            || f.dialogue[1].yarn.as_deref() != Some("GuardDelivery")
            || !f.dialogue[0].wait
        {
            return Err("独立回读的演出轨道属性与实际作者输入不一致".into());
        }
        let policy = json!({"repeat":f.repeat,"conditions":f.conditions,"on_finish":f.on_finish});
        if policy != json!({
            "repeat":{"once_per_quest":{"quest":"guard_delivery"}},
            "conditions":[
                {"kind":"quest","quest":"guard_delivery","status":"active","stage":1},
                {"kind":"has_item","item":"name:守印剑"},
                {"kind":"seen","cinematic":"unseal","seen":true}
            ],
            "on_finish":[
                {"kind":"set_variable","key":"gate_open","value":3.0},
                {"kind":"set_variable","key":"cinematic_done","value":true},
                {"kind":"set_variable","key":"sword_route","value":"guard"},
                {"kind":"quest_objective","quest":"guard_delivery","from":1,"to":2}
            ]
        }) {
            return Err("独立回读的播放次数、条件或收尾动作与可视输入不符".into());
        }
        let selected_id = proof["edit"]["saved_rule_from_form"]
            .as_str()
            .filter(|id| id.starts_with("play_"))
            .ok_or("窗口未记录显式保存的规则 ID")?;
        let file = read_json(&rules_path)?;
        let Some([old, added]) = file["rules"].as_array().map(Vec::as_slice) else {
            return Err("独立回读应包含原有规则和一条新绑定".into());
        };
        if old != &existing_rule
            || added["id"] != selected_id
            || added["when"] != json!({"event":"location.entered","target":"east_gate"})
            || added["actions"] != json!([{"request":"cinematic.play","target":f.id}])
        {
            return Err("工程规则回读与窗口选中的绑定或原有规则不一致".into());
        }
        let image =
            fs::read(work.join(format!("cinematic-{phase}.png"))).map_err(|e| e.to_string())?;
        if !image.starts_with(b"\x89PNG\r\n\x1a\n")
            || window["screenshot"]["sha256"] != sha256(&image)
        {
            return Err("演出时间轴窗口截图校验不符".into());
        }
        proof["asset_id"] = json!(f.id);
        proof["asset_sha256"] = json!(sha256(&bytes));
    }
    let settings = fs::read(work.join("cinematic-settings.png")).map_err(|e| e.to_string())?;
    let tree = fs::read(work.join("cinematic-tree.png")).map_err(|e| e.to_string())?;
    if proof["edit"]["scene_tree_screenshot"]["sha256"] != sha256(&tree)
        || !tree.starts_with(b"\x89PNG\r\n\x1a\n") || proof["reopen"]["scene_tree_reopen_verified"] != true
        || tree_probe.exists() || tree_probe.with_file_name("更名验收.cinematic.json").exists()
    {
        return Err("场景树新建显示、切换、外部文件刷新或双击重开的证据缺失".into());
    }
    let menu = fs::read(work.join("cinematic-properties-menu.png")).map_err(|e| e.to_string())?;
    if !menu.starts_with(b"\x89PNG\r\n\x1a\n")
        || proof["reopen"]["properties_menu_screenshot"]["sha256"] != sha256(&menu)
        || proof["reopen"]["properties_menu_verified"] != true
        || menu_probe_path.exists() || menu_probe_path.with_file_name("演出菜单改名.cinematic.json").exists()
    {
        return Err("剧情演出属性、右键菜单或文件事务的证据缺失".into());
    }
    if proof["edit"]["same_scene_layout_verified"] != true
        || proof["reopen"]["same_scene_layout_verified"] != true
        || proof["reopen"]["close_reopen_verified"] != true
    {
        return Err("原场景视口、底部时间轴、右侧属性或关闭重开的验收证据缺失".into());
    }
    if proof["reopen"]["storyboard_thumbnails_verified"] != true
        || proof["reopen"]["camera_retime_verified"] != true
    {
        return Err("镜头缩略图或拖动切点与公共撤销的验收证据缺失".into());
    }
    if proof["edit"]["draft_save_blocked"] != true
        || proof["edit"]["saved_camera_playback_verified"] != true
        || proof["edit"]["shared_viewport_verified"] != true
        || proof["edit"]["preview_camera_navigation_locked"] != true
    {
        return Err("草稿保护、保存后直接试播、自由构图或镜头试播的验收证据缺失".into());
    }
    if proof["edit"]["policy_input_checked"] != true
        || proof["edit"]["policy_screenshot"]["sha256"] != sha256(&settings)
        || !settings.starts_with(b"\x89PNG\r\n\x1a\n")
    {
        return Err("演出设置的真实操作或截图证据缺失".into());
    }
    let export = fs::read(work.join("cinematic-export.png")).map_err(|e| e.to_string())?;
    let export_failure = fs::read(work.join("cinematic-export-failure.png")).map_err(|e| e.to_string())?;
    if proof["reopen"]["export_input_checked"] != true
        || proof["reopen"]["export_screenshot"]["sha256"] != sha256(&export)
        || !export.starts_with(b"\x89PNG\r\n\x1a\n")
        || proof["reopen"]["export_failure_verified"] != true
        || proof["reopen"]["export_failure_screenshot"]["sha256"] != sha256(&export_failure)
        || !export_failure.starts_with(b"\x89PNG\r\n\x1a\n")
        || root.join("交付验收.mp4").exists()
    {
        return Err("视频面板截图、输入校验或失败后输出保护不符".into());
    }
    proof["disk_reread_verified"] = json!(true);
    Ok(())
}
