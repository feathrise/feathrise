//! 为草预设专项提供独占工程、双图元来源和真实窗口启动。

use super::*;
use feathrise_scene_content::{
    VegetationPresetCatalogAsset, VegetationPresetRuntime, VEGETATION_PRESET_CATALOG_ASSET_PATH,
};

pub(super) const SCENARIO: &str = "FEATHRISE_GRASS_PRESET_VALIDATION";
const WINDOW: &str = "FEATHRISE_GRASS_PRESET_VALIDATION_DIR";
const REOPEN: &str = "FEATHRISE_GRASS_PRESET_VALIDATION_REOPEN";
const OWNER: &str = ".grass-preset-owner";

pub(super) fn run(work: &Path, repository: &Path, target: &Path, control: &BuildControl, steps: &mut Vec<Value>) -> Result<(), String> {
    let name = fixture_project_name("草预设编辑验收");
    let root = project_template::create_with_control(&work.join("project"), &name, repository, control)?;
    fixture::prepare(&root, &name)?;
    author_tools::prepare(&root)?;
    let assets = root.join("assets");
    let catalog_path = assets.join(VEGETATION_PRESET_CATALOG_ASSET_PATH);
    let mut catalog: VegetationPresetCatalogAsset = serde_json::from_str(include_str!(
        "../crates/feathrise_editor_scene/tests/fixtures/vegetation_presets.vegetation_presets.json"
    )).map_err(|error| error.to_string())?;
    catalog.presets.retain(|preset| preset.id == "hn01_ordinary_grass");
    let preset = catalog.presets.first_mut().ok_or("夹具缺少草预设")?;
    preset.author_asset_path = "scene/验收/Blade叶片.glb".into();
    // 夹具使用显式作者备注，逐字段比对能抓到误写，并避开旧目录缺省备注的正常迁移。
    preset.notes = Some("验收夹具：检查逐档覆盖范围".into());
    let VegetationPresetRuntime::Blade { lods, .. } = &mut preset.runtime else {
        return Err("夹具缺少草本 LOD".into());
    };
    fs::copy(assets.join("scene/验收/Blade叶片.glb"), assets.join("scene/验收/Blade中档.glb"))
        .map_err(|error| error.to_string())?;
    for (index, lod) in lods.iter_mut().enumerate() {
        let file = if index == 1 { "Blade中档" } else { "Blade叶片" };
        lod.mesh_path = format!("scene/验收/{file}.glb#Mesh0/Primitive0");
    }
    fs::create_dir_all(catalog_path.parent().ok_or("草预设夹具缺少目录")?).map_err(|error| error.to_string())?;
    fs::write(&catalog_path, serde_json::to_vec_pretty(&catalog).map_err(|error| error.to_string())?)
        .map_err(|error| error.to_string())?;
    fs::write(work.join(OWNER), name.as_bytes()).map_err(|error| error.to_string())?;

    run_window(work, &root, target, control, steps, false)?;
    // 退出首窗后独立读取正式目录。整条预设比对可以发现错写相邻档位或其他字段。
    let VegetationPresetRuntime::Blade { lods, .. } = &mut catalog.presets[0].runtime else { unreachable!() };
    lods[1].outer_radius = 7.0;
    let saved: VegetationPresetCatalogAsset = serde_json::from_slice(&fs::read(catalog_path).map_err(|error| error.to_string())?)
        .map_err(|error| error.to_string())?;
    if saved.presets != catalog.presets { return Err("落盘预设与单字段改动预期不一致".into()); }
    steps.push(json!({"stage":"grass_preset_disk","passed":true,"outer_radius_m":7}));
    run_window(work, &root, target, control, steps, true)
}

fn run_window(work: &Path, root: &Path, target: &Path, control: &BuildControl, steps: &mut Vec<Value>, reopen: bool) -> Result<(), String> {
    let label = if reopen { "reopen" } else { "window" };
    let output = work.join(label);
    fs::create_dir(&output).map_err(|error| error.to_string())?;
    let mut child = Command::new(std::env::current_exe().map_err(|error| error.to_string())?);
    child.args(["--native-editor", "--project"]).arg(root).arg("--target-dir").arg(target)
        .env_remove(SCENARIO).env(WINDOW, &output).env(REOPEN, if reopen { "1" } else { "0" });
    isolate_author_command(&mut child, &output)?;
    let result = build_process::run(&child, control, Some(Duration::from_secs(105)), tail)?;
    fs::write(work.join(format!("grass-preset-{label}.log")), format!("{}\n{}", result.stdout, result.stderr))
        .map_err(|error| error.to_string())?;
    let receipt: Value = serde_json::from_slice(
        &fs::read(output.join("grass-preset.json")).map_err(|error| format!("草预设窗口缺少回执（退出码 {}）：{error}", result.exit_code))?,
    ).map_err(|error| error.to_string())?;
    let passed = result.exit_code == 0 && receipt["passed"] == true;
    steps.push(json!({"stage":format!("grass_preset_{label}"),"passed":passed,"project":root,"receipt":receipt}));
    if !passed {
        return Err(format!("草预设窗口验收未完成：{}", receipt["error"]));
    }
    Ok(())
}

pub(crate) fn install(app: &mut bevy::prelude::App, project: &project::Project, assets: &Path) -> Result<(), String> {
    let Some(output) = std::env::var_os(WINDOW).map(PathBuf::from) else { return Ok(()); };
    let work = output.parent().ok_or("草预设窗口夹具缺少归属根")?;
    if project.root != work.join("project") || assets != project.root.join("assets")
        || fs::read(work.join(OWNER)).ok().as_deref() != Some(project.name.as_bytes())
        || std::env::var_os("FEATHRISE_PREFERENCES_FILE").as_deref() != Some(output.join("isolated-preferences.json").as_os_str())
        || std::env::var_os("FEATHRISE_VALIDATION_GLOBAL_PLUGINS").as_deref() != Some(output.join("isolated-global-plugins").as_os_str())
    {
        return Err("草预设窗口夹具的工程或隔离状态归属无效".into());
    }
    app.insert_resource(bevy::winit::WinitSettings::continuous());
    feathrise_editor_scene::standalone::install_grass_preset_validation(app, output, std::env::var(REOPEN).as_deref() == Ok("1"));
    Ok(())
}
