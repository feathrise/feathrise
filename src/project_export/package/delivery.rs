//! 三种资产交付共用已保存快照；PAK 清单只引用当前文件，删除与回退不依赖旧包的覆盖顺序。

use super::{files::{self, Plan}, manifest::FileRecord, transaction::Stage};
use crate::{build_artifacts, build_process::BuildControl, project::Project, project_export::types::AssetMode};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::{BTreeMap, BTreeSet}, fs::{self, OpenOptions}, io::Write, path::{Path, PathBuf}};

pub(super) const INDEX: &str = "asset-delivery.json";
const BASE: &str = "assets-base.pak";

/// 基线绑定已核验的索引摘要，后续复制只采用同一份索引描述的偏移与资产包。
pub(super) struct PakBaseline {
    pub directory: PathBuf,
    pub manifest_sha256: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LocatedFile {
    record: FileRecord,
    archive: String,
    offset: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DeliveryManifest {
    format: u32,
    project_id: String,
    files: Vec<LocatedFile>,
    directories: Vec<PathBuf>,
    archives: Vec<FileRecord>,
}

pub(crate) struct Embedding {
    _stage: Stage,
    pub source: PathBuf,
    pub digest: String,
    snapshot: Plan,
}

pub(crate) fn prepare_embedded(project: &Project, target: &Path, control: &BuildControl) -> Result<Embedding, String> {
    fs::create_dir_all(target).map_err(|error| error.to_string())?;
    let stage = Stage::create(&target.join("embedded-export"))?;
    let source = stage.path.join("source");
    fs::create_dir(&source).map_err(|error| error.to_string())?;
    let snapshot = Plan::project_files(project, control)?;
    let digest = write_snapshot(project, &snapshot, None, &source, control)?;
    Ok(Embedding { _stage: stage, source, digest, snapshot })
}

pub(super) fn deliver(
    project: &Project, original: &Plan, directory: &Path, mode: AssetMode,
    previous: Option<&PakBaseline>, embedding: Option<&Embedding>, control: &BuildControl,
    progress: &std::sync::mpsc::SyncSender<String>,
) -> Result<Plan, String> {
    if mode == AssetMode::External { original.copy(directory, control, progress)?; return Ok(original.clone()); }
    let snapshot = Plan::project_files(project, control)?;
    #[cfg(windows)]
    if snapshot.saved_icon != original.saved_icon {
        return Err("收集资产期间已保存的工程图标变化，请重新导出".into());
    }
    let mut delivered = original.without_assets(project);
    delivered.copy(directory, control, progress)?;
    delivered.asset_mode = mode;
    delivered.asset_manifest_sha256 = Some(match mode {
        AssetMode::Embedded => {
            let embedding = embedding.ok_or("嵌入导出缺少本次构建使用的资产快照")?;
            if snapshot != embedding.snapshot { return Err("嵌入构建期间已保存资产变化，请重新导出；原输出保留".into()); }
            embedding.digest.clone()
        }
        AssetMode::Pak => {
            let digest = write_snapshot(project, &snapshot, previous, directory, control)?;
            let manifest = read_index(directory, project, None, control)?;
            for archive in manifest.archives {
                delivered.add_file(directory.join(&archive.path), archive.path, control)?;
            }
            delivered.add_file(directory.join(INDEX), INDEX.into(), control)?;
            digest
        }
        AssetMode::External => unreachable!(),
    });
    Ok(delivered)
}

fn read_index(directory: &Path, project: &Project, expected_digest: Option<&str>, control: &BuildControl) -> Result<DeliveryManifest, String> {
    let bytes = files::read_bounded(&directory.join(INDEX), files::MANIFEST_LIMIT, control)?;
    // 使用本次实际读到的字节核对冻结摘要，再解析偏移，避免旧目录校验后被改写而产生坏包。
    if let Some(expected) = expected_digest
        && Sha256::digest(&bytes).iter().map(|byte| format!("{byte:02x}")).collect::<String>() != expected {
        return Err("旧 PAK 索引在校验后变化，请重新导出；原输出保留".into());
    }
    let index: DeliveryManifest = serde_json::from_slice(&bytes).map_err(|error| format!("资产包清单无效：{error}"))?;
    if index.format != 1 || index.project_id != project.id { return Err("资产包清单不属于当前工程".into()); }
    Ok(index)
}

fn write_snapshot(project: &Project, snapshot: &Plan, previous: Option<&PakBaseline>, directory: &Path, control: &BuildControl) -> Result<String, String> {
    let old = previous.map(|previous| read_index(&previous.directory, project, Some(&previous.manifest_sha256), control)).transpose()?;
    let old_files: BTreeMap<_, _> = old.as_ref().into_iter().flat_map(|old| &old.files)
        .map(|file| (file.record.path.clone(), file.clone())).collect();
    let changed: Vec<_> = snapshot.files.values().filter(|file| old_files.get(&file.record.path)
        .is_none_or(|old| old.record != file.record)).collect();
    let mut locations = BTreeMap::new();
    for file in snapshot.files.values() {
        if let Some(old) = old_files.get(&file.record.path).filter(|old| old.record == file.record) {
            locations.insert(file.record.path.clone(), old.clone());
        }
    }
    // 旧清单外的文件不进入新视图，因此删除和“改回基础包版本”都不会复活陈旧资产。
    if !changed.is_empty() || old.is_none() {
        let name = if old.is_none() { BASE.to_owned() }
            else { format!("assets-patch-{}.pak", bevy::asset::uuid::Uuid::new_v4()) };
        let records: Vec<_> = changed.iter().map(|file| &file.record).collect();
        let header = serde_json::to_vec(&serde_json::json!({"format":1,"project_id":project.id,"files":records}))
            .map_err(|error| error.to_string())?;
        if header.len() as u64 > files::MANIFEST_LIMIT { return Err("PAK 索引超过导出清单预算".into()); }
        let mut archive = OpenOptions::new().write(true).create_new(true).open(directory.join(&name)).map_err(|error| error.to_string())?;
        archive.write_all(b"FTHPAK01").and_then(|_| archive.write_all(&(header.len() as u64).to_le_bytes()))
            .and_then(|_| archive.write_all(&header)).map_err(|error| error.to_string())?;
        let mut offset = 16 + header.len() as u64;
        for file in changed {
            control.check()?;
            if files::copy_into(&file.source, &mut archive, file.record.bytes, control)? != file.record.sha256
                || build_artifacts::hash_file(&file.source, control)? != (file.record.sha256.clone(), file.record.bytes) {
                return Err("PAK 写入期间资产变化，原输出保留".into());
            }
            locations.insert(file.record.path.clone(), LocatedFile { record: file.record.clone(), archive: name.clone(), offset });
            offset = offset.checked_add(file.record.bytes).ok_or("PAK 偏移溢出")?;
        }
        archive.sync_all().map_err(|error| error.to_string())?;
    }
    let needed: BTreeSet<_> = locations.values().map(|file| file.archive.clone()).collect();
    let mut archives = Vec::new();
    for name in needed {
        super::paths::relative(Path::new(&name))?;
        if Path::new(&name).components().count() != 1 { return Err("PAK 必须位于包根目录".into()); }
        let path = directory.join(&name);
        if let Some(previous) = previous.filter(|_| !path.exists()) {
            let expected = old.as_ref().and_then(|old| old.archives.iter().find(|archive| archive.path == Path::new(&name)))
                .ok_or("旧资产清单缺少仍被引用的 PAK")?;
            files::copy_file(&previous.directory.join(&name), &path, expected.bytes, control)?;
            if build_artifacts::hash_file(&path, control)? != (expected.sha256.clone(), expected.bytes) { return Err("旧 PAK 已变化，原输出保留".into()); }
        }
        let (sha256, bytes) = build_artifacts::hash_file(&path, control)?;
        archives.push(FileRecord { path: name.into(), bytes, sha256 });
    }
    let index = DeliveryManifest { format: 1, project_id: project.id.clone(), files: locations.into_values().collect(),
        directories: snapshot.directories.iter().cloned().collect(), archives };
    let bytes = serde_json::to_vec_pretty(&index).map_err(|error| error.to_string())?;
    if bytes.len() as u64 > files::MANIFEST_LIMIT { return Err("资产包清单超过导出预算".into()); }
    files::write_new(&directory.join(INDEX), &bytes)?;
    if let Some(log) = control.log_sink() {
        log.task_message(&format!("资产快照完成：{} 个文件，{} 个资产包", index.files.len(), index.archives.len()));
    }
    Ok(Sha256::digest(&bytes).iter().map(|byte| format!("{byte:02x}")).collect())
}
