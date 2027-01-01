//! 资料事务只写名称备注，并保留独立网格和LOD的真实文件回归。
use super::*;
use feathrise_editor_scene_browser::edit_on_disk;
use feathrise_scene_content::{SceneId, SceneCatalogEntry};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

struct Fixture {
    root: PathBuf,
    entry: SceneCatalogEntry,
    target: SceneEditTarget,
}
impl Fixture {
    fn new() -> Self {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "map-metadata-{}-{}",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(root.join("scenes/MAP-fixture")).unwrap();
        let catalog = serde_json::json!({"schema_version":2,"scenes":[
            {"id":"MAP-fixture","display_name":"原名称","folder":"scenes/MAP-fixture","published":true}
        ]});
        let value = serde_json::json!({
            "schema_version":2,"id":"MAP-fixture","display_name":"原名称","runtime_scene":"data_driven",
            "world_min":[-512,-512],"world_max":[512,512],"default_spawn":[0,2,0],
            "terrains":[{
                "id":"primary","display_name":"Clipmap网格","enabled":true,
                "transform":{"translation":[0,0,0],"yaw_degrees":0,"scale":[1,1,1]},
                "world_min":[-512,-512],"world_max":[512,512],
                "terrain":{"kind":"sparse_clipmap","glb_path":"","height_path":"scenes/MAP-fixture/terrain/height_tiles.scene_height_manifest.json",
                    "resolution":[4097,4097],"base_height":-80,"height_scale":160,
                    "collision_lods":[{"max_distance_meters":16,"spacing_multiplier":1},{"max_distance_meters":64,"spacing_multiplier":4}],
                    "display_lods":[{"outer_half_extent_meters":16,"spacing_multiplier":1},{"outer_half_extent_meters":null,"spacing_multiplier":64}]}
            }],
            "future_author_field":[1,2,3]
        });
        let catalog: SceneCatalogAsset = serde_json::from_value(catalog).unwrap();
        let entry = catalog.scenes[0].clone();
        std::fs::write(
            root.join(SCENE_CATALOG_ASSET_PATH),
            serde_json::to_vec(&catalog).unwrap(),
        )
        .unwrap();
        std::fs::write(
            root.join(entry.manifest_path()),
            serde_json::to_vec(&value).unwrap(),
        )
        .unwrap();
        let target = SceneEditTarget {
            id: entry.id.clone(),
            original_name: "原名称".into(),
            original_notes: String::new(),
        };
        Self {
            root,
            entry,
            target,
        }
    }
    fn bytes(&self) -> (Vec<u8>, Vec<u8>) {
        (
            std::fs::read(self.root.join(SCENE_CATALOG_ASSET_PATH)).unwrap(),
            std::fs::read(self.root.join(self.entry.manifest_path())).unwrap(),
        )
    }
    fn save(&self, name: &str, notes: &str) -> Result<EditedScene, String> {
        edit_on_disk(&self.root, &self.entry, &self.target, name, notes)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        assert!(self.root.starts_with(std::env::temp_dir()));
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn metadata_save_never_reads_height_sources_or_changes_mesh_lods() {
    let fixture = Fixture::new();
    let before = fixture.bytes();
    fixture.save("原名称", "新备注\n第二行").unwrap();
    let after = fixture.bytes();
    assert_eq!(before.0, after.0);
    let before: serde_json::Value = serde_json::from_slice(&before.1).unwrap();
    let after: serde_json::Value = serde_json::from_slice(&after.1).unwrap();
    assert_eq!(before["terrains"], after["terrains"]);
    assert_eq!(before["future_author_field"], after["future_author_field"]);
    assert_eq!(after["notes"], "新备注\n第二行");
    assert!(after.get("terrain").is_none());
    assert!(!fixture.root.join("scenes/MAP-fixture/terrain").exists());
}

#[test]
fn notes_then_rename_preserve_both_boms_extension_numbers_and_legacy_settings() {
    use feathrise_scene_content::authoring_io::parse_json_bytes;
    use serde_json::{Value, json};
    const PRECISE: &str = "18446744073709551615999";
    let mut fixture = Fixture::new();
    let (catalog, manifest) = fixture.bytes();
    let mut catalog: Value = parse_json_bytes(&catalog).unwrap();
    let mut manifest: Value = parse_json_bytes(&manifest).unwrap();
    catalog["scenes"][0]["vendor"] = json!({"number":"precise"});
    manifest["vendor"] = json!({"nested":{"number":"precise"}});
    let encode = |v: &Value| format!("\u{feff}{}", v.to_string().replace("\"precise\"", PRECISE));
    let catalog = encode(&catalog);
    let manifest = encode(&manifest);
    std::fs::write(fixture.root.join(SCENE_CATALOG_ASSET_PATH), &catalog).unwrap();
    std::fs::write(fixture.root.join(fixture.entry.manifest_path()), &manifest).unwrap();
    let mut expected: Value = parse_json_bytes(manifest.as_bytes()).unwrap();
    // 旧文件带有非零出生点且省略环境，资料编辑不能顺带执行整图保存的迁移。
    fixture.save("原名称", "只改备注").unwrap();
    let (unchanged, noted) = fixture.bytes();
    assert_eq!(unchanged, catalog.as_bytes());
    expected["notes"] = json!("只改备注");
    assert_eq!(parse_json_bytes::<Value>(&noted).unwrap(), expected);

    fixture.target.original_notes = "只改备注".into();
    fixture.save("新名称", "").unwrap();
    let (updated, renamed) = fixture.bytes();
    let mut index: Value = parse_json_bytes(catalog.as_bytes()).unwrap();
    index["scenes"][0]["display_name"] = json!("新名称");
    expected["display_name"] = json!("新名称");
    expected.as_object_mut().unwrap().remove("notes");
    assert_eq!(parse_json_bytes::<Value>(&updated).unwrap(), index);
    assert_eq!(parse_json_bytes::<Value>(&renamed).unwrap(), expected);
    for raw in [noted, updated, renamed] {
        assert!(raw.starts_with(b"\xef\xbb\xbf"));
        assert!(std::str::from_utf8(&raw).unwrap().contains(PRECISE));
    }
}

#[test]
fn scene_rename_updates_standard_glb_name_and_rejects_another_owner() {
    use feathrise_scene_content::{SceneId, ScenePlacementsAsset, authoring_io::bytes_hash};
    let mut fixture = Fixture::new();
    fixture.entry.placements_glb = true;
    let catalog_path = fixture.root.join(SCENE_CATALOG_ASSET_PATH);
    let mut catalog: SceneCatalogAsset = serde_json::from_slice(&fixture.bytes().0).unwrap();
    catalog.scenes[0] = fixture.entry.clone();
    std::fs::write(catalog_path, serde_json::to_vec(&catalog).unwrap()).unwrap();
    let path = fixture.entry.placements_path();
    let glb_path = fixture.root.join(&path);
    let create = |scene_id| feathrise_scene_glb::write_scene_placements_glb(
        &ScenePlacementsAsset { scene_id, ..Default::default() }, &path, None,
    ).unwrap();
    let other = create(SceneId::parse("SCENE-other").unwrap());
    std::fs::write(&glb_path, &other).unwrap();
    let before = fixture.bytes();
    assert!(fixture.save("副本", "不应提交").is_err());
    assert_eq!(fixture.bytes(), before);
    assert_eq!(std::fs::read(&glb_path).unwrap(), other);
    let original = create(fixture.entry.id.clone());
    std::fs::write(&glb_path, &original).unwrap();
    let result = fixture.save("新码头", "").unwrap();
    let saved = std::fs::read(glb_path).unwrap();
    assert_eq!(result.glb_hashes, Some((bytes_hash(&original), bytes_hash(&saved))));
    assert!(feathrise_scene_glb::sync_scene_glb_names(&saved, fixture.entry.id.as_str(), "新码头").unwrap().is_none());
}

#[test]
fn standard_scene_name_rejects_stale_form_and_allows_matching_index_repair() {
    let mut fixture = Fixture::new();
    fixture.entry.placements_glb = true;
    let mut catalog: SceneCatalogAsset = serde_json::from_slice(&fixture.bytes().0).unwrap();
    catalog.scenes[0] = fixture.entry.clone();
    std::fs::write(fixture.root.join(SCENE_CATALOG_ASSET_PATH), serde_json::to_vec(&catalog).unwrap()).unwrap();
    let relative = fixture.entry.placements_path();
    let glb_path = fixture.root.join(&relative);
    let original = feathrise_scene_glb::write_scene_placements_glb(
        &feathrise_scene_content::ScenePlacementsAsset { scene_id: fixture.entry.id.clone(), ..Default::default() },
        &relative, None,
    ).unwrap();
    let external = feathrise_scene_glb::sync_scene_glb_names(&original, fixture.entry.id.as_str(), "外部改名")
        .unwrap().unwrap();
    std::fs::write(&glb_path, &external).unwrap();
    let before = fixture.bytes();
    for name in ["原名称", "表单改名"] {
        assert!(fixture.save(name, "试改备注").err().unwrap().contains("外部改名"));
        assert_eq!(fixture.bytes(), before);
        assert_eq!(std::fs::read(&glb_path).unwrap(), external);
    }
    let result = fixture.save("外部改名", "同步").unwrap();
    assert!(result.glb_hashes.is_none());
    assert_eq!(std::fs::read(glb_path).unwrap(), external);
    let (catalog, manifest) = fixture.bytes();
    assert_eq!(serde_json::from_slice::<SceneCatalogAsset>(&catalog).unwrap().scenes[0].display_name, "外部改名");
    assert_eq!(serde_json::from_slice::<SceneManifestAsset>(&manifest).unwrap().display_name, "外部改名");
}

#[test]
fn chinese_rename_publishes_catalog_and_manifest_together() {
    let fixture = Fixture::new();
    fixture.save("  中文新名称  ", "备注").unwrap();
    let (catalog, manifest) = fixture.bytes();
    let catalog: SceneCatalogAsset = serde_json::from_slice(&catalog).unwrap();
    let manifest: SceneManifestAsset = serde_json::from_slice(&manifest).unwrap();
    assert_eq!(catalog.scenes[0].display_name, "中文新名称");
    assert_eq!(manifest.display_name, "中文新名称");
    assert_eq!(manifest.notes, "备注");
}

#[test]
fn geometry_changed_after_open_is_preserved_by_metadata_only_save() {
    let fixture = Fixture::new();
    let path = fixture.root.join(fixture.entry.manifest_path());
    let mut current: serde_json::Value = serde_json::from_slice(&fixture.bytes().1).unwrap();
    current["terrains"][0]["terrain"]["display_lods"][0]["outer_half_extent_meters"] = 20.into();
    std::fs::write(path, serde_json::to_vec(&current).unwrap()).unwrap();
    fixture.save("原名称", "只改资料").unwrap();
    let saved: serde_json::Value = serde_json::from_slice(&fixture.bytes().1).unwrap();
    assert_eq!(saved["terrains"], current["terrains"]);
}

#[test]
fn concurrent_metadata_changes_and_invalid_names_leave_disk_untouched() {
    for concurrent in [false, true] {
        let fixture = Fixture::new();
        if concurrent {
            let path = fixture.root.join(fixture.entry.manifest_path());
            let mut value: serde_json::Value = serde_json::from_slice(&fixture.bytes().1).unwrap();
            value["notes"] = "其他作者的新备注".into();
            std::fs::write(path, serde_json::to_vec(&value).unwrap()).unwrap();
        }
        let before = fixture.bytes();
        assert!(
            fixture
                .save(if concurrent { "原名称" } else { "" }, "未保存备注")
                .is_err()
        );
        assert_eq!(fixture.bytes(), before);
    }
}

#[test]
fn successful_save_closes_only_the_matching_unchanged_text_dialog() {
    for pending in [false, true] {
        let fixture = Fixture::new();
        let saved = fixture.save("原名称", "新备注").unwrap();
        let mut editor = SceneEditorState { new_scene_dialog_open: true, ..default() };
        let mut form = NewSceneForm {
            edit_target: Some(fixture.target.clone()),
            name: "原名称".into(),
            notes: if pending { "后续备注" } else { "新备注" }.into(),
            ..default()
        };
        assert_eq!(finish_edit_dialog(&mut editor, &mut form, &saved, false), !pending);
        assert_eq!(editor.new_scene_dialog_open, pending);
        if pending {
            assert_eq!(
                form.edit_target.as_ref().unwrap().original_notes,
                "新备注"
            );
        }
    }
}

#[test]
fn a_late_success_does_not_close_another_scene_and_failure_keeps_text_drafts() {
    let fixture = Fixture::new();
    let saved = fixture.save("原名称", "新备注").unwrap();
    let mut editor = SceneEditorState { new_scene_dialog_open: true, ..default() };
    let mut form = NewSceneForm {
        edit_target: Some(SceneEditTarget {
            id: SceneId::parse("MAP-other").unwrap(),
            ..fixture.target.clone()
        }),
        name: "后续名称".into(),
        notes: "后续备注".into(),
        ..default()
    };
    assert!(!finish_edit_dialog(&mut editor, &mut form, &saved, false));
    report_edit_failure(&mut editor, "外部修改");
    assert!(editor.new_scene_dialog_open);
    assert_eq!(form.name, "后续名称");
    assert_eq!(form.notes, "后续备注");
    assert!(editor.status.contains("外部修改"));
}
