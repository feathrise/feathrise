//! 导出事务确定性回归；运行文件使用字节夹具，仅验证文件事务，不冒充真实程序启动验收。

use super::*;
use crate::build_artifacts::{self, PublishedBundle, RuntimeFile};
use std::{fs, path::PathBuf, sync::mpsc};

mod model_assets;

pub(super) struct Fixture {
    root: PathBuf,
    pub(super) project: Project,
    pub(super) target: PathBuf,
    pub(super) bundle: PublishedBundle,
}

impl Fixture {
    pub(super) fn new() -> Self {
        Self::with_data(".editor")
    }

    fn with_data(data: &str) -> Self {
        Self::with_content(data, false)
    }

    fn with_content(data: &str, rpg: bool) -> Self {
        let root = std::env::temp_dir().join(format!("feathrise-export-package-tests-{}", bevy::asset::uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let project_root = root.join("中文 工程");
        fs::create_dir_all(project_root.join("assets/empty")).unwrap();
        let scene_catalog = project_root.join("assets").join(feathrise_scene_content::SCENE_CATALOG_ASSET_PATH);
        fs::create_dir_all(scene_catalog.parent().unwrap()).unwrap();
        let empty_catalog = feathrise_scene_content::SceneCatalogAsset::default();
        fs::write(&scene_catalog, serde_json::to_vec(&empty_catalog).unwrap()).unwrap();
        fs::create_dir_all(project_root.join("secondary/models")).unwrap();
        fs::create_dir(project_root.join("src")).unwrap();
        fs::write(project_root.join("src/main.rs"), "作者源码，不进入导出").unwrap();
        fs::write(project_root.join("Cargo.toml"), "[package]\nname='fixture_game'\nversion='0.1.0'\n").unwrap();
        let mut descriptor = serde_json::json!({
            "format":2,"id":"045f04e0-1234-4abc-8def-123456789abc","name":"中文 工程","package":"fixture_game",
            "cargo_manifest":"Cargo.toml","asset_roots":["assets","secondary"],"editor_data":data,
            "game_entry":{"kind":"saved-world","version":1},"custom_field":{"preserved":true}
        });
        if rpg { descriptor["rpg_content"] = "sword-and-wanderer".into(); }
        fs::write(
            project_root.join(feathrise_project::DESCRIPTOR_FILE_NAME),
            feathrise_project::serialize_descriptor(&descriptor).unwrap(),
        ).unwrap();
        fs::write(project_root.join(crate::startup_document::FILE_NAME), serde_json::to_vec(&serde_json::json!({
            "format":2,"project_id":"045f04e0-1234-4abc-8def-123456789abc","revision":1
        })).unwrap()).unwrap();
        fs::write(project_root.join("assets/config.json"), b"{\"value\":1}").unwrap();
        fs::write(project_root.join("secondary/models/mesh.glb"), b"saved model bytes").unwrap();
        let project = crate::project::open(&project_root).unwrap();
        fs::create_dir_all(&project.context.editor_data).unwrap();
        fs::write(project.context.editor_data.join("author-private.txt"), b"private draft").unwrap();
        let target = root.join("cache");
        fs::create_dir(&target).unwrap();
        let executable = root.join("fixture_game.exe");
        fs::write(&executable, b"runtime-byte-fixture").unwrap();
        let dll = root.join("fixture-runtime.dll");
        fs::write(&dll, b"dll-byte-fixture").unwrap();
        let source_identity = crate::code_iteration::export_source_identity(&project, &target, &BuildControl::default()).unwrap();
        let bundle = build_artifacts::publish(&target, &project.context.storage_key, &executable,
            &[RuntimeFile { source:dll,relative:"fixture-runtime.dll".into() }],
            serde_json::json!({"project_id":project.id,"project_root":project.root,"profile":"render-dev","export_source_identity":source_identity}), &BuildControl::default()).unwrap();
        Self { root, project, target, bundle }
    }

    fn export(&self, destination: &Path, control: &BuildControl) -> Result<ExportReceipt, String> {
        let (sender, _) = mpsc::sync_channel(32);
        export_bundle(&self.project, &self.bundle, destination, &self.target, control, &sender)
    }

    fn export_mode(&self, mode: crate::project_export::types::AssetMode) -> Result<ExportReceipt, String> {
        let control = BuildControl::default();
        let (sender, _) = mpsc::sync_channel(32);
        let embedding = (mode == crate::project_export::types::AssetMode::Embedded)
            .then(|| delivery::prepare_embedded(&self.project, &self.target, &control).unwrap());
        export_selected_bundle(&self.project, &self.bundle, &self.output(), &self.target, &control, &sender, mode, embedding.as_ref(), None, None)
    }

    pub(super) fn output(&self) -> PathBuf { self.project.root.join("output") }

    fn player_data(&self) -> PathBuf {
        let key = feathrise_scene_content::authoring_io::bytes_hash(self.project.id.as_bytes());
        self.project.root.join(format!(".feathrise-export-data-{key}"))
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        // 仅清理本测试独占创建并复核UUID名称的临时根，绝不接触真实工程或已有target。
        if let Ok(root) = paths::checked(&self.root, true) {
            let owned = root.file_name().and_then(|name| name.to_str())
                .and_then(|name| name.strip_prefix("feathrise-export-package-tests-"))
                .is_some_and(|id| bevy::asset::uuid::Uuid::parse_str(id).is_ok());
            if owned && files::tree(&root, &BuildControl::default()).is_ok() { let _ = fs::remove_dir_all(root); }
        }
    }
}

#[test]
fn default_output_contains_complete_saved_runtime_without_source_or_author_data() {
    let fixture = Fixture::with_data(".feathrise");
    let runtime_manifest = fs::read(fixture.bundle.directory.join("runtime-manifest.json")).unwrap();
    let receipt = fixture.export(Path::new("output"), &BuildControl::default()).unwrap();
    assert_eq!(receipt.directory, fixture.output());
    assert_eq!(receipt.executable, fixture.output().join("中文 工程.exe"));
    assert_eq!(fs::read(receipt.executable).unwrap(), b"runtime-byte-fixture");
    assert!(!fixture.output().join("fixture_game.exe").exists(), "交付包只保留工程名入口");
    assert_eq!(fs::read(fixture.bundle.directory.join("runtime-manifest.json")).unwrap(), runtime_manifest);
    assert_eq!(fs::read(&fixture.bundle.executable).unwrap(), b"runtime-byte-fixture");
    assert_eq!(fs::read(fixture.output().join("fixture-runtime.dll")).unwrap(), b"dll-byte-fixture");
    for relative in [feathrise_project::DESCRIPTOR_FILE_NAME, crate::startup_document::FILE_NAME, "assets/config.json", "secondary/models/mesh.glb"] {
        assert_eq!(fs::read(fixture.output().join(relative)).unwrap(), fs::read(fixture.project.root.join(relative)).unwrap());
    }
    assert!(fixture.output().join("assets/empty").is_dir());
    for excluded in ["src", "Cargo.toml", ".feathrise", "target", "runtime-manifest.json", STAGE_NAME] {
        assert!(!fixture.output().join(excluded).exists(), "{excluded} must not be exported");
    }
    let verified = manifest::verify(&fixture.output(), &fixture.project, &BuildControl::default(), false).unwrap();
    assert_eq!(verified.marker.executable, PathBuf::from("中文 工程.exe"));
    assert_eq!(verified.marker.profile, "render-dev");
    assert_eq!(verified.marker.manifest, "export-manifest.json");
    let marker = fs::read_to_string(fixture.output().join(manifest::MARKER)).unwrap();
    assert!(!marker.contains("project_root") && !marker.contains("cache") && marker.len() < 64 * 1024);
    assert_eq!(receipt.files, 9);
    assert!(receipt.bytes > 0 && receipt.warning.is_none());
}

#[cfg(all(windows, target_env = "msvc"))]
#[test]
fn exported_executable_uses_the_latest_saved_windows_icon() {
    use crate::{project::metadata::{self, Edit, IconEdit}, project_export::types::ExportOptions};
    use std::{os::windows::ffi::OsStrExt, ptr};
    use windows_sys::Win32::UI::{Shell::ExtractIconExW, WindowsAndMessaging::DestroyIcon};

    let fixture = Fixture::new();
    let project = &fixture.project;
    fs::write(project.root.join("src/main.rs"), "fn main() {}").unwrap();
    fs::write(project.root.join("Cargo.lock"), "version=4\n[[package]]\nname='fixture_game'\nversion='0.1.0'\n").unwrap();
    let options = ExportOptions { profile: feathrise_editor_core::ProjectBuildProfile::Debug, ..Default::default() };
    let control = BuildControl::default();
    let prepared = crate::native_play::prepare_export(project, &fixture.target, &options, None, &control).unwrap();
    let original = prepared.distribution_bundle(&control).unwrap();
    let original_bytes = fs::read(&original.executable).unwrap();
    let runtime_manifest = original.directory.join("runtime-manifest.json");
    let original_manifest = fs::read(&runtime_manifest).unwrap();

    let set_icon = |filename: &str, bytes: &[u8]| {
        let selected = fixture.root.join(filename);
        fs::write(&selected, bytes).unwrap();
        let before = metadata::read(project).unwrap();
        let (_, saved) = metadata::save(project, &before, Edit {
            name: project.name.clone(), description: before.metadata.description.clone(), icon: IconEdit::Import(selected),
        }).unwrap();
        metadata::saved_icon_path(project, &saved.metadata.icon.unwrap()).unwrap()
    };
    let export = || {
        let (progress, _messages) = mpsc::sync_channel(32);
        super::super::worker::run(project, &fixture.target, Path::new("output"), &options, &control, &progress)
    };
    let verify_icon = |receipt: &ExportReceipt, icon: &Path| {
        assert_eq!(receipt.executable.file_name().unwrap(), "中文 工程.exe");
        manifest::verify(&receipt.directory, project, &control, false).unwrap();
        build_artifacts::validate_static_distribution(&receipt.executable, &[], &control).unwrap();
        let path: Vec<_> = receipt.executable.as_os_str().encode_wide().chain([0]).collect();
        // 外壳 API 从实际交付程序提取默认图标，测试全程不运行游戏或打开窗口。
        let mut handle = ptr::null_mut();
        let count = unsafe { ExtractIconExW(path.as_ptr(), 0, &mut handle, ptr::null_mut(), 1) };
        if !handle.is_null() { unsafe { DestroyIcon(handle); } }
        assert_eq!(count, 1, "Windows 外壳无法提取默认图标");
        assert!(!handle.is_null());

        let executable = fs::read(&receipt.executable).unwrap();
        let decoded = feathrise_editor_scene::project_icon::decode(icon).unwrap();
        let images = decoded.windows_icon_pngs().unwrap();
        assert_eq!(images.iter().map(|(size, _)| *size).collect::<Vec<_>>(), [16, 32, 48, 256]);
        for (_, png) in images { assert!(executable.windows(png.len()).any(|bytes| bytes == png)); }
        executable
    };

    let first_icon = set_icon("初次.png", include_bytes!("../../../assets/icons/editor/tree_water.png"));
    let first = export().unwrap();
    let first_bytes = verify_icon(&first, &first_icon);
    let second_icon = set_icon("换图.jpg", include_bytes!("../../../docs/media/still-water-editing.jpg"));
    let second = export().unwrap();
    assert_ne!(first_bytes, verify_icon(&second, &second_icon));
    assert_eq!(fs::read(&first.executable).unwrap(), first_bytes);
    assert_eq!(fs::read(&original.executable).unwrap(), original_bytes);
    assert_eq!(fs::read(&runtime_manifest).unwrap(), original_manifest);

    fs::write(second_icon, b"corrupt saved icon").unwrap();
    let error = export().unwrap_err();
    assert!(error.contains("无法读取已保存的工程图标"), "{error}");
    assert_eq!(fs::read_dir(fixture.output()).unwrap().count(), 2, "失败时回收本次占号并保留两个已发布版本");
    manifest::verify(&second.directory, project, &control, false).unwrap();
}

#[test]
fn exported_project_name_conflict_preserves_previous_package_and_build_inputs() {
    let mut fixture = Fixture::new();
    let control = BuildControl::default();
    fixture.export(&fixture.output(), &control).unwrap();
    let previous = fs::read(fixture.output().join(manifest::MARKER)).unwrap();
    let source = fixture.root.join("other-runtime.bin");
    fs::write(&source, b"other runtime bytes").unwrap();
    let metadata: serde_json::Value = serde_json::from_slice(
        &fs::read(fixture.bundle.directory.join("runtime-manifest.json")).unwrap()).unwrap();
    fixture.bundle = build_artifacts::publish(&fixture.target, &fixture.project.context.storage_key, &fixture.bundle.executable,
        &[RuntimeFile { source: source.clone(), relative: "中文 工程.exe".into() }], metadata["metadata"].clone(), &control).unwrap();
    let error = fixture.export(&fixture.output(), &control).unwrap_err();
    assert!(error.contains("同一相对文件名"), "{error}");
    assert_eq!(fs::read(fixture.output().join(manifest::MARKER)).unwrap(), previous);
    assert_eq!(fs::read(fixture.output().join("中文 工程.exe")).unwrap(), b"runtime-byte-fixture");
    assert_eq!(fs::read(source).unwrap(), b"other runtime bytes");
    build_artifacts::verify(&fixture.bundle, &control).unwrap();
}

const STAGE_NAME: &str = ".feathrise-export-stage-owner";

/// 从真实导出索引按偏移读回字节，独立核对增量引用，而非只看成功回执。
pub(super) fn pak_file(output: &Path, path: &str) -> Option<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};
    let index: serde_json::Value = serde_json::from_slice(&fs::read(output.join("asset-delivery.json")).unwrap()).unwrap();
    let entry = index["files"].as_array().unwrap().iter()
        .find(|entry| Path::new(entry["record"]["path"].as_str().unwrap()) == Path::new(path))?;
    let mut input = fs::File::open(output.join(entry["archive"].as_str().unwrap())).unwrap();
    input.seek(SeekFrom::Start(entry["offset"].as_u64().unwrap())).unwrap();
    let mut bytes = vec![0; entry["record"]["bytes"].as_u64().unwrap() as usize];
    input.read_exact(&mut bytes).unwrap();
    Some(bytes)
}

#[test]
fn pak_updates_reuse_unchanged_archives_and_remove_deleted_assets() {
    use crate::project_export::types::AssetMode;
    let fixture = Fixture::new();
    let control = BuildControl::default();
    fixture.export_mode(AssetMode::Pak).unwrap();
    let output = fixture.output();
    assert!(!output.join("assets").exists() && !output.join("secondary").exists());
    assert_eq!(pak_file(&output, "assets/config.json").unwrap(), b"{\"value\":1}");
    let base = fs::read(output.join("assets-base.pak")).unwrap();
    fixture.export_mode(AssetMode::Pak).unwrap();
    assert_eq!(fs::read(output.join("assets-base.pak")).unwrap(), base);
    assert_eq!(fs::read_dir(&output).unwrap().filter_map(Result::ok)
        .filter(|entry| entry.path().extension().is_some_and(|extension| extension == "pak")).count(), 1);

    fs::write(fixture.project.root.join("assets/config.json"), b"changed").unwrap();
    fs::write(fixture.project.root.join("assets/new.txt"), b"added").unwrap();
    fs::remove_file(fixture.project.root.join("secondary/models/mesh.glb")).unwrap();
    fixture.export_mode(AssetMode::Pak).unwrap();
    assert_eq!(fs::read(output.join("assets-base.pak")).unwrap(), base);
    assert_eq!(pak_file(&output, "assets/config.json").unwrap(), b"changed");
    assert_eq!(pak_file(&output, "assets/new.txt").unwrap(), b"added");
    assert!(pak_file(&output, "secondary/models/mesh.glb").is_none());
    let before = manifest::verify(&output, &fixture.project, &control, false).unwrap();
    let cancelled = BuildControl::default(); cancelled.cancel();
    let (sender, _) = mpsc::sync_channel(32);
    assert!(export_selected_bundle(&fixture.project, &fixture.bundle, &output, &fixture.target,
        &cancelled, &sender, AssetMode::Pak, None, None, None).is_err());
    assert_eq!(manifest::verify(&output, &fixture.project, &control, false).unwrap().marker.export_id, before.marker.export_id);

    // 还原文件写入新的当前引用，不能被上次补丁遮蔽；切回外置也删除旧 PAK。
    fs::write(fixture.project.root.join("assets/config.json"), b"{\"value\":1}").unwrap();
    fixture.export_mode(AssetMode::Pak).unwrap();
    assert_eq!(pak_file(&output, "assets/config.json").unwrap(), b"{\"value\":1}");
    fixture.export_mode(AssetMode::External).unwrap();
    assert!(!output.join("asset-delivery.json").exists() && !output.join("assets-base.pak").exists());
    assert_eq!(fs::read(output.join("assets/new.txt")).unwrap(), b"added");
}

#[test]
fn embedded_delivery_uses_frozen_snapshot_without_loose_assets_and_preserves_previous_on_change() {
    use crate::project_export::types::AssetMode;
    let fixture = Fixture::new();
    fixture.export_mode(AssetMode::Embedded).unwrap();
    let output = fixture.output();
    assert!(!output.join("assets").exists() && !output.join("secondary").exists());
    assert!(!output.join("asset-delivery.json").exists() && !output.join("assets-base.pak").exists());
    let control = BuildControl::default();
    let before = manifest::verify(&output, &fixture.project, &control, false).unwrap();
    assert_eq!(before.marker.asset_mode, AssetMode::Embedded);
    assert!(before.marker.asset_manifest_sha256.is_some());
    let snapshot = delivery::prepare_embedded(&fixture.project, &fixture.target, &control).unwrap();
    assert!(snapshot.source.join("assets-base.pak").is_file());
    fs::write(fixture.project.root.join("assets/config.json"), b"changed after compile").unwrap();
    let (sender, _) = mpsc::sync_channel(32);
    let error = export_selected_bundle(&fixture.project, &fixture.bundle, &output, &fixture.target,
        &control, &sender, AssetMode::Embedded, Some(&snapshot), None, None).unwrap_err();
    assert!(error.contains("嵌入构建期间已保存资产变化"));
    assert_eq!(manifest::verify(&output, &fixture.project, &control, false).unwrap().marker.export_id, before.marker.export_id);
}

#[test]
fn independently_moved_package_keeps_exact_relative_identity_and_hashes() {
    let fixture = Fixture::new();
    fixture.export(&fixture.output(), &BuildControl::default()).unwrap();
    let moved = fixture.root.join("可移动 独立包");
    fs::rename(fixture.output(), &moved).unwrap();
    let verified = manifest::verify(&moved, &fixture.project, &BuildControl::default(), false).unwrap();
    assert_eq!(verified.marker.executable, PathBuf::from("中文 工程.exe"));
    assert_eq!(fs::read(moved.join("secondary/models/mesh.glb")).unwrap(), b"saved model bytes");
}

#[cfg(windows)]
#[test]
fn long_chinese_asset_and_destination_names_can_be_exported() {
    let fixture = Fixture::new();
    let name = format!("{}.glb", "中".repeat(100));
    let asset = fixture.project.root.join("assets").join(&name);
    fs::write(&asset, b"valid Windows asset").unwrap();
    let destination = fixture.root.join("出".repeat(100));
    let receipt = fixture.export(&destination, &BuildControl::default()).unwrap();
    assert_eq!(receipt.directory, destination);
    assert_eq!(fs::read(receipt.directory.join("assets").join(name)).unwrap(), b"valid Windows asset");
    manifest::verify(&receipt.directory, &fixture.project, &BuildControl::default(), false).unwrap();
}

#[test]
fn repeated_export_replaces_only_verified_previous_package() {
    let fixture = Fixture::new();
    fixture.export(&fixture.output(), &BuildControl::default()).unwrap();
    let first = fs::read(fixture.output().join(manifest::MARKER)).unwrap();
    fs::write(fixture.project.root.join("assets/config.json"), b"{\"value\":2}").unwrap();
    let receipt = fixture.export(&fixture.output(), &BuildControl::default()).unwrap();
    assert!(receipt.warning.is_none());
    assert_ne!(first, fs::read(fixture.output().join(manifest::MARKER)).unwrap());
    assert_eq!(fs::read(fixture.output().join("assets/config.json")).unwrap(), b"{\"value\":2}");
    assert!(!fs::read_dir(&fixture.project.root).unwrap().any(|entry| entry.unwrap().file_name().to_string_lossy().starts_with(".feathrise-export-")));
}

const RPG_SETTINGS: &[u8] = br#"{"graphics":{"vsync":true},"control":{},"skill_keybindings":[],"general_keybindings":{"pickup":"KeyH"}}"#;

#[test]
fn repeated_rpg_export_preserves_settings_and_saves_outside_the_bundle() {
    for (author_data, old_saves) in [
        (".feathrise", "saves/feathrise-play"),
        (".feathrise", ".feathrise/game-saves"),
        ("author/data", "author/data/game-saves"),
        (".feathrise", "bevy_learn5_3d/saves"),
    ] {
        let fixture = Fixture::with_content(author_data, true);
        let control = BuildControl::default();
        let output = fixture.output();
        fixture.export(&output, &control).unwrap();
        let old_saves = output.join(old_saves);
        fs::create_dir_all(&old_saves).unwrap();
        fs::write(output.join("settings.json"), RPG_SETTINGS).unwrap();
        fs::write(old_saves.join("index.json"), b"previous index bytes").unwrap();
        fs::write(old_saves.join("save_1.json"), b"previous slot bytes").unwrap();

        let data = fixture.player_data();
        assert!(fixture.export(&output, &control).unwrap().warning.is_none());
        assert_eq!(fs::read(data.join("settings.json")).unwrap(), RPG_SETTINGS);
        assert_eq!(fs::read(data.join("saves/index.json")).unwrap(), b"previous index bytes");
        assert_eq!(fs::read(data.join("saves/save_1.json")).unwrap(), b"previous slot bytes");
        assert!(!output.join("settings.json").exists() && !old_saves.exists());

        fs::write(data.join("settings.json"), b"updated settings").unwrap();
        fs::write(data.join("saves/save_1.json"), b"updated progress").unwrap();
        assert!(fixture.export(&output, &control).unwrap().warning.is_none());
        assert_eq!(fs::read(data.join("settings.json")).unwrap(), b"updated settings");
        assert_eq!(fs::read(data.join("saves/save_1.json")).unwrap(), b"updated progress");
    }
}

#[test]
fn legacy_rpg_data_never_bypasses_foreign_content_or_overwrites_existing_player_data() {
    let fixture = Fixture::with_content(".feathrise", true);
    let control = BuildControl::default();
    let output = fixture.output();
    fixture.export(&output, &control).unwrap();
    let marker = fs::read(output.join(manifest::MARKER)).unwrap();
    let settings = output.join("settings.json");
    fs::write(&settings, b"unrelated settings").unwrap();
    assert!(fixture.export(&output, &control).is_err());
    assert_eq!(fs::read(&settings).unwrap(), b"unrelated settings");

    fs::write(&settings, RPG_SETTINGS).unwrap();
    let foreign = output.join("foreign.txt");
    fs::write(&foreign, b"foreign data").unwrap();
    assert!(fixture.export(&output, &control).is_err());
    assert_eq!(fs::read(&foreign).unwrap(), b"foreign data");
    assert!(!fixture.player_data().exists());
    fs::remove_file(foreign).unwrap();

    let data = fixture.player_data();
    fs::create_dir(&data).unwrap();
    fs::write(data.join("settings.json"), b"existing preferences").unwrap();
    let error = fixture.export(&output, &control).unwrap_err();
    assert!(error.contains("无法与现有目录自动合并"), "{error}");
    assert_eq!(fs::read(output.join(manifest::MARKER)).unwrap(), marker);
    assert_eq!(fs::read(&settings).unwrap(), RPG_SETTINGS);
    assert_eq!(fs::read(data.join("settings.json")).unwrap(), b"existing preferences");
    assert!(fixture.export(&data, &control).unwrap_err().contains("不能占用玩家数据目录"));
}

#[test]
fn unowned_nonempty_directory_is_never_overwritten() {
    let fixture = Fixture::new();
    fs::create_dir(fixture.output()).unwrap();
    fs::write(fixture.output().join("important.txt"), b"author bytes").unwrap();
    assert!(fixture.export(&fixture.output(), &BuildControl::default()).is_err());
    assert_eq!(fs::read(fixture.output().join("important.txt")).unwrap(), b"author bytes");
    assert!(!fixture.output().join("中文 工程.exe").exists());
}

#[test]
fn custom_target_listener_is_registered_only_after_path_and_existing_content_validation() {
    use std::sync::{Arc, Mutex};
    let fixture = Fixture::new();
    let registrations = Arc::new(Mutex::new(Vec::new()));
    let completions = Arc::new(Mutex::new(Vec::new()));
    let activations = Arc::new(Mutex::new(Vec::new()));
    let observed = registrations.clone();
    let completed = completions.clone();
    let activated = activations.clone();
    let control = BuildControl::with_export_guards(None, None, Some(crate::build_process::OutputRegistrar(Arc::new(move |path, create_parent| {
        assert!(!create_parent);
        observed.lock().unwrap().push(path.to_owned());
        let completed = completed.clone();
        let activated = activated.clone();
        Ok(crate::build_process::OutputLease::new(move |path, create| {
            create()?;
            activated.lock().unwrap().push(path.to_owned());
            Ok(())
        }, move |published| completed.lock().unwrap().push(published)))
    }))));
    let destination = fixture.project.root.join("custom-output");
    assert!(fixture.export(&fixture.project.root.join("src"), &control).is_err());
    fs::create_dir(&destination).unwrap();
    fs::write(destination.join("author.txt"), b"unowned content").unwrap();
    assert!(fixture.export(&destination, &control).is_err());
    assert!(registrations.lock().unwrap().is_empty(), "无归属目标不得先吞掉源码事件");
    fs::remove_file(destination.join("author.txt")).unwrap();
    fixture.export(&destination, &control).unwrap();
    fixture.export(&destination, &control).unwrap();
    assert_eq!(*registrations.lock().unwrap(), vec![fixture.project.root.clone(), fixture.project.root.clone()]);
    assert_eq!(*activations.lock().unwrap(), vec![destination.clone(), destination]);
    let completions = completions.lock().unwrap();
    assert_eq!(completions.len(), 2);
    assert!(completions.iter().all(|id| id.as_deref().is_some_and(|id| bevy::asset::uuid::Uuid::parse_str(id).is_ok())));
}

#[test]
fn changed_previous_file_and_extra_empty_directory_block_replacement() {
    let fixture = Fixture::new();
    fixture.export(&fixture.output(), &BuildControl::default()).unwrap();
    fs::write(fixture.output().join("assets/config.json"), b"external modification").unwrap();
    assert!(fixture.export(&fixture.output(), &BuildControl::default()).is_err());
    assert_eq!(fs::read(fixture.output().join("assets/config.json")).unwrap(), b"external modification");
    fs::write(fixture.output().join("assets/config.json"), b"{\"value\":1}").unwrap();
    fs::create_dir(fixture.output().join("author folder")).unwrap();
    assert!(fixture.export(&fixture.output(), &BuildControl::default()).is_err());
    assert!(fixture.output().join("author folder").is_dir());
}

#[test]
fn output_cannot_overlap_source_assets_author_data_cache_or_engine_source() {
    let fixture = Fixture::new();
    let control = BuildControl::default();
    for destination in [fixture.project.root.clone(), fixture.root.clone(), fixture.project.root.join("assets/output"),
        fixture.project.root.join(".editor/output"), fixture.target.join("output"), fixture.project.root.join("src")] {
        assert!(fixture.export(&destination, &control).is_err(), "{}", destination.display());
    }
    // Cargo 的测试、示例与基准目录同样承担源码职责，目录暂空也不能变成发布目标。
    for source in ["tests", "examples", "benches"] {
        let directory = fixture.project.root.join(source);
        fs::create_dir(&directory).unwrap();
        let error = fixture.export(&directory.join("custom-output"), &control).unwrap_err();
        assert!(error.contains("工程源码"), "{error}");
        assert!(fs::read_dir(directory).unwrap().next().is_none());
    }
    assert_eq!(fs::read(fixture.project.root.join("src/main.rs")).unwrap(), "作者源码，不进入导出".as_bytes());
}

#[cfg(windows)]
#[test]
fn windows_directory_comparison_is_symmetric_and_preserves_component_boundaries() {
    let assets = Path::new(r"C:\project\assets");
    let output = Path::new(r"C:\project\output");
    assert!(!paths::contains(assets, output));
    assert!(!paths::contains(output, assets), "排序大于不能误判为相同目录");

    let upper = Path::new(r"C:\project\Ässets");
    let lower = Path::new(r"C:\project\ässets");
    assert!(paths::contains(upper, lower));
    assert!(paths::contains(lower, upper));
    let child = Path::new(r"C:\project\ässets\nested\output");
    assert!(paths::contains(upper, child));
    assert!(!paths::contains(child, upper));
    assert!(!paths::contains(upper, Path::new(r"C:\project\ässets-extra\output")));
}

#[cfg(windows)]
#[test]
fn unicode_case_aliases_cannot_repurpose_an_empty_asset_root_as_export_output() {
    let mut fixture = Fixture::new();
    let assets = fixture.project.root.join("Ässets");
    fs::create_dir(&assets).unwrap();
    let descriptor = fixture.project.root.join(feathrise_project::DESCRIPTOR_FILE_NAME);
    let mut value: serde_json::Value = feathrise_project::parse_descriptor(
        feathrise_project::DESCRIPTOR_FILE_NAME,
        &fs::read(&descriptor).unwrap(),
    ).unwrap();
    value["asset_roots"].as_array_mut().unwrap().push("Ässets".into());
    let saved_descriptor = feathrise_project::serialize_descriptor(&value).unwrap().into_bytes();
    fs::write(&descriptor, &saved_descriptor).unwrap();
    fixture.project = crate::project::open(&fixture.project.root).unwrap();
    let alias = fixture.project.root.join("ässets");
    assert_eq!(assets.canonicalize().unwrap(), alias.canonicalize().unwrap(), "本机大小写变体必须指向同一实际目录");
    // 既保护被直接选中的空资产根，也保护输入中既有父目录使用大小写别名的子目标。
    for destination in [&alias, &alias.join("nested-output")] {
        let error = paths::destination(&fixture.project, destination, &fixture.target).unwrap_err();
        assert!(error.contains("资产根"), "{error}");
    }
    assert!(fs::read_dir(&assets).unwrap().next().is_none(), "拒绝后空资产根必须保持原状");
    assert_eq!(fs::read(descriptor).unwrap(), saved_descriptor);
    assert_eq!(fs::read(fixture.project.root.join("assets/config.json")).unwrap(), b"{\"value\":1}");
}

#[test]
fn cancellation_preserves_old_package_and_reclaims_only_owned_stage() {
    let fixture = Fixture::new();
    fixture.export(&fixture.output(), &BuildControl::default()).unwrap();
    let before = fs::read(fixture.output().join(manifest::MARKER)).unwrap();
    let control = BuildControl::default();
    let stage_path;
    {
        let stage = transaction::Stage::create(&fixture.output()).unwrap();
        stage_path = stage.path.clone();
        fs::write(stage.path.join("partial.bin"), b"unfinished bytes").unwrap();
        control.cancel();
        assert!(fixture.export(&fixture.output(), &control).is_err());
    }
    assert!(!stage_path.exists());
    assert_eq!(fs::read(fixture.output().join(manifest::MARKER)).unwrap(), before);
}

#[test]
fn saved_file_changes_and_additions_invalidate_source_snapshot() {
    let fixture = Fixture::new();
    let control = BuildControl::default();
    let plan = files::Plan::collect(&fixture.project, &fixture.bundle, &control).unwrap();
    fs::write(fixture.project.root.join(crate::startup_document::FILE_NAME), serde_json::to_vec(&serde_json::json!({
        "format":2,"project_id":fixture.project.id,"revision":2
    })).unwrap()).unwrap();
    assert!(plan.verify_sources(&fixture.project, &fixture.bundle, &fixture.target, &control).is_err());
    let plan = files::Plan::collect(&fixture.project, &fixture.bundle, &control).unwrap();
    fs::write(fixture.project.root.join("assets/new.bin"), b"new saved file").unwrap();
    assert!(plan.verify_sources(&fixture.project, &fixture.bundle, &fixture.target, &control).is_err());
    assert!(!fixture.output().exists());
}

#[test]
fn copying_changed_length_never_writes_beyond_the_frozen_file_budget() {
    let fixture = Fixture::new();
    let control = BuildControl::default();
    let source = fixture.root.join("changing-source.bin");
    // 小字节夹具直接提供收集阶段冻结的长度，覆盖复制前或复制期间已观察到的增长／截短。
    fs::write(&source, b"growing source").unwrap();
    let grown = fixture.root.join("grown-copy.bin");
    let error = files::copy_file(&source, &grown, 4, &control).unwrap_err();
    assert!(error.contains("增长"));
    assert!(fs::metadata(&grown).unwrap().len() <= 4, "超出冻结长度的块不能先写入暂存");

    fs::write(&source, b"tiny").unwrap();
    let shortened = fixture.root.join("shortened-copy.bin");
    let error = files::copy_file(&source, &shortened, 8, &control).unwrap_err();
    assert!(error.contains("缩短"));
    assert_eq!(fs::read(shortened).unwrap(), b"tiny");
    assert!(!fixture.output().exists());
}

#[test]
fn invalid_default_startup_preserves_previous_export() {
    let fixture = Fixture::new();
    let control = BuildControl::default();
    fixture.export(&fixture.output(), &control).unwrap();
    let marker = fixture.output().join(manifest::MARKER);
    let original = fs::read(&marker).unwrap();
    let catalog = fixture.project.root.join("assets").join(feathrise_scene_content::SCENE_CATALOG_ASSET_PATH);
    let write_entry = |published| {
        let document = serde_json::json!({
            "schema_version": feathrise_scene_content::SCENE_SCHEMA_VERSION,
            "scenes": [{"id":"SCENE-MISSING","display_name":"测试场景","folder":"scenes/SCENE-MISSING","published":published}]
        });
        fs::write(&catalog, serde_json::to_vec(&document).unwrap()).unwrap();
    };

    // 启动文档未选择时，有目录记录但没有已发布场景，独立运行与导出都不能继续。
    write_entry(false);
    assert!(fixture.export(&fixture.output(), &control).unwrap_err().contains("没有已保存启动场景"));
    assert_eq!(fs::read(&marker).unwrap(), original);

    // 无启动文档时也使用正式回退规则，首个已发布场景缺清单必须保留旧包。
    fs::remove_file(fixture.project.root.join(crate::startup_document::FILE_NAME)).unwrap();
    fs::create_dir(fixture.project.root.join("assets/scenes/SCENE-MISSING")).unwrap();
    write_entry(true);
    let error = fixture.export(&fixture.output(), &control).unwrap_err();
    assert!(error.contains(feathrise_scene_content::SCENE_MANIFEST_FILE_NAME));
    assert_eq!(fs::read(marker).unwrap(), original);
}

#[test]
fn invalid_saved_startup_identity_or_selection_preserves_previous_export() {
    let fixture = Fixture::new();
    let control = BuildControl::default();
    fixture.export(&fixture.output(), &control).unwrap();
    let original = fs::read(fixture.output().join(manifest::MARKER)).unwrap();
    for value in [
        serde_json::json!({"format":1,"project_id":fixture.project.id,"revision":1}),
        serde_json::json!({"format":2,"project_id":"another-project","revision":1}),
        serde_json::json!({"format":2,"project_id":fixture.project.id,"revision":0}),
        serde_json::json!({"format":2,"project_id":fixture.project.id,"revision":1,"startup_scene_id":null}),
        serde_json::json!({"format":2,"project_id":fixture.project.id,"revision":1,"startup_scene_id":"SCENE-MISSING"}),
    ] {
        fs::write(fixture.project.root.join(crate::startup_document::FILE_NAME), serde_json::to_vec(&value).unwrap()).unwrap();
        assert!(fixture.export(&fixture.output(), &control).is_err(), "{value}");
        assert_eq!(fs::read(fixture.output().join(manifest::MARKER)).unwrap(), original);
    }
}

#[test]
fn empty_saved_world_without_startup_document_can_be_exported() {
    let fixture = Fixture::new();
    fs::remove_file(fixture.project.root.join(crate::startup_document::FILE_NAME)).unwrap();
    let receipt = fixture.export(&fixture.output(), &BuildControl::default()).unwrap();
    assert_eq!(receipt.files, 8);
    assert!(!fixture.output().join(crate::startup_document::FILE_NAME).exists());
    assert!(receipt.executable.is_file());
}

#[test]
fn destination_created_after_preflight_is_preserved() {
    let fixture = Fixture::new();
    let control = BuildControl::default();
    let mut stage = transaction::Stage::create(&fixture.output()).unwrap();
    fs::create_dir(fixture.output()).unwrap();
    fs::write(fixture.output().join("arrived.txt"), b"author file").unwrap();
    assert!(stage.publish(&fixture.output(), None, &fixture.project, &control).is_err());
    assert_eq!(fs::read(fixture.output().join("arrived.txt")).unwrap(), b"author file");
}

#[test]
fn relative_paths_reject_windows_devices_and_traversal() {
    for path in ["", "../escape", "/absolute", "CON", "aux.txt", "bad:stream", "trailing.", "trailing ", "COM1.log", "LPT².exe", "CON .exe"] {
        assert!(paths::relative(Path::new(path)).is_err(), "{path}");
    }
    assert!(paths::relative(Path::new("assets/中文 模型.glb")).is_ok());
}

#[test]
fn exported_project_names_preserve_unicode_and_convert_only_windows_unsafe_parts() {
    for (original, expected) in [
        ("中文 工程", "中文 工程"), ("剑与侠客：第一章", "剑与侠客：第一章"),
        ("工程:测试/一\\二?*", "工程_测试_一_二__"), ("末尾. ", "末尾"),
        ("CON", "_CON"), ("aux.demo", "_aux.demo"), ("COM1", "_COM1"), ("LPT²", "_LPT²"),
        ("CON .demo", "_CON .demo"), ("... ", "_"), ("", "_"),
    ] {
        let name = paths::project_name(original);
        assert_eq!(name, expected, "{original}");
        paths::relative(Path::new(&format!("{name}.exe"))).unwrap();
        paths::relative(Path::new(&format!("{name}-0.1.0-build-1"))).unwrap();
    }
}

#[test]
fn relative_paths_measure_windows_names_in_utf16_units() {
    // 合法中文名称的 UTF-8 字节可能超过255；非BMP字符则占两个 UTF-16 单元。
    let chinese = format!("{}.glb", "中".repeat(100));
    assert!(chinese.len() > 255);
    assert!(paths::relative(Path::new(&chinese)).is_ok());
    let full_budget = format!("{}a", "😀".repeat(127));
    assert!(paths::relative(Path::new(&full_budget)).is_ok());
    assert!(paths::relative(Path::new(&format!("{full_budget}a"))).is_err());
    assert!(paths::relative(Path::new(&"a".repeat(256))).is_err());
}

#[test]
fn explicitly_selected_empty_directory_is_allowed() {
    let fixture = Fixture::new();
    fs::create_dir(fixture.output()).unwrap();
    let receipt = fixture.export(&fixture.output(), &BuildControl::default()).unwrap();
    assert!(receipt.executable.is_file());
    assert!(receipt.warning.is_none());
}

#[test]
fn source_change_after_runtime_build_is_rejected_even_without_live_watcher() {
    let fixture = Fixture::new();
    fs::write(fixture.project.root.join("src/main.rs"), "changed after build").unwrap();
    let error = fixture.export(&fixture.output(), &BuildControl::default()).unwrap_err();
    assert!(error.contains("源码已变化"));
    assert!(!fixture.output().exists());
}

#[test]
fn nested_asset_root_preserves_all_intermediate_and_empty_directories() {
    let mut fixture = Fixture::new();
    let descriptor = fixture.project.root.join(feathrise_project::DESCRIPTOR_FILE_NAME);
    let mut value: serde_json::Value = feathrise_project::parse_descriptor(
        feathrise_project::DESCRIPTOR_FILE_NAME,
        &fs::read(&descriptor).unwrap(),
    ).unwrap();
    value["asset_roots"] = serde_json::json!(["assets", "data/nested/assets"]);
    fs::create_dir_all(fixture.project.root.join("data/nested/assets/empty")).unwrap();
    fs::write(fixture.project.root.join("data/nested/assets/file.bin"), b"nested saved bytes").unwrap();
    fs::write(&descriptor, feathrise_project::serialize_descriptor(&value).unwrap()).unwrap();
    fixture.project = crate::project::open(&fixture.project.root).unwrap();
    // bind_metadata要求未交付的独占租约；此处重建字节夹具版本，不修改现有活动包。
    let executable = fixture.root.join("nested_game.exe");
    fs::write(&executable, b"nested runtime fixture").unwrap();
    let source_identity = crate::code_iteration::export_source_identity(&fixture.project, &fixture.target, &BuildControl::default()).unwrap();
    let bundle = build_artifacts::publish(&fixture.target, &fixture.project.context.storage_key, &executable, &[],
        serde_json::json!({"project_id":fixture.project.id,"project_root":fixture.project.root,"profile":"render-dev","export_source_identity":source_identity}), &BuildControl::default()).unwrap();
    fixture.bundle = bundle;
    fixture.export(&fixture.output(), &BuildControl::default()).unwrap();
    assert!(fixture.output().join("data/nested/assets/empty").is_dir());
    assert_eq!(fs::read(fixture.output().join("data/nested/assets/file.bin")).unwrap(), b"nested saved bytes");
}

#[cfg(windows)]
#[test]
fn locked_stage_directory_rolls_back_previous_package_after_rename_failure() {
    use std::os::windows::fs::OpenOptionsExt;
    let fixture = Fixture::with_content(".feathrise", true);
    let control = BuildControl::default();
    fixture.export(&fixture.output(), &control).unwrap();
    let settings = fixture.output().join("settings.json");
    fs::write(&settings, RPG_SETTINGS).unwrap();
    let original = fs::read(fixture.output().join(manifest::MARKER)).unwrap();
    let previous = transaction::existing(&fixture.output(), &fixture.project, &control).unwrap();
    let plan = files::Plan::collect(&fixture.project, &fixture.bundle, &control).unwrap();
    let mut stage = transaction::Stage::create(&fixture.output()).unwrap();
    let (progress, _) = mpsc::sync_channel(32);
    plan.copy(&stage.path, &control, &progress).unwrap();
    manifest::write(&fixture.project, &fixture.bundle, &plan, &stage.path, &control).unwrap();
    // 允许读写以保持真实摘要校验，唯独不共享DELETE，使新目录rename实际失败。
    let lock = fs::OpenOptions::new().read(true).share_mode(0x1 | 0x2)
        .custom_flags(0x02000000) // FILE_FLAG_BACKUP_SEMANTICS：打开真实目录句柄。
        .open(&stage.path).unwrap();
    let error = stage.publish(&fixture.output(), previous.as_ref(), &fixture.project, &control).unwrap_err();
    assert!(error.contains("旧导出已恢复"), "{error}");
    assert_eq!(fs::read(fixture.output().join(manifest::MARKER)).unwrap(), original);
    assert_eq!(fs::read(&settings).unwrap(), RPG_SETTINGS);
    let stage_path = stage.path.clone();
    drop(lock);
    drop(stage);
    assert!(!stage_path.exists());
    assert!(!fs::read_dir(&fixture.project.root).unwrap().any(|entry| entry.unwrap().file_name().to_string_lossy().starts_with(".feathrise-export-backup-")));
    assert!(fixture.export(&fixture.output(), &control).unwrap().warning.is_none());
    assert!(!settings.exists());
    assert_eq!(fs::read(fixture.player_data().join("settings.json")).unwrap(), RPG_SETTINGS);
}
