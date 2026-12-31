//! 预设编辑与图层更换共用独占工程、窗口归属、磁盘回读与重开流程。
use super::*;
use feathrise_scene_content::{
    BladePresetMotion, SCENE_VEGETATION_FILE_NAME, SceneVegetationAsset, SceneVegetationAuthorLayer,
    VEGETATION_PRESET_CATALOG_ASSET_PATH, VegetationPresetCatalogAsset, VegetationPresetRuntime,
};

#[path = "native_vegetation_material_fill.rs"]
mod material_fill;

pub(super) const SCENARIO: &str = "FEATHRISE_GRASS_PRESET_VALIDATION";
pub(super) const MESH_SCENARIO: &str = "FEATHRISE_MESH_PRESET_VALIDATION";
pub(super) use feathrise_editor_scene::standalone::LAYER_PRESET_CHANGE_VALIDATION as LAYER_SCENARIO;
pub(super) const FILL_SCENARIO: &str = "FEATHRISE_VEGETATION_MATERIAL_FILL_VALIDATION";
const WINDOW: &str = "FEATHRISE_GRASS_PRESET_VALIDATION_DIR";
const REOPEN: &str = "FEATHRISE_GRASS_PRESET_VALIDATION_REOPEN";
const OWNER: &str = ".grass-preset-owner";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Scenario {
    Water,
    Grass,
    Mesh,
    Layer { batch: bool },
    MaterialFill,
}

pub(super) fn run(work: &Path, repository: &Path, target: &Path, control: &BuildControl, steps: &mut Vec<Value>, scenario: Scenario) -> Result<(), String> {
    let mesh = scenario == Scenario::Mesh;
    let layer = matches!(scenario, Scenario::Layer { .. });
    let batch = scenario == (Scenario::Layer { batch: true });
    let name = fixture_project_name(match scenario {
        Scenario::Water => "静水预设实时预览验收",
        Scenario::Grass => "草预设编辑验收",
        Scenario::Mesh => "模型预设编辑验收",
        Scenario::Layer { batch: false } => "植被图层换预设验收",
        Scenario::Layer { batch: true } => "植被预设批量更换验收",
        Scenario::MaterialFill => "地表作者层填充植被验收",
    });
    let root = project_template::create_with_control(&work.join("project"), &name, repository, control)?;
    fixture::prepare(&root, &name)?;
    author_tools::prepare(&root)?;
    let assets = root.join("assets");
    fs::write(work.join(OWNER), name.as_bytes()).map_err(|e| e.to_string())?;
    if scenario == Scenario::Water {
        use feathrise_scene_content::{WaterPresetCatalogAsset, WATER_PRESET_CATALOG_ASSET_PATH};
        // 初始水色和可辨识的风浪均来自本轮夹具。父进程在首窗退出后独立比对整个目录。
        let mut expected: WaterPresetCatalogAsset = serde_json::from_str(include_str!(
            "../crates/feathrise_editor_scene/tests/fixtures/water_presets.water_presets.json"
        )).map_err(|e| e.to_string())?;
        let pond = &mut expected.presets[0];
        pond.label = "池塘".into();
        pond.base_color_srgba = [0.055, 0.22, 0.20, 0.76];
        pond.macro_waves[0].amplitude_meters = 0.07;
        pond.macro_waves[0].wavelength_meters = 2.3;
        pond.macro_waves[0].speed_meters_per_second = 0.65;
        pond.macro_waves[1].amplitude_meters = 0.025;
        pond.macro_waves[1].speed_meters_per_second = 0.4;
        let path = assets.join(WATER_PRESET_CATALOG_ASSET_PATH);
        fs::write(&path, serde_json::to_vec_pretty(&expected).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        run_window(work, &root, target, control, steps, false, scenario)?;
        // 物理像素取整后轨道中点可略偏离 0.5，以已核对范围的实窗回执比对正式文件。
        let green = steps.last().and_then(|step| step["receipt"]["green"].as_f64())
            .filter(|v| (0.49..0.51).contains(v)).ok_or("水色滑杆没有产生中点回执")? as f32;
        expected.presets[0].base_color_srgba[1] = green;
        expected.presets[0].base_color_srgba[3] = 0.42;
        let actual: WaterPresetCatalogAsset = serde_json::from_slice(&fs::read(path).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        if actual.presets != expected.presets || actual.schema_version != expected.schema_version {
            return Err("保存后的完整水体目录与预期不符".into());
        }
        steps.push(json!({"stage":"water_preset_disk","passed":true,"alpha":actual.presets[0].base_color_srgba[3],"green":green}));
        return run_window(work, &root, target, control, steps, true, scenario);
    }
    let surface_fill = (scenario == Scenario::MaterialFill).then(|| material_fill::seed(&assets, work)).transpose()?;
    let catalog_path = assets.join(VEGETATION_PRESET_CATALOG_ASSET_PATH);
    let source = mesh.then(|| std::env::var_os("FEATHRISE_MESH_PRESET_FIXTURE_ASSETS")).flatten().map(PathBuf::from);
    let mut catalog: VegetationPresetCatalogAsset = if let Some(base) = &source {
        serde_json::from_slice(&fs::read(base.join(VEGETATION_PRESET_CATALOG_ASSET_PATH)).map_err(|e| e.to_string())?)
    } else {
        serde_json::from_str(include_str!("../crates/feathrise_editor_scene/tests/fixtures/vegetation_presets.vegetation_presets.json"))
    }.map_err(|e| e.to_string())?;
    catalog.presets.retain(|p| p.id == if mesh { "hn01_tree" } else { "hn01_ordinary_grass" });
    let preset = catalog.presets.first_mut().ok_or("验收目录缺少目标预设")?;
    if let Some(fixture) = &surface_fill { preset.resolution = fixture.resolution; }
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
                preset.label = "地形网格植被验收".into();
                for (i,lod) in lods.iter_mut().enumerate() {
                    if i == 3 { lod.parts.truncate(1); }
                    for (j,part) in lod.parts.iter_mut().enumerate() {
                        part.mesh_path = format!("scene/material-slots.glb#Mesh0/Primitive{j}");
                        // 同一草稿覆盖跨文件旧标签、随图元加载和与原材质相同的显式固定引用。
                        part.material_path = match (i, j) {
                            (0, 0) => "scene/animation.glb#Material0".into(),
                            (_, 1) => String::new(),
                            _ => format!("scene/material-slots.glb#Material{j}/std"),
                        };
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
    if layer || surface_fill.is_some() {
        let mut autumn = preset.clone();
        autumn.id = "validation-autumn-grass".into();
        autumn.output_id.clone_from(&autumn.id);
        autumn.label = "秋草".into();
        autumn.runtime_layer_id = None;
        autumn.seed = None;
        if let VegetationPresetRuntime::Blade { appearance, .. } = &mut autumn.runtime {
            appearance.root_color = [0.52, 0.13, 0.02, 1.0];
            appearance.tip_color = [1.0, 0.49, 0.08, 1.0];
        }
        catalog.presets.push(autumn);
    }
    fs::create_dir_all(catalog_path.parent().ok_or("夹具缺少目录")?).map_err(|e| e.to_string())?;
    let catalog_bytes = serde_json::to_vec_pretty(&catalog).map_err(|e| e.to_string())?;
    fs::write(&catalog_path, &catalog_bytes).map_err(|e| e.to_string())?;
    if let Some(fixture) = surface_fill {
        run_window(work, &root, target, control, steps, false, scenario)?;
        material_fill::check_disk(&assets, &fixture, &catalog.presets[1].id, steps)?;
        return run_window(work, &root, target, control, steps, true, scenario);
    }
    let layer_files = layer.then(|| {
        seed_usage_scene(&assets)?;
        seed_layer_fixture(&assets, &catalog, batch)
    }).transpose()?;
    run_window(work, &root, target, control, steps, false, scenario)?;
    if let Some(files) = layer_files {
        for (path, expected) in &files {
            let bytes = fs::read(path).map_err(|error| format!("缺少图层磁盘文件 {}：{error}", path.display()))?;
            // 保存流程会在 JSON 末尾加换行。文档核对完整字段，R8 和 KTX2 仍逐字节核对。
            let matches = if path.extension().is_some_and(|extension| extension == "json") {
                let parse = |bytes: &[u8]| serde_json::from_slice::<Value>(bytes)
                    .map_err(|error| format!("植被文档 JSON 无效（{}）：{error}", path.display()));
                parse(&bytes)? == parse(expected)?
            } else {
                bytes == *expected
            };
            if !matches {
                return Err(format!("图层磁盘文件与预期不符：{}", path.display()));
            }
        }
        if fs::read(catalog_path).map_err(|e| e.to_string())? != catalog_bytes {
            return Err("更换图层预设改写了全局目录".into());
        }
        steps.push(json!({"stage":"layer_preset_disk","passed":true,"batch":batch,"files_checked":files.len(),"catalog_unchanged":true}));
        return run_window(work, &root, target, control, steps, true, scenario);
    }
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
        VegetationPresetRuntime::Blade { lods, motion, .. } => {
            lods[1].outer_radius = 7.0;
            *motion = BladePresetMotion::Wind { swing_speed: 1.25, max_tip_displacement: 0.24 };
        }
        VegetationPresetRuntime::Mesh { lods, .. } => lods[0].end[0] = 74.0,
    }
    if duplicate { catalog.presets.push(expected); } else { catalog.presets[0] = expected; }
    let saved: VegetationPresetCatalogAsset = serde_json::from_slice(&fs::read(catalog_path).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    if saved.presets != catalog.presets { return Err("落盘目录与源预设及本轮编辑的预期不一致".into()); }
    steps.push(if mesh { json!({"stage":"mesh_preset_disk","passed":true,"fade_start_m":74}) }
        else { json!({"stage":"grass_preset_disk","passed":true,"outer_radius_m":7,"swing_speed":1.25,"max_tip_cm":24}) });
    run_window(work, &root, target, control, steps, true, scenario)
}

/// 两块互不相交的已绘制源共用一次正式输出，落盘后两块须各自归属对应预设。
fn seed_layer_fixture(assets: &Path, catalog: &VegetationPresetCatalogAsset, batch: bool) -> Result<Vec<(PathBuf, Vec<u8>)>, String> {
    let folder = feathrise_project::seed::SAMPLE_TERRAIN_FOLDER;
    let document = assets.join(folder).join(SCENE_VEGETATION_FILE_NAME);
    let mut vegetation: SceneVegetationAsset = serde_json::from_slice(&fs::read(&document).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    let authoring = vegetation.authoring.as_mut().ok_or("夹具缺少植被作者画布")?;
    let ordinary = catalog.presets[0].create_scene_layer(folder);
    let autumn = catalog.presets[1].create_scene_layer(folder);
    if batch {
        // 用两组核对批量更换不合并作者分组。两个来源保持可分别比较的原始像素。
        let mut east = authoring.groups.iter().find(|group| group.id == "base").ok_or("夹具缺少基础分组")?.clone();
        east.id = "east-bank".into();
        east.label = "东岸组".into();
        authoring.groups.push(east);
    }
    let [width, height] = ordinary.resolution;
    let mut files = Vec::new();
    for (west, id, label) in [(true, "layer-west", "西侧草地"), (false, "layer-east", "东侧草地")] {
        let path = format!("{folder}/vegetation/author/{id}.r8");
        let pixels: Vec<u8> = (0..width * height).map(|index| {
            let (x, y) = (index % width, index / width);
            let painted = y > 0 && y + 1 < height && (x < width / 2) == west;
            if painted { 255 } else { 0 }
        }).collect();
        let source = assets.join(&path);
        fs::create_dir_all(source.parent().unwrap()).map_err(|e| e.to_string())?;
        fs::write(&source, &pixels).map_err(|e| e.to_string())?;
        files.push((source, pixels));
        authoring.layers.push(SceneVegetationAuthorLayer {
            id: id.into(), label: label.into(), group_id: if batch && !west { "east-bank" } else { "base" }.into(),
            output_layer_id: ordinary.id.clone(), density_source_path: path,
            resolution: ordinary.resolution, enabled: true, locked: false,
            opacity: 1.0, priority: 0, weight: 1.0,
        });
    }
    let combined: Vec<u8> = files[0].1.iter().zip(&files[1].1).map(|(&west, &east)| west.max(east)).collect();
    fs::write(assets.join(&ordinary.density_source_path), &combined).map_err(|e| e.to_string())?;
    let texture = feathrise_editor_assets::ktx2::encode_r8(&combined, ordinary.resolution)?;
    fs::write(assets.join(&ordinary.density_texture_path), texture).map_err(|e| e.to_string())?;
    vegetation.layers.push(ordinary.clone());
    authoring.validate(&vegetation.layers)?;
    fs::write(&document, serde_json::to_vec_pretty(&vegetation).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    // 单独构造预期保存文档与两张输出。原作者源及同组兄弟不应被更换事务写坏。
    let replaced = if batch { 2 } else { 1 };
    for layer in &mut vegetation.authoring.as_mut().unwrap().layers[..replaced] {
        layer.output_layer_id.clone_from(&autumn.id);
    }
    let (autumn_pixels, ordinary_pixels) = if batch {
        let empty = vec![0; combined.len()];
        (combined, empty)
    } else { (files[0].1.clone(), files[1].1.clone()) };
    for (output, pixels) in [(&autumn, autumn_pixels), (&ordinary, ordinary_pixels)] {
        let texture = feathrise_editor_assets::ktx2::encode_r8(&pixels, output.resolution)?;
        files.push((assets.join(&output.density_source_path), pixels));
        files.push((assets.join(&output.density_texture_path), texture));
    }
    vegetation.layers.push(autumn);
    files.push((document, serde_json::to_vec_pretty(&vegetation).map_err(|e| e.to_string())?));
    Ok(files)
}

/// 第二张空地图用于停放第一张图的未保存稿；搜索结果必须能从这里带回原作者层。
fn seed_usage_scene(assets: &Path) -> Result<(), String> {
    use feathrise_editor_assets::files::{atomic_write_json, read_scene_catalog};
    use feathrise_scene_content::{SCENE_CATALOG_ASSET_PATH, SCENE_SCHEMA_VERSION, SceneCatalogEntry,
        SceneManifestAsset, ScenePlacementsAsset, ScenePortalsAsset};
    let id = feathrise_editor_scene::standalone::VEGETATION_USAGE_EMPTY_SCENE;
    let name = "植被定位空场景";
    let folder = format!("scenes/{id}");
    let entry: SceneCatalogEntry = serde_json::from_value(json!({"id":id, "display_name":name, "folder":folder, "published":true}))
        .map_err(|error| error.to_string())?;
    let manifest: SceneManifestAsset = serde_json::from_value(json!({
        "schema_version":SCENE_SCHEMA_VERSION, "id":id, "display_name":name, "runtime_scene":"data_driven",
        "world_min":[0,0], "world_max":[1,1], "terrains":[], "asset_roots":[folder],
    })).map_err(|error| error.to_string())?;
    fs::create_dir(assets.join(&entry.folder)).map_err(|error| error.to_string())?;
    atomic_write_json(&assets.join(entry.manifest_path()), &manifest)?;
    atomic_write_json(&assets.join(entry.portals_path()), &ScenePortalsAsset { scene_id: entry.id.clone(), ..Default::default() })?;
    atomic_write_json(&assets.join(entry.placements_path()), &ScenePlacementsAsset { scene_id: entry.id.clone(), ..Default::default() })?;
    let mut catalog = read_scene_catalog(assets)?;
    catalog.scenes.push(entry);
    atomic_write_json(&assets.join(SCENE_CATALOG_ASSET_PATH), &catalog)
}

fn run_window(work: &Path, root: &Path, target: &Path, control: &BuildControl, steps: &mut Vec<Value>, reopen: bool, scenario: Scenario) -> Result<(), String> {
    let kind = match scenario {
        Scenario::Water => "water",
        Scenario::Grass => "grass",
        Scenario::Mesh => "mesh",
        Scenario::Layer { .. } => "layer",
        Scenario::MaterialFill => "material-fill",
    };
    let label = if reopen { "reopen" } else { "window" };
    let output = work.join(label);
    fs::create_dir(&output).map_err(|e| e.to_string())?;
    let mut child = Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
    child.args(["--native-editor", "--project"]).arg(root).arg("--target-dir").arg(target)
        .env_remove(SCENARIO).env(MESH_SCENARIO, if scenario == Scenario::Mesh { "1" } else { "0" })
        .env(LAYER_SCENARIO, match scenario {
            Scenario::Layer { batch: false } => "1",
            Scenario::Layer { batch: true } => "batch",
            _ => "0",
        })
        .env(FILL_SCENARIO, if scenario == Scenario::MaterialFill { "1" } else { "0" })
        .env(WINDOW, &output).env(REOPEN, if reopen { "1" } else { "0" });
    isolate_author_command(&mut child, &output)?;
    let deadline = if matches!(scenario, Scenario::Layer { .. } | Scenario::MaterialFill) { 130 } else { 105 };
    let result = build_process::run(&child, control, Some(Duration::from_secs(deadline)), tail)?;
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
    let reopen = std::env::var(REOPEN).as_deref() == Ok("1");
    if std::env::var(feathrise_editor_scene::standalone::WATER_PRESET_VALIDATION).as_deref() == Ok("1") {
        feathrise_editor_scene::standalone::install_water_preset_validation(app, output, reopen);
    } else if std::env::var(FILL_SCENARIO).as_deref() == Ok("1") {
        feathrise_editor_scene::standalone::install_surface_layer_fill_validation(app, output, reopen);
    } else if let Ok(mode @ ("1" | "batch")) = std::env::var(LAYER_SCENARIO).as_deref() {
        feathrise_editor_scene::standalone::install_vegetation_layer_change_validation(app, output, reopen, mode == "batch");
    } else {
        feathrise_editor_scene::standalone::install_grass_preset_validation(app, output,
            reopen, std::env::var(MESH_SCENARIO).as_deref() == Ok("1"));
    }
    Ok(())
}
