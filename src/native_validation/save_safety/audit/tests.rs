//! V2 父端只用进程证据和前后两份完整清单判定，回执不能补齐缺失的磁盘证据。
use super::*;
use feathrise_scene_content::authoring_io::bytes_hash;
use std::path::PathBuf;

const PID: u32 = 712;
const NONCE: &str = "abcdef1234567890abcdef1234567890";
const ASSETS: &str = r"\\?\D:\work\独立工程 A\assets";
const FILES: [&str; 4] = [
    "scenes/M1-SAMPLE/scene.scene_manifest.json", SAMPLE_SCENE_GLB, SOURCES[0], SOURCES[1],
];

struct Evidence {
    mode: &'static str,
    before: Hashes,
    after: Hashes,
    batch: Value,
    receipt: Value,
}

fn rejection(code: i32, cleanup: Option<i32>) -> String {
    let os = std::io::Error::from_raw_os_error;
    let stem = format!(r"{ASSETS}\scene\.safety-b.glb.scene-save-{PID}-9-3");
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
            let old = bytes_hash(name.as_bytes());
            let new = bytes_hash(format!("edited-{name}").as_bytes());
            before.insert(name.into(), old.clone());
            let published = mode == "control" || mode == "interrupt" && index == 0;
            after.insert(name.into(), if published { new.clone() } else { old.clone() });
            if mode == "stage-error" { continue; }
            let (dir, file) = name.rsplit_once('/').unwrap();
            let stage = format!("{dir}/.{file}.scene-save-{PID}-9-{index}.stage");
            let backup = stage.replace(".stage", ".backup");
            if mode == "interrupt" {
                if index > 0 { after.insert(stage.clone().into(), new.clone()); }
                if index < 2 { after.insert(backup.clone().into(), old.clone()); }
            }
            entries.push(json!({"path":name,"old":old,"new":new,"stage":stage,
                "backup":backup,"backup_predicted":index > 0}));
        }
        batch["entries"] = json!(entries);
        if mode == "interrupt" {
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
                receipt["error"] = json!("V2 stage-error：scene/safety-b.glb");
            } else if mode == "replace-error" {
                receipt["error"] = json!(rejection(32, None));
                receipt["rollback_targets"] = json!(&FILES[..3]);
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
    proof.after.remove(Path::new("untouched"));
    assert!(proof.check().is_err());
    let mut proof = Evidence::new("control");
    proof.batch["entries"][2]["old"] = json!(bytes_hash(b"forged"));
    assert!(proof.check().is_err());
    let mut proof = Evidence::new("control");
    proof.batch["targets"][1] = json!(FILES[2]);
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
fn replacement_failure_requires_the_exact_published_prefix_and_retained_copy() {
    let mut proof = Evidence::new("replace-error");
    assert_eq!(proof.check().unwrap()["rollback_complete"], true);
    proof.receipt["rollback_targets"] = json!(&FILES[..2]);
    assert!(proof.check().is_err());
    let mut proof = Evidence::new("replace-error");
    let backup = proof.copy(3, "backup");
    proof.after.insert(backup.clone(), proof.before[Path::new(FILES[3])].clone());
    assert!(proof.check().is_err());
    proof.receipt["rollback_complete"] = json!(false);
    for error in [
        rejection(2, Some(32)), rejection(32, Some(2)),
        rejection(32, Some(5)).replace("-9-3.backup", "-8-3.backup"),
        format!("{}；无法恢复其他目标", rejection(32, Some(5))),
    ] {
        proof.receipt["error"] = json!(error);
        assert!(proof.check().is_err());
    }
    proof.receipt["error"] = json!(rejection(32, Some(5)));
    let report = proof.check().unwrap();
    assert_eq!(report["refusal"], json!({"replace_os_error":32,"cleanup_os_error":5}));
    assert_eq!(report["retained_backup"], proof.batch["entries"][3]["backup"]);
    assert_eq!(report["rollback_complete"], false);
    proof.after.insert(backup, bytes_hash(b"foreign"));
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
        error.replace("-9-3.stage", "-8-3.stage"), error.replace("原子替换", "回滚失败：原子替换"),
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
    let hash = bytes_hash(b"original");
    let target = path.join("target");
    fs::write(&target, b"original").unwrap();
    fs::hard_link(&target, path.join("link")).unwrap();
    fs::copy(&target, path.join("copy")).unwrap();
    let mut row = json!({"path":"target", "actual":hash, "backup":"link", "stage":"copy"});
    for (key, same) in [("backup", true), ("stage", false)] {
        let relation = residue_identity(&path, &row, key, &hash).unwrap();
        assert_eq!(relation["same_file_as_target"], same, "{relation}");
    }
    assert!(residue_identity(&path, &row, "stage", &bytes_hash(b"changed")).is_err());
    row["actual"] = Value::Null;
    assert!(residue_identity(&path, &row, "stage", &hash).unwrap()["same_file_as_target"].is_null());
    for name in ["link", "copy", "target"] { fs::remove_file(path.join(name)).unwrap(); }
    fs::remove_dir(path).unwrap();
}

#[test]
fn interrupt_requires_one_real_change_both_backups_and_all_remaining_stages() {
    let mut proof = Evidence::new("interrupt");
    let files = proof.check().unwrap();
    assert_eq!(files["files"][0]["state"], "new");
    assert_eq!(files["files"][1]["state"], "old");
    let second = proof.copy(1, "backup");
    proof.after.remove(&second);
    assert!(proof.check().is_err());
    let mut proof = Evidence::new("interrupt");
    let last = proof.copy(3, "stage");
    proof.after.remove(&last);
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
