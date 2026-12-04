//! 草本与模型预设共用独占工程、窗口归属、目录回读与重开流程。
use super::*;
use feathrise_scene_content::{VegetationPresetCatalogAsset, VegetationPresetRuntime, VEGETATION_PRESET_CATALOG_ASSET_PATH};

pub(super) const SCENARIO: &str = "FEATHRISE_GRASS_PRESET_VALIDATION";
pub(super) const MESH_SCENARIO: &str = "FEATHRISE_MESH_PRESET_VALIDATION";
const WINDOW: &str = "FEATHRISE_GRASS_PRESET_VALIDATION_DIR";
const REOPEN: &str = "FEATHRISE_GRASS_PRESET_VALIDATION_REOPEN";
const OWNER: &str = ".grass-preset-owner";

pub(super) fn run(work: &Path, repository: &Path, target: &Path, control: &BuildControl, steps: &mut Vec<Value>, mesh: bool) -> Result<(), String> {
    let name = fixture_project_name(if mesh { "模型预设编辑验收" } else { "草预设编辑验收" });
    let root = project_template::create_with_control(&work.join("project"), &name, repository, control)?;
    fixture::prepare(&root, &name)?;
    author_tools::prepare(&root)?;
    let assets = root.join("assets");
    let catalog_path = assets.join(VEGETATION_PRESET_CATALOG_ASSET_PATH);
    let source = mesh.then(|| std::env::var_os("FEATHRISE_MESH_PRESET_FIXTURE_ASSETS")).flatten().map(PathBuf::from);
    let mut catalog: VegetationPresetCatalogAsset = if let Some(base) = &source {
        serde_json::from_slice(&fs::read(base.join(VEGETATION_PRESET_CATALOG_ASSET_PATH)).map_err(|e| e.to_string())?)
    } else {
        serde_json::from_str(include_str!("../crates/feathrise_editor_scene/tests/fixtures/vegetation_presets.vegetation_presets.json"))
    }.map_err(|e| e.to_string())?;
    catalog.presets.retain(|p| p.id == if mesh { "hn01_tree" } else { "hn01_ordinary_grass" });
    let preset = catalog.presets.first_mut().ok_or("验收目录缺少目标预设")?;
    preset.notes.get_or_insert_with(|| "验收夹具：检查逐档预览".into());
    match &mut preset.runtime {
        VegetationPresetRuntime::Blade { lods, .. } => {
            preset.author_asset_path = "scene/验收/Blade叶片.glb".into();
            fs::copy(assets.join("scene/验收/Blade叶片.glb"), assets.join("scene/验收/Blade中档.glb")).map_err(|e| e.to_string())?;
            for (i,lod) in lods.iter_mut().enumerate() {
                let file = if i == 1 { "Blade中档" } else { "Blade叶片" };
                lod.mesh_path = format!("scene/验收/{file}.glb#Mesh0/Primitive0");
            }
        }
        VegetationPresetRuntime::Mesh { lods, .. } => {
            if let Some(base) = source {
                // 可选的实物样本只读。把目录中实际引用的自包含 GLB 复制到本轮独占工程。
                let paths = lods.iter().flat_map(|l| &l.parts).flat_map(|p| [&p.mesh_path, &p.material_path])
                    .filter_map(|p| p.split_once('#').map(|(path,_)| Path::new(path))).collect::<std::collections::BTreeSet<_>>();
                for path in paths {
                    if !path.components().all(|p| matches!(p, std::path::Component::Normal(_))) || path.extension().and_then(|v| v.to_str()) != Some("glb") {
                        return Err(format!("验收样本需要资产根内的 GLB：{}", path.display()));
                    }
                    let destination = assets.join(path);
                    fs::create_dir_all(destination.parent().unwrap()).map_err(|e| e.to_string())?;
                    fs::copy(base.join(path), destination).map_err(|e| e.to_string())?;
                }
            } else {
                // 公开源码自带双图元和跨文件材质。末档取一个部件，与近档的两个部件区分。
                fixture::write_material_slots(&assets)?;
                preset.author_asset_path = "scene/material-slots.glb".into();
                preset.label = "模型植被验收".into();
                for (i,lod) in lods.iter_mut().enumerate() {
                    if i == 3 { lod.parts.truncate(1); }
                    for (j,part) in lod.parts.iter_mut().enumerate() {
                        part.mesh_path = format!("scene/material-slots.glb#Mesh0/Primitive{j}");
                        part.material_path = if i == 0 && j == 0 { "scene/animation.glb#Material0".into() } else { format!("scene/material-slots.glb#Material{j}/std") };
                        part.transform.translation[0] = j as f32 * 0.4;
                        if j == 0 {
                            part.material_overrides.double_sided = Some(true);
                            part.material_overrides.alpha_mode = Some(feathrise_scene_content::MeshPresetAlphaMode::Mask { cutoff: 0.4 });
                        } else {
                            part.transform.yaw_degrees = 28.0;
                            part.transform.scale = [1.2, 0.9, 1.0];
                        }
                    }
                }
                lods[0].end = [75.0, 90.0];
            }
        }
    }
    fs::create_dir_all(catalog_path.parent().ok_or("夹具缺少目录")?).map_err(|e| e.to_string())?;
    fs::write(&catalog_path, serde_json::to_vec_pretty(&catalog).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    fs::write(work.join(OWNER), name.as_bytes()).map_err(|e| e.to_string())?;
    run_window(work, &root, target, control, steps, false, mesh)?;
    // 父进程从首窗回执取实际副本 ID，以原始夹具独立构造预期值，逐字段核对源项与副本。
    let duplicate = std::env::var(feathrise_editor_scene::standalone::COPY_PRESET_VALIDATION).as_deref() == Ok("1");
    let mut expected = catalog.presets[0].clone();
    if duplicate {
        let id = steps.last().and_then(|step| step["receipt"]["checks"]["copy_id"].as_str()).ok_or("首窗缺少实际副本 ID")?;
        if id == expected.id { return Err("副本复用了源预设身份".into()); }
        expected.id = id.into();
        expected.output_id = id.into();
        expected.aliases.clear();
        expected.runtime_layer_id = None;
        expected.prototype_id = None;
        expected.label.push_str(" 副本");
    }
    match &mut expected.runtime {
        VegetationPresetRuntime::Blade { lods, .. } => lods[1].outer_radius = 7.0,
        VegetationPresetRuntime::Mesh { lods, .. } => lods[0].end[0] = 74.0,
    }
    if duplicate { catalog.presets.push(expected); } else { catalog.presets[0] = expected; }
    let saved: VegetationPresetCatalogAsset = serde_json::from_slice(&fs::read(catalog_path).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    if saved.presets != catalog.presets { return Err("落盘目录与源预设及本轮编辑的预期不一致".into()); }
    steps.push(if mesh { json!({"stage":"mesh_preset_disk","passed":true,"fade_start_m":74}) }
        else { json!({"stage":"grass_preset_disk","passed":true,"outer_radius_m":7}) });
    run_window(work, &root, target, control, steps, true, mesh)
}

fn run_window(work: &Path, root: &Path, target: &Path, control: &BuildControl, steps: &mut Vec<Value>, reopen: bool, mesh: bool) -> Result<(), String> {
    let kind = if mesh { "mesh" } else { "grass" };
    let label = if reopen { "reopen" } else { "window" };
    let output = work.join(label);
    fs::create_dir(&output).map_err(|e| e.to_string())?;
    let mut child = Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
    child.args(["--native-editor", "--project"]).arg(root).arg("--target-dir").arg(target)
        .env_remove(SCENARIO).env(MESH_SCENARIO, if mesh { "1" } else { "0" })
        .env(WINDOW, &output).env(REOPEN, if reopen { "1" } else { "0" });
    isolate_author_command(&mut child, &output)?;
    let result = build_process::run(&child, control, Some(Duration::from_secs(105)), tail)?;
    fs::write(work.join(format!("{kind}-preset-{label}.log")), format!("{}\n{}", result.stdout, result.stderr)).map_err(|e| e.to_string())?;
    let receipt: Value = serde_json::from_slice(&fs::read(output.join(format!("{kind}-preset.json")))
        .map_err(|e| format!("预设窗口缺少回执（退出码 {}）：{e}", result.exit_code))?).map_err(|e| e.to_string())?;
    let passed = result.exit_code == 0 && receipt["passed"] == true;
    steps.push(json!({"stage":format!("{kind}_preset_{label}"),"passed":passed,"project":root,"receipt":receipt}));
    if !passed { return Err(format!("预设窗口验收未完成：{}", receipt["error"])); }
    Ok(())
}

pub(crate) fn install(app: &mut bevy::prelude::App, project: &project::Project, assets: &Path) -> Result<(), String> {
    let Some(output) = std::env::var_os(WINDOW).map(PathBuf::from) else { return Ok(()); };
    let work = output.parent().ok_or("预设窗口夹具缺少归属根")?;
    if project.root != work.join("project") || assets != project.root.join("assets")
        || fs::read(work.join(OWNER)).ok().as_deref() != Some(project.name.as_bytes())
        || std::env::var_os("FEATHRISE_PREFERENCES_FILE").as_deref() != Some(output.join("isolated-preferences.json").as_os_str())
        || std::env::var_os("FEATHRISE_VALIDATION_GLOBAL_PLUGINS").as_deref() != Some(output.join("isolated-global-plugins").as_os_str())
    { return Err("预设窗口夹具的工程或隔离状态归属无效".into()); }
    app.insert_resource(bevy::winit::WinitSettings::continuous());
    feathrise_editor_scene::standalone::install_grass_preset_validation(app, output,
        std::env::var(REOPEN).as_deref() == Ok("1"), std::env::var(MESH_SCENARIO).as_deref() == Ok("1"));
    Ok(())
}
