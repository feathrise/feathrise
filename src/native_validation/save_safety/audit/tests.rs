//! V2 父端只用进程证据和前后两份完整清单判定，回执不能补齐缺失的磁盘证据。
use super::*;
use feathrise_scene_content::authoring_io::bytes_hash;
use std::path::PathBuf;

const PID: u32 = 712;
const NONCE: &str = "abcdef1234567890abcdef1234567890";
const ASSETS: &str = r"\\?\D:\work\独立工程 A\assets";
use super::TARGETS as FILES;

struct Evidence {
    mode: &'static str,
    before: Hashes,
    after: Hashes,
    batch: Value,
    receipt: Value,
}

fn rejection(code: i32, cleanup: Option<i32>) -> String {
    let os = std::io::Error::from_raw_os_error;
    let stem = format!(r"{ASSETS}\scene\.safety-b.glb.scene-save-{PID}-9-5");
    let rollback = match cleanup {
        None => "已恢复保存前全部场景文件".to_owned(),
        Some(n) => format!("场景保存回滚不完整：清理未发布备份{stem}.backup失败：{}", os(n)),
    };
    format!(r"原子替换{ASSETS}\scene\safety-b.glb失败（源{stem}.stage）：{}；{rollback}", os(code))
}

impl Evidence {
    fn new(mode: &'static str) -> Self {
        let mut before = Hashes::from([(PathBuf::from("untouched"), bytes_hash(b"unrelated"))]);
        let mut after = before.clone();
        let mut entries = Vec::new();
        let mut receipt = json!({"mode":mode, "pid":PID, "nonce":NONCE, "first_verified":mode != "stage-error"});
        let mut batch = json!({"mode":mode,"pid":PID,"nonce":NONCE,"targets":FILES});
        for (index, name) in FILES.into_iter().enumerate() {
            let original = index != 2;
            let old = if original { bytes_hash(name.as_bytes()) } else { "missing".into() };
            let identity = original.then_some((351u64, [index as u8 + 1; 16]));
            let new = if index == 1 { old.clone() } else { bytes_hash(format!("edited-{name}").as_bytes()) };
            if original { before.insert(name.into(), old.clone()); }
            let published = mode == "control" || mode == "interrupt" && index == 0;
            if published { after.insert(name.into(), new.clone()); }
            else if original { after.insert(name.into(), old.clone()); }
            if mode == "stage-error" { continue; }
            let (dir, file) = name.rsplit_once('/').unwrap();
            let stage = format!("{dir}/.{file}.scene-save-{PID}-9-{index}.stage");
            let backup = stage.replace(".stage", ".backup");
            if mode == "interrupt" {
                if index > 0 { after.insert(stage.clone().into(), new.clone()); }
                if original { after.insert(backup.clone().into(), old.clone()); }
            }
            entries.push(json!({"path":name,"old":old,"new":new,"stage":stage,
                "backup":backup,"backup_digest":old,"old_identity":identity}));
        }
        batch["entries"] = json!(entries);
        if mode == "interrupt" {
            after.insert(JOURNAL.into(), bytes_hash(b"manifest"));
            receipt["first"] = json!(FILES[0]);
            receipt["second"] = json!(FILES[1]);
            receipt["first_changed"] = json!(true);
        } else {
            receipt["success"] = json!(mode == "control");
            receipt["rollback_complete"] = json!((mode != "control").then_some(true));
            receipt["rollback_targets"] = json!([]);
            receipt["error"] = Value::Null;
            if mode == "stage-error" {
                batch["stage_error"] = json!(SOURCES[1]);
                receipt["error"] = json!("V2 stage-error：scene/safety-b.glb 已写出 546 字节后模拟失败");
            } else if mode == "replace-error" {
                receipt["error"] = json!(rejection(32, None));
                receipt["rollback_targets"] = json!(&FILES[..5]);
            }
        }
        Self { mode, before, after, batch, receipt }
    }

    fn check(&self) -> Result<Value, String> {
        reconcile(Path::new(ASSETS), self.mode, PID, NONCE, (&self.before, &self.after),
            self.batch.clone(), self.receipt.clone())
    }

    fn copy(&self, index: usize, key: &str) -> PathBuf {
        PathBuf::from(self.batch["entries"][index][key].as_str().unwrap())
    }
}

#[test]
fn control_checks_candidate_ownership_and_the_whole_asset_tree() {
    let mut proof = Evidence::new("control");
    assert_eq!(proof.check().unwrap()["files"][2]["state"], "new");
    for (index, hash) in [(1, bytes_hash(b"portal-edited")), (0, bytes_hash(FILES[0].as_bytes()))] {
        let mut invalid = Evidence::new("control");
        invalid.batch["entries"][index]["new"] = json!(hash);
        invalid.after.insert(FILES[index].into(), hash);
        assert!(invalid.check().is_err());
    }
    proof.after.remove(Path::new("untouched"));
    assert!(proof.check().is_err());
    let mut proof = Evidence::new("control");
    proof.batch["entries"][2]["old"] = json!(bytes_hash(b"forged"));
    assert!(proof.check().is_err());
    let mut proof = Evidence::new("control");
    proof.batch["targets"][1] = json!(FILES[2]);
    assert!(proof.check().is_err());
    let mut proof = Evidence::new("control");
    proof.batch["targets"].as_array_mut().unwrap().pop();
    proof.batch["entries"].as_array_mut().unwrap().pop();
    assert!(proof.check().is_err());
}

#[test]
fn stage_failure_has_no_candidate_proof_or_stray_files() {
    let mut proof = Evidence::new("stage-error");
    assert!(proof.check().unwrap()["files"][3]["new"].is_null());
    proof.after.insert("unexpected.stage".into(), bytes_hash(b"partial"));
    assert!(proof.check().is_err());
}

#[test]
fn replacement_failure_requires_the_exact_published_prefix_and_complete_cleanup() {
    let mut proof = Evidence::new("replace-error");
    assert_eq!(proof.check().unwrap()["rollback_complete"], true);
    proof.receipt["rollback_targets"] = json!(&FILES[..2]);
    assert!(proof.check().is_err());
    let mut proof = Evidence::new("replace-error");
    let backup = proof.copy(5, "backup");
    proof.after.insert(backup.clone(), proof.before[Path::new(FILES[5])].clone());
    assert!(proof.check().is_err());
    proof.after.remove(&backup);
    proof.receipt["error"] = json!(rejection(32, Some(5)));
    assert!(proof.check().is_err());
    proof.receipt["rollback_complete"] = json!(false);
    proof.receipt["error"] = json!(rejection(32, None));
    assert!(proof.check().is_err());
}

#[test]
fn only_the_real_b_stage_and_windows_sharing_error_can_prove_replacement_refusal() {
    let mut proof = Evidence::new("replace-error");
    for n in [5, 32, 33] {
        proof.receipt["error"] = json!(rejection(n, None));
        assert_eq!(proof.check().unwrap()["refusal"]["replace_os_error"], n);
    }
    let error = rejection(32, None);
    for invalid in [
        rejection(2, None), error.replace("独立工程 A", "独立工程 B"),
        error.replace("safety-b.glb失败", "safety-a.glb失败"),
        error.replace("-9-5.stage", "-8-5.stage"), error.replace("原子替换", "回滚失败：原子替换"),
        error.replace(&std::io::Error::from_raw_os_error(32).to_string(), "未找到暂存"),
    ] {
        proof.receipt["error"] = json!(invalid);
        assert!(proof.check().is_err());
    }
}

#[test]
fn retained_files_with_equal_bytes_can_be_hard_links_or_distinct_files() {
    use std::fs;
    let path = std::env::temp_dir().join(format!("v2-files-{}", bevy::asset::uuid::Uuid::new_v4()));
    fs::create_dir(&path).unwrap();
    let path = path.canonicalize().unwrap();
    let hash = json!(bytes_hash(b"original"));
    let target = path.join("target");
    fs::write(&target, b"original").unwrap();
    fs::hard_link(&target, path.join("link")).unwrap();
    fs::copy(&target, path.join("copy")).unwrap();
    let archive = path.join(ARCHIVE);
    let check = |name| interrupt::preserve(&path, &archive, name, &hash).unwrap().unwrap();
    let original = check("target");
    assert_eq!(original, check("link"));
    assert_ne!(original, check("copy"));
    assert!(interrupt::preserve(&path, &archive, "target", &json!(bytes_hash(b"changed"))).is_err());
    for name in ["link", "copy", "target"] {
        fs::remove_file(archive.join(name)).unwrap();
        fs::remove_file(path.join(name)).unwrap();
    }
    fs::remove_dir(archive).unwrap();
    fs::remove_dir(path).unwrap();
}

#[test]
fn interrupt_requires_one_real_change_all_backups_remaining_stages_and_journal() {
    let mut proof = Evidence::new("interrupt");
    let files = proof.check().unwrap();
    assert_eq!(files["files"][0]["state"], "new");
    assert_eq!(files["files"][1]["state"], "old");
    assert_eq!(files["files"][2]["state"], "absent");
    proof.after.remove(Path::new(JOURNAL));
    assert!(proof.check().is_err());
    let mut proof = Evidence::new("interrupt");
    let last = proof.copy(6, "backup");
    proof.after.remove(&last);
    assert!(proof.check().is_err());
    let mut proof = Evidence::new("interrupt");
    let stage = proof.copy(2, "stage");
    proof.after.remove(&stage);
    assert!(proof.check().is_err());
    let mut proof = Evidence::new("interrupt");
    proof.batch["entries"][6]["backup_digest"] = json!("missing");
    assert!(proof.check().is_err());
    let mut proof = Evidence::new("interrupt");
    proof.after.insert(FILES[0].into(), proof.before[Path::new(FILES[0])].clone());
    assert!(proof.check().is_err());
}

#[test]
fn foreign_receipts_and_ambiguous_transaction_names_do_not_count() {
    let mut proof = Evidence::new("interrupt");
    proof.receipt["pid"] = json!(PID + 1);
    assert!(proof.check().is_err());
    let mut proof = Evidence::new("control");
    proof.batch["nonce"] = json!("unrelated");
    assert!(proof.check().is_err());
    let mut proof = Evidence::new("control");
    for key in ["stage", "backup"] {
        let field = &mut proof.batch["entries"][2][key];
        *field = json!(field.as_str().unwrap().replace("-9-2.", "-8-2."));
    }
    assert!(proof.check().is_err());
}
