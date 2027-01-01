//! 在第二次启动会清理现场之前，核对原件、暂存、独立备份与恢复清单。留证副本只进本轮验收目录。
use super::{Identity, JOURNAL, TARGETS, read_owned, safe_asset_path};
use crate::native_validation::fixture::write_new;
use feathrise_editor_assets::files::identity::file_key;
use feathrise_scene_content::authoring_io::bytes_hash;
use serde_json::{Value, json};
use std::{collections::BTreeSet, fs::{self, File}, os::windows::fs::OpenOptionsExt, path::Path};

pub(in crate::native_validation::save_safety) fn identity(file: &File, path: &Path) -> Result<Identity, String> {
    let key = file_key(file, path)?;
    Ok((key.volume, key.id))
}

// 本机夹具的 Windows 事务使用 DWORD 卷号和 64 位文件号。完整 128 位文件号仍留在验收报告里。
pub(in crate::native_validation::save_safety) fn journal_id((volume, id): Identity) -> [u64; 2] {
    [u64::from(volume as u32), u64::from_le_bytes(id[..8].try_into().unwrap())]
}

fn directory_id(path: &Path) -> Result<[u64; 2], String> {
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x02000000;
    let directory = File::options().read(true).custom_flags(FILE_FLAG_BACKUP_SEMANTICS).open(path).map_err(|e| e.to_string())?;
    Ok(journal_id(identity(&directory, path)?))
}

fn stamp(id: Option<Identity>, hash: &Value) -> Value {
    json!(id.map(|key| json!({"id":journal_id(key), "hash":hash})))
}

/// 持有拒绝写入、替换的只读句柄直到摘要和留证均完成。目标与残件指向同一文件即失败。
pub(super) fn preserve(assets: &Path, archive: &Path, name: &str, hash: &Value) -> Result<Option<Identity>, String> {
    let Some(digest) = hash.as_str() else { return Ok(None) };
    let path = safe_asset_path(assets, name)?;
    const SHARE_READ: u32 = 1;
    let file = File::options().read(true).share_mode(SHARE_READ).open(&path).map_err(|e| e.to_string())?;
    let key = identity(&file, &path)?;
    let bytes = read_owned(assets, name, file.metadata().map_err(|e| e.to_string())?.len())?;
    if bytes_hash(&bytes) != digest {
        return Err(format!("V2 退出清单采集后文件已改变：{name}"));
    }
    write_new(&archive.join(name), &bytes)?;
    Ok(Some(key))
}

pub(super) fn observe(assets: &Path, archive: &Path, report: &mut Value) -> Result<(), String> {
    fs::create_dir(archive).map_err(|e| e.to_string())?;
    let manifest = preserve(assets, archive, JOURNAL, &report["manifest_sha256"])?.ok_or("V2 缺少清单摘要")?;
    let text = fs::read_to_string(archive.join(JOURNAL)).map_err(|e| e.to_string())?;
    let lines = text.strip_suffix('\n').ok_or("V2 恢复清单未写完")?.split('\n')
        .map(serde_json::from_str::<Value>).collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())?;
    let head = &lines[0];
    let records = &head["records"];
    if lines.len() != 1 + 2 * TARGETS.len() || head["version"] != 1 || head["root"] != json!(assets)
        || head["directory_id"] != json!(directory_id(assets)?) || head["tag"] != report["tag"]
        || records["directory"] != json!(directory_id(assets.join(JOURNAL).parent().unwrap())?)
        || records["manifest"] != json!(journal_id(manifest)) || records["manifest"] == records["local"]
        || head["targets"].as_array().map(Vec::len) != Some(TARGETS.len())
    {
        return Err("V2 恢复清单版本、资产根、批号或件数不符".into());
    }
    let mut identities = BTreeSet::from([manifest]);
    for (i, row) in report["files"].as_array_mut().unwrap().iter_mut().enumerate() {
        let name = TARGETS[i];
        let old: Option<Identity> = serde_json::from_value(row["old_identity"].clone()).map_err(|e| e.to_string())?;
        let target = preserve(assets, archive, name, &row["actual"])?;
        let stage = preserve(assets, archive, row["stage"].as_str().unwrap(), &row["stage_sha256"])?;
        let backup = preserve(assets, archive, row["backup"].as_str().unwrap(), &row["backup_sha256"])?;
        // 首份暂存已经原子换入正式件，其余正式件须仍为首窗见证的原文件号（新增水文件仍缺席）。
        let new = if i == 0 { target } else { stage };
        if i != 0 && target != old || new.is_none() || old.is_some() != backup.is_some()
            || [old, new, backup].into_iter().flatten().any(|key| !identities.insert(key))
            || head["targets"][i] != json!({"name":name,"old":stamp(old, &row["old"])})
            || lines[1+i] != stamp(new, &row["new"])
            || lines[1+TARGETS.len()+i] != stamp(backup, &row["old"])
        {
            return Err(format!("V2 正式件、暂存、独立备份和恢复清单不符：{name}"));
        }
        let describe = |(volume, id): Identity| json!({"volume":volume,"id":id});
        row["actual_identity"] = json!(target.map(describe));
        for (key, residue) in [("stage", stage), ("backup", backup)] {
            if let Some(id) = residue {
                row[format!("{key}_identity")] = json!({"residue":describe(id),
                    "target":target.map(describe),"same_file_as_target":target.map(|t| t == id)});
            }
        }
    }
    report["before_recovery"] = json!({"archive":archive,"manifest":JOURNAL,"directory_id":head["directory_id"]});
    Ok(())
}
