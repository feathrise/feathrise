//! 通过正式复制事务验证 RPG 角色文档归属，以及两次复制对共享预设的保留。

use super::copy_scene;
use feathrise_editor_assets::files::{read_scene_catalog, read_scene_manifest_for_reference_check};
use feathrise_scene_content::{
    SCENE_CATALOG_ASSET_PATH, SCENE_SCHEMA_VERSION, SceneCatalogAsset, SceneCatalogEntry, SceneId,
    ScenePlacementsAsset, ScenePortalsAsset, authoring_io::parse_json_bytes,
};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
    time::{SystemTime, UNIX_EPOCH},
};

struct Fixture {
    root: PathBuf,
    source: SceneCatalogEntry,
    characters_file: &'static str,
}

impl Fixture {
    fn new(registered: bool) -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "feathrise-copy-roles-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir(&root).unwrap();
        let folder = if registered { "scenes/守卫区.版本#1" } else { "scenes/守卫区" };
        let characters_file = if registered {
            "配置/守卫.map_characters.json"
        } else {
            "characters.map_characters.json"
        };
        let source = SceneCatalogEntry {
            id: SceneId::parse("SCENE-role-source").unwrap(),
            display_name: "守卫区".to_owned(),
            folder: folder.to_owned(),
            published: true,
            placements_glb: false,
            surface_path: None,
            vegetation_path: None,
            water_path: None,
            boundary_path: None,
            characters_path: registered.then(|| format!("{folder}/{characters_file}")),
        };
        let fixture = Self {
            root,
            source,
            characters_file,
        };
        let source = &fixture.source;
        fs::create_dir_all(fixture.role_path().parent().unwrap()).unwrap();
        fixture.write_json(
            SCENE_CATALOG_ASSET_PATH,
            &SceneCatalogAsset {
                schema_version: SCENE_SCHEMA_VERSION,
                scenes: vec![source.clone()],
            },
        );
        fixture.write_json(
            &source.manifest_path(),
            &json!({
                "schema_version": SCENE_SCHEMA_VERSION,
                "id": &source.id,
                "display_name": &source.display_name,
                "runtime_scene": "data_driven",
                "world_min": [-4.0, -4.0],
                "world_max": [4.0, 4.0],
                "default_spawn": [0.0, 0.0, 0.0],
                "terrains": [],
                "asset_roots": [&source.folder],
            }),
        );
        fixture.write_json(
            &source.placements_path(),
            &ScenePlacementsAsset {
                scene_id: source.id.clone(),
                ..Default::default()
            },
        );
        fixture.write_json(
            &source.portals_path(),
            &ScenePortalsAsset {
                scene_id: source.id.clone(),
                ..Default::default()
            },
        );
        fixture
    }

    fn write_json(&self, relative: &str, value: &impl serde::Serialize) {
        fs::write(self.root.join(relative), serde_json::to_vec(value).unwrap()).unwrap();
    }

    fn role_path(&self) -> PathBuf {
        self.root
            .join(&self.source.folder)
            .join(self.characters_file)
    }

    fn roles(&self) -> Value {
        json!({
            "schema_version": 1,
            "map_id": &self.source.id,
            "load_distance": 120.0,
            "unload_distance": 160.0,
            "points": [{
                "id": "guard-point",
                "label": self.source.id.as_str(),
                "preset_id": "shared-gate-guard",
                "position": [0.0, 0.0, 0.0],
                "patrol_route": {"mode": "ping_pong", "points": [
                    {"id": "watch-gate", "position": [1.0, 0.0, 0.0], "wait_seconds": 2.0},
                    {"id": "watch-road", "position": [2.0, 0.0, 0.0]}
                ]}
            }],
            "regions": [],
            "layers": [{
                "id": "guard-layer", "label": "守卫", "visible": true,
                "preset_id": "shared-gate-guard", "sources": ["guard-point"]
            }]
        })
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root); // 仅回收本例成功独占创建的目录。
    }
}

fn read_json(path: &Path) -> Value {
    let bytes = fs::read(path).unwrap();
    parse_json_bytes(&bytes).unwrap()
}

#[test]
fn catalog_and_private_extensions_survive_create_copy_delete_and_reopen() {
    use feathrise_editor_scene_model::io::{
        NewSceneTerrainMode, SceneDeletionMode, creation_input::validated_creation_request,
        scene_deletion_request,
    };
    const PRECISE: &str = "18446744073709551615999";
    let fixture = Fixture::new(true);
    let root = &fixture.root;
    let catalog = root.join(SCENE_CATALOG_ASSET_PATH);
    let mut data = read_json(&catalog);
    data["vendor"] = json!({"v": [1, 2]});
    data["scenes"][0]["extra"] = json!({"value": "precise"});
    let with_bom = |v: Value| format!("\u{feff}{}", v.to_string().replace("\"precise\"", PRECISE));
    fs::write(&catalog, with_bom(data)).unwrap();
    let manifest = root.join(fixture.source.manifest_path());
    let mut data = read_json(&manifest);
    data["extra"] = json!({"value": "precise"});
    let original = with_bom(data);
    fs::write(&manifest, &original).unwrap();
    let portals = root.join(fixture.source.portals_path());
    fs::write(&portals, with_bom(read_json(&portals))).unwrap();
    fs::write(fixture.role_path(), with_bom(fixture.roles())).unwrap();

    let request = validated_creation_request("临时图", "", "", "", NewSceneTerrainMode::Empty).unwrap();
    let created = crate::create::create_scene(root, request).unwrap();
    let copy = copy_scene(root, &fixture.source.id, "守卫副本", &AtomicBool::new(false), |_| {}).unwrap();
    let before = read_scene_catalog(root).unwrap();
    let entry = &before.scenes[1];
    assert_eq!(entry.id, created.scene_id);
    let request = scene_deletion_request(entry).unwrap();
    crate::delete::delete_scene_at(root, &request, SceneDeletionMode::Recycle).unwrap();

    // 中间条目删除后，扩展仍在各自的来源和副本上。逐项复读，排除仅目录层面看似成功。
    let reopened = read_scene_catalog(root).unwrap();
    assert_eq!(reopened.scenes.len(), 2);
    assert_eq!(reopened.scenes[0].id, fixture.source.id);
    assert_eq!(reopened.scenes[1].id, copy.scene_id);
    let raw = fs::read_to_string(&catalog).unwrap();
    assert!(raw.starts_with('\u{feff}'));
    assert_eq!(raw.matches(PRECISE).count(), 2);
    assert_eq!(read_json(&catalog)["vendor"], json!({"v": [1, 2]}));
    for entry in &reopened.scenes {
        let manifest = read_scene_manifest_for_reference_check(root, entry).unwrap();
        assert_eq!(manifest.asset_roots, [entry.folder.clone()]);
        let raw = fs::read_to_string(root.join(entry.manifest_path())).unwrap();
        assert!(raw.starts_with('\u{feff}') && raw.contains(PRECISE));
    }
    assert_eq!(fs::read_to_string(manifest).unwrap(), original);
}

#[test]
fn ambiguous_catalog_extensions_block_copy_without_writing() {
    let fixture = Fixture::new(false);
    let catalog = fixture.root.join(SCENE_CATALOG_ASSET_PATH);
    let original = fs::read_to_string(&catalog).unwrap();
    for extension in [
        r#""extra":{"tag":1,"\u0074ag":2}"#.to_owned(),
        format!(r#""extra":{{"plugin_path":"{}/private.bin"}}"#, fixture.source.folder),
    ] {
        let input = original.replacen(r#""scenes":[{"#, &format!(r#""scenes":[{{{extension},"#), 1);
        assert_ne!(input, original);
        fs::write(&catalog, &input).unwrap();
        let result = copy_scene(&fixture.root, &fixture.source.id, "冲突图", &AtomicBool::new(false), |_| {});
        assert!(result.is_err());
        assert_eq!(fs::read_to_string(&catalog).unwrap(), input);
        assert!(!fixture.root.join("scenes/冲突图").exists());
    }
}

#[test]
fn future_water_document_is_not_rebound_to_new_scene() {
    let fixture = Fixture::new(false);
    let path = format!("{}/water.scene_water.json", fixture.source.folder);
    let catalog = fixture.root.join(SCENE_CATALOG_ASSET_PATH);
    let mut data = read_json(&catalog);
    data["scenes"][0]["water_path"] = json!(path);
    fixture.write_json(SCENE_CATALOG_ASSET_PATH, &data);
    let bytes = fs::read(&catalog).unwrap();
    let water = json!({"schema_version": u32::MAX, "scene_id": fixture.source.id, "layers":[]});
    fixture.write_json(&path, &water);
    let result = copy_scene(&fixture.root, &fixture.source.id, "未来图", &AtomicBool::new(false), |_| {});
    assert!(result.err().unwrap().contains("water.scene_water.json"));
    assert_eq!(fs::read(&catalog).unwrap(), bytes);
    assert_eq!(read_json(&fixture.root.join(path)), water);
    assert!(!fixture.root.join("scenes/未来图").exists());
}

#[test]
fn scene_copy_rekeys_registered_and_legacy_character_documents() {
    for registered in [true, false] {
        let fixture = Fixture::new(registered);
        let original = fixture.roles();
        let mut bytes = b"\xef\xbb\xbf".to_vec(); // 角色的正式读端接受 Windows UTF-8 BOM。
        bytes.extend(serde_json::to_vec(&original).unwrap());
        fs::write(fixture.role_path(), &bytes).unwrap();

        let cancelled = AtomicBool::new(false);
        let first = copy_scene(
            &fixture.root,
            &fixture.source.id,
            "守卫区 副本",
            &cancelled,
            |_| {},
        )
        .unwrap();
        let second = copy_scene(
            &fixture.root,
            &fixture.source.id,
            "守卫区 变体",
            &cancelled,
            |_| {},
        )
        .unwrap();
        assert_ne!(first.scene_id, second.scene_id);
        assert_eq!(fs::read(fixture.role_path()).unwrap(), bytes);

        let catalog = read_scene_catalog(&fixture.root).unwrap();
        assert_eq!(catalog.scenes.len(), 3);
        assert_eq!(
            catalog.scenes[0].characters_path,
            fixture.source.characters_path
        );
        for copied in [first, second] {
            assert_ne!(copied.scene_id, fixture.source.id);
            let entry = catalog
                .scenes
                .iter()
                .find(|entry| entry.id == copied.scene_id)
                .unwrap();
            let relative = format!("{}/{}", entry.folder, fixture.characters_file);
            assert_eq!(
                entry.characters_path.as_deref(),
                registered.then_some(relative.as_str())
            );
            let mut expected = original.clone();
            expected["map_id"] = json!(copied.scene_id);
            // 点位名故意等于旧场景ID，防止误改显示名；公用预设和巡逻路线也应原样保留。
            assert_eq!(read_json(&fixture.root.join(relative)), expected);
        }
    }
}

#[test]
fn scene_copy_rejects_a_character_document_owned_by_another_scene() {
    let fixture = Fixture::new(true);
    let mut roles = fixture.roles();
    roles["map_id"] = json!("SCENE-other-owner");
    let bytes = serde_json::to_vec(&roles).unwrap();
    fs::write(fixture.role_path(), &bytes).unwrap();
    let catalog = fixture.root.join(SCENE_CATALOG_ASSET_PATH);
    let original_catalog = fs::read(&catalog).unwrap();

    assert!(
        copy_scene(
            &fixture.root,
            &fixture.source.id,
            "归属错误副本",
            &AtomicBool::new(false),
            |_| {},
        )
        .is_err()
    );
    assert_eq!(fs::read(catalog).unwrap(), original_catalog);
    assert_eq!(fs::read(fixture.role_path()).unwrap(), bytes);
    assert!(!fixture.root.join("scenes/归属错误副本").exists());
}
