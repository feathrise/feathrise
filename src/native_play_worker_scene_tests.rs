//! F12后台边界回归：目标校验与运行版本身份绑定，不让坏图、共享租约或失败尝试污染下一次运行。

use super::{BuildControl, Project, validate_requested_scene, verify_game_contract};
use feathrise_scene_content::{SCENE_CATALOG_ASSET_PATH, SCENE_MANIFEST_FILE_NAME};
use serde_json::json;
use std::{fs, path::PathBuf};

struct Fixture {
    root: PathBuf,
    project: Project,
}

impl Fixture {
    fn new() -> Self {
        Self::with_package("new_editor_game_template")
    }

    fn with_package(package: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "saved-play-map-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        fs::create_dir_all(root.join("assets/scenes/SELECTED")).unwrap();
        fs::create_dir_all(root.join("assets/scenes/UNRELATED")).unwrap();
        fs::write(
            root.join("Cargo.toml"),
            format!("[package]\nname='{package}'\nversion='0.1.0'\nedition='2024'\n"),
        )
        .unwrap();
        let descriptor = json!({
            "format":2,"sdk_abi":crate::project::LEGACY_SDK_ABI,
            "id":"26c5f149-a3ca-43a8-9cc1-741eb25c0298","name":"F12目标回归",
            "package":package,"cargo_manifest":"Cargo.toml",
            "asset_roots":["assets"],"editor_data":".editor","game_entry":{"kind":"saved-world","version":1}
        });
        fs::write(root.join(crate::project::TOML_DESCRIPTOR), feathrise_project::serialize_descriptor(&descriptor).unwrap()).unwrap();
        fs::write(root.join("assets").join(SCENE_CATALOG_ASSET_PATH), serde_json::to_vec(&json!({"schema_version":2,"scenes":[
            {"id":"SELECTED","display_name":"有效目标","folder":"scenes/SELECTED","published":true},
            {"id":"UNRELATED","display_name":"无关坏图","folder":"scenes/UNRELATED","published":false}
        ]})).unwrap()).unwrap();
        fs::write(
            root.join("assets/scenes/UNRELATED")
                .join(SCENE_MANIFEST_FILE_NAME),
            b"unrelated invalid JSON",
        )
        .unwrap();
        fs::write(
            root.join("author-draft.sentinel"),
            b"author draft stays intact",
        )
        .unwrap();
        let project = crate::project::open(&root).unwrap();
        let fixture = Self { root, project };
        fixture.write_target("SELECTED");
        fixture
    }

    fn target(&self) -> PathBuf {
        self.root
            .join("assets/scenes/SELECTED")
            .join(SCENE_MANIFEST_FILE_NAME)
    }

    fn write_target(&self, id: &str) {
        fs::write(self.target(), serde_json::to_vec(&json!({
            "schema_version":2,"id":id,"display_name":"有效目标","runtime_scene":"data_driven",
            "world_min":[-32.,-32.],"world_max":[32.,32.],"default_spawn":[0.,2.,6.],"terrains":[],"asset_roots":["scene"]
        })).unwrap()).unwrap();
    }
}

#[test]
fn saved_play_accepts_template_and_custom_package_names_without_rewriting_author_files() {
    // 包名归作者工程：模板改名只影响未来新建，不成为打开或F12合同的白名单。
    for package in ["new_editor_game_template", "feathrise_game_template", "author-custom-game"] {
        let fixture = Fixture::with_package(package);
        fs::create_dir(fixture.root.join("src")).unwrap();
        fs::write(fixture.root.join("src/main.rs"), b"fn main() { /* author source */ }").unwrap();
        fs::write(fixture.root.join("Cargo.lock"), b"# author-owned lockfile\nversion = 4\n").unwrap();
        let paths = [
            "Cargo.toml", "Cargo.lock", crate::project::TOML_DESCRIPTOR, "src/main.rs",
            "author-draft.sentinel",
        ];
        let before: Vec<_> = paths.iter().map(|path| fs::read(fixture.root.join(path)).unwrap()).collect();
        let project = crate::project::open(&fixture.root).unwrap();
        assert_eq!(project.package, package);
        verify_game_contract(&project, &BuildControl::default()).unwrap();
        validate_requested_scene(&project, "SELECTED", &BuildControl::default()).unwrap();
        assert_eq!(project, fixture.project);
        for (path, bytes) in paths.iter().zip(before) {
            assert_eq!(fs::read(fixture.root.join(path)).unwrap(), bytes, "{package}: {path}");
        }
    }
}

#[test]
fn nested_cargo_diagnostics_resolve_the_source_used_by_rustc() {
    use std::{process::Command, sync::{Arc, Mutex}, time::Duration};

    let fixture = Fixture::new();
    let workspace = fixture.root.join("game");
    let package = workspace.join("member");
    fs::create_dir_all(package.join("src")).unwrap();
    fs::create_dir_all(fixture.root.join("member/src")).unwrap();
    // 放入同名源码，覆盖原先错误跳转和找不到成员模块两种情况。
    fs::write(fixture.root.join("member/src/main.rs"), b"fn main() {}").unwrap();
    fs::write(workspace.join("Cargo.toml"), b"[workspace]\nmembers = ['member']\nresolver = '3'\n").unwrap();
    let manifest = package.join("Cargo.toml");
    fs::write(&manifest, b"[package]\nname = 'diagnostic-fixture'\nversion = '0.1.0'\nedition = '2024'\n").unwrap();
    fs::write(package.join("src/main.rs"), b"mod support;\nfn main() { let _ = missing_main; }").unwrap();
    fs::write(package.join("src/support.rs"), b"fn helper() { let _ = missing_support; }").unwrap();

    let control = BuildControl::default();
    let mut command = Command::new(env!("CARGO"));
    command.current_dir(&fixture.root)
        .args(["check", "--offline", "--message-format=json", "--manifest-path", "game/member/Cargo.toml"])
        .env("CARGO_TARGET_DIR", fixture.root.join("diagnostic-target"));
    let source_base = super::diagnostic_workspace(&command, &manifest, false, &control).unwrap();
    assert_eq!(source_base, workspace);
    let diagnostics = Arc::new(Mutex::new(Vec::new()));
    let received = diagnostics.clone();
    let callback: super::DiagnosticCallback = Arc::new(move |item| received.lock().unwrap().push(item));
    let project_root = fixture.root.clone();
    let output = super::build_process::run(&command, &control, Some(Duration::from_secs(30)), move |file| {
        super::read_artifacts_with_diagnostics(file, &manifest, &project_root, Some(&source_base), None, Some(callback), false)
    }).unwrap();
    assert_eq!(output.exit_code, 101, "{}", output.stderr);
    let diagnostics = diagnostics.lock().unwrap();
    for expected in ["game/member/src/main.rs", "game/member/src/support.rs"] {
        assert!(diagnostics.iter().any(|item| item.code.as_deref() == Some("E0425")
            && item.location.as_ref().is_some_and(|location| location.path == std::path::Path::new(expected))),
            "未定位到 {expected}：{diagnostics:?}");
    }
}

#[test]
fn prepared_standalone_worker_rejects_the_other_backend_before_any_spawn() {
    use crate::native_play::ProjectBuildBackend::{Dx, Native};
    let fixture = Fixture::new();
    for (built_with, selected) in [(Dx, Native), (Native, Dx)] {
        let mut prepared = super::prepared_for_test(&fixture.project, Default::default());
        prepared.build_backend = built_with;
        let request = feathrise_editor_scene::standalone::RunSavedProject {
            profile: Default::default(), scene_id: None, has_unsaved_changes: false, stop_only: false,
        };
        let (progress, progress_rx) = std::sync::mpsc::sync_channel(4);
        let (started, started_rx) = std::sync::mpsc::sync_channel(1);
        let error = super::run_prepared(fixture.project.clone(), std::sync::Arc::new(prepared), request,
            selected, &super::ProjectBuildFeatures::default(), &BuildControl::default(), &progress, Some(started)).unwrap_err();
        assert!(error.contains("构建方式"));
        assert!(progress_rx.try_recv().is_err());
        assert!(started_rx.try_recv().is_err(), "后端不匹配时不能创建游戏Job或发布启动回执");
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let temporary = std::env::temp_dir().canonicalize().unwrap();
        assert!(self.root.starts_with(temporary));
        assert!(
            self.root
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("saved-play-map-")
        );
        fs::remove_dir_all(&self.root).unwrap();
    }
}

#[test]
fn requested_target_ignores_bad_unrelated_scene_and_absent_unused_presets() {
    let fixture = Fixture::new();
    let before = fs::read(fixture.target()).unwrap();
    assert!(!fixture.root.join("assets/config").exists());
    validate_requested_scene(&fixture.project, "SELECTED", &BuildControl::default()).unwrap();
    assert_eq!(fs::read(fixture.target()).unwrap(), before);
    assert_eq!(
        fs::read(
            fixture
                .root
                .join("assets/scenes/UNRELATED")
                .join(SCENE_MANIFEST_FILE_NAME)
        )
        .unwrap(),
        b"unrelated invalid JSON"
    );
}

#[test]
fn missing_or_wrong_target_rejects_then_retries_after_repair_without_writing_author_state() {
    let fixture = Fixture::new();
    let before = fs::read(fixture.root.join("author-draft.sentinel")).unwrap();
    fs::remove_file(fixture.target()).unwrap();
    assert!(
        validate_requested_scene(&fixture.project, "SELECTED", &BuildControl::default()).is_err()
    );
    fixture.write_target("WRONG-MAP");
    assert!(
        validate_requested_scene(&fixture.project, "SELECTED", &BuildControl::default()).is_err()
    );
    assert!(
        validate_requested_scene(&fixture.project, "UNREGISTERED", &BuildControl::default()).is_err()
    );
    fixture.write_target("SELECTED");
    validate_requested_scene(&fixture.project, "SELECTED", &BuildControl::default()).unwrap();
    assert_eq!(
        fs::read(fixture.root.join("author-draft.sentinel")).unwrap(),
        before
    );
}

#[test]
fn cancelled_validation_does_not_poison_the_next_attempt_control() {
    let fixture = Fixture::new();
    let cancelled = BuildControl::default();
    cancelled.cancel();
    assert!(validate_requested_scene(&fixture.project, "SELECTED", &cancelled).is_err());
    let next_attempt = BuildControl::default();
    validate_requested_scene(&fixture.project, "SELECTED", &next_attempt).unwrap();
    assert!(!next_attempt.is_cancelled());
    assert!(!next_attempt.cleanup_failed());
}
#[test]
fn selected_backend_uses_the_frozen_profile_and_current_project_cache() {
    use feathrise_editor_core::ProjectBuildProfile;
    use super::ProjectBuildBackend;
    let fixture = Fixture::new();
    let target = crate::writable_paths::project_target(&fixture.project.root, None).unwrap();
    assert_eq!(target, fixture.project.root.join("target"));
    for (backend, debug_profile) in [(ProjectBuildBackend::Native, "dev"), (ProjectBuildBackend::Dx, "render-dev")] {
        for (profile, expected) in [(ProjectBuildProfile::Debug, debug_profile), (ProjectBuildProfile::Release, "release")] {
            let mut command = std::process::Command::new("unused-cargo");
            command.arg("build");
            super::configure_project_cargo(&mut command, &fixture.project, &target, backend.cargo_profile(profile));
            let args: Vec<_> = command.get_args().map(|arg| arg.to_string_lossy().into_owned()).collect();
            assert_eq!(args.windows(2).find(|args| args[0] == "--profile").unwrap()[1], expected);
            assert_eq!(args.iter().filter(|arg| arg.as_str() == "--profile").count(), 1);
            assert_eq!(command.get_current_dir(), Some(fixture.project.root.as_path()));
            assert!(command.get_envs().any(|(key, value)| key == "CARGO_TARGET_DIR" && value == Some(target.as_os_str())));
        }
    }
}

#[test]
fn native_debug_reuses_cargo_run_in_each_projects_target() {
    use feathrise_editor_core::ProjectBuildProfile;
    let first = Fixture::new();
    let second = Fixture::new();
    for fixture in [&first, &second] {
        // 默认组与宿主能力故意不同。原生 Debug 必须用工程默认组命中 cargo run 的产物。
        fs::write(&fixture.project.manifest, format!(
            "[package]\nname='{}'\nversion='0.1.0'\nedition='2024'\n[features]\ndefault = ['fixture_default']\nfixture_default = []\nraytracing = []\n",
            fixture.project.package
        )).unwrap();
        fs::write(fixture.root.join("Cargo.lock"), format!(
            "version = 4\n[[package]]\nname = '{}'\nversion = '0.1.0'\n", fixture.project.package,
        )).unwrap();
        fs::create_dir(fixture.root.join("src")).unwrap();
        fs::write(fixture.root.join("src/main.rs"), "\
#[cfg(any(not(feature = \"fixture_default\"), feature = \"raytracing\"))]\n\
compile_error!(\"expected the project's Cargo defaults without editor raytracing\");\n\
fn main() {}\n").unwrap();
        let output = std::process::Command::new(env!("CARGO"))
            .args(["run", "--offline"])
            .current_dir(&fixture.root)
            .env("CARGO_TARGET_DIR", fixture.root.join("target"))
            .output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    }
    let mut targets = Vec::new();
    for fixture in [&first, &second, &first] {
        let target = crate::writable_paths::project_target(&fixture.project.root, None).unwrap();
        let source = fs::read(fixture.root.join("src/main.rs")).unwrap();
        let draft = fs::read(fixture.root.join("author-draft.sentinel")).unwrap();
        let exe = target.join("debug").join(format!("{}{}", fixture.project.package, std::env::consts::EXE_SUFFIX));
        let modified = fs::metadata(&exe).unwrap().modified().unwrap();
        let (sink, logs) = crate::project_log::fixture_log_probe(&fixture.project.id);
        let prepared = super::prepare_with_backend(&fixture.project, &target, None, ProjectBuildProfile::Debug,
            super::ProjectBuildBackend::Native, &super::ProjectBuildFeatures::default(), &BuildControl::with_log(sink), None).unwrap();
        let logs = logs.drain();
        assert!(logs.iter().any(|event| event.text.contains("--profile dev")));
        assert!(!logs.iter().any(|event| event.text.contains("Compiling ")),
            "{}", logs.iter().map(|event| event.text.as_str()).collect::<Vec<_>>().join("\n"));
        assert_eq!(fs::metadata(&exe).unwrap().modified().unwrap(), modified);
        assert_eq!(fs::read(prepared.executable).unwrap(), fs::read(exe).unwrap());
        assert_eq!(prepared.target, fixture.project.root.join("target"));
        assert_eq!(fs::read(fixture.root.join("src/main.rs")).unwrap(), source);
        assert_eq!(fs::read(fixture.root.join("author-draft.sentinel")).unwrap(), draft);
        targets.push(target);
    }
    assert_ne!(targets[0], targets[1]);
    assert_eq!(targets[0], targets[2]);
}

#[cfg(all(windows, target_env = "msvc"))]
#[test]
fn static_export_builds_without_running_and_preserves_author_inputs() {
    use feathrise_editor_core::ProjectBuildProfile;
    use super::ProjectBuildBackend;
    let fixture = Fixture::with_package("static_export_fixture");
    fs::create_dir_all(fixture.root.join("renderer/src")).unwrap();
    fs::create_dir(fixture.root.join("src")).unwrap();
    fs::create_dir(fixture.root.join(".cargo")).unwrap();
    // 微型真实 Cargo 工程同时证明：静态 CRT、原配置参数、玩法/可选依赖保留及宿主构建脚本隔离。
    fs::write(&fixture.project.manifest, "\
[package]\nname='static_export_fixture'\nversion='0.1.0'\nedition='2024'\n\
[features]\ndefault=['gameplay','dynamic_linking']\ngameplay=[]\ndynamic_linking=['renderer/dynamic_linking']\n\
[dependencies]\nrenderer={path='renderer',optional=true}\n\
[profile.render-dev]\ninherits='dev'\n").unwrap();
    fs::write(fixture.root.join("renderer/Cargo.toml"), "\
[package]\nname='renderer'\nversion='0.1.0'\nedition='2024'\n\
[features]\ndynamic_linking=[]\n").unwrap();
    fs::write(fixture.root.join("renderer/src/lib.rs"), "\
#[cfg(feature = \"dynamic_linking\")]\ncompile_error!(\"dynamic linking must be disabled\");\n\
pub fn value() -> u8 { 7 }\n").unwrap();
    fs::write(fixture.root.join("src/main.rs"), "\
#[cfg(any(not(feature = \"gameplay\"), feature = \"dynamic_linking\", not(target_feature = \"crt-static\"), not(author_option)))]\n\
compile_error!(\"static export must preserve gameplay and author flags\");\n\
fn main() { println!(\"{}\", renderer::value()); }\n").unwrap();
    fs::write(fixture.root.join("build.rs"), "\
#[cfg(target_feature = \"crt-static\")]\ncompile_error!(\"target CRT flags must not leak into host tools\");\n\
fn main() { println!(\"cargo::rustc-check-cfg=cfg(author_option)\"); }\n").unwrap();
    fs::write(fixture.root.join(".cargo/config.toml"), "\
[target.'cfg(all(windows, target_env = \"msvc\"))']\nrustflags=['--cfg=author_option']\n").unwrap();
    fs::write(fixture.root.join("Cargo.lock"), "\
version=4\n[[package]]\nname='renderer'\nversion='0.1.0'\n\
[[package]]\nname='static_export_fixture'\nversion='0.1.0'\ndependencies=['renderer']\n").unwrap();
    let paths = ["Cargo.toml", "Cargo.lock", ".cargo/config.toml", "src/main.rs", "build.rs", crate::project::TOML_DESCRIPTOR];
    let before: Vec<_> = paths.iter().map(|path| fs::read(fixture.root.join(path)).unwrap()).collect();
    let target = fixture.root.join("target");
    for backend in [ProjectBuildBackend::Native, ProjectBuildBackend::Dx] {
        let options = crate::project_export::types::ExportOptions { profile: ProjectBuildProfile::Debug, backend, ..Default::default() };
        let (sink, logs) = crate::project_log::fixture_log_probe(&fixture.project.id);
        let prepared = super::prepare_export(&fixture.project, &target, &options, None, &BuildControl::with_log(sink)).unwrap();
        assert!(prepared.executable.is_file());
        let bundle = prepared.distribution_bundle(&BuildControl::default()).unwrap();
        let manifest: serde_json::Value = serde_json::from_slice(&fs::read(bundle.directory.join("runtime-manifest.json")).unwrap()).unwrap();
        assert_eq!(manifest["files"].as_array().unwrap().len(), 1, "静态微型工程只交付主程序");
        assert_eq!(manifest["metadata"]["profile"], backend.cargo_profile(ProjectBuildProfile::Debug));
        assert!(prepared.matches_build_selection(backend, &options.build_features()));
        let logs = logs.drain().into_iter().map(|event| event.text).collect::<Vec<_>>().join("\n");
        assert!(logs.contains("--target") && logs.contains("--no-default-features"), "{logs}");
        assert!(logs.contains(&format!("--profile {}", backend.cargo_profile(ProjectBuildProfile::Debug))), "{logs}");
        assert!(logs.contains(" build --locked"), "导出必须进入 Cargo 完整构建：{logs}");
        for (path, bytes) in paths.iter().zip(&before) { assert_eq!(&fs::read(fixture.root.join(path)).unwrap(), bytes, "{path}"); }
    }
    // 只调用准备/静态产物核验，不启动生成的 EXE，也不创建编辑器或游戏窗口。
}

fn fat_metadata_version(fixture: &Fixture) -> super::PreparedGame {
    use crate::{build_artifacts::{self, RuntimeFile}, code_iteration::{SourceSnapshot, hotpatch::FatBaseline}};
    let executable = fixture.root.join("metadata-unexecuted.exe");
    let pdb = fixture.root.join("metadata-unexecuted.pdb");
    fs::write(&executable, b"owned-unexecuted-fat-executable").unwrap();
    fs::write(&pdb, b"owned-fat-pdb").unwrap();
    // 真实发布两份文件及清单，绝不执行此夹具；两份内部租约与生产fat返回结构一致。
    let bundle = build_artifacts::publish(&fixture.root, &fixture.project.context.storage_key, &executable,
        &[RuntimeFile { source: pdb, relative: "metadata-unexecuted.pdb".into() }], json!({}), &BuildControl::default()).unwrap();
    let mut prepared = super::prepared_for_test(&fixture.project, Default::default());
    prepared.executable = bundle.executable.clone();
    prepared.target = fixture.root.clone();
    prepared.bundle = Some(bundle.clone());
    prepared.hotpatch = Some(std::sync::Arc::new(FatBaseline {
        client_json: std::sync::Arc::new(b"owned-fat-client".to_vec()),
        source: SourceSnapshot { sha256: "owned-source".into(), environment_sha256: "owned-context".into(),
            hotpatch_shape: Some("owned-shape".into()), files: 1, bytes: 1,
            watches: Default::default(), source_watches: Default::default() },
        base_build: "owned-fat-base".into(), directory: bundle.directory.clone(),
        patch_root: bundle.directory.join("code-patches"), features: "function_hotpatch".into(),
        selected_features: super::ProjectBuildFeatures::default(), bundle,
    }));
    prepared
}

fn assert_fat_metadata(prepared: &super::PreparedGame, metadata: serde_json::Value) {
    let bundle = prepared.bundle.as_ref().expect("任何结果都必须恢复本对象的运行副本");
    let baseline = prepared.hotpatch.as_ref().unwrap();
    crate::build_artifacts::verify(bundle, &BuildControl::default()).unwrap();
    crate::build_artifacts::verify(&baseline.bundle, &BuildControl::default()).unwrap();
    assert_eq!(bundle.manifest_sha256, baseline.bundle.manifest_sha256);
    let manifest: serde_json::Value = serde_json::from_slice(&fs::read(bundle.directory.join("runtime-manifest.json")).unwrap()).unwrap();
    assert_eq!(manifest["metadata"], metadata);
}

#[test]
fn fat_metadata_internal_handles_bind_export_and_iteration_without_changing_the_baseline() {
    let fixture = Fixture::new();
    let mut prepared = fat_metadata_version(&fixture);
    let baseline = prepared.hotpatch.as_ref().unwrap();
    let identity = (baseline.client_json.clone(), baseline.source.clone(), baseline.base_build.clone(),
        baseline.directory.clone(), baseline.patch_root.clone(), baseline.features.clone());
    let executable = prepared.executable.clone();
    for metadata in [json!({"export_source_identity":"export-input"}), json!({"build_identity":"iteration-input"})] {
        prepared.bind_build_metadata(metadata.clone(), &BuildControl::default()).unwrap();
        assert_fat_metadata(&prepared, metadata);
    }
    let baseline = prepared.hotpatch.as_ref().unwrap();
    assert_eq!(identity, (baseline.client_json.clone(), baseline.source.clone(), baseline.base_build.clone(),
        baseline.directory.clone(), baseline.patch_root.clone(), baseline.features.clone()));
    assert_eq!(prepared.executable, executable);
    assert_eq!(fs::read(&executable).unwrap(), b"owned-unexecuted-fat-executable");
    assert_eq!(fs::read(baseline.directory.join("metadata-unexecuted.pdb")).unwrap(), b"owned-fat-pdb");
}

#[test]
fn fat_metadata_external_baseline_blocks_binding_until_the_owner_releases_it() {
    let fixture = Fixture::new();
    let mut prepared = fat_metadata_version(&fixture);
    let external = prepared.clone();
    assert!(prepared.bind_build_metadata(json!({"attempt":"blocked"}), &BuildControl::default()).is_err());
    assert_fat_metadata(&prepared, json!({}));
    assert_fat_metadata(&external, json!({}));
    drop(external);
    prepared.bind_build_metadata(json!({"attempt":"retry"}), &BuildControl::default()).unwrap();
    assert_fat_metadata(&prepared, json!({"attempt":"retry"}));
}

#[test]
fn fat_metadata_external_bundle_still_blocks_the_original_unique_lease_gate() {
    let fixture = Fixture::new();
    let mut prepared = fat_metadata_version(&fixture);
    let external = prepared.bundle.as_ref().unwrap().clone();
    assert!(prepared.bind_build_metadata(json!({"attempt":"blocked"}), &BuildControl::default()).is_err());
    assert_fat_metadata(&prepared, json!({}));
    crate::build_artifacts::verify(&external, &BuildControl::default()).unwrap();
    drop(external);
    prepared.bind_build_metadata(json!({"attempt":"retry"}), &BuildControl::default()).unwrap();
    assert_fat_metadata(&prepared, json!({"attempt":"retry"}));
}

#[test]
fn fat_metadata_cancellation_restores_both_handles_for_a_fresh_retry() {
    let fixture = Fixture::new();
    let mut prepared = fat_metadata_version(&fixture);
    let cancelled = BuildControl::default();
    cancelled.cancel();
    assert!(prepared.bind_build_metadata(json!({"attempt":"cancelled"}), &cancelled).is_err());
    assert_fat_metadata(&prepared, json!({}));
    prepared.bind_build_metadata(json!({"attempt":"retry"}), &BuildControl::default()).unwrap();
    assert_fat_metadata(&prepared, json!({"attempt":"retry"}));
}
