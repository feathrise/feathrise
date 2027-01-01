//! 真实主文件、清单和目录的冲突、回滚与无损同步。
use super::*;
use super::super::{
    domain_files::DraftSourceSaveGuard, tests::SaveTransactionTestDirectory,
};
use feathrise_scene_content::{SCENE_CATALOG_ASSET_PATH, authoring_io::bytes_hash};
use feathrise_scene_glb::{read_scene_glb_name, sync_scene_glb_names, write_scene_placements_glb};
use serde_json::{Value, json};
use std::fs;

#[test]
fn standard_scene_name_stale_draft_is_rejected_before_a_noop_or_write() {
    let fixture = SaveTransactionTestDirectory::new();
    let root = &fixture.path;
    let mut draft = crate::authoring::test_heightfield_draft(Arc::new(vec![0; 121]));
    draft.placement_glb_hash = Some(String::new());
    draft.placements.schema_version = SCENE_SCHEMA_VERSION;
    let relative = draft.placements_path();
    let path = root.join(&relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let old = write_scene_placements_glb(&draft.placements, &relative, None).unwrap();
    let bytes = sync_scene_glb_names(&old, draft.scene_id.as_str(), "外部改名").unwrap().unwrap();
    fs::write(&path, &bytes).unwrap();
    draft.placement_glb_hash = Some(bytes_hash(&bytes));
    let mut writes = Vec::new();
    let error = prepare_placements_write(root, &draft, &mut writes, &Default::default()).err().unwrap();
    assert!(error.to_string().contains("外部改名"));
    assert_eq!(error.conflict_path(), Some(path.as_path()));
    assert!(writes.is_empty());
    drop(writes);
    draft.scene_index_name = Some(draft.manifest.display_name.clone());
    draft.adopt_scene_name(read_scene_glb_name(&bytes, draft.scene_id.as_str()).unwrap()).unwrap();
    let mut writes = Vec::new();
    prepare_placements_write(root, &draft, &mut writes, &Default::default()).unwrap();
    assert!(writes.is_empty());
    drop(writes);
    // 采用标准名后再次发生外部修改，不能用旧摘要确认本轮保存。
    fs::write(&path, &old).unwrap();
    assert!(prepare_placements_write(root, &draft, &mut Vec::new(), &Default::default()).is_err());
    assert_eq!(fs::read(path).unwrap(), old);
}

#[test]
fn standard_scene_name_repair_keeps_unknown_fields_and_rolls_back_conflicts() {
    let fixture = SaveTransactionTestDirectory::new();
    let root = &fixture.path;
    let mut draft = crate::authoring::test_heightfield_draft(Arc::new(vec![0; 121]));
    draft.placement_glb_hash = Some(String::new());
    let catalog_path = root.join(SCENE_CATALOG_ASSET_PATH);
    let folder = root.join(&draft.folder);
    fs::create_dir_all(&folder).unwrap();
    let manifest_path = folder.join(SCENE_MANIFEST_FILE_NAME);
    let mut manifest = serde_json::to_value(&draft.manifest).unwrap();
    manifest["future"] = json!({"extra":42});
    manifest["environment"]["vendor"] = json!({"curve":[1,3,5]});
    let catalog = json!({
        "schema_version": SCENE_SCHEMA_VERSION, "future":true,
        "scenes":[{"id":draft.scene_id, "display_name":draft.manifest.display_name,
                   "folder":draft.folder, "placements_glb":true, "future":[1,2]}]
    });
    fs::write(&manifest_path, manifest.to_string()).unwrap();
    fs::write(&catalog_path, catalog.to_string()).unwrap();
    draft.scene_index_name = Some("冲突".into());
    assert!(draft.adopt_scene_name(Some("新名称".into())).is_err());
    draft.scene_index_name = Some(draft.manifest.display_name.clone());
    draft.adopt_scene_name(None).unwrap();
    assert!(!draft.scene_name_pending());
    draft.adopt_scene_name(Some("新名称".into())).unwrap();
    assert!(draft.scene_name_pending());

    for path in [&catalog_path, &manifest_path] {
        let original = fs::read(path).unwrap();
        fs::write(path, b"{").unwrap();
        let error = DraftSourceSaveGuard::prepare(root, &draft).err().unwrap();
        assert_eq!(error.read_failure_path(), Some(path.as_path()));
        assert!(error.conflict_path().is_none());
        fs::write(path, original).unwrap();
    }

    for conflict in [true, false] {
        let guard = DraftSourceSaveGuard::prepare(root, &draft).unwrap();
        let manifest_bytes = feathrise_scene_content::authoring_io::edit_manifest_bytes(
            &manifest_path, guard.manifest_source.as_ref().unwrap(), &draft.manifest,
        ).unwrap();
        let (path, catalog_bytes) = prepare_optional_catalog_bytes(root, &draft).unwrap().unwrap();
        let writes = vec![
            PreparedWrite::new(manifest_path.clone(), manifest_bytes),
            PreparedWrite::new(path, catalog_bytes),
        ];
        let result = commit_prepared_writes_checked(writes, |_, target| {
            if conflict && target == catalog_path {
                let mut changed = catalog.clone();
                changed["scenes"][0]["display_name"] = json!("并发改名");
                fs::write(&catalog_path, changed.to_string()).unwrap();
            }
            guard.check(target)
        });
        if conflict {
            assert!(result.unwrap_err().rollback_complete());
            assert_eq!(fs::read(&manifest_path).unwrap(), manifest.to_string().into_bytes());
            assert!(DraftSourceSaveGuard::prepare(root, &draft).is_err());
            fs::write(&catalog_path, catalog.to_string()).unwrap();
        } else {
            result.unwrap_or_else(|e| panic!("{}", e.message()));
        }
    }
    let saved = |path: &Path| serde_json::from_slice::<Value>(&fs::read(path).unwrap()).unwrap();
    let mut expected_catalog = catalog;
    expected_catalog["scenes"][0]["display_name"] = json!("新名称");
    manifest["display_name"] = json!("新名称");
    assert_eq!(saved(&catalog_path), expected_catalog);
    assert_eq!(saved(&manifest_path), manifest);
    draft.scene_index_name = Some("新名称".into());
    assert!(prepare_optional_catalog_bytes(root, &draft).unwrap().is_none());
    manifest["display_name"] = json!("清单又改名");
    fs::write(&manifest_path, manifest.to_string()).unwrap();
    assert!(DraftSourceSaveGuard::prepare(root, &draft).is_err());
}
