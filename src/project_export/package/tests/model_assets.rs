//! 资产测试使用既有字节运行夹具，核验迁移和包内原件，不以进程启动代替内容比较。
use super::*;
use crate::project_export::types::AssetMode;
use feathrise_project::{DESCRIPTOR_FILE_NAME, LEGACY_DESCRIPTOR_FILE_NAME};
use feathrise_scene_content as scene;
use serde_json::{Value, json};

fn copy_tree(from: &Path, to: &Path) -> Vec<PathBuf> {
    let tree = files::tree(from, &BuildControl::default()).unwrap();
    fs::create_dir_all(to).unwrap();
    for dir in tree.directories { fs::create_dir_all(to.join(dir)).unwrap(); }
    for path in &tree.files { fs::copy(from.join(path), to.join(path)).unwrap(); }
    tree.files.into_iter().collect()
}

// 仅给本次自建工程写旧描述。保留原工程，复核复制、改名、跨目录移动后所有资产根基于新目录重建。
fn relocate(f: &mut Fixture) {
    let copy = f.root.join("bevy_learn5_3d-旧工程副本");
    let moved = f.root.join("新 目录/bevy_learn5_3d-模型交付");
    copy_tree(&f.project.root, &copy);
    let original = fs::read(f.project.root.join(DESCRIPTOR_FILE_NAME)).unwrap();
    let mut value: Value = feathrise_project::parse_descriptor(DESCRIPTOR_FILE_NAME, &original).unwrap();
    value["name"] = json!("bevy_learn5_3d-模型交付");
    value["custom_field"]["旧模型"] = json!({"配置":[true, false],"整数":9007199254740993u64});
    fs::write(copy.join(LEGACY_DESCRIPTOR_FILE_NAME), serde_json::to_vec(&value).unwrap()).unwrap();
    fs::remove_file(copy.join(DESCRIPTOR_FILE_NAME)).unwrap();
    fs::create_dir(moved.parent().unwrap()).unwrap();
    fs::rename(copy, &moved).unwrap();
    let p = crate::project::open_for_editor(&moved).unwrap();
    assert_eq!(p.context.asset_roots, [moved.join("assets"), moved.join("secondary")]);
    assert_eq!(p, crate::project::open(&moved).unwrap());
    assert!(!p.same_session(&f.project));
    assert_eq!(fs::read(f.project.root.join(DESCRIPTOR_FILE_NAME)).unwrap(), original);
    let migrated = fs::read(moved.join(DESCRIPTOR_FILE_NAME)).unwrap();
    assert_eq!(feathrise_project::parse_descriptor::<Value>(DESCRIPTOR_FILE_NAME, &migrated).unwrap(), value);
    assert!(!moved.join(LEGACY_DESCRIPTOR_FILE_NAME).exists());
    // 沿用旧根的运行回执必须失败；按搬家后的真实源码身份重新发布字节运行夹具。
    let control = BuildControl::default();
    assert!(files::Plan::collect(&p, &f.bundle, &control).is_err());
    let identity = crate::code_iteration::export_source_identity(&p, &f.target, &control).unwrap();
    f.bundle = build_artifacts::publish(&f.target, &p.context.storage_key, &f.root.join("fixture_game.exe"), &[],
        json!({"project_id":p.id,"project_root":p.root,"profile":"render-dev","export_source_identity":identity}), &control).unwrap();
    f.project = p;
}

fn check_outputs(f: &Fixture, relative: &[PathBuf]) {
    let control = BuildControl::default();
    f.export_mode(AssetMode::External).unwrap();
    let moved = f.root.join("已移动游戏");
    fs::rename(f.output(), &moved).unwrap();
    manifest::verify(&moved, &f.project, &control, false).unwrap();
    f.export_mode(AssetMode::Pak).unwrap();
    let embedded = delivery::prepare_embedded(&f.project, &f.target, &control).unwrap();
    for path in relative {
        let key = path.to_str().unwrap();
        let bytes = fs::read(f.project.root.join(path)).unwrap();
        assert!(fs::read(moved.join(path)).unwrap() == bytes, "外置 {key}");
        assert!(pak_file(&f.output(), key).unwrap() == bytes, "PAK {key}");
        assert!(pak_file(&embedded.source, key).unwrap() == bytes, "嵌入快照 {key}");
    }
}

// 一张已发布场景，另一张无效草稿不能阻塞导出；同时保留新旧两份摆放，只有目录指定的一份有效。
fn scene_files(f: &Fixture, glb: bool) {
    let assets = f.project.root.join("assets");
    let dir = assets.join("scenes/SELECTED");
    fs::create_dir_all(&dir).unwrap();
    fs::write(assets.join(scene::SCENE_CATALOG_ASSET_PATH), json!({"schema_version":2,"scenes":[
        {"id":"SELECTED","display_name":"已保存","folder":"scenes/SELECTED/","published":true,"placements_glb":glb},
        {"id":"DRAFT","display_name":"草稿","folder":"scenes/DRAFT","published":false,"placements_glb":true}
    ]}).to_string()).unwrap();
    fs::write(dir.join(scene::SCENE_MANIFEST_FILE_NAME), json!({
        "schema_version":2,"id":"SELECTED","display_name":"已保存","runtime_scene":"data_driven",
        "world_min":[-32.,-32.],"world_max":[32.,32.],"default_spawn":[0.,2.,6.],"terrains":[],"asset_roots":["scene"]
    }).to_string()).unwrap();
    let mut records = json!({"schema_version":2,"scene_id":"SELECTED","placements":[{"id":"旧模型",
        "asset_path":"models/旧 模型.glb#Mesh0/Primitive0","translation":[0,0,0],"scale":[1,1,1],"yaw_degrees":0}]});
    if glb {
        let document = serde_json::from_value(records.clone()).unwrap();
        let bytes = scene::write_scene_placements_glb(&document, "scenes/SELECTED/scene.glb", None).unwrap();
        fs::write(dir.join(scene::SCENE_PLACEMENTS_GLB_FILE_NAME), bytes).unwrap();
        records["placements"][0]["asset_path"] = json!("不存在.glb");
    }
    fs::write(dir.join(scene::SCENE_PLACEMENTS_FILE_NAME), records.to_string()).unwrap();
}

fn as_glb(value: Value) -> Vec<u8> {
    let mut bytes = Vec::new();
    let tail = b"\x04\0\0\0TESTkeep";
    feathrise_editor_assets::glb_metadata::write_json_prefix(&mut bytes, &value, tail.len() as u64).unwrap();
    bytes.extend_from_slice(tail);
    bytes
}

// 内嵌一个三角形与一帧平移，唯一坏引用是动画目标没有从任一场景出发的节点路径。
fn detached_model() -> Vec<u8> {
    as_glb(json!({
        "asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],
        "nodes":[{"mesh":0},{"name":"断开的动画对象"}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],
        "buffers":[{"byteLength":52,"uri":"data:application/octet-stream;base64,AAAAAAAAAAAAAAAAAACAPwAAAAAAAAAAAAAAAAAAgD8AAAAAAAAAAAAAAAAAAAAAAAAAAA=="}],
        "bufferViews":[{"buffer":0,"byteLength":36},{"buffer":0,"byteOffset":36,"byteLength":4},
            {"buffer":0,"byteOffset":40,"byteLength":12}],
        "accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,0]},
            {"bufferView":1,"componentType":5126,"count":1,"type":"SCALAR","min":[0],"max":[0]},
            {"bufferView":2,"componentType":5126,"count":1,"type":"VEC3"}],
        "animations":[{"name":"平移","samplers":[{"input":1,"output":2}],
            "channels":[{"sampler":0,"target":{"node":1,"path":"translation"}}]}]
    }))
}

#[test]
fn detached_animation_blocks_all_deliveries_without_repairing_the_source_or_replacing_the_game() {
    let f = Fixture::new();
    f.export_mode(AssetMode::External).unwrap();
    let marker = f.output().join(manifest::MARKER);
    let original = fs::read(&marker).unwrap();
    scene_files(&f, true);
    let relative = PathBuf::from("assets/models/旧 模型.glb");
    let path = f.project.root.join(&relative);
    fs::create_dir(path.parent().unwrap()).unwrap();
    let broken = detached_model();
    fs::write(&path, &broken).unwrap();
    let reason = scene::validate_glb_references(&broken).unwrap_err();
    assert!(reason.contains("animations[0].channels[0]") && reason.contains("nodes[1]"), "{reason}");
    for error in [
        f.export_mode(AssetMode::External).unwrap_err(),
        f.export_mode(AssetMode::Pak).unwrap_err(),
        delivery::prepare_embedded(&f.project, &f.target, &BuildControl::default()).err().unwrap(),
    ] {
        assert!(error.contains("models/旧 模型.glb") && error.contains(&reason), "{error}");
    }
    assert_eq!(fs::read(&marker).unwrap(), original);
    assert_eq!(fs::read(&path).unwrap(), broken);
    // 只显式采用 SDK 修复候选，三种交付方式都要逐字节保留这份带非默认保留场景的模型。
    fs::write(&path, scene::references::repair_glb_references(&broken).unwrap()).unwrap();
    check_outputs(&f, &[relative, "assets/scenes/SELECTED/scene.glb".into()]);
}

#[test]
fn unpublished_scene_glb_is_checked_when_instantiated_from_a_playable_scene() {
    let f = Fixture::new();
    scene_files(&f, true);
    let assets = f.project.root.join("assets");
    fs::create_dir(assets.join("models")).unwrap();
    fs::write(assets.join("models/旧 模型.glb"), scene::references::repair_glb_references(&detached_model()).unwrap()).unwrap();
    let parent = assets.join("scenes/SELECTED").join(scene::SCENE_MANIFEST_FILE_NAME);
    let mut manifest: Value = serde_json::from_slice(&fs::read(&parent).unwrap()).unwrap();
    let sub = assets.join("scenes/DRAFT");
    fs::create_dir(&sub).unwrap();
    let mut child = manifest.clone();
    child["id"] = json!("DRAFT");
    fs::write(sub.join(scene::SCENE_MANIFEST_FILE_NAME), child.to_string()).unwrap();
    let path = sub.join(scene::SCENE_PLACEMENTS_GLB_FILE_NAME);
    let records = scene::ScenePlacementsAsset { scene_id: scene::SceneId("DRAFT".into()), ..Default::default() };
    let valid = scene::write_scene_placements_glb(&records, "scenes/DRAFT/scene.glb", None).unwrap();
    let (json, _) = feathrise_editor_assets::glb_metadata::split_json(&valid).unwrap();
    let mut document: Value = serde_json::from_slice(json).unwrap();
    document["scenes"][0]["nodes"] = json!([999]);
    let broken = as_glb(document);
    fs::write(&path, &broken).unwrap();
    let control = BuildControl::default();
    files::Plan::project_files(&f.project, &control).unwrap(); // 没有引用时仍是独立草稿。
    manifest["subscenes"] = json!([{"id":"child","source_scene_id":"DRAFT","notes":{"source_scene_id":"未引用"}}]);
    fs::write(parent, manifest.to_string()).unwrap();
    let error = files::Plan::project_files(&f.project, &control).unwrap_err();
    let reason = scene::validate_glb_references(&broken).unwrap_err();
    assert!(error.contains("scenes/DRAFT/scene.glb") && error.contains(&reason), "{error}");
    fs::write(path, valid).unwrap();
    files::Plan::project_files(&f.project, &control).unwrap();
}

#[test]
fn controller_clip_checks_the_runtime_glb_even_with_a_valid_base_model() {
    let f = Fixture::new();
    scene_files(&f, false);
    let assets = f.project.root.join("assets");
    let placement = assets.join("scenes/SELECTED").join(scene::SCENE_PLACEMENTS_FILE_NAME);
    let mut records: scene::ScenePlacementsAsset = serde_json::from_slice(&fs::read(&placement).unwrap()).unwrap();
    records.placements[0].asset_path = "base#1.glb".into();
    assert!(records.placements[0].asset_target.set_animation_controller(Some("move#1.animation_controller.json".into())));
    fs::write(placement, serde_json::to_vec(&records).unwrap()).unwrap();
    fs::write(assets.join("move#1.animation_controller.json"), json!({
        "schema_version":1,"preview_model":"未采用.glb","parameters":[],
        "layers":[{"kind":"base","initial":"move","transitions":[],"states":[{
            "id":"move","name":"平移","looping":true,"mask":"full_body","position":[0,0],
            "clip":{"path":"motion#2.GLB","name":"平移"}
        }]}]
    }).to_string()).unwrap();
    let broken = detached_model();
    let repaired = scene::references::repair_glb_references(&broken).unwrap();
    fs::write(assets.join("base#1.glb"), &repaired).unwrap();
    fs::write(assets.join("motion#2.GLB"), broken).unwrap();
    let control = BuildControl::default();
    let error = files::Plan::project_files(&f.project, &control).unwrap_err();
    assert!(error.contains("motion#2.GLB") && error.contains("nodes[1]"), "{error}");
    fs::write(assets.join("motion#2.GLB"), repaired).unwrap();
    files::Plan::project_files(&f.project, &control).unwrap();
}

#[test]
fn copied_legacy_project_keeps_external_textures_recipe_and_unknown_chunks_across_delivery_modes() {
    let mut f = Fixture::new();
    scene_files(&f, true);
    let assets = f.project.root.join("assets");
    fs::create_dir(assets.join("models")).unwrap();
    fs::write(assets.join("models/旧 模型.glb"), as_glb(json!({
        "asset":{"version":"2.0"},"images":[{"uri":"../%E5%8F%B6%20a.png"},{"uri":"data:image/png;base64,AA=="}],
        "buffers":[{"byteLength":4,"uri":"mesh.bin"}],"extras":{"uri":"draft.png","feathrise_topology":[0,1,2]},
        "extensions":{"VENDOR_preserve":{"extra":12}}
    }))).unwrap();
    fs::write(assets.join("叶 a.png"), b"texture").unwrap();
    fs::write(assets.join("models/mesh.bin"), b"mesh").unwrap();
    fs::write(assets.join("models/draft.glb"), b"unfinished").unwrap();
    relocate(&mut f);
    check_outputs(&f, &["assets/叶 a.png","assets/models/mesh.bin","assets/models/旧 模型.glb",
        "assets/scenes/SELECTED/scene.glb","assets/models/draft.glb"].map(PathBuf::from));
}

#[test]
fn legacy_placement_uses_the_registered_secondary_root_for_external_buffers() {
    let f = Fixture::new();
    scene_files(&f, false);
    let saved = f.project.root.join("assets/scenes/SELECTED").join(scene::SCENE_PLACEMENTS_FILE_NAME);
    let mut records: Value = serde_json::from_slice(&fs::read(&saved).unwrap()).unwrap();
    let model = f.project.root.join("secondary/models/tree#青.gltf");
    fs::write(&model, json!({"asset":{"version":"2.0"},"buffers":[{"uri":"../old%20mesh.bin","byteLength":4}]}).to_string()).unwrap();
    fs::write(f.project.root.join("assets/old mesh.bin"), b"fake").unwrap();
    // 旧尾签仅检查历史文件的交付依赖。实际打包采用物理路径和单列目标。
    for label in ["#Scene0", ""] {
        records["placements"][0]["asset_path"] = json!(format!("root1://models/tree#青.gltf{label}"));
        if label.is_empty() { records["placements"][0]["asset_target"] = json!(scene::ScenePlacementAssetTarget::Scene0); }
        fs::write(&saved, records.to_string()).unwrap();
        let error = files::Plan::project_files(&f.project, &BuildControl::default()).unwrap_err();
        assert!(error.contains("secondary") && error.contains("old mesh.bin"), "{error}");
    }
    fs::write(f.project.root.join("secondary/old mesh.bin"), b"mesh").unwrap();
    f.export_mode(AssetMode::Pak).unwrap();
    assert_eq!(pak_file(&f.output(), "secondary/old mesh.bin").unwrap(), b"mesh");
}

#[test]
fn missing_and_external_model_dependencies_fail_before_replacing_an_existing_game() {
    let f = Fixture::new();
    let control = BuildControl::default();
    f.export_mode(AssetMode::External).unwrap();
    let marker = f.output().join(manifest::MARKER);
    let original = fs::read(&marker).unwrap();
    scene_files(&f, false);
    let model = f.project.root.join("assets/models/旧 模型.glb");
    fs::create_dir(model.parent().unwrap()).unwrap();
    for (uri, message) in [("", "旧 模型.glb"), ("../missing.png","missing.png"), ("%2E%2E/../outside.png","越出资产根"),
        ("file:///C:/outside.png","相对 URI"), ("bad%xx.png","编码无效"), ("leaf%23.png","解析路径不一致")] {
        if !uri.is_empty() {
            fs::write(&model, as_glb(json!({"asset":{"version":"2.0"},"images":[{"uri":uri}]}))).unwrap();
        }
        let error = f.export_mode(AssetMode::Pak).unwrap_err();
        assert!(error.contains(message), "{uri} {error}");
        assert!(delivery::prepare_embedded(&f.project, &f.target, &control).is_err());
        assert_eq!(fs::read(&marker).unwrap(), original);
    }
}

#[test]
#[ignore = "FEATHRISE_TEST_MODEL_ASSETS 指向只读真实资源目录；在本轮隔离副本运行完整交付"]
fn real_model_assets_migrate_move_and_export() {
    let from = PathBuf::from(std::env::var_os("FEATHRISE_TEST_MODEL_ASSETS").expect("指定真实资产根"));
    let mut f = Fixture::new();
    let paths = copy_tree(&from, &f.project.root.join("assets"));
    let models = paths.iter().filter(|p| feathrise_editor_assets::files::gltf_uri::is_model(p)).count();
    assert!(models > 0);
    let files: Vec<_> = paths.iter().map(|p| Path::new("assets").join(p)).collect();
    relocate(&mut f);
    check_outputs(&f, &files);
    eprintln!("逐件对比 {} 个文件，含 {models} 个模型", files.len());
}

/// 复用本机模板和原游戏导出线程。真实启动由实窗验收单独执行，本测试只生成可携带的游戏包。
#[test]
#[cfg(feature = "validation")]
#[ignore = "仅限带本地 SDK 覆盖的开发树，需指定 FEATHRISE_TEST_MODEL_ASSETS；保留本轮独占目录供实窗复验"]
fn export_local_game_with_real_models() {
    let from = PathBuf::from(std::env::var_os("FEATHRISE_TEST_MODEL_ASSETS").expect("指定真实资产根"));
    let editor = Path::new(env!("CARGO_MANIFEST_DIR"));
    let workspace = editor.parent().unwrap();
    assert!(editor.join(".cargo/local-dev.toml").is_file());
    let work = workspace.join("target").join(format!("model-export-{}", bevy::asset::uuid::Uuid::new_v4()));
    fs::create_dir_all(work.parent().unwrap()).unwrap();
    fs::create_dir(&work).unwrap();
    // 第二组往返样本只复用上一轮独占编译缓存，源码、资产、工程和交付目录仍分别新建。
    let target = if let Ok(id) = std::env::var("FEATHRISE_TEST_MODEL_CACHE_ID") {
        let id = bevy::asset::uuid::Uuid::parse_str(&id).unwrap();
        paths::checked(&workspace.join("target").join(format!("model-export-{id}")).join("构建"), true).unwrap()
    } else {
        let target = work.join("构建");
        fs::create_dir(&target).unwrap();
        target
    };
    let name = format!("{}-模型导出", workspace.file_name().unwrap().to_string_lossy());
    let control = BuildControl::default();
    let root = crate::project_template::create_with_control(&work.join(&name), &name, editor, &control).unwrap();
    let manifest = crate::project_template::read_cargo_manifest(&root.join("Cargo.toml")).unwrap();
    let sdk = Path::new(manifest["dependencies"]["feathrise_runtime"]["path"].as_str().unwrap());
    assert_eq!(sdk.canonicalize().unwrap(), workspace.join("feathrise_runtime").canonicalize().unwrap());
    let patches = workspace.join("feathrise_patches").canonicalize().unwrap();
    let overrides = manifest["patch"]["crates-io"].as_table().unwrap();
    assert!(!overrides.is_empty());
    for entry in overrides.values() {
        let patch = Path::new(entry["path"].as_str().unwrap()).canonicalize().unwrap();
        assert!(patch.starts_with(&patches), "补丁不属于本地配套目录 {}", patch.display());
    }
    let files = copy_tree(&from, &root.join("assets"));
    let project = crate::project::open_for_editor(&root).unwrap();
    let options = crate::project_export::types::ExportOptions {
        profile: feathrise_editor_core::ProjectBuildProfile::Debug, features: vec!["validation".into()], ..Default::default()
    };
    let (progress, _events) = mpsc::sync_channel(64);
    eprintln!("正式导出工程 {}", root.display());
    let receipt = crate::project_export::worker::run(&project, &target, Path::new("output"), &options, &control, &progress).unwrap();
    let delivered = work.join("独立游戏");
    fs::rename(&receipt.directory, &delivered).unwrap();
    manifest::verify(&delivered, &project, &control, false).unwrap();
    for path in &files {
        assert!(fs::read(from.join(path)).unwrap() == fs::read(delivered.join("assets").join(path)).unwrap(), "{}", path.display());
    }
    eprintln!("已核对 {} 个源文件并迁移到 {}", files.len(), delivered.display());
}
