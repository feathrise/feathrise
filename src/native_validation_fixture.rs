//! 显式原生验收的中性资产夹具；只准备本轮独占工程，不参与普通新建工程或复制原游戏内容。

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
};

const OWNER_FILE: &str = ".feathrise-native-validation-owner.json";
const OWNER_PURPOSE: &str = "ordinary-author-boundary-validation";
const EMPTY_REFERENCE: &str = ".native-fixture-empty-reference";
const STAGING_ASSETS: &str = ".native-fixture-staging-assets";
const EMPTY_BACKUP: &str = ".native-fixture-original-empty-assets";
const MAX_EMPTY_ENTRIES: usize = 64;
const MAX_SMALL_BYTES: u64 = 128 * 1024;
const SAMPLE_FOLDER: &str = "scenes/M1-SAMPLE";
pub(super) const MODEL_SURFACE_SOURCE: &str = "scenes/M1-SAMPLE/scene.glb";
pub(super) const MODEL_SURFACE_ID: &str = "model-surface-fixture";
const MODEL_VEGETATION_FOLDER: &str = "scene/vegetation-probe";
pub(super) const SCENE_TREE_WATER_IDS: [&str; 2] = ["scene-tree-water-target", "scene-tree-water-neighbor"];

/// 调用方必须先create_dir独占工作根并create_new写入父级owner，再新建空工程；不得用于已有作者工程。
/// 本函数只在窗口启动前的显式验收流程调用，固定场景/纹理生成不进入Bevy帧关键路径。
pub(super) fn prepare(root: &Path, label: &str) -> Result<(), String> {
    let root = owned_project_root(root)?;
    let project = crate::project::open(&root)?;
    let assets = root.join("assets");
    if project.package != "feathrise_game_template"
        || project.context.asset_roots != [assets.clone()]
    {
        return Err("验收夹具只接受本轮创建、仅有assets根的正式空模板".into());
    }

    // 不靠“目录看起来很空”判断作者数据：用同一create_empty产生参照，逐路径逐字节核对。
    // 参照、暂存和旧空骨架均保留；重复执行或部分失败不会删除/覆盖上次证据。
    let reference = root.join(EMPTY_REFERENCE);
    fs::create_dir(&reference).map_err(|error| format!("空骨架参照不能独占创建：{error}"))?;
    feathrise_project::seed::create_empty(&reference)?;
    let expected = empty_tree(&reference)?;
    if empty_tree(&assets)? != expected {
        return Err("工程assets已不是新建的空骨架，拒绝替换任何作者内容".into());
    }
    if root.join(EMPTY_BACKUP).try_exists().map_err(|error| error.to_string())? {
        return Err("验收原空资产备份已存在，拒绝覆盖".into());
    }
    let staging = root.join(STAGING_ASSETS);
    fs::create_dir(&staging).map_err(|error| format!("中性夹具暂存不能独占创建：{error}"))?;
    let scene_tree_startup = label == "独立工程 A" && super::uses_scene_tree_fixture();
    let mut sources = seed_sample_assets(&staging, label, scene_tree_startup)?;
    // 验收能力只写入本轮独占夹具的依赖配置；普通新工程与既有工程不开启故障注入。
    let manifest_path = root.join("Cargo.toml");
    let mut manifest: toml::Value = toml::from_str(&fs::read_to_string(&manifest_path).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    enable_validation_features(&mut manifest)?;
    fs::write(&manifest_path, toml::to_string_pretty(&manifest).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    write_animation(&staging)?;
    if label == "独立工程 A" && std::env::var("FEATHRISE_MATERIAL_SLOT_VALIDATION").as_deref() == Ok("1") {
        write_material_slots(&staging)?;
    }
    if label == "独立工程 A" && std::env::var("FEATHRISE_GLB_COMPOSITION_VALIDATION").as_deref() == Ok("1") {
        // 两个独立路径的同名动作检验合并命名，目标从真实的零动作蒙皮 GLB 开始。
        let action = include_bytes!("../crates/feathrise_editor_animation/tests/fixtures/animation_preview/skinned_animated_rig.glb");
        let model = include_bytes!("../crates/feathrise_editor_animation/tests/fixtures/animation_preview/skinned_rig.glb");
        for (name, bytes) in [("motion-a.glb", action.as_slice()), ("motion-b.glb", action.as_slice()), ("actor.glb", model.as_slice())] {
            fs::write(staging.join("scene").join(name), bytes).map_err(|e| e.to_string())?;
        }
    }
    if scene_tree_startup {
        // 完整场景工具链会从空目录新增预设。仅首次打开专项预置作者层。
        write_scene_tree_group(&staging, true)?;
        sources.extend(write_scene_tree_vegetation(&staging)?);
        write_scene_tree_water(&staging)?;
        match super::scene_tree_validation_mode().as_deref() {
            Some("environment") => write_environment_skies(&staging)?,
            Some("main-mesh" | "materials") => write_main_mesh_fixture(&staging)?,
            Some("air-wall") => {
                // 中性样例可能自带外框。从本轮独占夹具的空列表开始验证两种新建墙形。
                let path = staging.join(SAMPLE_FOLDER).join(feathrise_scene_content::SCENE_BOUNDARIES_FILE_NAME);
                if path.is_file() {
                    let mut walls: feathrise_scene_content::SceneBoundariesAsset =
                        serde_json::from_slice(&fs::read(&path).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
                    walls.paths.clear();
                    fs::write(path, serde_json::to_vec_pretty(&walls).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
                }
            }
            _ => {}
        }
    } else if std::env::var("FEATHRISE_MODEL_SURFACE_VALIDATION").as_deref() == Ok("1") {
        sources.extend(copy_model_vegetation_probe(&staging)?);
        write_model_surface_fixture(&staging)?;
    } else if label == "独立工程 A" && std::env::var("FEATHRISE_SCENE_TREE_VALIDATION").as_deref() == Ok("1") {
        write_scene_tree_group(&staging, false)?;
    } else if label == "独立工程 A" && std::env::var("FEATHRISE_PLANE_VALIDATION").as_deref() == Ok("surface") {
        // 与正式新建场景一致，让内嵌网格、图元、贴图和场景对象共用主 GLB。
        write_sample_scene_glb(&staging, &read_sample_placements(&staging)?, None)?;
    } else if label == "独立工程 A" && std::env::var("FEATHRISE_BLENDER_MESH_VALIDATION").as_deref() == Ok("1") {
        let mut placements = read_sample_placements(&staging)?;
        // 复用实际带索引的 GLB。额外碰撞面分开放置，让验收能逐个用物理射线核验。
        for index in 0..8_193 {
            let collision = index < 130;
            let translation = if collision {
                [30.0 + (index % 13) as f32 * 6.0, 2.0, 30.0 + (index / 13) as f32 * 6.0]
            } else {
                [30.0 + (index % 128) as f32 * 5.0, 2.0, -30.0 - (index / 128) as f32 * 5.0]
            };
            placements.placements.push(serde_json::from_value(json!({
                "id":format!("blender-count-probe-{index:04}"),
                "asset_path":"scene/probe.glb",
                "asset_target":{"kind":"scene0","collision":collision},
                "translation":translation, "yaw_degrees":0.0, "scale":[1.0,1.0,1.0]
            })).map_err(|e| e.to_string())?);
        }
        // 与正式工程一样，主 GLB 引用独立模型。将目标放到探针之后，覆盖大列表尾部的树行。
        let (cube, bytes) = feathrise_editor_scene::standalone::validation_fixture::blender_source_fixture()?;
        write_new(&staging.join(&cube.asset_path), &bytes)?;
        placements.placements.push(cube);
        write_sample_scene_glb(&staging, &placements, None)?;
    }
    write_new(
        &root.join(".native-fixture-provenance.json"),
        &serde_json::to_vec_pretty(&json!({
            "schema":1,"purpose":OWNER_PURPOSE,"project_root":root,
            "project_id":project.id,"label":label,
            "scope":"explicit-owned-native-fixture-only",
            "scene_source":"feathrise_project::seed::create",
            "surface_encoder":"feathrise_editor_assets::ktx2",
            "animation_source":"procedural named triangle with two translation keys",
            "scene_view":"scene-owned Camera3d and PrimarySceneView positioned by template; no player or RPG fixture",
            "copied_files":sources,"original_empty_assets_backup":EMPTY_BACKUP,
            "not_in_normal_template":true
        })).map_err(|error| error.to_string())?,
    )?;

    // 生成期间原空目录若被写入，整体发布失败；不把生成好的部分文件混进作者目录。
    if owned_project_root(&root)? != root || empty_tree(&assets)? != expected {
        return Err("夹具准备期间工程归属或空骨架变化，拒绝发布".into());
    }
    let backup = root.join(EMPTY_BACKUP);
    fs::rename(&assets, &backup).map_err(|error| format!("保留原空资产失败：{error}"))?;
    if let Err(error) = fs::rename(&staging, &assets) {
        // 仅恢复刚刚由本函数重命名的自有目录；恢复失败仍保留备份并报告具体位置。
        let restored = fs::rename(&backup, &assets);
        return Err(format!("中性夹具发布失败：{error}；原空骨架恢复结果：{restored:?}；备份位置：{}", backup.display()));
    }
    Ok(())
}

/// 在本轮独占场景中添加真实原生网格，并让默认场景不等于 Scene0。
fn write_main_mesh_fixture(assets: &Path) -> Result<(), String> {
    use feathrise_scene_content::{ScenePlacementAssetTarget, ScenePlacementRecord, read_scene_placements, write_scene_placements_glb};

    let path = assets.join(MODEL_SURFACE_SOURCE);
    let original = read_small(&path)?;
    let mut placements = read_scene_placements(&original, MODEL_SURFACE_SOURCE)?;
    let record: ScenePlacementRecord = serde_json::from_value(json!({
        "id":"scene-tree-main-native-mesh",
        "asset_target":{"kind":"cuboid","size_mm":[2000,2000,2000],
            "color_srgb":[140,150,160],"roughness_milli":600,"collision":false},
        "translation":[8.0,2.0,7.0],"yaw_degrees":0.0,"scale":[1.0,1.0,1.0],
        "editor":{"name":"主场景原生建模验收"}
    })).map_err(|error| error.to_string())?;
    let mut witness = record.clone();
    witness.id = "scene-tree-main-mesh-witness".into();
    witness.translation = [13.0, 2.0, 7.0];
    std::sync::Arc::make_mut(&mut witness.editor).name = "共享网格未编辑对象".into();
    placements.placements.extend([record, witness]); // 两个对象先共享几何，核验编辑不会污染作者配方。
    let encoded = write_scene_placements_glb(&placements, MODEL_SURFACE_SOURCE, Some(&original))?;
    let mut glb = bevy::gltf::gltf::Glb::from_slice(&encoded).map_err(|error| error.to_string())?;
    let mut document: Value = serde_json::from_slice(&glb.json).map_err(|error| error.to_string())?;
    let nodes = document["nodes"].as_array_mut().ok_or("夹具缺少主场景节点")?;
    for id in ["scene-tree-main-native-mesh", "scene-tree-main-mesh-witness"] {
        let node = nodes.iter_mut().find(|node| node["extras"]["feathrise_id"] == id)
            .ok_or("夹具缺少原生网格节点")?;
        let extras = node["extras"].as_object_mut().ok_or("夹具节点缺少属性")?;
        extras.remove("feathrise_builtin");
        extras.remove("feathrise_builtin_mesh"); // 两个对象都须从同一 GLB 网格加载，才能比较切换时的可见画面。
    }
    if super::scene_tree_validation_mode().as_deref() == Some("materials") {
        feathrise_editor_scene::standalone::validation_fixture::add_unused_material(&mut document, glb.bin.as_deref())?;
    }
    let default = document["scenes"][0].clone();
    document["scenes"] = json!([{"nodes":[]}, default]);
    document["scene"] = json!(1);
    glb.json = std::borrow::Cow::Owned(serde_json::to_vec(&document).map_err(|error| error.to_string())?);
    let bytes = glb.to_vec().map_err(|error| error.to_string())?;
    let loaded = read_scene_placements(&bytes, MODEL_SURFACE_SOURCE)?;
    if ["scene-tree-main-native-mesh", "scene-tree-main-mesh-witness"].into_iter().any(|id|
        !loaded.placements.iter().any(|record| record.id == id && record.asset_path == MODEL_SURFACE_SOURCE
            && matches!(record.asset_target, ScenePlacementAssetTarget::Primitive { primitive: 0, .. })))
    { return Err("主场景原生网格夹具身份无效".into()); }
    fs::write(path, bytes).map_err(|error| error.to_string())
}

/// 只用于已确认归属的空资产根。场景种子还需要探针模型和派生地表纹理才能完整打开。
pub(crate) fn seed_sample_assets(assets: &Path, label: &str, source_coordinates: bool) -> Result<Vec<Value>, String> {
    feathrise_project::seed::create(assets, label)?;
    let sources = copy_probe(assets, source_coordinates)?;
    encode_surface(assets)?;
    Ok(sources)
}

fn enable_validation_features(manifest: &mut toml::Value) -> Result<(), String> {
    // 夹具也可能遇到不完整模板；按可诊断错误退出，不用索引 panic 中断验收收口。
    let features = manifest.get_mut("dependencies")
        .and_then(|dependencies| dependencies.get_mut("feathrise_runtime"))
        .and_then(|sdk| sdk.get_mut("features"))
        .and_then(toml::Value::as_array_mut)
        .ok_or("中性模板缺少 SDK features 数组")?;
    if !features.iter().any(|feature| feature.as_str() == Some("validation")) {
        features.push(toml::Value::String("validation".into()));
    }
    Ok(())
}

fn write_animation(assets: &Path) -> Result<(), String> {
    // 两关键帧平移通道只服务原动画UI的编辑/UndoRedo/保存；无骨骼、角色或原游戏动作依赖。
    let positions = [-0.5_f32, 0., 0., 0.5, 0., 0., 0., 1., 0.];
    let times = [0_f32, 1.];
    let translations = [0_f32, 0., 0., 0., 0.1, 0.];
    let mut binary = Vec::new();
    for value in positions.into_iter().chain(times).chain(translations) {
        binary.extend_from_slice(&value.to_le_bytes());
    }
    let document = json!({
        "asset":{"version":"2.0","generator":"Feathrise owned native validation"},
        "scene":0,"scenes":[{"nodes":[0]}],
        "nodes":[{"name":"NativeAnimation","mesh":0}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0},"material":0}]}],
        "materials":[{"pbrMetallicRoughness":{"baseColorFactor":[0.4,0.7,0.9,1.0],"metallicFactor":0.0,"roughnessFactor":0.8}}],
        "buffers":[{"byteLength":binary.len()}],
        "bufferViews":[
            {"buffer":0,"byteOffset":0,"byteLength":36,"target":34962},
            {"buffer":0,"byteOffset":36,"byteLength":8},
            {"buffer":0,"byteOffset":44,"byteLength":24}
        ],
        "accessors":[
            {"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[-0.5,0.0,0.0],"max":[0.5,1.0,0.0]},
            {"bufferView":1,"componentType":5126,"count":2,"type":"SCALAR","min":[0.0],"max":[1.0]},
            {"bufferView":2,"componentType":5126,"count":2,"type":"VEC3"}
        ],
        "animations":[{"name":"中性平移动画","samplers":[{"input":1,"output":2,"interpolation":"LINEAR"}],
            "channels":[{"sampler":0,"target":{"node":0,"path":"translation"}}]}]
    });
    let mut json = serde_json::to_vec(&document).map_err(|error| error.to_string())?;
    while json.len() % 4 != 0 {
        json.push(b' ');
    }
    let mut glb = b"glTF".to_vec();
    glb.extend_from_slice(&2_u32.to_le_bytes());
    glb.extend_from_slice(&((28 + json.len() + binary.len()) as u32).to_le_bytes());
    glb.extend_from_slice(&(json.len() as u32).to_le_bytes());
    glb.extend_from_slice(&0x4e4f534a_u32.to_le_bytes());
    glb.extend_from_slice(&json);
    glb.extend_from_slice(&(binary.len() as u32).to_le_bytes());
    glb.extend_from_slice(&0x004e4942_u32.to_le_bytes());
    glb.extend_from_slice(&binary);
    write_new(&assets.join("scene/animation.glb"), &glb)
}

/// 两个对象共享一份含上下两个图元的网格，验证替换只影响左下三角，并保留原动画。
pub(super) fn write_material_slots(assets: &Path) -> Result<(), String> {
    use std::borrow::Cow;
    let bytes = fs::read(assets.join("scene/animation.glb")).map_err(|e| e.to_string())?;
    let mut glb = bevy::gltf::gltf::Glb::from_slice(&bytes).map_err(|e| e.to_string())?;
    let mut doc: Value = serde_json::from_slice(&glb.json).map_err(|e| e.to_string())?;
    let binary = glb.bin.as_mut().ok_or("夹具缺少几何数据")?.to_mut();
    let offset = binary.len();
    for v in [-0.5f32,1.2,0.,0.5,1.2,0.,0.,2.2,0.] { binary.extend_from_slice(&v.to_le_bytes()); }
    doc["buffers"][0]["byteLength"] = json!(binary.len());
    doc["bufferViews"].as_array_mut().unwrap().push(json!({"buffer":0,"byteOffset":offset,"byteLength":36,"target":34962}));
    doc["accessors"].as_array_mut().unwrap().push(json!({"bufferView":3,"componentType":5126,"count":3,"type":"VEC3","min":[-0.5,1.2,0.0],"max":[0.5,2.2,0.0]}));
    doc["scenes"][0]["nodes"] = json!([0,1]);
    doc["nodes"] = json!([{"name":"Left panel","mesh":0},{"name":"Right panel","mesh":0,"translation":[1.4,0.,0.]}]);
    doc["meshes"][0]["primitives"].as_array_mut().unwrap().push(json!({"attributes":{"POSITION":3},"material":0}));
    doc["materials"] = json!([
        {"name":"Red","doubleSided":true,"pbrMetallicRoughness":{"baseColorFactor":[0.8,0.05,0.04,1.0],"metallicFactor":0.0}},
        {"name":"Blue","doubleSided":true,"pbrMetallicRoughness":{"baseColorFactor":[0.03,0.2,0.85,1.0],"metallicFactor":0.0}}
    ]);
    glb.json = Cow::Owned(serde_json::to_vec(&doc).map_err(|e| e.to_string())?);
    write_new(&assets.join("scene/material-slots.glb"), &glb.to_vec().map_err(|e| e.to_string())?)
}

/// 两层相距15厘米且互不连接。模型直接嵌入场景私有 GLB，保存仍走原摆放事务。
fn write_model_surface_fixture(assets: &Path) -> Result<(), String> {
    use feathrise_scene_content::{
        SCENE_SCHEMA_VERSION, ScenePlacementAssetTarget, read_scene_placements,
    };
    const RELATIVE: &str = MODEL_SURFACE_SOURCE;
    const MODEL: &str = MODEL_SURFACE_ID;
    let positions: [[f32;3];8] = [[-2.,0.,-2.],[2.,0.,-2.],[2.,0.,2.],[-2.,0.,2.],
        [-2.,0.15,-2.],[2.,0.15,-2.],[2.,0.15,2.],[-2.,0.15,2.]];
    let indices = [0_u32,2,1,0,3,2,4,6,5,4,7,6];
    let mut binary = Vec::new();
    for value in positions.iter().flatten() { binary.extend_from_slice(&value.to_le_bytes()); }
    for _ in 0..8 { for value in [0_f32,1.,0.] { binary.extend_from_slice(&value.to_le_bytes()); } }
    for value in indices { binary.extend_from_slice(&value.to_le_bytes()); }
    let document = json!({
        "asset":{"version":"2.0","generator":"Feathrise owned model surface validation"},
        "scene":0,"scenes":[{"nodes":[0,1]}],
        "nodes":[{"name":"Feathrise","extras":{"feathrise_scene_id":"M1-SAMPLE","feathrise_scene_version":SCENE_SCHEMA_VERSION}},
            {"name":"双层种植平面","mesh":0,"translation":[12.,1.,12.],
                "extras":{"feathrise_id":MODEL,"feathrise_collision":false}}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0,"NORMAL":1},"indices":2,"material":0}]}],
        "materials":[{"doubleSided":true,"pbrMetallicRoughness":{"baseColorFactor":[0.42,0.40,0.30,1.],"metallicFactor":0.,"roughnessFactor":0.9}}],
        "buffers":[{"byteLength":binary.len()}],
        "bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":96,"target":34962},
            {"buffer":0,"byteOffset":96,"byteLength":96,"target":34962},
            {"buffer":0,"byteOffset":192,"byteLength":48,"target":34963}],
        "accessors":[{"bufferView":0,"componentType":5126,"count":8,"type":"VEC3","min":[-2.,0.,-2.],"max":[2.,0.15,2.]},
            {"bufferView":1,"componentType":5126,"count":8,"type":"VEC3"},
            {"bufferView":2,"componentType":5125,"count":12,"type":"SCALAR"}]
    });
    let mut json = serde_json::to_vec(&document).map_err(|error| error.to_string())?;
    while json.len() % 4 != 0 { json.push(b' '); }
    let mut glb = b"glTF".to_vec();
    glb.extend_from_slice(&2_u32.to_le_bytes());
    glb.extend_from_slice(&((28 + json.len() + binary.len()) as u32).to_le_bytes());
    glb.extend_from_slice(&(json.len() as u32).to_le_bytes());
    glb.extend_from_slice(b"JSON"); glb.extend_from_slice(&json);
    glb.extend_from_slice(&(binary.len() as u32).to_le_bytes());
    glb.extend_from_slice(b"BIN\0"); glb.extend_from_slice(&binary);
    // 原写入器合并模板摆放，保留共享资产引用以及桥的网格索引和原始 BIN。
    let mut placements = read_sample_placements(assets)?;
    let bridge = read_scene_placements(&glb, RELATIVE)?;
    if placements.scene_id != bridge.scene_id || placements.placements.iter().any(|record| record.id == MODEL)
        || !matches!(bridge.placements.as_slice(), [record] if record.id == MODEL && record.asset_path == RELATIVE
            && matches!(record.asset_target, ScenePlacementAssetTarget::Primitive { mesh: 0, primitive: 0, collision: false, .. }))
    {
        return Err("模型验收夹具缺少唯一无碰撞私有 GLB 网格".into());
    }
    placements.placements.extend(bridge.placements);
    write_sample_scene_glb(assets, &placements, Some(&glb))?;
    // 正常主视图仍由工程控制器创建，只调整本轮自有场景的观察起点。
    // F12 与独立运行截图必须直接看到桥面的种植结果，不能只拍到原点处的另一块探针模型。
    let manifest_path = assets.join(SAMPLE_FOLDER).join(feathrise_scene_content::SCENE_MANIFEST_FILE_NAME);
    let mut manifest: Value = serde_json::from_slice(&read_small(&manifest_path)?)
        .map_err(|error| error.to_string())?;
    manifest["default_spawn"] = json!([12., 2., 16.]);
    fs::write(manifest_path, serde_json::to_vec_pretty(&manifest).map_err(|error| error.to_string())?)
        .map_err(|error| error.to_string())?;
    Ok(())
}

pub(super) fn read_sample_placements(assets: &Path) -> Result<feathrise_scene_content::ScenePlacementsAsset, String> {
    let file = assets.join(SAMPLE_FOLDER).join(feathrise_scene_content::SCENE_PLACEMENTS_FILE_NAME);
    serde_json::from_slice(&read_small(&file)?).map_err(|error| error.to_string())
}

/// 两个同源 GLB 分开放置，原树的组定位必须取到成员之间的范围中心。
fn write_scene_tree_group(assets: &Path, source_coordinates: bool) -> Result<(), String> {
    let mode = super::scene_tree_validation_mode();
    let follow = mode.as_deref() == Some("follow");
    let stress = source_coordinates && mode.as_deref().is_some_and(super::scene_mesh_stress);
    let mut placements = read_sample_placements(assets)?;
    let source = placements.placements.iter_mut().find(|record| record.id == "sample-model")
        .ok_or("场景树夹具缺少样例 GLB")?;
    if source_coordinates {
        // 整件偏移五米，让源 GLB 与顶层场景的坐标有可核对的差值。
        source.translation[0] = 5.0;
        source.building_preset_id = None;
    }
    if super::scene_tree_validation_mode().as_deref() == Some(super::SCENE_TREE_WIND_ZONE) {
        // 把通用坐标探针移到固定机位后面，原点留作草、灌木和风区的共同取样位置。
        source.translation = [0.0, 0.0, 24.0];
    }
    if follow { std::sync::Arc::make_mut(&mut source.editor).name = "QXZ 查找样例".into(); }
    if super::scene_tree_validation_mode().as_deref() == Some("air-wall") {
        // 保留通用夹具模型的树结构，隐藏与空气墙形状相近的蓝色探针平面。
        std::sync::Arc::make_mut(&mut source.editor).hidden = true;
    }
    let source = source.clone();
    // 跟随专项在同一子文件夹保留两个不同位置的成员，后续真实测试范围选取和整笔移动。
    let members = if stress { super::STRESS_INSTANCES - 1 } else if follow { 3 } else { 2 };
    for index in 0..members {
        let mut member = source.clone();
        member.id = format!("scene-tree-group-{index}");
        // 压力夹具保留原来的切换目标和分组。其余摆放在样例地图负 Z 一侧铺开，不遮挡拾取。
        let extra = stress && index >= 2;
        member.translation = if extra {
            let cell = index - 2;
            [-30.0 + 9.0 * (cell % 7) as f32, 2.0, -30.0 + 2.0 * (cell / 7) as f32]
        } else {
            [24.0 + 12.0 * index as f32, 2.0, 12.0]
        };
        member.height_mode = feathrise_scene_content::ScenePlacementHeightMode::FixedHeight;
        member.building_preset_id = None; // 本组使用普通 GLB，无需示例建筑的五点地基。
        let editor = std::sync::Arc::make_mut(&mut member.editor);
        editor.group = if extra { "验收组压力摆放" } else if follow && index != 1 { "定位子文件夹" } else { "验收组" }.into();
        if follow { editor.name = format!("验收定位对象 {index}"); }
        if mode.as_deref() == Some("loose") {
            // 两行同名同源，右键移除必须只命中各自的摆放 ID；第三个同源实例保留。
            editor.group.clear();
            editor.name = "123".into();
        }
        placements.placements.push(member);
    }
    if super::scene_tree_validation_mode().as_deref() == Some("mesh-blender") {
        // 字节相同、路径不同，验收 Blender 持有的是文件而非内容摘要。
        let mut peer = source.clone();
        peer.id = "scene-tree-blender-peer".into();
        peer.asset_path = "scene/blender-peer.glb".into();
        peer.translation = [13.0, 2.0, 12.0];
        std::sync::Arc::make_mut(&mut peer.editor).name = "Blender 验收独立模型".into();
        write_new(&assets.join(&peer.asset_path), &read_small(&assets.join(&source.asset_path))?)?;
        placements.placements.push(peer);
    }
    write_sample_scene_glb(assets, &placements, None)?;
    if source_coordinates {
        // 在本轮夹具预置一个空文件夹，整夹归类和落盘随后由原窗口完成。
        let path = assets.join(MODEL_SURFACE_SOURCE);
        let bytes = read_small(&path)?;
        let mut glb = bevy::gltf::gltf::Glb::from_slice(&bytes).map_err(|error| error.to_string())?;
        let mut document: Value = serde_json::from_slice(&glb.json).map_err(|error| error.to_string())?;
        if follow {
            // 空文件夹让目标位于首屏下方，避免为验收占用多余的渲染实体。
            let mut folders = (0..48).map(|i| format!("{i:02}-定位验收填充")).collect::<Vec<_>>();
            folders.extend(["定位父文件夹".into(), "定位子文件夹".into()]);
            document["extras"]["feathrise_object_folders"] = json!(folders);
            document["extras"]["feathrise_object_folder_parents"] = json!({"定位子文件夹":"定位父文件夹"});
        } else {
            document["extras"]["feathrise_object_folders"] = json!(["验收目标"]);
        }
        if matches!(mode.as_deref(), Some("1" | "loose")) {
            let nodes = document["nodes"].as_array_mut().ok_or("场景树夹具缺少节点")?;
            let mut removed = nodes.iter().find(|node| node["extras"]["feathrise_id"] == "sample-model")
                .ok_or("场景树夹具缺少外部摆放")?.clone();
            removed["name"] = json!("验收已移除摆放");
            removed["extras"]["feathrise_id"] = json!("detached-placement");
            nodes.push(removed);
            nodes.push(json!({"name":"验收独立节点"})); // 非摆放节点必须保留。
        }
        glb.json = std::borrow::Cow::Owned(serde_json::to_vec(&document).map_err(|error| error.to_string())?);
        fs::write(path, glb.to_vec().map_err(|error| error.to_string())?).map_err(|error| error.to_string())?;
    }
    Ok(())
}

/// 只给场景树专项布置已保存的私有作者层，从首次打开场景就能检查目录，无需先选地形。
fn write_scene_tree_vegetation(assets: &Path) -> Result<Vec<Value>, String> {
    use feathrise_scene_content::{
        SCENE_VEGETATION_FILE_NAME, VEGETATION_PRESET_CATALOG_ASSET_PATH, SceneVegetationAsset,
        SceneVegetationAuthorLayer, SceneVegetationKind, VegetationPresetCatalogAsset, VegetationPresetRuntime,
    };

    let wind_zone = super::scene_tree_validation_mode().as_deref() == Some(super::SCENE_TREE_WIND_ZONE);
    // 公开编辑器仍可独立跑场景树烟雾。显式提供样本根才复制项目的真实草叶和灌木。
    let (mut catalog, mut sources) = if let Some(root) = std::env::var_os("FEATHRISE_WIND_ZONE_FIXTURE_ASSETS").filter(|_| wind_zone) {
        copy_wind_zone_vegetation(assets, Path::new(&root))?
    } else {
        let mut catalog: VegetationPresetCatalogAsset = serde_json::from_str(include_str!(
            "../crates/feathrise_editor_scene/tests/fixtures/vegetation_presets.vegetation_presets.json"
        )).map_err(|error| error.to_string())?;
        let grass_id = catalog.presets.iter().find(|preset| preset.kind() == SceneVegetationKind::Blade)
            .ok_or("场景树夹具缺少 Blade 预设")?.id.clone();
        catalog.presets.retain(|preset| preset.id == grass_id || (wind_zone && preset.id == "hn01_tree"));
        (catalog, Vec::new())
    };
    let real_vegetation = !sources.is_empty();
    // 叶片加载会给无 UV 的图元补根尖坐标。网格专项独立使用叶片样本，不能污染待比较的源模型。
    let probe = if matches!(super::scene_tree_validation_mode().as_deref(), Some("mesh" | "mesh-dense" | "mesh-recipe")) {
        sources.extend(copy_model_vegetation_probe(assets)?);
        format!("{MODEL_VEGETATION_FOLDER}/vegetation-probe.glb")
    } else { "scene/probe.glb".into() };
    let folder = feathrise_project::seed::SAMPLE_TERRAIN_FOLDER;
    let document = assets.join(folder).join(SCENE_VEGETATION_FILE_NAME);
    let mut vegetation: SceneVegetationAsset = serde_json::from_slice(&read_small(&document)?)
        .map_err(|error| error.to_string())?;
    let authoring = vegetation.authoring.as_mut().ok_or("场景树夹具缺少私有植被作者画布")?;
    for preset in &mut catalog.presets {
        if wind_zone { preset.resolution = [128, 128]; }
        if !real_vegetation { preset.author_asset_path.clone_from(&probe); }
        let mesh_path = format!("{}#Mesh0/Primitive0", preset.author_asset_path);
        let (id, label) = match &mut preset.runtime {
            VegetationPresetRuntime::Blade { lods, base_color_texture_path, view_lod, .. } => {
                *base_color_texture_path = None;
                if real_vegetation {
                    // 固定视角只用一档近景叶片，以免风区边缘恰与植被 LOD 切换重合。
                    lods.truncate(1);
                    let lod = lods.first_mut().ok_or("风区草叶夹具缺少近景 LOD")?;
                    lod.grid_side = 129;
                    lod.spacing = 0.25;
                    lod.outer_radius = 16.0;
                    lod.snap_cells = 1;
                    preset.spacing_meters = lod.spacing;
                    view_lod.finest_grid_spacing = lod.spacing;
                    view_lod.residency_radii = vec![lod.outer_radius];
                    view_lod.pixel_thresholds.clear();
                    view_lod.residency_transition_widths.clear();
                }
                for lod in lods { lod.mesh_path.clone_from(&mesh_path); }
                ("scene-tree-private-grass", "验收私有植被")
            }
            VegetationPresetRuntime::Mesh { lods, collision, ground_embed_depth, .. } => {
                *collision = Default::default();
                if real_vegetation {
                    // 加密散布候选以覆盖两侧及重叠区。较小的冠幅让同机位仍能分辨单株。
                    preset.spacing_meters = 1.25;
                    preset.scale_range = [1.75, 1.75];
                    *ground_embed_depth = 0.0;
                    lods.truncate(1);
                }
                for lod in lods {
                    lod.parts.truncate(1);
                    for part in &mut lod.parts {
                        part.mesh_path.clone_from(&mesh_path);
                        // Mesh 预设绑定生产着色使用的标准 PBR 材质。
                        part.material_path = format!("{}#Material0/std", preset.author_asset_path);
                        if real_vegetation && let Some(wind) = &mut part.wind { wind.strength = 0.4; }
                    }
                }
                ("scene-tree-private-trees", "验收风摆网格")
            }
        };
        let output = preset.create_scene_layer(folder);
        let resolution = output.resolution;
        let author_path = format!("{folder}/vegetation/{id}.r8");
        authoring.layers.push(SceneVegetationAuthorLayer {
            id: id.into(), label: label.into(),
            group_id: "base".into(), output_layer_id: output.id.clone(),
            density_source_path: author_path.clone(), resolution,
            enabled: true, locked: false, opacity: 1.0, priority: 0, weight: 1.0,
        });
        let [width, height] = resolution.map(|value| value as usize);
        let mut pixels = vec![0; width * height];
        if wind_zone {
            // 64 米地形的 128 像素密度图每格半米。草在前，灌木在后，沿 X 轴连续跨越盒内外。
            let (columns, rows) = if preset.kind() == SceneVegetationKind::Blade {
                (52..76, 65..68) // X −6 至 6，Z 0.5 至 2
            } else if real_vegetation {
                (50..78, 58..62) // X −7 至 7，Z −3 至 −1，给随机散布保留两米深度
            } else {
                (50..78, 59..62) // X −7 至 7，Z −2.5 至 −1
            };
            for row in pixels.chunks_exact_mut(width).take(rows.end).skip(rows.start) {
                row[columns.clone()].fill(255);
            }
        }
        write_new(&assets.join(&author_path), &pixels)?;
        write_new(&assets.join(&output.density_source_path), &pixels)?;
        write_new(&assets.join(&output.density_texture_path), &feathrise_editor_assets::ktx2::encode_r8(&pixels, resolution)?)?;
        vegetation.layers.push(output);
    }
    authoring.validate(&vegetation.layers)?;
    for (path, bytes) in [
        (document, serde_json::to_vec_pretty(&vegetation).map_err(|error| error.to_string())?),
        (assets.join(VEGETATION_PRESET_CATALOG_ASSET_PATH), serde_json::to_vec_pretty(&catalog).map_err(|error| error.to_string())?),
    ] {
        fs::write(path, bytes).map_err(|error| error.to_string())?; // 两份目标均为本轮暂存区已有的空骨架。
    }
    Ok(sources)
}

/// 只读取显式指定的样本根，将原 GLB 逐字节复制进本轮独占工程。
fn copy_wind_zone_vegetation(assets: &Path, root: &Path) -> Result<(feathrise_scene_content::VegetationPresetCatalogAsset, Vec<Value>), String> {
    use feathrise_scene_content::{VEGETATION_PRESET_CATALOG_ASSET_PATH, VegetationPresetCatalogAsset};
    let mut catalog: VegetationPresetCatalogAsset = serde_json::from_slice(&read_small(&root.join(VEGETATION_PRESET_CATALOG_ASSET_PATH))?)
        .map_err(|error| error.to_string())?;
    let selected = [("hn01_ordinary_grass", "scene/wind-grass.glb"), ("hn01_shrub", "scene/wind-shrub.glb")];
    catalog.presets.retain(|preset| selected.iter().any(|(id, _)| preset.id == *id));
    let mut sources = Vec::new();
    for (id, destination) in selected {
        let preset = catalog.presets.iter_mut().find(|preset| preset.id == id)
            .ok_or_else(|| format!("风区样本目录缺少预设 {id}"))?;
        let relative = Path::new(&preset.author_asset_path);
        if relative.extension().and_then(|value| value.to_str()) != Some("glb")
            || relative.components().any(|part| !matches!(part, std::path::Component::Normal(_)))
        {
            return Err(format!("风区样本必须是资产根内的 GLB：{}", relative.display()));
        }
        let bytes = read_small(&root.join(relative))?;
        write_new(&assets.join(destination), &bytes)?;
        let sha256: String = Sha256::digest(&bytes).iter().map(|byte| format!("{byte:02x}")).collect();
        sources.push(json!({"source":root.join(relative),"destination":destination,"bytes":bytes.len(),"sha256":sha256}));
        preset.author_asset_path = destination.into();
    }
    Ok((catalog, sources))
}

/// 两个不相交的根静水使用真实 R8 和 KTX2，各自能在场景树中领取独立按钮。
fn write_scene_tree_water(assets: &Path) -> Result<(), String> {
    use feathrise_scene_content::{SCENE_CATALOG_ASSET_PATH, SCENE_SCHEMA_VERSION, SCENE_WATER_FILE_NAME,
        SceneCatalogAsset, SceneWaterAsset};

    let catalog_path = assets.join(SCENE_CATALOG_ASSET_PATH);
    let mut catalog: SceneCatalogAsset = serde_json::from_slice(&read_small(&catalog_path)?)
        .map_err(|error| error.to_string())?;
    let sample = catalog.scenes.iter_mut().find(|entry| entry.id.as_str() == "M1-SAMPLE")
        .ok_or("场景树夹具缺少示例场景")?;
    let relative = format!("{SAMPLE_FOLDER}/{SCENE_WATER_FILE_NAME}");
    let mut layers = Vec::new();
    let resolution = [2, 2];
    let pixels = [255; 4];
    let texture = feathrise_editor_assets::ktx2::encode_r8(&pixels, resolution)?;
    for (id, label, x) in [
        (SCENE_TREE_WATER_IDS[0], "验收目标静水", -8.0),
        (SCENE_TREE_WATER_IDS[1], "验收邻近静水", 2.0),
    ] {
        let source_path = format!("{SAMPLE_FOLDER}/water/{id}.r8");
        let texture_path = format!("{SAMPLE_FOLDER}/water/{id}.ktx2");
        write_new(&assets.join(&source_path), &pixels)?;
        write_new(&assets.join(&texture_path), &texture)?;
        layers.push(json!({
            "id":id, "label":label, "resolution":resolution, "water_level":1.0,
            "canvas_bounds":[[x,-24.0],[x+6.0,-18.0]],
            "mask_source_path":source_path,"mask_texture_path":texture_path,
        }));
    }
    let water: SceneWaterAsset = serde_json::from_value(json!({
        "schema_version":SCENE_SCHEMA_VERSION,"scene_id":sample.id,"layers":layers,
    })).map_err(|error| error.to_string())?;
    water.validate(&sample.id)?;
    write_new(&assets.join(&relative), &serde_json::to_vec_pretty(&water).map_err(|error| error.to_string())?)?;
    sample.water_path = Some(relative);
    fs::write(catalog_path, serde_json::to_vec_pretty(&catalog).map_err(|error| error.to_string())?)
        .map_err(|error| error.to_string())
}

/// 实窗验收共用真实写入器。只切换本轮暂存目录的示例图，保持其他模板场景的各自来源。
pub(super) fn write_sample_scene_glb(assets: &Path, placements: &feathrise_scene_content::ScenePlacementsAsset, source: Option<&[u8]>) -> Result<(), String> {
    use feathrise_scene_content::{SCENE_CATALOG_ASSET_PATH, SceneCatalogAsset, read_scene_placements, write_scene_placements_glb};

    let path = MODEL_SURFACE_SOURCE;
    let bytes = write_scene_placements_glb(placements, path, source)?;
    if read_scene_placements(&bytes, path)?.placements != placements.placements {
        return Err("夹具私有 GLB 未完整保留原模板摆放".into());
    }
    write_new(&assets.join(path), &bytes)?;
    let catalog_path = assets.join(SCENE_CATALOG_ASSET_PATH);
    let mut catalog: SceneCatalogAsset = serde_json::from_slice(&read_small(&catalog_path)?)
        .map_err(|error| error.to_string())?;
    let row = catalog.scenes.iter_mut().find(|row| row.id == placements.scene_id && row.folder == SAMPLE_FOLDER)
        .ok_or("GLB 验收夹具缺少示例场景目录项")?;
    row.placements_glb = true;
    fs::write(catalog_path, serde_json::to_vec_pretty(&catalog).map_err(|error| error.to_string())?)
        .map_err(|error| error.to_string())
}

/// 验收读回私有 GLB 和原局部网格，确认保存后的模型锚点仍落在桥面。
pub(super) fn verify_private_model_surface(
    assets: &Path,
    density: &feathrise_scene_content::ModelSurfaceVegetation,
) -> Result<feathrise_scene_content::ScenePlacementRecord, String> {
    use feathrise_scene_content::{ScenePlacementAssetTarget, SurfaceTarget, read_scene_placements};
    let placements = read_scene_placements(
        &read_small(&assets.join(MODEL_SURFACE_SOURCE))?, MODEL_SURFACE_SOURCE,
    )?;
    let record = placements.placements.into_iter().find(|record| record.id == MODEL_SURFACE_ID)
        .ok_or("保存后的私有 GLB 缺少原模型稳定 ID")?;
    if placements.scene_id.as_str() != "M1-SAMPLE" || record.asset_path != MODEL_SURFACE_SOURCE
        || !matches!(record.asset_target, ScenePlacementAssetTarget::Primitive {
            mesh: 0, primitive: 0, collision: false, ..
        }) || !matches!(&density.target, SurfaceTarget::Model { object_id } if object_id == &record.id)
    {
        return Err("保存后的种植目标没有绑定原私有 GLB 网格".into());
    }
    let geometry = feathrise_scene::paint_surface::load_model_surface(assets, &record)?;
    if geometry.topology() != density.topology || density.samples.is_empty()
        || density.samples.iter().any(|sample| geometry.resolve(sample.anchor, bevy::math::Mat4::IDENTITY)
            .is_none_or(|hit| (hit.local_position.y - 0.15).abs() > 0.001))
    {
        return Err("保存后的私有 GLB 网格与原桥面作者锚点不匹配".into());
    }
    Ok(record)
}

fn owned_project_root(root: &Path) -> Result<PathBuf, String> {
    require_ordinary(root, true)?;
    let root = root.canonicalize().map_err(|error| error.to_string())?;
    let work = root.parent().ok_or("验收工程缺少工作父目录")?;
    require_ordinary(work, true)?;
    let owner: Value = serde_json::from_slice(&read_small(&work.join(OWNER_FILE))?)
        .map_err(|error| format!("验收owner JSON无效：{error}"))?;
    if owner["schema"] != 1
        || owner["purpose"] != OWNER_PURPOSE
        || owner["work_root"] != json!(work)
    {
        return Err("验收工程父目录缺少匹配的本轮独占owner，拒绝准备夹具".into());
    }
    Ok(root)
}

/// 显式验收只内嵌两份已有小夹具，分发目录不必夹带测试源码或依赖编译机路径。
/// 普通新建不调用此入口，仍保持零场景、零预设的空工程。
pub(super) fn scene_fixture(name: &str) -> Result<&'static [u8], String> {
    match name {
        "probe.glb" => Ok(include_bytes!("../tests/fixtures/scene/probe.glb")),
        "albedo.png" => Ok(include_bytes!("../tests/fixtures/scene/albedo.png")),
        _ => Err(format!("未知内嵌验收素材：{name}")),
    }
}

fn copy_probe(assets: &Path, source_coordinates: bool) -> Result<Vec<Value>, String> {
    use std::borrow::Cow;

    let mut sources = Vec::new();
    for name in ["probe.glb", "albedo.png"] {
        let mode = super::scene_tree_validation_mode();
        let source = match (name, mode.as_deref()) {
            ("probe.glb", Some("mesh-dense")) => std::env::var_os(super::SCENE_MESH_DENSE_SOURCE),
            ("probe.glb", Some("mesh")) => std::env::var_os("FEATHRISE_SCENE_MESH_SOURCE"),
            _ => None,
        };
        let source = source.map(PathBuf::from).map(|path| path.canonicalize()
            .map_err(|error| format!("无法读取网格验收源文件：{error}"))).transpose()?;
        if name == "probe.glb" && mode.as_deref() == Some("mesh-dense") && source.is_none() {
            return Err("大网格验收需要显式指定只读 GLB 来源".into());
        }
        let relative = source.as_ref().map_or_else(|| format!("tests/fixtures/scene/{name}"),
            |path| path.to_string_lossy().into_owned());
        let embedded = source.is_none();
        let bytes = scene_fixture(name)?;
        let bytes = if name == "probe.glb" && mode.as_deref() == Some("mesh-recipe") {
            // 直接用 SDK 生成参数网格。保留 0 号场景标记和 1 号对象，检验普通引用入口能展开真实四边面。
            let scene = serde_json::from_value(json!({
                "schema_version":feathrise_scene_content::SCENE_SCHEMA_VERSION, "scene_id":"SCENE-mesh-recipe",
                "placements":[{"id":"recipe-cube", "asset_target":{"kind":"cuboid","size_mm":[2000,2000,2000],
                    "color_srgb":[100,145,205],"roughness_milli":500,"collision":true},
                    "translation":[0.0,3.5,0.0],"yaw_degrees":0.0,"scale":[1.0,1.0,1.0]}]
            })).map_err(|error| error.to_string())?;
            Cow::Owned(feathrise_scene_content::write_scene_placements_glb(&scene, "scene/probe.glb", None)?)
        } else if let Some(path) = source {
            // 只读取用户指定的来源；write_new 仅写本轮独占暂存目录。
            let bytes = fs::read(path).map_err(|error| error.to_string())?;
            let gltf = bevy::gltf::gltf::Gltf::from_slice(&bytes).map_err(|error| error.to_string())?;
            let node = gltf.nodes().next().and_then(|node| node.mesh()).ok_or("验收来源的节点 0 缺少网格")?;
            let multi = mode.as_deref() == Some("mesh");
            if (node.primitives().count() > 1) != multi || gltf.blob.is_none()
                || gltf.buffers().any(|buffer| matches!(buffer.source(), bevy::gltf::gltf::buffer::Source::Uri(_)))
                || gltf.images().any(|image| matches!(image.source(), bevy::gltf::gltf::image::Source::Uri { .. })) {
                return Err("验收要求 mesh 为多图元、mesh-dense 为单图元，资源完整内嵌在 GLB 中".into());
            }
            Cow::Owned(bytes)
        } else if source_coordinates && name == "probe.glb" {
            // 保留原几何与贴图；新增父节点后，源 GLB 坐标与网格的直接局部坐标不同。
            let mut glb = bevy::gltf::gltf::Glb::from_slice(bytes).map_err(|error| error.to_string())?;
            let mut document: Value = serde_json::from_slice(&glb.json).map_err(|error| error.to_string())?;
            document["scenes"][0]["nodes"] = json!([1]);
            document["nodes"][0]["translation"] = json!([0.5, 0.0, 0.0]);
            document["nodes"][0]["scale"] = json!([2.0, 1.0, 1.0]);
            document["nodes"].as_array_mut().ok_or("坐标验收 GLB 缺少节点")?
                .push(json!({"name":"CoordinateParent","translation":[1.25,0.0,0.0],"children":[0]}));
            if super::scene_tree_validation_mode().as_deref() == Some("follow") {
                // 与主场景同样的元数据空节点在独立 GLB 中仍是可浏览的原始节点。
                let nodes = document["nodes"].as_array_mut().expect("已核对坐标夹具节点列表");
                let metadata = nodes.len();
                nodes.push(json!({"name":"Feathrise","extras":{
                    "feathrise_scene_id":"follow-metadata-probe",
                    "feathrise_scene_version":feathrise_scene_content::SCENE_SCHEMA_VERSION
                }}));
                document["scenes"][0]["nodes"] = json!([1, metadata]);
            }
            if super::scene_tree_validation_mode().as_deref() == Some("materials") {
                feathrise_editor_scene::standalone::validation_fixture::add_unused_material(&mut document, None)?;
            }
            // 场景树会把这个网格拖到另一个 GLB。贴图随原 BIN 一起迁移，保留实际材质。
            let pixels = scene_fixture("albedo.png")?;
            let mut binary = glb.bin.take().ok_or("坐标验收 GLB 缺少 BIN")?.into_owned();
            let image_offset = binary.len().next_multiple_of(4);
            binary.resize(image_offset, 0);
            binary.extend_from_slice(pixels);
            let views = document["bufferViews"].as_array_mut().ok_or("坐标验收 GLB 缺少缓冲视图")?;
            let image_view = views.len();
            views.push(json!({"buffer":0,"byteOffset":image_offset,"byteLength":pixels.len()}));
            let image = document["images"][0].as_object_mut().ok_or("坐标验收 GLB 缺少贴图描述")?;
            image.remove("uri");
            image.insert("bufferView".into(), json!(image_view));
            image.insert("mimeType".into(), json!("image/png"));
            document["buffers"][0]["byteLength"] = json!(binary.len());
            glb.bin = Some(Cow::Owned(binary));
            glb.json = Cow::Owned(serde_json::to_vec(&document).map_err(|error| error.to_string())?);
            let encoded = glb.to_vec().map_err(|error| error.to_string())?;
            // 场景建模和独立模型往返共用双材质夹具，来源摘要记录最终字节。
            let encoded = if matches!(super::scene_tree_validation_mode().as_deref(), Some("mesh" | "glb-roundtrip")) {
                super::scene_mesh::with_two_primitives(&encoded)?
            } else {
                encoded
            };
            Cow::Owned(encoded)
        } else {
            Cow::Borrowed(bytes)
        };
        write_new(&assets.join("scene").join(name), &bytes)?;
        let sha256: String = Sha256::digest(&bytes).iter().map(|byte| format!("{byte:02x}")).collect();
        let origin = if name == "probe.glb" && mode.as_deref() == Some("mesh-recipe") { "SDK:recipe-cube" } else { &relative };
        sources.push(json!({"source":origin,"embedded":embedded,"destination":format!("scene/{name}"),"bytes":bytes.len(),"sha256":sha256}));
    }
    Ok(sources)
}

/// 模型种植原型与后续GLB/贴图热更新专项分目录，保持原GLB相邻贴图引用且互不污染。
fn copy_model_vegetation_probe(assets: &Path) -> Result<Vec<Value>, String> {
    let mut sources = Vec::new();
    for (source, name) in [("probe.glb", "vegetation-probe.glb"), ("albedo.png", "albedo.png")] {
        let bytes = scene_fixture(source)?;
        let destination = format!("{MODEL_VEGETATION_FOLDER}/{name}");
        write_new(&assets.join(&destination), bytes)?;
        let sha256: String = Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect();
        sources.push(json!({"source":format!("tests/fixtures/scene/{source}"),"embedded":true,
            "destination":destination,"bytes":bytes.len(),"sha256":sha256,
            "purpose":"isolated-model-surface-vegetation-runtime"}));
    }
    Ok(sources)
}

/// 只在本轮验收工程生成 2×2 六面 Cube 和同目录干扰项，验证资源窗过滤与保存重开。
fn write_environment_skies(assets: &Path) -> Result<(), String> {
    use feathrise_editor_assets::ktx2::{Rgba8ArrayKind, encode_rgba8_array};
    let folder = assets.join("00-sky");
    for sky in ["day", "night"] {
        // 暖色与冷色两份主 Cube 的六面明度各异，能从实窗像素检出串图和固定占位图。
        let faces: Vec<_> = (0..6u8).map(|face| {
            let value = 105 + face * 25;
            let rgba = if sky == "day" { [value, 56, 12, 255] } else { [12, 56, value, 255] };
            rgba.repeat(4)
        }).collect();
        let mut cube = encode_rgba8_array(&faces, [2, 2], Rgba8ArrayKind::LinearData)?;
        // 每级六张连续方形切片的字节布局相同，表头标识为非数组的六面立方体。
        cube[32..36].copy_from_slice(&0u32.to_le_bytes());
        cube[36..40].copy_from_slice(&6u32.to_le_bytes());
        for suffix in ["", "_diffuse", "_specular"] {
            write_new(&folder.join(format!("{sky}{suffix}.ktx2")), &cube)?;
        }
    }
    write_new(&folder.join("notes.txt"), b"sky picker fixture")
}

fn encode_surface(assets: &Path) -> Result<(), String> {
    use feathrise_editor_assets::ktx2::{Rgba8ArrayKind, encode_rgba8_array, encode_surface_maps};
    for (name, pixel, kind) in [
        ("base.ktx2", vec![255, 255, 255, 255], Rgba8ArrayKind::SrgbColor),
        ("normal.ktx2", vec![128, 128, 255, 255], Rgba8ArrayKind::TangentNormal),
        ("arm_height.ktx2", vec![255, 204, 0, 128], Rgba8ArrayKind::LinearData),
    ] {
        write_new(&assets.join("textures/surface").join(name), &encode_rgba8_array(&[pixel], [1, 1], kind)?)?;
    }
    let terrain = assets.join(feathrise_project::seed::SAMPLE_TERRAIN_FOLDER);
    let (indices, weights) = encode_surface_maps(
        &fs::read(terrain.join("surface/indices.rgba32")).map_err(|error| error.to_string())?,
        &fs::read(terrain.join("surface/weights.rgba8")).map_err(|error| error.to_string())?,
        feathrise_project::seed::SAMPLE_SURFACE_RESOLUTION,
        0,
    )?;
    write_new(&terrain.join("surface/indices.ktx2"), &indices)?;
    write_new(&terrain.join("surface/weights.ktx2"), &weights)
}

fn write_new(path: &Path, bytes: &[u8]) -> Result<(), String> {
    fs::create_dir_all(path.parent().ok_or("夹具文件缺少父目录")?).map_err(|error| error.to_string())?;
    OpenOptions::new().write(true).create_new(true).open(path)
        .and_then(|mut file| file.write_all(bytes))
        .map_err(|error| format!("夹具文件不能独占创建 {}：{error}", path.display()))
}

fn read_small(path: &Path) -> Result<Vec<u8>, String> {
    require_ordinary(path, false)?;
    let mut bytes = Vec::new();
    fs::File::open(path).map_err(|error| error.to_string())?
        .take(MAX_SMALL_BYTES + 1).read_to_end(&mut bytes).map_err(|error| error.to_string())?;
    if bytes.len() as u64 > MAX_SMALL_BYTES {
        return Err(format!("验收小文件超过128KiB预算：{}", path.display()));
    }
    Ok(bytes)
}

fn require_ordinary(path: &Path, directory: bool) -> Result<(), String> {
    let metadata = fs::symlink_metadata(path).map_err(|error| format!("验收路径不可读取 {}：{error}", path.display()))?;
    #[cfg(windows)]
    let reparse = {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    };
    #[cfg(not(windows))]
    let reparse = false;
    if metadata.file_type().is_symlink() || reparse
        || if directory { !metadata.is_dir() } else { !metadata.is_file() }
    {
        return Err(format!("验收路径必须是无链接的普通{}：{}", if directory { "目录" } else { "文件" }, path.display()));
    }
    Ok(())
}

fn empty_tree(root: &Path) -> Result<BTreeMap<PathBuf, Option<Vec<u8>>>, String> {
    require_ordinary(root, true)?;
    let mut entries = BTreeMap::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(&directory).map_err(|error| error.to_string())? {
            let path = entry.map_err(|error| error.to_string())?.path();
            let relative = path.strip_prefix(root).map_err(|error| error.to_string())?.to_path_buf();
            if entries.len() >= MAX_EMPTY_ENTRIES || relative.components().count() > 8 {
                return Err("验收空骨架超过固定文件/深度预算".into());
            }
            let directory = fs::symlink_metadata(&path).map_err(|error| error.to_string())?.is_dir();
            require_ordinary(&path, directory)?;
            let bytes = if directory {
                pending.push(path);
                None
            } else {
                Some(read_small(&path)?)
            };
            entries.insert(relative, bytes);
        }
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validation_feature_reports_missing_sdk_and_is_idempotent() {
        for source in ["[package]\nname='fixture'", "[dependencies]\nfeathrise_runtime='0.1'", "[dependencies.feathrise_runtime]\nfeatures='validation'"] {
            let mut manifest = toml::from_str(source).unwrap();
            assert!(enable_validation_features(&mut manifest).unwrap_err().contains("features"));
        }
        let mut manifest: toml::Value = toml::from_str("[dependencies.feathrise_runtime]\nfeatures=['existing']").unwrap();
        enable_validation_features(&mut manifest).unwrap();
        enable_validation_features(&mut manifest).unwrap();
        assert_eq!(manifest["dependencies"]["feathrise_runtime"]["features"].as_array().unwrap(), &vec![
            toml::Value::String("existing".into()), toml::Value::String("validation".into()),
        ]);
    }

    struct OwnedDirectory(PathBuf);
    impl OwnedDirectory {
        fn new() -> Self {
            let directory = std::env::temp_dir().join(format!(
                "feathrise-native-fixture-{}-{}",
                std::process::id(),
                std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
            ));
            fs::create_dir(&directory).unwrap();
            Self(directory.canonicalize().unwrap())
        }

        fn owner(&self) {
            write_new(&self.0.join(OWNER_FILE), &serde_json::to_vec(&json!({
                "schema":1,"purpose":OWNER_PURPOSE,"work_root":self.0
            })).unwrap()).unwrap();
        }
    }
    impl Drop for OwnedDirectory {
        fn drop(&mut self) {
            // 仅回收本测试create_dir成功的唯一临时根，先验证绝对路径身份与临时父目录。
            assert_eq!(self.0.parent(), Some(std::env::temp_dir().canonicalize().unwrap().as_path()));
            assert_eq!(self.0.canonicalize().unwrap(), self.0);
            assert!(self.0.file_name().unwrap().to_string_lossy().starts_with("feathrise-native-fixture-"));
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn fixture_requires_matching_exclusive_parent_owner() {
        let directory = OwnedDirectory::new();
        let project = directory.0.join("project");
        fs::create_dir(&project).unwrap();
        assert!(owned_project_root(&project).is_err());
        directory.owner();
        assert_eq!(owned_project_root(&project).unwrap(), project);
        let other = directory.0.join("other");
        fs::create_dir(&other).unwrap();
        fs::write(directory.0.join(OWNER_FILE), serde_json::to_vec(&json!({
            "schema":1,"purpose":OWNER_PURPOSE,"work_root":other
        })).unwrap()).unwrap();
        assert!(owned_project_root(&project).is_err());
    }

    #[test]
    fn fixture_never_replaces_a_modified_empty_project() {
        let directory = OwnedDirectory::new();
        directory.owner();
        let project = directory.0.join("project");
        fs::create_dir(&project).unwrap();
        fs::create_dir(project.join(".editor")).unwrap();
        write_new(&project.join("Cargo.toml"), b"[package]\nname=\"feathrise_game_template\"\nversion=\"0.1.0\"\n").unwrap();
        let descriptor = json!({
            "format":2,"sdk_abi":crate::project::LEGACY_SDK_ABI,"id":"045f04e0-1234-4abc-8def-123456789abc",
            "name":"fixture","package":"feathrise_game_template","cargo_manifest":"Cargo.toml",
            "asset_roots":["assets"],"editor_data":".editor"
        });
        let descriptor = feathrise_project::serialize_descriptor(&descriptor).unwrap();
        write_new(&project.join(crate::project::TOML_DESCRIPTOR), descriptor.as_bytes()).unwrap();
        let assets = project.join("assets");
        feathrise_project::seed::create_empty(&assets).unwrap();
        fs::write(assets.join("scenes/catalog.scene_catalog.json"), b"author-owned-modification").unwrap();
        let before = empty_tree(&assets).unwrap();
        let error = prepare(&project, "fixture").unwrap_err();
        assert!(error.contains("空骨架"), "{error}");
        assert_eq!(empty_tree(&assets).unwrap(), before);
        assert!(!project.join(STAGING_ASSETS).exists());
        assert!(!project.join(EMPTY_BACKUP).exists());
    }

    #[test]
    fn procedural_animation_has_real_named_translation_keys_and_valid_chunks() {
        let directory = OwnedDirectory::new();
        write_animation(&directory.0).unwrap();
        let bytes = fs::read(directory.0.join("scene/animation.glb")).unwrap();
        let word = |offset| u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap());
        assert_eq!(&bytes[..4], b"glTF");
        assert_eq!(word(4), 2);
        assert_eq!(word(8) as usize, bytes.len());
        assert_eq!(word(16), 0x4e4f534a);
        let json_len = word(12) as usize;
        let document: Value = serde_json::from_slice(&bytes[20..20 + json_len]).unwrap();
        let binary_header = 20 + json_len;
        assert_eq!(word(binary_header + 4), 0x004e4942);
        assert_eq!(word(binary_header) as usize + binary_header + 8, bytes.len());
        assert_eq!(document["nodes"][0]["name"], "NativeAnimation");
        assert_eq!(document["animations"][0]["channels"][0]["target"]["path"], "translation");
        assert_eq!(document["accessors"][1]["count"], 2);
        assert_eq!(document["accessors"][2]["count"], 2);
        let binary = &bytes[binary_header + 8..];
        let float = |offset| f32::from_le_bytes(binary[offset..offset + 4].try_into().unwrap());
        assert_eq!((float(36), float(40)), (0., 1.));
        assert_eq!((float(56), float(60), float(64)), (0., 0.1, 0.));
    }

    #[test]
    fn model_vegetation_source_and_adjacent_texture_survive_other_probe_hot_reload() {
        let directory = OwnedDirectory::new();
        copy_probe(&directory.0, false).unwrap();
        let sources = copy_model_vegetation_probe(&directory.0).unwrap();
        // 重现另一专项替换同名GLB与贴图；种植预设必须仍看到完整原型和原相邻贴图。
        fs::write(directory.0.join("scene/probe.glb"), b"other-model-hot-reload").unwrap();
        fs::write(directory.0.join("scene/albedo.png"), b"other-texture-hot-reload").unwrap();
        for (index, source, destination) in [
            (0, "probe.glb", "vegetation-probe.glb"), (1, "albedo.png", "albedo.png"),
        ] {
            let relative = format!("{MODEL_VEGETATION_FOLDER}/{destination}");
            let bytes = fs::read(directory.0.join(&relative)).unwrap();
            assert_eq!(bytes, scene_fixture(source).unwrap());
            let digest: String = Sha256::digest(&bytes).iter().map(|byte| format!("{byte:02x}")).collect();
            assert_eq!(sources[index]["destination"], relative);
            assert_eq!(sources[index]["sha256"], digest);
        }
    }
}
