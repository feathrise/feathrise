//! 一个文档一份原子副本。位置由当前作者实例确定，工程文件不能指定恢复区和清理目标。

#[cfg(test)]
mod tests;

use feathrise_editor_assets::files::{atomic_create, bytes_hash, destination_hash, replace_confirmed, identity};
use feathrise_editor_core::{EditorProjectPaths, recovery::DraftPayload};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{fs, path::{Component, Path, PathBuf}, time::{SystemTime, UNIX_EPOCH}};

#[derive(Clone, Debug, Hash, Eq, PartialEq, Serialize, Deserialize)]
pub(super) struct Document {
    pub kind: String,
    pub key: String,
}

#[derive(Serialize, Deserialize)]
struct Header {
    schema: u8,
    project: String,
    doc: Document,
    sources: Vec<(PathBuf, Option<String>)>,
    captured: u64,
}

/// 只有用户看过的副本和本次写入的版本才可清理。名称相同不代表是同一份。
#[derive(Clone, Debug)]
pub(super) struct Record {
    pub doc: Document,
    pub captured: u64,
    path: PathBuf,
    digest: String,
    identity: identity::FileKey,
}

#[derive(Clone)]
pub(super) struct Store {
    pub folder: PathBuf,
    root: PathBuf,
    project: String,
}

fn error(e: impl std::fmt::Display) -> String { e.to_string() }

// 文件末尾校验码和整文件身份共用同一次大块输入。跨越用户选择或写入的复核仍读实盘。
fn checksums(body: &[u8]) -> (String, String) {
    let mut digest = Sha256::new();
    digest.update(body);
    let hex = |d: Sha256| d.finalize().iter().map(|byte| format!("{byte:02x}")).collect::<String>();
    let seal = hex(digest.clone());
    digest.update(seal.as_bytes());
    (seal, hex(digest))
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos() as u64
}

fn file_key(path: &Path) -> Result<identity::FileKey, String> {
    let file = fs::File::open(path).map_err(error)?;
    #[cfg(windows)]
    { identity::file_key(&file, path) }
    #[cfg(not(windows))]
    { identity::metadata_file_key(&file.metadata().map_err(error)?).ok_or("无法核对恢复副本身份".into()) }
}

/// 仅由验收父进程在两次独立作者退出后读盘。扫描同时核实副本校验码、工程归属与来源。
#[cfg(feature = "validation")]
pub fn stored_copies(paths: &EditorProjectPaths, id: &str) -> Result<Vec<serde_json::Value>, String> {
    Store::open(paths, id)?.scan()?.into_iter().map(|row| {
        let (record, available) = row?;
        Ok(serde_json::json!({"kind":record.doc.kind,"key":record.doc.key,"available":available,"captured":record.captured,
            "sha256":record.digest,"volume":record.identity.volume,"file_id":record.identity.id}))
    }).collect()
}

impl Store {
    pub fn open(paths: &EditorProjectPaths, id: &str) -> Result<Self, String> {
        let home = std::env::var_os("LOCALAPPDATA").or_else(|| std::env::var_os("XDG_STATE_HOME"))
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state")))
            .filter(|path| path.is_absolute()).ok_or("无法定位本机用户恢复目录")?;
        let project = bytes_hash(&serde_json::to_vec(&(id, paths.project_root(), paths.asset_root())).map_err(error)?);
        let folder = home.join("Feathrise/DraftRecovery").join(&project);
        fs::create_dir_all(&folder).map_err(error)?;
        let folder = folder.canonicalize().map_err(error)?;
        if folder.starts_with(paths.project_root()) { return Err("恢复区不能位于工程内".into()); }
        Ok(Self { folder, root: paths.project_root().to_owned(), project })
    }

    // 宿主的工程写租约覆盖整个作者进程。忽略未完成的临时件，损坏的正式副本保留供核查。
    pub fn scan(&self) -> Result<Vec<Result<(Record, bool), String>>, String> {
        let mut rows = Vec::new();
        for entry in fs::read_dir(&self.folder).map_err(error)? {
            let path = entry.map_err(error)?.path();
            if path.extension().is_some_and(|ext| ext == "draft") {
                rows.push(self.read(&path).map(|(record, payload)| {
                    let matches = self.check_sources(&payload).is_ok();
                    (record, matches)
                }));
            }
        }
        Ok(rows)
    }

    fn check_sources(&self, payload: &DraftPayload) -> Result<(), String> {
        if payload.sources.is_empty() { return Err("副本缺少文档来源".into()); }
        for (path, old) in &payload.sources {
            let relative = path.strip_prefix(&self.root).map_err(|_| "来源不属于当前工程")?;
            if old.as_ref().is_some_and(|hash| hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()))
                || !relative.components().all(|c| matches!(c, Component::Normal(_)))
                || !path.parent().and_then(|p| p.canonicalize().ok()).is_some_and(|p| p.starts_with(&self.root))
                || fs::symlink_metadata(path).is_ok_and(|m| !m.is_file() || m.file_type().is_symlink())
                || destination_hash(path)? != old.as_deref().unwrap_or("missing")
            {
                return Err(format!("文件已变化，保留恢复副本：{}", path.display()));
            }
        }
        Ok(())
    }

    fn read(&self, path: &Path) -> Result<(Record, DraftPayload), String> {
        if path.parent() != Some(self.folder.as_path()) || !fs::symlink_metadata(path).map_err(error)?.is_file()
            || path.canonicalize().map_err(error)? != path
        {
            return Err("恢复文件路径已改变".into());
        }
        let identity = file_key(path)?;
        let mut bytes = fs::read(path).map_err(error)?;
        if file_key(path)? != identity { return Err("读取时恢复副本被替换".into()); }
        // [原始内容][JSON 元数据][元数据长度 u64][前面全部字节的 SHA-256 小写十六进制]。
        let body = bytes.len().checked_sub(64).filter(|n| *n >= 8).ok_or("恢复文件不完整")?;
        let (seal, digest) = checksums(&bytes[..body]);
        if bytes[body..] != *seal.as_bytes() { return Err("恢复文件校验失败".into()); }
        let size = u64::from_le_bytes(bytes[body-8..body].try_into().unwrap());
        let start = (body-8).checked_sub(usize::try_from(size).map_err(error)?).ok_or("恢复文件长度异常")?;
        let header: Header = serde_json::from_slice(&bytes[start..body-8]).map_err(error)?;
        if header.schema != 1 || header.project != self.project || header.doc.key.is_empty() {
            return Err("恢复文件版本或工程身份不符".into());
        }
        bytes.truncate(start);
        Ok((Record { doc: header.doc, path: path.to_owned(), digest, identity, captured: header.captured },
            DraftPayload { bytes, sources: header.sources }))
    }

    pub fn load(&self, record: &Record) -> Result<DraftPayload, String> {
        let (disk, payload) = self.read(&record.path)?;
        if disk.digest != record.digest || disk.identity != record.identity { return Err("候选副本已改变".into()); }
        self.check_sources(&payload)?;
        Ok(payload)
    }

    pub fn save(&self, doc: Document, mut payload: DraftPayload, old: Option<&Record>) -> Result<Record, String> {
        if payload.sources.is_empty() { return Err("拒绝写入无来源的副本".into()); }
        let stamp = now();
        let header = Header { schema: 1, project: self.project.clone(), doc: doc.clone(),
            sources: payload.sources, captured: stamp };
        let data = &mut payload.bytes;
        let start = data.len();
        serde_json::to_writer(&mut *data, &header).map_err(error)?;
        data.extend_from_slice(&((data.len() - start) as u64).to_le_bytes());
        let (seal, digest) = checksums(data);
        data.extend_from_slice(seal.as_bytes());
        // “下次再说”留下的旧稿与本次新编辑不共用名字。先刷完新副本，再替换本会话已知版本。
        let path = if let Some(old) = old {
            // 将核对放在临时件写完之后，避免长时间编码期间用户换入的同名文件被覆盖。
            replace_confirmed(&old.path, data, &old.digest, || self.matches(old, &doc))?;
            old.path.clone()
        } else {
            let path = self.folder.join(format!("{stamp}-{}-{}.draft", std::process::id(), &digest[..16]));
            atomic_create(&path, data, || Ok(()))?;
            path
        };
        Ok(Record { doc, identity: file_key(&path)?, path, digest, captured: header.captured })
    }

    fn matches(&self, record: &Record, doc: &Document) -> Result<(), String> {
        if &record.doc != doc || record.path.parent() != Some(self.folder.as_path())
            || record.path.canonicalize().map_err(error)? != record.path
            || file_key(&record.path)? != record.identity
        {
            return Err("恢复副本已被替换，保留原件".into());
        }
        Ok(())
    }

    pub fn remove(&self, record: &Record) -> Result<(), String> {
        if destination_hash(&record.path)? != record.digest { return Err("恢复副本已改变，保留原件".into()); }
        self.matches(record, &record.doc)?;
        fs::remove_file(&record.path).map_err(error)
    }
}
