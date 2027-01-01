//! V2 父进程核账。以子进程退出后独立采集的整棵资产树为准，不改写、移动或清理现场。
use super::{Hashes, LABEL, fixture::SAMPLE_SCENE_GLB, joint::SOURCES};
use crate::native_play_recovery_validation::read_owned;
use feathrise_editor_assets::files::safe_asset_path;
use feathrise_scene_content::authoring_transaction::ensure_no_pending_writes;
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::Path;

pub(super) mod interrupt;
#[cfg(test)]
mod tests;

// 按夹具独立列出 SDK 写入顺序，避免作者行和事务同时漏列附属件仍相互印证。
const TARGETS: [&str; 7] = [
    SAMPLE_SCENE_GLB, "scenes/M1-SAMPLE/portals.scene_portals.json", "scenes/M1-SAMPLE/water.scene_water.json",
    super::super::CLOSE_SCENE_MANIFEST_PATH, SOURCES[0], SOURCES[1], "scenes/catalog.scene_catalog.json",
];
pub(super) const JOURNAL: &str = ".feathrise-save/manifest.jsonl";
pub(super) const ARCHIVE: &str = "v2-before-recovery";
pub(super) type Identity = (u64, [u8; 16]);

#[derive(Deserialize)]
struct Entry {
    path: String,
    old: String,
    old_identity: Option<Identity>,
    new: String,
    stage: String,
    backup: String,
    backup_digest: String,
}

pub(super) fn audit(
    output: &Path, mode: &str, pid: u32, nonce: &str, before: &Hashes, after: &Hashes,
) -> Result<Value, String> {
    let output = output.canonicalize().map_err(|e| e.to_string())?;
    let read = |name: &str| -> Result<Value, String> {
        let length = output.join(name).symlink_metadata().map_err(|e| format!("{name}：{e}"))?.len();
        let bytes = read_owned(&output, name, length)?;
        serde_json::from_slice(&bytes).map_err(|e| format!("V2 无法读取 {name}：{e}"))
    };
    let (receipt, forbidden) = if mode == "interrupt" {
        ("v2-interrupt.json", "v2-result.json")
    } else {
        ("v2-result.json", "v2-interrupt.json")
    };
    if output.join(forbidden).try_exists().map_err(|e| e.to_string())? {
        return Err(format!("V2 退出时序冲突，出现了 {forbidden}"));
    }
    let work = output.parent().ok_or("V2 缺少验收工作目录")?;
    let assets = work.join(LABEL).join("assets");
    if output != work.join("editor-1") || assets.canonicalize().map_err(|e| e.to_string())? != assets {
        return Err("V2 验收工作目录或资产根已改变".into());
    }
    let mut report = reconcile(&assets, mode, pid, nonce, (before, after), read("v2-batch.json")?, read(receipt)?)?;
    if mode == "interrupt" {
        for name in ["editor-save.json", "result-render.json", "result.png"] {
            if output.join(name).try_exists().map_err(|e| e.to_string())? {
                return Err(format!("V2 强退不能出现作者结果：{name}"));
            }
        }
        let archive = output.join(ARCHIVE);
        interrupt::observe(&assets, &archive, &mut report)?;
        let first = read("observed.json")?;
        report["before_recovery"]["content"] = super::verify::read_batch(
            &archive, &first["current"], &first["before"], super::joint::ORIGINAL,
        )?;
    } else {
        ensure_no_pending_writes(&assets)?;
    }
    Ok(report)
}

pub(super) fn sharing_error(text: &str) -> Result<i32, String> {
    [5, 32, 33].into_iter()
        .find(|&n| std::io::Error::from_raw_os_error(n).to_string() == text)
        .ok_or_else(|| format!("V2 缺少本次系统共享拒绝证据：{text}"))
}

/// 拒绝来自正式目标的系统共享冲突。独立副本不应再被同一个读句柄阻止清理。
fn refusal(assets: &Path, entry: &Entry, error: &str) -> Result<Value, String> {
    let target = assets.join(SOURCES[1]);
    let stage = assets.join(&entry.stage);
    let prefix = format!("原子替换{}失败（源{}）：", target.display(), stage.display());
    let normalized = error.replace('\\', "/");
    let (primary, rollback) = normalized.strip_prefix(&prefix.replace('\\', "/"))
        .and_then(|body| body.split_once('；')).ok_or("V2 原子替换目标或暂存身份不符")?;
    let replace_code = sharing_error(primary)?;
    if rollback != "已恢复保存前全部场景文件" {
        return Err("V2 回滚声明与实际诊断不符".into());
    }
    Ok(json!({"replace_os_error":replace_code, "cleanup_os_error":null}))
}

fn reconcile(
    assets: &Path, mode: &str, pid: u32, nonce: &str, (before, after): (&Hashes, &Hashes),
    batch: Value, receipt: Value,
) -> Result<Value, String> {
    for marker in [&batch, &receipt] {
        if marker["mode"] != mode || marker["pid"] != pid || marker["nonce"] != nonce {
            return Err("V2 批次或回执不属于本次子进程".into());
        }
    }
    let targets: Vec<String> = serde_json::from_value(batch["targets"].clone()).map_err(|e| e.to_string())?;
    let entries: Vec<Entry> = serde_json::from_value(batch["entries"].clone()).map_err(|e| e.to_string())?;
    if targets != TARGETS || before.contains_key(Path::new(JOURNAL))
        || TARGETS.iter().any(|&path| before.contains_key(Path::new(path)) != (path != TARGETS[2]))
    {
        return Err("V2 应按夹具顺序写入七件，且只有水文件原本缺席".into());
    }
    let fault = targets.iter().position(|path| path == SOURCES[1]).unwrap();
    let staged = if mode == "stage-error" { 0 } else { targets.len() };
    if entries.len() != staged || receipt["first_verified"] != (mode != "stage-error") {
        return Err("V2 暂存清单或首项替换见证与执行阶段不符".into());
    }
    let error = receipt["error"].as_str().unwrap_or("");
    let rollback = receipt["rollback_complete"].as_bool();
    let mut refusal_codes = Value::Null;
    match mode {
        "control" if receipt["success"] == true && receipt.get("error") == Some(&Value::Null)
            && receipt["rollback_targets"] == json!([]) && receipt.get("rollback_complete") == Some(&Value::Null) => {}
        "stage-error" if batch["stage_error"] == SOURCES[1] && receipt["success"] == false
            && rollback == Some(true) && receipt["rollback_targets"] == json!([])
            && error.split_once(&format!("V2 stage-error：{} 已写出 ", SOURCES[1]))
                .and_then(|(_, s)| s.strip_suffix(" 字节后模拟失败"))
                .and_then(|n| n.parse::<u64>().ok()).is_some_and(|n| n > 0) => {}
        "replace-error" if receipt["success"] == false && rollback == Some(true)
            && receipt["rollback_targets"] == json!(&targets[..fault]) => {
                refusal_codes = refusal(assets, &entries[fault], error)?;
            }
        "interrupt" if receipt["first"] == targets[0] && receipt["second"] == targets[1]
            && receipt["first_changed"] == true && receipt.get("success").is_none()
            && receipt.get("rollback_complete").is_none() && receipt.get("rollback_targets").is_none() => {}
        _ => return Err(format!("V2 {mode} 未收到相符的事务回执：{receipt}")),
    }

    // 从原件推演本次唯一允许的变化，再与完整的 after 对账。未知文件的新增、删除和篡改都不能漏掉。
    let mut expected = before.clone();
    let mut files = Vec::with_capacity(targets.len());
    let mut counter = None;
    let manifest = after.get(Path::new(JOURNAL));
    if mode == "interrupt" {
        expected.insert(JOURNAL.into(), manifest.ok_or("V2 强退缺少恢复清单")?.clone());
    }
    for (index, target) in targets.iter().enumerate() {
        let path = Path::new(target);
        let old = before.get(path);
        let actual = after.get(path);
        let mut row = json!({"path":target, "old":old, "actual":actual, "new":null,
            "state":if old.is_some() { "old" } else { "absent" }});
        if let Some(entry) = entries.get(index) {
            if entry.path != *target || entry.old != old.map_or("missing", String::as_str)
                || entry.new.len() != 64 || !entry.new.bytes().all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f'))
                // 传送点参与完整事务但未编辑，必须保留原字节。其余六项都产生了新内容。
                || (entry.old == entry.new) != (target == TARGETS[1]) || entry.old_identity.is_some() != old.is_some()
            {
                return Err(format!("V2 候选版本或原件身份不符：{target}"));
            }
            let stage = safe_asset_path(Path::new(""), &entry.stage)?;
            let backup = safe_asset_path(Path::new(""), &entry.backup)?;
            let id = transaction_id(path, &stage, pid, index)?;
            if counter.replace(id).is_some_and(|prev| prev != id)
                || stage.with_extension("backup") != backup || entry.backup_digest != entry.old
                || before.contains_key(&stage) || before.contains_key(&backup)
            {
                return Err(format!("V2 暂存或备份归属不明：{target}"));
            }
            row["new"] = json!(entry.new);
            row["old_identity"] = json!(entry.old_identity);
            row["stage"] = json!(entry.stage);
            row["stage_sha256"] = json!(after.get(&stage));
            row["backup"] = json!(entry.backup);
            row["backup_sha256"] = json!(after.get(&backup));
            if mode == "control" || mode == "interrupt" && index == 0 {
                expected.insert(path.to_path_buf(), entry.new.clone());
                row["state"] = json!("new");
            }
            if mode == "interrupt" {
                // 首项已消耗暂存，其他六份尚在。每个原有目标都必须保留独立旧版。
                if index != 0 { expected.insert(stage, entry.new.clone()); }
                if let Some(old) = old { expected.insert(backup, old.clone()); }
            }
        }
        files.push(row);
    }
    if expected != *after {
        let changed = expected.keys().chain(after.keys())
            .find(|path| expected.get(*path) != after.get(*path)).unwrap();
        return Err(format!("V2 {mode} 文件 {} 与事务不符，预期 {:?}，实际 {:?}",
            changed.display(), expected.get(changed), after.get(changed)));
    }
    Ok(json!({"mode":mode,"pid":pid,"nonce":nonce,"targets":targets,"files":files,
        "rollback_complete":rollback, "rollback_targets":receipt["rollback_targets"],
        "tag":counter.map(|id| format!("{pid}-{id}")), "manifest_sha256":manifest,
        "refusal":refusal_codes, "receipt":receipt}))
}

/// 只核对观测到的名称是否同目录、同进程、同事务、同一项，不凭现存副本猜测属于哪个批次。
fn transaction_id(path: &Path, stage: &Path, pid: u32, index: usize) -> Result<u64, String> {
    let file = path.file_name().and_then(|name| name.to_str()).ok_or("V2 目标缺少文件名")?;
    stage.file_name().and_then(|name| name.to_str()).filter(|_| stage.parent() == path.parent())
        .and_then(|name| name.strip_prefix(&format!(".{file}.scene-save-{pid}-")))
        .and_then(|suffix| suffix.strip_suffix(&format!("-{index}.stage")))
        .and_then(|id| id.parse::<u64>().ok().filter(|number| number.to_string() == id))
        .ok_or_else(|| format!("V2 暂存身份不符：{}", stage.display()))
}
