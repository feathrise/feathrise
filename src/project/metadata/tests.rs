//! 工程资料的原清单回读、外部冲突保护与本地图片复用。

use super::*;
use std::{fs, sync::atomic::{AtomicU64, Ordering}};

const PNG: &[u8] = &[
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1,
    8, 6, 0, 0, 0, 31, 21, 196, 137, 0, 0, 0, 16, 73, 68, 65, 84, 120, 1, 1, 5, 0, 250, 255,
    0, 37, 144, 75, 255, 3, 222, 2, 0, 67, 133, 149, 62, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
];

pub(crate) struct Fixture(pub(crate) PathBuf);

impl Fixture {
    pub(crate) fn new(descriptor: &str, bytes: &[u8]) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!("feathrise-project-metadata-{}-{}-{}", std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        fs::create_dir(&root).unwrap();
        fs::create_dir(root.join("assets")).unwrap();
        fs::write(root.join("Cargo.toml"), b"[package]\nname='fixture'\nversion='0.1.0'\n").unwrap();
        fs::write(root.join(descriptor), bytes).unwrap();
        Self(root)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
}

#[test]
fn project_metadata_toml_preserves_comments_and_imports_original_icon_bytes() {
    let source = "# 工程清单\nformat = 1\nid = 'metadata-fixture'\nname = '旧名称' # 保留标题注释\ncargo_manifest = 'Cargo.toml'\npackage = 'fixture'\nasset_roots = ['assets']\n[unknown]\nkeep = '原格式' # 保留未知内容\n";
    let original = [b"\xef\xbb\xbf".as_slice(), source.replace('\n', "\r\n").as_bytes()].concat();
    let fixture = Fixture::new(feathrise_project::DESCRIPTOR_FILE_NAME, &original);
    let old = crate::project::open(&fixture.0).unwrap();
    let before = read(&old).unwrap();
    let source_image = fixture.0.join("选中图标.png");
    fs::write(&source_image, PNG).unwrap();
    assert_eq!(preview_icon(&source_image).unwrap().size(), bevy::math::UVec2::ONE);
    let edit = || Edit { name: "新\"工程".into(), description: "第一行\n第二行".into(), icon: IconEdit::Import(source_image.clone()) };
    let (_, planned) = preview_import(&old, &source_image).unwrap();
    let (result, publication) = save_report(&old, &before, edit());
    let (changed, after) = result.unwrap();
    assert_eq!(publication.descriptor, SaveState::Written);
    assert_eq!(changed.name, "新\"工程");
    assert_eq!(changed.context.name, changed.name);
    assert!(old.same_session(&changed));
    assert_eq!(old.refresh_for_session().unwrap(), changed);
    assert_eq!(after.metadata.description, "第一行\n第二行");
    let icon = after.metadata.icon.as_ref().unwrap();
    assert!(icon.starts_with("assets/project-branding"));
    let saved_icon = saved_icon_path(&old, icon).unwrap();
    assert_eq!(planned.as_ref(), Some(&saved_icon));
    assert_eq!(publication.icon, Some((saved_icon.clone(), SaveState::Written)));
    assert_eq!(fs::read(&saved_icon).unwrap(), PNG);
    let saved = fs::read(fixture.0.join(feathrise_project::DESCRIPTOR_FILE_NAME)).unwrap();
    assert!(saved.starts_with(b"\xef\xbb\xbf"));
    let text = std::str::from_utf8(&saved).unwrap();
    assert!(text.contains(" # 保留标题注释\r\n"));
    assert!(text.contains("[unknown]\r\nkeep = '原格式' # 保留未知内容\r\n"));
    let (result, publication) = save_report(&old, &after, edit());
    let (_, repeated) = result.unwrap();
    assert_eq!(publication.descriptor, SaveState::Unchanged);
    assert_eq!(publication.icon, Some((saved_icon.clone(), SaveState::Unchanged)));
    assert_eq!(repeated.raw.as_ref(), saved);
    let (result, publication) = save_report(&old, &after, Edit {
        name: changed.name, description: String::new(), icon: IconEdit::Remove,
    });
    let (_, removed) = result.unwrap();
    assert_eq!(publication.descriptor, SaveState::Written);
    assert!(publication.icon.is_none());
    assert!(removed.metadata.icon.is_none() && removed.metadata.description.is_empty());
    assert_eq!(fs::read(saved_icon).unwrap(), PNG);
}

#[test]
fn occupied_icon_target_blocks_descriptor_without_overwriting_either_file() {
    let source = b"format=1\nid='icon-fixture'\nname='old'\ncargo_manifest='Cargo.toml'\npackage='fixture'\nasset_roots=['assets']\n";
    let fixture = Fixture::new(feathrise_project::DESCRIPTOR_FILE_NAME, source);
    let project = crate::project::open(&fixture.0).unwrap();
    let before = read(&project).unwrap();
    let selected = project.root.join("selected.png");
    fs::write(&selected, PNG).unwrap();
    let target = preview_import(&project, &selected).unwrap().1.unwrap();
    fs::create_dir(target.parent().unwrap()).unwrap();
    fs::write(&target, b"occupied").unwrap();
    let (result, publication) = save_report(&project, &before, Edit {
        name: "new".into(), description: String::new(), icon: IconEdit::Import(selected),
    });
    assert!(result.is_err());
    assert_eq!(publication.descriptor, SaveState::Skipped);
    assert_eq!(publication.icon, Some((target.clone(), SaveState::Conflict)));
    assert_eq!(fs::read(target).unwrap(), b"occupied".as_slice());
    assert_eq!(fs::read(before.target(&project)).unwrap(), source.as_slice());
}

#[test]
fn migrated_project_metadata_preserves_unknown_fields_and_rejects_stale_or_bad_input() {
    let original = r#"{"format":1,"id":"legacy-fixture","name":"旧工程","cargo_manifest":"Cargo.toml","package":"fixture","unknown":{"preserve":true}}"#;
    let fixture = Fixture::new(feathrise_project::LEGACY_DESCRIPTOR_FILE_NAME, original.as_bytes());
    let project = crate::project::open_for_editor(&fixture.0).unwrap();
    let before = read(&project).unwrap();
    let edit = |icon| Edit { name: "新工程".into(), description: "简介".into(), icon };
    let path = fixture.0.join(feathrise_project::DESCRIPTOR_FILE_NAME);
    assert!(!fixture.0.join(feathrise_project::LEGACY_DESCRIPTOR_FILE_NAME).exists());
    let migrated = fs::read_to_string(&path).unwrap();
    let bad = fixture.0.join("坏图标.png");
    fs::write(&bad, b"not a PNG").unwrap();
    let (failure, publication) = save_report(&project, &before, edit(IconEdit::Import(bad)));
    assert!(failure.is_err());
    assert_eq!(publication.descriptor, SaveState::Failed);
    assert!(publication.icon.is_none());
    assert_eq!(fs::read_to_string(&path).unwrap(), migrated);
    let external = migrated.replace("preserve = true", "preserve = false");
    fs::write(&path, &external).unwrap();
    let (failure, publication) = save_report(&project, &before, edit(IconEdit::Keep));
    assert!(failure.is_err());
    assert_eq!(publication.descriptor, SaveState::Conflict);
    assert_eq!(fs::read_to_string(&path).unwrap(), external);
    let (_, after) = save(&project, &read(&project).unwrap(), edit(IconEdit::Keep)).unwrap();
    let saved: toml::Value = toml::from_str(std::str::from_utf8(&after.raw).unwrap()).unwrap();
    assert_eq!(saved["unknown"]["preserve"].as_bool(), Some(false));
    assert_eq!(saved["name"].as_str(), Some("新工程"));
    assert!(saved_icon_path(&project, Path::new("../unrelated.png")).is_err());

    fs::write(&path, String::from_utf8(after.raw.to_vec()).unwrap().replace("package = \"fixture\"", "package = \"changed-package\"")).unwrap();
    assert!(project.refresh_for_session().is_err());
}
