//! 联合保存首退后的连续重开。父进程只对本轮夹具制造外改与共享冲突，恢复仍由正式作者入口执行。
use super::{Hashes, LABEL, Run, audit::{self, Identity, JOURNAL, interrupt::{identity, journal_id}},
    check_owner, digest, fixture, joint, snapshot, write};
use crate::native_play_recovery_validation::read_owned;
use feathrise_scene_content::authoring_io::content_author_lock_path;
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs::File, io::{Read, Seek, SeekFrom, Write},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle}, path::{Path, PathBuf}, time::SystemTime};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_SHARE_READ, FILE_SHARE_WRITE, GetFileInformationByHandle,
};

#[cfg(test)]
mod tests;

pub(super) type Files = BTreeMap<PathBuf, (String, Identity)>;
const SOURCE: &str = joint::SOURCES[1];
const REFUSED: &str = "上次联合保存未能安全收尾，已保留现场，未打开工程：";

fn io(error: std::io::Error) -> String { error.to_string() }

pub(super) fn inventory(run: &Run<'_>) -> Result<Files, String> {
    snapshot(run.project)?.into_iter().map(|(name, hash)| {
        let path = run.project.root.join("assets").join(&name);
        let id = identity(&File::open(&path).map_err(io)?, &path)?;
        Ok((name, (hash, id)))
    }).collect()
}

/// 只读本轮规范资产根对应的凭据。换阶段是原文件改名，字节和文件号均须延续首退记录。
fn witness(assets: &Path, files: &Files, phase: &str) -> Result<Identity, String> {
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
        .filter(|p| p.is_absolute()).ok_or("缺少本机事务目录")?
        .join("Feathrise/SceneSave").canonicalize().map_err(io)?;
    let key = content_author_lock_path(assets)?;
    let path = base.join(key.file_name().ok_or("缺少资产根锁键")?).with_extension(phase);
    for state in ["pending", "committed", "checked"] {
        if path.with_extension(state).try_exists().map_err(io)? != (state == phase) {
            return Err(format!("本轮联合保存没有唯一的 {phase} 凭据"));
        }
    }
    // 包应用可把本机凭据重定向到 LocalCache。只读已拒绝写入和替换的同一实体，不按路径重新打开。
    let local = File::options().read(true).share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT).open(&path).map_err(io)?;
    let id = identity(&local, &path)?;
    let manifest = files.get(Path::new(JOURNAL)).ok_or("缺少首退清单")?;
    let length = assets.join(JOURNAL).metadata().map_err(io)?.len();
    if !single_file(&local, length)? { return Err("本机凭据必须是与清单等长的单链接普通文件".into()); }
    let mut bytes = Vec::new();
    (&local).take(length).read_to_end(&mut bytes).map_err(io)?;
    if bytes.len() as u64 != length { return Err("未读到完整本机凭据".into()); }
    let head: Value = serde_json::from_slice(bytes.split(|&b| b == b'\n').next().unwrap()).map_err(|e| e.to_string())?;
    if digest(&bytes) != manifest.0 || head["records"]["local"] != json!(journal_id(id))
        || head["records"]["manifest"] != json!(journal_id(manifest.1))
    {
        return Err(format!("恢复重试的 {phase} 凭据与工程清单不符"));
    }
    Ok(id)
}

/// 只修改 West 节点首字节，保留网格名。即使身份、长度和时间都相同，仍应按正文摘要识别冲突。
fn alternate(bytes: &[u8]) -> Result<(usize, Vec<u8>), String> {
    let name = br#""West""#;
    let offset = bytes.windows(name.len()).position(|w| w == name).ok_or("夹具缺少 West 节点")? + 1;
    let mut changed = bytes.to_vec();
    changed[offset] = b'B';
    let model = bevy::gltf::gltf::Gltf::from_slice(&changed).map_err(|e| e.to_string())?;
    if model.nodes().next().is_none_or(|n| n.name() != Some("Best"))
        || model.meshes().next().is_none_or(|m| m.name() != Some(joint::MESHES[1])) {
        return Err("等长改写没有只改变指定 GLB 节点".into());
    }
    Ok((offset, changed))
}

fn single_file(file: &File, length: u64) -> Result<bool, String> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY：查询期间借用句柄保持有效，输出指向当前栈。拒绝链接，避免外改波及另一条路径。
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io(std::io::Error::last_os_error()));
    }
    let meta = file.metadata().map_err(io)?;
    Ok(meta.is_file() && meta.len() == length && info.nNumberOfLinks == 1
        && info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT == 0)
}

fn change_byte(path: &Path, id: Identity, modified: SystemTime, bytes: &[u8], at: usize, next: u8) -> Result<(), String> {
    let mut file = File::options().read(true).write(true).share_mode(0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT).open(path).map_err(io)?;
    if !single_file(&file, bytes.len() as u64)? || identity(&file, path)? != id
        || file.metadata().and_then(|m| m.modified()).map_err(io)? != modified {
        return Err("拒绝修改失去本轮归属或元数据已改变的 GLB".into());
    }
    let mut current = vec![0; bytes.len()];
    file.read_exact(&mut current).map_err(io)?;
    if current != bytes || at >= bytes.len() { return Err("等长外改前内容或位置已变化，保留现场".into()); }
    file.seek(SeekFrom::Start(at as u64)).map_err(io)?;
    file.write_all(&[next]).and_then(|_| file.sync_all()).and_then(|_| file.set_modified(modified)).map_err(io)?;
    drop(file);
    if path.metadata().and_then(|m| m.modified()).map_err(io)? != modified {
        return Err("等长外改未保留原修改时间".into());
    }
    Ok(())
}

enum Refusal<'a> { External, Backup(&'a Path), Manifest }

impl Refusal<'_> {
    fn diagnostic(&self, assets: &Path, stderr: &str) -> Result<Option<i32>, String> {
        let message = stderr.lines().last().and_then(|s| s.strip_prefix(REFUSED))
            .ok_or_else(|| format!("未在首次读场景前拒开工程：{stderr}"))?.replace('\\', "/");
        let prefix = match self {
            Self::External => {
                if message == format!("正式目标已被外部改写，保留事务：{}", assets.join(SOURCE).display()).replace('\\', "/") {
                    return Ok(None);
                }
                return Err(format!("未拦住指定外改目标：{message}"));
            }
            Self::Backup(path) => format!("清理{}失败：", assets.join(path).display()).replace('\\', "/"),
            Self::Manifest => "场景事务记录读写失败：".to_owned(),
        };
        audit::sharing_error(message.strip_prefix(&prefix).ok_or_else(|| format!("拒删目标不符：{message}"))?).map(Some)
    }
}

fn reject(run: &Run<'_>, fault: Refusal<'_>, expected: &Files, local: Identity, steps: &mut Vec<Value>) -> Result<(), String> {
    let assets = run.project.root.join("assets");
    let (name, phase, held) = match fault {
        Refusal::External => ("editor-conflict", "pending", None),
        Refusal::Backup(path) => ("editor-backup", "pending", Some(path)),
        Refusal::Manifest => ("editor-manifest", "checked", Some(Path::new(JOURNAL))),
    };
    // 允许读取和写入，单独拒绝删除，不能让凭据读取失败冒充已完成回滚后的清理失败。
    let guard = held.map(|path| File::options().read(true).share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(assets.join(path)).map_err(io)).transpose()?;
    let (launch, stderr) = run.launch(name, true, 1, steps)?;
    let code = fault.diagnostic(&assets, &stderr)?;
    let output = run.work.join(name);
    for file in ["observed.json", "author.png", "recovery.png", "editor-save.json", "v2-ticket.json", "native-editor.json"] {
        if output.join(file).try_exists().map_err(io)? {
            return Err(format!("拒开工程时出现作者加载或保存证据：{name}/{file}"));
        }
    }
    let actual = inventory(run)?;
    write(&output.join("after.json"), &json!(actual))?;
    if &actual != expected || witness(&assets, &actual, phase)? != local {
        return Err(format!("{name} 拒开后逐文件摘要、文件号或本机凭据不符"));
    }
    drop(guard);
    let reason = run.project.check_scene_save().err().filter(|e| e.contains("发现未清理的场景事务"))
        .ok_or("重开失败后未阻止运行或导出读取未结事务")?;
    steps.push(json!({"stage":"recovery_refused","attempt":name,"pid":launch["pid"],"stderr":stderr,
        "os_error":code,"files":output.join("after.json"),"count":actual.len(),"phase":phase,
        "local_identity":local,"manifest_sha256":actual[Path::new(JOURNAL)].0,"read_guard":reason}));
    Ok(())
}

pub(super) fn exercise(run: &Run<'_>, audit: &Value, before: &Hashes, disk: &Hashes, steps: &mut Vec<Value>) -> Result<Files, String> {
    if run.mode != "interrupt" || run.project.root != run.work.join(LABEL) || audit["mode"] != run.mode {
        return Err("仅允许本轮首退验收工程进入连续重试".into());
    }
    let assets = run.project.root.join("assets");
    let mut files = inventory(run)?;
    if files.len() != disk.len() || files.iter().any(|(path, (hash, _))| disk.get(path) != Some(hash)) {
        return Err("核账后首退现场已变化".into());
    }
    let local = witness(&assets, &files, "pending")?;
    let rows = &audit["files"];
    let (hash, id) = files.get(Path::new(SOURCE)).ok_or("首退现场缺少第二份 GLB")?.clone();
    if rows[5]["path"] != SOURCE || rows[5]["old_identity"] != json!(id) || before.get(Path::new(SOURCE)) != Some(&hash) {
        return Err("第二份 GLB 已被替换，停止外改验收".into());
    }
    let path = assets.join(SOURCE);
    let meta = path.metadata().map_err(io)?;
    let modified = meta.modified().map_err(io)?;
    let original = read_owned(&assets, SOURCE, meta.len())?;
    if digest(&original) != hash { return Err("外改前 GLB 原件已改变".into()); }
    let (at, changed) = alternate(&original)?;
    check_owner(run.project)?;
    change_byte(&path, id, modified, &original, at, changed[at])?;
    files.insert(SOURCE.into(), (digest(&changed), id));
    steps.push(json!({"stage":"in_place_external_edit","path":SOURCE,"identity":id,"length":original.len(),
        "modified":modified,"original":hash,"changed":files[Path::new(SOURCE)].0,"byte":at}));
    reject(run, Refusal::External, &files, local, steps)?;
    check_owner(run.project)?;
    change_byte(&path, id, modified, &changed, at, original[at])?;
    files.insert(SOURCE.into(), (hash, id));

    // 首件回滚会把主 GLB 的独立备份移回原位。清理次序为每件先暂存后备份，门备份占用时只少这两件。
    let artifact = |i: usize, key: &str| rows[i][key].as_str().map(Path::new).ok_or("首退清单缺少残件路径");
    let restored = files.remove(artifact(0, "backup")?).ok_or("缺少主 GLB 备份")?;
    files.insert(fixture::SAMPLE_SCENE_GLB.into(), restored);
    files.remove(artifact(1, "stage")?).ok_or("缺少传送点暂存")?;
    reject(run, Refusal::Backup(artifact(1, "backup")?), &files, local, steps)?;

    // 下次已核实旧版且清光暂存、备份，阻止删除清单。末次无故障重开再由原驱动核对整棵初始树。
    files.retain(|name, _| before.contains_key(name) || name == Path::new(JOURNAL));
    reject(run, Refusal::Manifest, &files, local, steps)?;
    files.remove(Path::new(JOURNAL));
    Ok(files)
}
