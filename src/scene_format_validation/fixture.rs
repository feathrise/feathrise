//! 在独占工作根创建生产空模板，协调两次作者进程与一次真实交付包启动。

use super::{
    CHILD, COPY, COPY_ENV, CUBE_ENV, ENV, OWNER, PARENT, PURPOSE, WINDOW_REPORT, copy_only,
    create_dir, cube, cube_only, read_json, write_json_new, write_new,
};
use crate::{
    build_process::{self, BuildControl},
    project::Project,
};
use feathrise_scene_content::{
    SCENE_CATALOG_ASSET_PATH, SCENE_MANIFEST_FILE_NAME, SCENE_SCHEMA_VERSION, SCENE_STARTUP_FILE_NAME,
    SceneCatalogAsset, SceneCatalogEntry, SceneId, SceneManifestAsset, ScenePlacementAssetTarget,
    ScenePlacementRecord, ScenePlacementsAsset, SceneStartup,
};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

pub(super) struct ScenePair {
    pub parent: SceneId,
    pub child: SceneId,
}

#[derive(serde::Serialize, PartialEq)]
pub(super) struct SavedCube {
    pub scene: SceneId,
    pub record: ScenePlacementRecord,
    file: PathBuf,
}

pub(crate) fn run(target: PathBuf, report: PathBuf) -> Result<(), String> {
    if !report.is_absolute() || report.exists() {
        return Err("场景格式验收报告必须为本轮新的绝对路径".into());
    }
    fs::create_dir_all(report.parent().ok_or("报告缺少父目录")?)
        .map_err(|error| error.to_string())?;
    let work = report.with_extension("work");
    create_dir(&work)?;
    let work = work.canonicalize().map_err(|error| error.to_string())?;
    let mut proof = json!({"schema":1,"purpose":PURPOSE,"work":work,"os_input_verified":false});
    let result = exercise(&work, &target, &mut proof);
    proof["passed"] = json!(result.is_ok());
    proof["error"] = json!(result.as_ref().err());
    write_json_new(&report, &proof)?;
    result
}

fn exercise(work: &Path, target: &Path, proof: &mut Value) -> Result<(), String> {
    if super::delete_only() && cube_only() {
        return Err("直接删除与立方体专项不能同时启动".into());
    }
    let root = crate::project_template::create_with_control(
        &work.join("project"),
        &std::env::var("FEATHRISE_VALIDATION_PROJECT_NAME").unwrap_or_else(|_| "场景格式验收".into()),
        &crate::project_template_root(),
        &BuildControl::default(),
    )?;
    let project = crate::project::open(&root)?;
    if project.root != work.join("project") {
        return Err("新建工程返回路径不属于本轮独占根".into());
    }
    verify_empty(&project)?;
    let mut launch = json!({"format":1,"mode":"saved_world","profile":"debug","backend":"cargo"});
    if cube_only() {
        // 立方体和碰撞专项都要展开网格、点选图元，夹具从完整树开始。
        launch["scene_tree"] = json!({"compact":false});
    } else if !super::delete_only() {
        enable_runtime_validation(&project)?;
    }
    write_json_new(&project.context.ensure_launch_settings_file()?, &launch)?;
    write_json_new(
        &project.root.join(OWNER),
        &json!({"schema":1,"purpose":PURPOSE,"project_id":project.id,"project_root":project.root,"work":work}),
    )?;
    proof["project"] = json!(project.root);
    if cube_only() {
        return exercise_cube(work, target, &project, proof);
    }
    if super::delete_only() {
        proof["scope"] = json!("editor-3d-close-and-delete-copy");
    } else if copy_only() {
        proof["scope"] = json!("editor-3d-independent-scene-copy");
    }
    proof["author"] = run_editor(work, target, &project, "author", 600).or_else(|error| {
        if let Ok(window) = read_json(&work.join("author").join(WINDOW_REPORT)) {
            proof["author"] = window;
        }
        Err(error)
    })?;
    if super::delete_only() {
        // 本轮只验关闭副本与删除，退出后用磁盘实物复核目录，不启动导出和试玩。
        let assets = &project.context.asset_roots[0];
        let author = &proof["author"];
        let source = serde_json::from_value(author["copy"]["source"].clone()).map_err(|e| e.to_string())?;
        let after = deletion_snapshot(assets, &source, None)?;
        let before = &author["before"];
        let removed = assets.join(before["copy"]["folder"].as_str().ok_or("删除前缺少副本目录")?);
        if before["copy"]["id"] != author["copy"]["destination"]
            || before["source"] != after["source"] || before["files"] != after["files"]
            || !matches!(fs::symlink_metadata(&removed), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
        {
            return Err("直接删除后源场景登记或文件改变，或副本目录仍在".into());
        }
        proof["disk"] = after;
        return Ok(());
    }
    let (scenes, saved) = verify_saved(&project)?;
    if proof["author"]["startup_save_completed"] != true
        || proof["author"]["child_save_sequence"].as_u64().unwrap_or(0) == 0
        || proof["author"]["parent_save_sequence"]
            .as_u64()
            .unwrap_or(0)
            == 0
        || copy_only() && proof["author"]["copy_save_sequence"].as_u64().unwrap_or(0) == 0
    {
        return Err("真实作者窗口缺少创建后内容与启动场景的保存回执".into());
    }
    proof["disk"] = saved.clone();
    proof["reopen"] = run_editor(work, target, &project, "reopen", 3300)?;
    let preview_result = &proof["reopen"]["preview"];
    let preview_verified = if copy_only() {
        preview_result["snapshot_adopted"] == true
    } else {
        preview_result["playing"] == true
    };
    if proof["reopen"]["pid"] == proof["author"]["pid"]
        || proof["reopen"]["parent_scene_id"] != json!(scenes.parent)
        || proof["reopen"]["child_scene_id"] != json!(scenes.child)
        || preview_result["scene_id"] != json!(scenes.parent)
        || !preview_verified
        || verify_saved(&project)?.1 != saved
    {
        return Err("重开或预览未核对同一份已保存的场景身份".into());
    }
    proof["delivery"] = run_delivery(work, &project, &scenes, &proof["reopen"]["export"])?;
    Ok(())
}

fn exercise_cube(work: &Path, target: &Path, project: &Project, proof: &mut Value) -> Result<(), String> {
    proof["scope"] = json!(if super::collision_probe() { "editor-3d-named-collision-layers" } else { "editor-3d-plain-cube-save-wireframe" });
    let author = run_editor(work, target, project, "author", 135);
    let disk = verify_saved_cube(project);
    // 原始版本失败时依然对照磁盘和作者草稿，让报告区分写盘问题、空接管及实体被隐藏。
    match &disk {
        Ok(saved) => proof["disk"] = json!(saved),
        Err(error) => proof["disk_error"] = json!(error),
    }
    proof["author"] = author.or_else(|error| {
        if let Ok(window) = read_json(&work.join("author").join(WINDOW_REPORT)) {
            proof["author"] = window;
        }
        Err(error)
    })?;
    let disk = disk?;
    if proof["author"]["cuboid"]["after"]["draft_record"] != json!(disk.record)
        || proof["author"]["cuboid"]["after"]["scene_id"] != json!(disk.scene)
        || proof["author"]["cuboid"]["save_sequence"].as_u64().unwrap_or(0) == 0
    {
        return Err("实际保存回执、热接管和磁盘立方体身份不一致".into());
    }
    proof["reopen"] = run_editor(work, target, project, "reopen", 135).or_else(|error| {
        if let Ok(window) = read_json(&work.join("reopen").join(WINDOW_REPORT)) {
            proof["reopen"] = window;
        }
        Err(error)
    })?;
    if proof["author"]["pid"] == proof["reopen"]["pid"]
        || proof["reopen"]["cuboid"]["reopened"]["draft_record"] != json!(disk.record)
        || verify_saved_cube(project)? != disk
    {
        return Err("同一工程重开后立方体身份或落盘记录发生改变".into());
    }
    Ok(())
}

fn enable_runtime_validation(project: &Project) -> Result<(), String> {
    // 仅本轮自建项目附带游戏端截图探针。正常模板和用户项目的 features 无需改动。
    let text = fs::read_to_string(&project.manifest).map_err(|error| error.to_string())?;
    let mut manifest = toml::from_str::<toml::Value>(&text).map_err(|error| error.to_string())?;
    let features = manifest
        .get_mut("dependencies")
        .and_then(|table| table.get_mut("feathrise_runtime"))
        .and_then(|sdk| sdk.get_mut("features"))
        .and_then(toml::Value::as_array_mut)
        .ok_or("正式空模板缺少 SDK 特性表")?;
    if !features
        .iter()
        .any(|feature| feature.as_str() == Some("validation"))
    {
        features.push(toml::Value::String("validation".into()));
    }
    fs::write(
        &project.manifest,
        toml::to_string(&manifest).map_err(|error| error.to_string())?,
    )
    .map_err(|error| error.to_string())
}

pub(super) fn verify_empty(project: &Project) -> Result<(), String> {
    let assets = project
        .context
        .asset_roots
        .first()
        .ok_or("验收工程缺少资产根")?;
    let catalog: SceneCatalogAsset = read_asset(&assets.join(SCENE_CATALOG_ASSET_PATH))?;
    if catalog.schema_version != SCENE_SCHEMA_VERSION
        || !catalog.scenes.is_empty()
        || project.root.join(SCENE_STARTUP_FILE_NAME).exists()
    {
        return Err("场景格式验收必须从无场景和启动选择的正式空模板开始".into());
    }
    Ok(())
}

fn read_asset<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, String> {
    serde_json::from_value(read_json(path)?)
        .map_err(|error| format!("读取场景文件 {} 失败：{error}", path.display()))
}

/// 关闭前在后台冻结原图，作者退出后从磁盘重算。大场景也只逐文件流式读取。
pub(super) fn deletion_snapshot(assets: &Path, source: &SceneId, copy: Option<&SceneId>) -> Result<Value, String> {
    use std::os::windows::fs::MetadataExt;

    let catalog: SceneCatalogAsset = read_asset(&assets.join(SCENE_CATALOG_ASSET_PATH))?;
    let entry = |id: &SceneId| -> Result<&SceneCatalogEntry, String> {
        let entry = catalog.scenes.iter().find(|entry| &entry.id == id).ok_or("本轮场景未登记")?;
        entry.validate_asset_paths()?;
        let directory = assets.join(&entry.folder);
        if directory.parent() != Some(assets.join("scenes").as_path())
            || directory.canonicalize().map_err(|e| e.to_string())? != directory
            || !assets.join(entry.manifest_path()).is_file() || !assets.join(entry.placements_path()).is_file()
        {
            return Err(format!("场景 {id} 未在本轮工程内完整落盘"));
        }
        Ok(entry)
    };
    let source = entry(source)?;
    let copy = copy.map(entry).transpose()?;
    if catalog.schema_version != SCENE_SCHEMA_VERSION || catalog.scenes.len() != 1 + copy.is_some() as usize
        || copy.is_some_and(|c| c.id == source.id || c.folder.eq_ignore_ascii_case(&source.folder))
    {
        return Err("直接删除专项的原图、副本身份或目录范围不符".into());
    }
    let root = assets.join(&source.folder);
    let mut pending = vec![root.clone()];
    let mut files = std::collections::BTreeMap::new();
    let control = BuildControl::default();
    while let Some(dir) = pending.pop() {
        for item in fs::read_dir(dir).map_err(|e| e.to_string())? {
            let item = item.map_err(|e| e.to_string())?;
            let meta = item.metadata().map_err(|e| e.to_string())?;
            let path = item.path();
            if meta.file_attributes() & 0x400 != 0 {
                return Err("原图私有目录含重解析点".into());
            } else if meta.is_dir() {
                pending.push(path);
            } else {
                let name = path.strip_prefix(&root).map_err(|e| e.to_string())?.to_owned();
                files.insert(name, crate::build_artifacts::hash_file(&path, &control)?);
            }
        }
    }
    Ok(json!({"source":source, "copy":copy, "files":files}))
}

fn find_scene<'a>(
    catalog: &'a SceneCatalogAsset,
    name: &str,
) -> Result<&'a SceneCatalogEntry, String> {
    let entry = catalog
        .scenes
        .iter()
        .find(|entry| entry.display_name == name)
        .ok_or_else(|| format!("正式目录缺少{name}"))?;
    if entry.folder != format!("scenes/{name}") {
        return Err(format!("正式目录将{name}指向了错误的资产目录"));
    }
    Ok(entry)
}

pub(super) fn verify_saved_cube(project: &Project) -> Result<SavedCube, String> {
    let assets = project.context.asset_roots.first().ok_or("验收工程缺少资产根")?;
    let catalog: SceneCatalogAsset = read_asset(&assets.join(SCENE_CATALOG_ASSET_PATH))?;
    if catalog.schema_version != SCENE_SCHEMA_VERSION || catalog.scenes.len() != 1 {
        return Err("立方体保存验收必须只包含由真实表单创建的一个空场景".into());
    }
    let entry = find_scene(&catalog, CHILD)?;
    let file = assets.join(entry.placements_path());
    let bytes = fs::read(&file).map_err(|error| format!("读取 {} 失败：{error}", file.display()))?;
    let placements = feathrise_scene_content::read_scene_placements(&bytes, &entry.placements_path())?;
    let [record] = <[_; 1]>::try_from(placements.placements)
        .map_err(|_| "落盘场景不是恰好一件立方体")?;
    if placements.scene_id != entry.id || placements.schema_version != SCENE_SCHEMA_VERSION
        || record.asset_target != ScenePlacementAssetTarget::DEFAULT_CUBOID || record.editor.hidden
        || record.translation != [0.0; 3]
    {
        return Err("落盘场景没有同身份的可见普通未细分立方体".into());
    }
    if super::collision_probe() {
        let table: feathrise_scene_content::CollisionCatalog = read_asset(&assets.join(feathrise_scene_content::COLLISION_CATALOG_PATH))?;
        if table.layer(record.collision_layer).is_none_or(|l| l.name != super::collisions::NAME) || record.collision_layer.is_world() {
            return Err("落盘 GLB 的碰撞层未指向工程配置中的新名称".into());
        }
    }
    Ok(SavedCube { scene: entry.id.clone(), record, file })
}

pub(super) fn verify_saved(project: &Project) -> Result<(ScenePair, Value), String> {
    let assets = project
        .context
        .asset_roots
        .first()
        .ok_or("验收工程缺少资产根")?;
    let catalog: SceneCatalogAsset = read_asset(&assets.join(SCENE_CATALOG_ASSET_PATH))?;
    let copied = copy_only();
    let expected_count = 2 + usize::from(copied);
    if catalog.schema_version != SCENE_SCHEMA_VERSION || catalog.scenes.len() != expected_count {
        return Err(format!("落盘场景目录应包含本轮创建的 {expected_count} 个场景"));
    }
    let parent = find_scene(&catalog, PARENT)?;
    let source = find_scene(&catalog, CHILD)?;
    let child = if copied { find_scene(&catalog, COPY)? } else { source };
    if catalog
        .scenes
        .first()
        .is_none_or(|entry| entry.id != source.id || !entry.published)
    {
        return Err("启动验证需要与目录默认首项不同的显式父场景选择".into());
    }
    let parent_doc: SceneManifestAsset =
        read_asset(&assets.join(&parent.folder).join(SCENE_MANIFEST_FILE_NAME))?;
    let child_doc: SceneManifestAsset =
        read_asset(&assets.join(&child.folder).join(SCENE_MANIFEST_FILE_NAME))?;
    let placements_path = child.placements_path();
    let child_objects = feathrise_scene_content::read_scene_placements(
        &fs::read(assets.join(&placements_path)).map_err(|error| error.to_string())?,
        &placements_path,
    )?;
    if parent_doc.id != parent.id
        || child_doc.id != child.id
        || child_objects.scene_id != child.id
        || parent_doc.schema_version != SCENE_SCHEMA_VERSION
        || child_doc.schema_version != SCENE_SCHEMA_VERSION
        || child_objects.schema_version != SCENE_SCHEMA_VERSION
        || !child.placements_glb
        || !parent.placements_glb
        || child_objects.placements.len() != 1 + usize::from(copied)
        || parent_doc.subscenes.len() != 1
        || parent_doc.subscenes[0].source_scene_id != child.id
        || !child_doc.subscenes.is_empty()
    {
        return Err("落盘清单、子场景引用或源场景立方体的身份不一致".into());
    }
    let startup: SceneStartup = read_asset(&project.root.join(SCENE_STARTUP_FILE_NAME))?;
    startup.validate(&project.id)?;
    if startup.selected() != Some(parent.id.as_str()) {
        return Err("正式启动设置没有保存本轮选中的父场景".into());
    }
    let pair = ScenePair {
        parent: parent.id.clone(),
        child: child.id.clone(),
    };
    let copy_evidence = copied.then(|| verify_independent_copy(assets, source, child, &child_doc, &child_objects)).transpose()?;
    let mut proof = json!({"catalog":catalog,"parent":parent_doc,"child":child_doc,"child_placements":child_objects,"startup":startup});
    if let Some(evidence) = copy_evidence {
        proof["copy"] = evidence;
    }
    Ok((pair, proof))
}

fn verify_independent_copy(
    assets: &Path,
    source: &SceneCatalogEntry,
    child: &SceneCatalogEntry,
    child_doc: &SceneManifestAsset,
    child_objects: &ScenePlacementsAsset,
) -> Result<Value, String> {
    let source_doc: SceneManifestAsset = read_asset(&assets.join(source.manifest_path()))?;
    let source_path = source.placements_path();
    let source_objects = feathrise_scene_content::read_scene_placements(
        &fs::read(assets.join(&source_path)).map_err(|error| error.to_string())?,
        &source_path,
    )?;
    let [source_cube] = source_objects.placements.as_slice() else {
        return Err("修改副本后，源场景应仍只有最初保存的一件立方体".into());
    };
    let is_cube_at = |record: &ScenePlacementRecord, translation| {
        record.asset_target == ScenePlacementAssetTarget::DEFAULT_CUBOID
            && !record.editor.hidden
            && record.translation == translation
    };
    // 副本必须继承同一个场景内对象身份。第二件立方体应只出现在副本的正式 GLB 中。
    if source.id == child.id
        || source_doc.id != source.id
        || source_objects.scene_id != source.id
        || source_doc.schema_version != SCENE_SCHEMA_VERSION
        || source_objects.schema_version != SCENE_SCHEMA_VERSION
        || !source.placements_glb
        || !source_doc.subscenes.is_empty()
        || source_doc.asset_roots.first() != Some(&source.folder)
        || child_doc.asset_roots.first() != Some(&child.folder)
        || !is_cube_at(source_cube, [0.0, 1.0, 0.0])
        || !child_objects.placements.contains(source_cube)
        || !child_objects.placements.iter().any(|record| {
            record.id != source_cube.id && is_cube_at(record, [3.0, 1.0, 0.0])
        })
    {
        return Err("场景副本的归属、继承立方体或独立保存结果与源场景不符".into());
    }
    Ok(json!({"source":source_doc,"source_glb":source_path,"source_placements":source_objects,"copy_glb":child.placements_path()}))
}

fn run_editor(
    work: &Path,
    target: &Path,
    project: &Project,
    mode: &str,
    seconds: u64,
) -> Result<Value, String> {
    let directory = work.join(mode);
    create_dir(&directory)?;
    let mut command = Command::new(std::env::current_exe().map_err(|error| error.to_string())?);
    clear_other_validation(&mut command);
    command
        .args(["--native-editor", "--project"])
        .arg(&project.root)
        .arg("--target-dir")
        .arg(target)
        .env(ENV, mode);
    if super::collision_probe() {
        command.env("FEATHRISE_COLLISION_LAYERS_VALIDATION", "1");
    }
    if cube_only() {
        command.env(CUBE_ENV, "1");
    } else if super::delete_only() {
        command.env(super::DELETE_ENV, "1");
    } else if copy_only() {
        command.env(COPY_ENV, "1");
    }
    crate::native_validation::isolate_author_command(&mut command, &directory)?;
    println!(
        "FEATHRISE_SCENE_FORMAT_VALIDATION stage={mode} project={}",
        project.root.display()
    );
    let process = build_process::run(
        &command,
        &BuildControl::default(),
        Some(Duration::from_secs(seconds)),
        tail,
    )?;
    write_new(
        &directory.join("process.log"),
        format!("{}\n{}", process.stdout, process.stderr).as_bytes(),
    )?;
    let window = read_json(&directory.join(WINDOW_REPORT))?;
    if process.exit_code != 0 || window["passed"] != true {
        return Err(format!(
            "真实作者窗口 {mode} 失败，退出码 {}：{}",
            process.exit_code, window["error"]
        ));
    }
    if cube_only() {
        let names: &[_] = if mode == "author" { &[cube::BEFORE, cube::AFTER] } else { &[cube::REOPENED] };
        for &name in names {
            verify_png(&directory.join(format!("{name}.png")), &window["cuboid"][name])?;
        }
    } else if super::delete_only() {
        for name in ["delete-copy", "delete-confirm", "delete-result"] {
            let path = directory.join(format!("{name}.png"));
            let capture = &window[name];
            verify_png(&path, capture)?;
            if capture["path"] != json!(path)
                || capture["png_sha256"] != crate::build_artifacts::hash_file(&path, &BuildControl::default())?.0
            {
                return Err(format!("本轮截图 {name} 路径或内容已改变"));
            }
        }
    } else {
        verify_png(&directory.join("scene-tree.png"), &window["screenshot"])?;
    }
    Ok(window)
}

fn run_delivery(
    work: &Path,
    project: &Project,
    scenes: &ScenePair,
    receipt: &Value,
) -> Result<Value, String> {
    let delivery = crate::project_export::validation::verify_delivery(
        project, &work.join("delivery"), receipt,
    )?;
    let package = delivery.directory;
    let executable = delivery.executable;
    let assets = project.context.asset_roots.first().ok_or("验收工程缺少资产根")?;
    let assets_relative = assets.strip_prefix(&project.root).map_err(|error| error.to_string())?;
    let catalog: SceneCatalogAsset = read_asset(&assets.join(SCENE_CATALOG_ASSET_PATH))?;
    let mut files = vec![
        PathBuf::from(SCENE_STARTUP_FILE_NAME),
        assets_relative.join(SCENE_CATALOG_ASSET_PATH),
    ];
    // 场景 ID 与文件夹名称独立，交付包也按正式目录路径核对原版、副本和父场景。
    for entry in &catalog.scenes {
        files.push(assets_relative.join(entry.manifest_path()));
        files.push(assets_relative.join(entry.placements_path()));
    }
    for relative in &files {
        if fs::read(project.root.join(relative)).map_err(|error| error.to_string())?
            != fs::read(package.join(relative)).map_err(|error| error.to_string())?
        {
            return Err(format!(
                "导出文件{}与场景保存后的原始字节不同",
                relative.display()
            ));
        }
    }
    let output = work.join("delivered-run");
    create_dir(&output)?;
    let mut command = Command::new(&executable);
    clear_other_validation(&mut command);
    command
        .env_remove("EDITOR_SAVED_PLAY")
        .env_remove("EDITOR_SAVED_PLAY_SCENE");
    // 从交付包之外的目录启动；应用需用包内描述与启动文件解析自身场景。
    command
        .current_dir(&output)
        .env("NEW_EDITOR_GAME_SMOKE_DIR", &output)
        .env("NEW_EDITOR_GAME_SMOKE_SECONDS", "180");
    println!(
        "FEATHRISE_SCENE_FORMAT_VALIDATION stage=delivery program={}",
        executable.display()
    );
    let process = build_process::run(
        &command,
        &BuildControl::default(),
        Some(Duration::from_secs(240)),
        tail,
    )?;
    write_new(
        &output.join("process.log"),
        format!("{}\n{}", process.stdout, process.stderr).as_bytes(),
    )?;
    let game = read_json(&output.join("game.json"))?;
    if process.exit_code != 0
        || game["passed"] != true
        || game["scene_id"] != json!(scenes.parent)
        || game["source"]["project_root"] != json!(package)
        || game["runtime"]["phase"] != "Ready"
        || !game["subscene_instances"]
            .as_array()
            .is_some_and(|instances| {
                instances.len() == 1
                    && instances[0]["source_scene_id"] == json!(scenes.child)
                    && instances[0]["active"] == true
            })
    {
        return Err(format!(
            "交付包未从包内启动设置进入父场景：{}",
            game["reason"]
        ));
    }
    crate::native_validation::verify_scene_view(&game)?;
    verify_png(&output.join("game.png"), &game["capture"])?;
    Ok(
        json!({"executable":executable,"bytes_verified":files,"runtime":game,"screenshot":output.join("game.png")}),
    )
}

fn verify_png(path: &Path, capture: &Value) -> Result<(), String> {
    let mut header = [0_u8; 24];
    File::open(path)
        .and_then(|mut file| file.read_exact(&mut header))
        .map_err(|error| error.to_string())?;
    let width = u32::from_be_bytes(header[16..20].try_into().unwrap());
    let height = u32::from_be_bytes(header[20..24].try_into().unwrap());
    if &header[..8] != b"\x89PNG\r\n\x1a\n"
        || &header[12..16] != b"IHDR"
        || width < 320
        || height < 240
        || capture["source"] != "Bevy ScreenshotCaptured"
        || capture["width"] != width
        || capture["height"] != height
        || capture["sha256"]
            .as_str()
            .is_none_or(|hash| hash.len() != 64)
    {
        return Err(format!("GPU回执与截图 {} 不一致", path.display()));
    }
    Ok(())
}

fn clear_other_validation(command: &mut Command) {
    for (key, _) in std::env::vars_os() {
        let text = key.to_string_lossy();
        if text.starts_with("NEW_EDITOR_")
            || text.starts_with("FEATHRISE_EMBEDDED_")
            || text.starts_with("FEATHRISE_WORKSPACE_")
            || text.contains("_VALIDATION")
            || text.contains("_SMOKE_")
            || text.starts_with("FEATHRISE_EXPORT_")
            || text.starts_with("FEATHRISE_CODE_ITERATION_")
        {
            command.env_remove(key);
        }
    }
}

fn tail(mut file: File) -> Result<String, String> {
    let size = file.metadata().map_err(|error| error.to_string())?.len();
    file.seek(SeekFrom::Start(size.saturating_sub(256 * 1024)))
        .map_err(|error| error.to_string())?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}
