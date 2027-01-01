//! 用同一个 SDK 事务验证 V2 取证边界。单测只检查中断信号，实际进程退出由专属宿主验收。
use super::*;
use feathrise_editor_glb_edit::data::tests::TemporaryDirectory;
use feathrise_scene_save::authoring_transaction::{commit_recoverable_writes_checked, ensure_no_pending_writes};

const NONCE: &str = "1234567890abcdef1234567890abcdef";
const MANIFEST: &str = "scenes/M1-SAMPLE/scene.scene_manifest.json";
const EXTRA: &str = "scenes/M1-SAMPLE/first-registration.json";
const TARGETS: [&str; 5] = [MANIFEST, SCENE, EXTRA, SOURCES[0], SOURCES[1]];

struct Fixture {
    _directory: TemporaryDirectory,
    root: PathBuf,
    output: PathBuf,
    mode: String,
}

impl Fixture {
    fn new(mode: Mode) -> Self {
        let directory = TemporaryDirectory::new();
        let work = directory.0.canonicalize().unwrap();
        let project = work.join("独立工程 A");
        let root = project.join("assets");
        let output = work.join("editor-1");
        fs::create_dir(&output).unwrap();
        for name in TARGETS {
            let path = root.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            if name != EXTRA {
                fs::write(path, b"old").unwrap();
            }
        }
        let descriptor = b"id = 'owned-v2'\n";
        fs::write(project.join(DESCRIPTOR_FILE_NAME), descriptor).unwrap();
        fs::write(project.join(".new-editor-recovery-owner.json"), json!({
            "schema":1, "purpose":"native-play-recovery", "project_root":project,
            "project_id":"owned-v2", "descriptor_sha256":bytes_hash(descriptor),
        }).to_string()).unwrap();
        let purpose = "ordinary-author-boundary-validation";
        fs::write(work.join(".feathrise-native-validation-owner.json"), json!({
            "schema":1, "purpose":purpose, "work_root":work,
        }).to_string()).unwrap();
        fs::write(project.join(".native-fixture-provenance.json"), json!({
            "schema":1, "purpose":purpose, "project_root":project, "project_id":"owned-v2",
            "scope":"explicit-owned-native-fixture-only", "not_in_normal_template":true,
        }).to_string()).unwrap();
        let mut request = json!({
            "mode":mode, "reopen":false, "nonce":NONCE, "project_root":project,
            "project_id":"owned-v2", "parent_pid":std::process::id() + 1,
            "executable":std::env::current_exe().unwrap(),
        });
        fs::write(output.join("request.json"), request.to_string()).unwrap();
        request["pid"] = json!(std::process::id());
        fs::write(output.join("launch.json"), request.to_string()).unwrap();
        fs::write(output.join(TICKET), json!({
            "schema":1, "project_root":project, "nonce":NONCE, "mode":mode,
            "pid":std::process::id(), "scene":SCENE, "sources":SOURCES,
        }).to_string()).unwrap();
        Self { _directory: directory, root, output, mode: request["mode"].as_str().unwrap().to_owned() }
    }

    fn writes(&self) -> Vec<PreparedWrite<'static>> {
        TARGETS.map(|name| PreparedWrite::new(self.root.join(name), format!("new-{name}").into_bytes())).into()
    }

    fn prepare(&self, writes: &mut Vec<PreparedWrite<'static>>) -> Result<Probe, String> {
        Probe::prepare(&self.root, self.output.clone(), NONCE, &self.mode, writes)
    }

    fn read(&self, name: &str) -> Value {
        serde_json::from_slice(&fs::read(self.output.join(name)).unwrap()).unwrap()
    }

    fn run(&self, mutate: impl Fn(&Self, usize)) -> Result<(), DraftSaveError> {
        let mut writes = self.writes();
        let mut probe = self.prepare(&mut writes)?;
        let result = commit_recoverable_writes_checked(&self.root, writes, |index, path| {
            mutate(self, index);
            if probe.before_replace(index, path)? {
                assert_eq!(index, 2);
                assert_eq!(fs::read(self.root.join(MANIFEST)).unwrap(), format!("new-{MANIFEST}").as_bytes());
                assert_eq!(fs::read(self.root.join(SCENE)).unwrap(), b"old");
                return Err("单测拦截退出信号".into());
            }
            if index == 1 {
                // SDK 在共享冲突时会以同一个序号再检查，不能生成第二张批次凭证。
                assert!(!probe.before_replace(index, path)?);
            }
            Ok(())
        }).map_err(|error| DraftSaveError::from_transaction(&self.root, error));
        probe.record(&result);
        result
    }

    fn check_old(&self) {
        ensure_no_pending_writes(&self.root).unwrap();
        for name in TARGETS {
            let expected = if name == EXTRA { "missing".to_owned() } else { bytes_hash(b"old") };
            assert_eq!(file_hash(&self.root.join(name)).unwrap(), expected);
        }
    }
}

#[test]
fn control_observes_every_stage_and_preserves_the_real_order() {
    let files = Fixture::new(Mode::Control);
    files.run(|_, _| {}).unwrap();
    let batch = files.read(BATCH);
    assert_eq!(batch["targets"], json!(TARGETS));
    ensure_no_pending_writes(&files.root).unwrap();
    for (position, name) in TARGETS.iter().enumerate() {
        let entry = &batch["entries"][position];
        assert_eq!(entry["path"], *name);
        assert_eq!(entry["backup_digest"], entry["old"]);
        assert_eq!(entry["new"], file_hash(&files.root.join(name)).unwrap());
        for key in ["stage", "backup"] {
            assert!(!files.root.join(entry[key].as_str().unwrap()).exists());
        }
    }
    assert_eq!(batch["entries"][2]["old"], "missing");
    assert_eq!(files.read(RESULT)["first_verified"], true);
    assert!(files.prepare(&mut files.writes()).is_err());
}

#[test]
fn stage_error_leaves_all_old_files_and_never_claims_publication() {
    let files = Fixture::new(Mode::StageError);
    let error = files.run(|_, _| panic!("未完成暂存不应替换")).unwrap_err();
    assert!(error.to_string().contains("V2 stage-error"));
    assert!(error.rollback_complete() && error.reload_asset_paths().is_empty());
    assert_eq!(files.read(BATCH)["entries"], json!([]));
    assert_eq!(files.read(RESULT)["first_verified"], false);
    files.check_old();
}

#[cfg(windows)]
#[test]
fn blocked_second_source_rolls_back_the_published_prefix() {
    let files = Fixture::new(Mode::ReplaceError);
    let error = files.run(|_, _| {}).unwrap_err();
    let batch = files.read(BATCH);
    let target = files.root.join(SOURCES[1]);
    let stage = files.root.join(batch["entries"][4]["stage"].as_str().unwrap());
    assert!([5, 32, 33].into_iter().any(|code| error.to_string().starts_with(&format!(
        "原子替换{}失败（源{}）：{}；", target.display(), stage.display(), std::io::Error::from_raw_os_error(code)
    ))), "{error}");
    assert_eq!(error.reload_asset_paths(), &TARGETS[..4]);
    files.check_old();
    assert!(error.rollback_complete(), "{error}");
}

#[test]
fn only_the_second_target_can_signal_an_interrupt_and_a_revoked_ticket_cannot() {
    let files = Fixture::new(Mode::Interrupt);
    let error = files.run(|_, _| {}).unwrap_err();
    assert!(error.to_string().contains("单测拦截退出信号"));
    assert_eq!(files.read(INTERRUPT)["first"], MANIFEST);
    assert_eq!(files.read(INTERRUPT)["second"], SCENE);
    let revoked = Fixture::new(Mode::Interrupt);
    revoked.run(|files, index| {
        if index == 2 {
            fs::write(files.output.join(TICKET), b"{}").unwrap();
        }
    }).unwrap_err();
    assert!(!revoked.output.join(INTERRUPT).exists());
    revoked.check_old();
}

#[test]
fn changing_control_to_interrupt_or_replacing_a_parent_record_cannot_arm_the_probe() {
    let files = Fixture::new(Mode::Control);
    let mut ticket = files.read(TICKET);
    ticket["mode"] = json!("interrupt");
    fs::write(files.output.join(TICKET), ticket.to_string()).unwrap();
    assert!(files.prepare(&mut files.writes()).is_err());
    for name in ["request.json", "launch.json"] {
        let mut record = files.read(name);
        record["mode"] = json!("interrupt");
        fs::write(files.output.join(name), record.to_string()).unwrap();
    }
    assert!(files.prepare(&mut files.writes()).is_err());

    let files = Fixture::new(Mode::Interrupt);
    let original = files.read("launch.json");
    for (key, invalid) in [
        ("mode", json!("control")), ("nonce", json!("other")), ("reopen", json!(true)),
        ("pid", json!(0)), ("parent_pid", json!(0)), ("project_root", json!("elsewhere")),
        ("project_id", json!("other")), ("executable", json!("foreign.exe")),
    ] {
        let mut launch = original.clone();
        launch[key] = invalid;
        fs::write(files.output.join("launch.json"), launch.to_string()).unwrap();
        assert!(files.prepare(&mut files.writes()).is_err(), "{key}");
    }
    assert!(!files.output.join(BATCH).exists());
    files.check_old();
}

#[test]
fn revoked_launch_or_fixture_origin_prevents_interrupt_and_restores_the_first_target() {
    for name in ["editor-1/launch.json", ".feathrise-native-validation-owner.json",
        "独立工程 A/.native-fixture-provenance.json"] {
        let files = Fixture::new(Mode::Interrupt);
        files.run(|files, index| {
            if index == 2 {
                let path = files.output.parent().unwrap().join(name);
                fs::rename(&path, path.with_extension("revoked")).unwrap();
            }
        }).unwrap_err();
        assert!(!files.output.join(INTERRUPT).exists());
        files.check_old();
    }
}

#[test]
fn ambiguous_stage_or_stale_process_owner_and_missing_targets_fail_closed() {
    let files = Fixture::new(Mode::Interrupt);
    let mut writes = files.writes();
    writes.pop();
    assert!(files.prepare(&mut writes).is_err());
    assert!(verify(&files.root, &files.output, "stale").is_err());
    let stale = files.root.join(MANIFEST).with_file_name(format!(
        ".scene.scene_manifest.json.scene-save-{}-{}-0.stage", std::process::id(), u64::MAX
    ));
    fs::write(&stale, b"other").unwrap();
    assert!(files.run(|_, _| {}).unwrap_err().to_string().contains("多份"));
    assert_eq!(fs::read(&stale).unwrap(), b"other");
    assert!(!files.output.join(INTERRUPT).exists());
    files.check_old();
    let mut ticket = files.read(TICKET);
    ticket["pid"] = json!(0);
    fs::write(files.output.join(TICKET), ticket.to_string()).unwrap();
    assert!(verify(&files.root, &files.output, NONCE).is_err());
    let files = Fixture::new(Mode::Control);
    fs::write(files.root.parent().unwrap().join(DESCRIPTOR_FILE_NAME), b"id='owned-v2'").unwrap();
    assert!(files.prepare(&mut files.writes()).is_err());
}
