//! V2 父进程核账。以子进程退出后独立采集的整棵资产树为准，不改写、移动或清理现场。
use super::{Hashes, LABEL, fixture::SAMPLE_SCENE_GLB, joint::SOURCES};
use crate::native_play_recovery_validation::read_owned;
use feathrise_editor_assets::{
    files::{asset_path_collision_key, identity::file_key, safe_asset_path},
    glb_metadata::ordinary,
};
use feathrise_scene_content::authoring_io::file_hash;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeSet, fs::File, os::windows::fs::OpenOptionsExt, path::Path};

#[cfg(test)]
mod tests;

#[derive(Deserialize)]
struct Entry {
    path: String,
    old: String,
    new: String,
    stage: String,
    backup: String,
    backup_predicted: bool,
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
    for file in report["files"].as_array_mut().unwrap() {
        for key in ["stage", "backup"] {
            if let Some(hash) = file[format!("{key}_sha256")].as_str() {
                let relation = residue_identity(&assets, file, key, hash)?;
                file[format!("{key}_identity")] = relation;
            }
        }
    }
    Ok(report)
}

/// 摘要相同不能证明存在独立副本。并持只读句柄，复核摘要后只比较此时残件与正式路径的文件身份。
fn residue_identity(assets: &Path, row: &Value, key: &str, hash: &str) -> Result<Value, String> {
    let open = |name: &str, digest: &str| {
        let path = safe_asset_path(assets, row[name].as_str().ok_or("V2 无文件路径")?)?;
        if !ordinary(&path)?.is_file() || path.canonicalize().map_err(|e| e.to_string())? != path {
            return Err(format!("V2 文件不在原位置：{}", path.display()));
        }
        const SHARE_READ: u32 = 1;
        let file = File::options().read(true).share_mode(SHARE_READ).open(&path).map_err(|e| e.to_string())?;
        if file_hash(&path)? != digest {
            return Err(format!("V2 清单采集后文件被改变：{}", path.display()));
        }
        Ok((file, path))
    };
    let (residue, path) = open(key, hash)?;
    let Some(digest) = row["actual"].as_str() else {
        return Ok(json!({"same_file_as_target":null, "unverified":"正式目标缺席"}));
    };
    let (target, target_path) = open("path", digest)?;
    match (file_key(&residue, &path), file_key(&target, &target_path)) {
        (Ok(a), Ok(b)) => Ok(json!({"same_file_as_target":a == b,
            "residue":{"volume":a.volume,"id":a.id}, "target":{"volume":b.volume,"id":b.id}})),
        (Err(error), _) | (_, Err(error)) => Ok(json!({"same_file_as_target":null, "unverified":error})),
    }
}

/// 与 SDK atomic.rs 的 Win32 共享类重试及原文对齐。只从首段认定替换原因，回滚报错单独举证。
fn refusal(assets: &Path, entry: &Entry, error: &str, complete: bool) -> Result<Value, String> {
    let code = |text: &str| [5, 32, 33].into_iter()
        .find(|&n| std::io::Error::from_raw_os_error(n).to_string() == text)
        .ok_or_else(|| format!("V2 缺少本次系统共享拒绝证据：{text}"));
    let target = assets.join(SOURCES[1]);
    let stage = assets.join(&entry.stage);
    let prefix = format!("原子替换{}失败（源{}）：", target.display(), stage.display());
    let normalized = error.replace('\\', "/");
    let (primary, rollback) = normalized.strip_prefix(&prefix.replace('\\', "/"))
        .and_then(|body| body.split_once('；')).ok_or("V2 原子替换目标或暂存身份不符")?;
    let replace_code = code(primary)?;
    let cleanup_code = if complete {
        if rollback != "已恢复保存前全部场景文件" {
            return Err("V2 回滚声明与实际诊断不符".into());
        }
        None
    } else {
        let backup = assets.join(&entry.backup);
        let prefix = format!("场景保存回滚不完整：清理未发布备份{}失败：", backup.display());
        Some(code(rollback.strip_prefix(&prefix.replace('\\', "/")).ok_or("V2 未发布备份清理诊断不符")?)?)
    };
    Ok(json!({"replace_os_error":replace_code, "cleanup_os_error":cleanup_code}))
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
    let mut keys = BTreeSet::new();
    for target in &targets {
        let relative = safe_asset_path(Path::new(""), target)?;
        if !keys.insert(asset_path_collision_key(&relative)) {
            return Err(format!("V2 存在重复目标：{target}"));
        }
    }
    let required = [SAMPLE_SCENE_GLB, SOURCES[0], SOURCES[1]];
    if !required.iter().all(|&name| before.contains_key(Path::new(name))
        && targets.iter().any(|target| target == name))
    {
        return Err("V2 主场景及两份源 GLB 必须在同一批且有旧版本".into());
    }
    let fault = targets.iter().position(|path| path == SOURCES[1]).unwrap();
    let staged = if mode == "stage-error" { 0 } else { targets.len() };
    if !required[..2].iter().all(|&name| targets[..fault].iter().any(|path| path == name))
        || entries.len() != staged
        || receipt["first_verified"] != (mode != "stage-error")
    {
        return Err("V2 不能证明场景和第一份源先于第二份源执行".into());
    }
    let error = receipt["error"].as_str().unwrap_or("");
    let rollback = receipt["rollback_complete"].as_bool();
    let mut refusal_codes = Value::Null;
    match mode {
        "control" if receipt["success"] == true && receipt.get("error") == Some(&Value::Null)
            && receipt["rollback_targets"] == json!([]) && receipt.get("rollback_complete") == Some(&Value::Null) => {}
        "stage-error" if batch["stage_error"] == SOURCES[1] && receipt["success"] == false
            && rollback == Some(true) && receipt["rollback_targets"] == json!([])
            && error.contains("V2 stage-error") && error.contains(SOURCES[1]) => {}
        "replace-error" if receipt["success"] == false && rollback.is_some()
            && receipt["rollback_targets"] == json!(&targets[..fault]) => {
                refusal_codes = refusal(assets, &entries[fault], error, rollback.unwrap())?;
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
    let mut retained_backup = None;
    for (index, target) in targets.iter().enumerate() {
        let path = Path::new(target);
        let old = before.get(path);
        let actual = after.get(path);
        let mut row = json!({"path":target, "old":old, "actual":actual, "new":null,
            "state":if old.is_some() { "old" } else { "absent" }});
        if let Some(entry) = entries.get(index) {
            if entry.path != *target || entry.old != old.map_or("missing", String::as_str)
                || entry.new.len() != 64 || !entry.new.bytes().all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f'))
                || (required.contains(&target.as_str()) || mode == "interrupt" && index == 0) && entry.old == entry.new
            {
                return Err(format!("V2 候选版本或原件身份不符：{target}"));
            }
            let stage = safe_asset_path(Path::new(""), &entry.stage)?;
            let backup = safe_asset_path(Path::new(""), &entry.backup)?;
            let id = transaction_id(path, &stage, pid, index)?;
            if counter.replace(id).is_some_and(|prev| prev != id)
                || stage.with_extension("backup") != backup || entry.backup_predicted != (index != 0)
                || before.contains_key(&stage) || before.contains_key(&backup)
                || keys.contains(&asset_path_collision_key(&stage)) || keys.contains(&asset_path_collision_key(&backup))
            {
                return Err(format!("V2 暂存或备份归属不明：{target}"));
            }
            row["new"] = json!(entry.new);
            row["stage"] = json!(entry.stage);
            row["stage_sha256"] = json!(after.get(&stage));
            row["backup"] = json!(entry.backup);
            row["backup_sha256"] = json!(after.get(&backup));
            if mode == "control" || mode == "interrupt" && index == 0 {
                expected.insert(path.to_path_buf(), entry.new.clone());
                row["state"] = if entry.old == entry.new { "identical" } else { "new" }.into();
            }
            if mode == "interrupt" {
                // 第二项备份先于 before_replace 形成。此时首项 stage 已消耗，其余尚无正式替换。
                if index != 0 { expected.insert(stage, entry.new.clone()); }
                if index <= 1 && let Some(old) = old { expected.insert(backup, old.clone()); }
            } else if rollback == Some(false) && index == fault {
                // Windows 读者也可能锁住同 inode 的未发布硬链接。只接受精确这一份、逐字节一致的遗留。
                expected.insert(backup, entry.old.clone());
                retained_backup = Some(entry.backup.clone());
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
        "retained_backup":retained_backup, "refusal":refusal_codes, "receipt":receipt}))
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
