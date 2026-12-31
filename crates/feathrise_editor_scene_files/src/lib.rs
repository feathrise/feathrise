//! 场景来源文件的快照、外链和保存前复核。只生成 PreparedWrite，不另行提交磁盘。
use bevy::tasks::{AsyncComputeTaskPool, IoTaskPool, TaskPool};
use feathrise_editor_glb_edit::data::{GlbExternalSnapshot, GlbStructure, file_matches_bytes};
use feathrise_editor_scene_model::source_glbs::{
    FrozenSource, OriginalGlb, SourceGlbEdits, SourceGlbVersion, source_content_hash,
};
use feathrise_scene_content::{authoring_io::bytes_hash, authoring_transaction::PreparedWrite};
use std::{collections::BTreeMap, path::{Path, PathBuf}, sync::Arc};

mod source_path;
pub use source_path::{capture_deletion, source_path, verify_deletion};
use source_path::source_path_for_edits;

pub mod content;
pub mod transaction;

/// 仅复核当前主场景的外链。独立来源依旧按各自冻结的原件和引用判断。
pub fn check_scene_external(edits: &SourceGlbEdits, path: &str) -> Result<(), String> {
    edits.scene_baseline(path).map_or(Ok(()), |(_, external)| external.check_disk())
}

pub fn verify_placement_glb_hash(expected: &str, actual: &str) -> Result<(), String> {
    if expected != actual {
        return Err("场景 GLB 已被外部程序修改，请重新打开场景后保存".into());
    }
    Ok(())
}

/// 普通保存与 Blender 交接共用最终复核。外链可能很大，必须在读取即将替换的正文之前检查。
pub fn check_scene_file(
    edits: &SourceGlbEdits, relative: &str, path: &Path, expected: &str,
) -> Result<(), String> {
    edits.verify_scene(relative, Some(expected))?;
    let external = check_scene_external(edits, relative);
    let body = feathrise_scene_content::authoring_io::file_hash(path)
        .and_then(|actual| verify_placement_glb_hash(expected, &actual));
    source_result(external, body)
}

// 一次导出可能同时替换模型和外链。各读一次，保留两个实际冲突，不能只报告贴图变化。
fn source_result(external: Result<(), String>, body: Result<(), String>) -> Result<(), String> {
    match (external, body) {
        (Err(resources), Err(file)) => Err(format!("{resources}。{file}")),
        (resources, file) => resources.and(file),
    }
}

pub struct SourceGlbSave<'a> {
    pub paths: Vec<String>,
    pub writes: Vec<PreparedWrite<'a>>,
    originals: BTreeMap<PathBuf, (&'a SourceGlbVersion, Option<Arc<Vec<u8>>>)>,
}

impl<'a> SourceGlbSave<'a> {
    pub fn prepare(root: &Path, edits: &'a SourceGlbEdits) -> Result<Self, String> {
        Self::prepare_checked(root, edits).map_err(|error| error.to_string())
    }

    pub fn prepare_checked(root: &Path, edits: &'a SourceGlbEdits)
        -> Result<Self, feathrise_editor_scene_model::io::save::DraftSaveError> {
        let mut batch = Self {
            paths: Vec::new(),
            writes: Vec::new(),
            originals: BTreeMap::new(),
        };
        for (relative, version) in edits.versions() {
            let path = source_path_for_edits(root, relative, edits)?;
            let (original, external) = version.originals();
            check_frozen_source(&path, original, external).map_err(|message|
                feathrise_editor_scene_model::io::save::DraftSaveError::from(message).with_conflict(&path))?;
            batch.paths.push(relative.clone());
            // 主场景候选由摆放、动画和文件夹共同合并后只写入一次。
            let standalone = if edits.scene_version(relative).is_none() {
                let bytes = version.encoded_bytes()?;
                let repaired = GlbStructure::publication_repair(&original.bytes, &bytes)
                    .map_err(|error| format!("源 GLB {relative} 引用检查失败：{error}"))?;
                let candidate = repaired.map(Arc::new).unwrap_or(bytes);
                batch.writes.push(PreparedWrite::shared(path.clone(), candidate.clone()));
                Some(candidate)
            } else { None };
            batch.originals.insert(path, (version, standalone));
        }
        Ok(batch)
    }

    /// Blender 单件交接需比较实际待发布字节，不能以修复前的草稿摘要作为落盘回执。
    pub fn single_candidate(&self) -> Result<&[u8], String> {
        let [write] = self.writes.as_slice() else { return Err("Blender 交接缺少唯一的外链 GLB 候选".into()); };
        self.originals.get(&write.path).and_then(|(_, bytes)| bytes.as_ref())
            .map(|bytes| bytes.as_slice()).ok_or_else(|| "外链 GLB 待写版本已失效".into())
    }

    pub fn check_source(&self, path: &Path) -> Result<(), String> {
        if let Some((version, standalone)) = self.originals.get(path) {
            let (original, external) = version.originals();
            check_frozen_source(path, original, external)?;
            // 即使 GLB 原字节未变，同目录新建的清单也会把写入权转交主场景。
            if standalone.is_some() {
                feathrise_editor_assets::files::check_standalone_glb(path)?;
            }
        }
        Ok(())
    }
}

/// 仅供必须使用完整 GLB 的文件消费者。网格与节点读取直接借用结构快照。
pub async fn freeze_source_async(
    root: &Path,
    draft: &SourceGlbEdits,
    relative: &str,
) -> Result<(Arc<Vec<u8>>, String, GlbExternalSnapshot), String> {
    let source = freeze_source_with_original(root, draft, relative).await?;
    let bytes = source.encoded_bytes().await?;
    Ok((bytes, source.hash().to_owned(), source.external().clone()))
}

pub async fn freeze_source_with_original(
    root: &Path, draft: &SourceGlbEdits, relative: &str,
) -> Result<FrozenSource, String> {
    enum Source {
        Staged(FrozenSource),
        Disk(PathBuf, OriginalGlb, Option<(String, GlbExternalSnapshot)>),
    }
    let root = root.to_owned();
    let draft = draft.clone();
    let relative = relative.to_owned();
    let source = IoTaskPool::get_or_init(TaskPool::new).spawn(async move {
        let path = source_path_for_edits(&root, &relative, &draft).map_err(|error| error.to_string())?;
        if let Some(staged) = draft.version(&relative) {
            let (original, external) = staged.originals();
            check_frozen_source(&path, original, external)?;
            return Ok::<_, String>(Source::Staged(staged.frozen()));
        }
        let canonical = path.canonicalize().map_err(|error| format!("无法打开源 GLB {relative}：{error}"))?;
        let bytes = std::fs::read(&path).map_err(|error| format!("读取源 GLB {relative} 失败：{error}"))?;
        let scene = draft.scene_baseline(&relative).map(|(hash, external)| (hash.to_owned(), external.clone()));
        Ok(Source::Disk(path, OriginalGlb { bytes: Arc::new(bytes), canonical }, scene))
    }).await?;
    let (path, original, scene) = match source {
        Source::Staged(source) => return Ok(source),
        Source::Disk(path, original, scene) => (path, original, scene),
    };
    let hash_bytes = original.bytes.clone();
    let file_hash = AsyncComputeTaskPool::get_or_init(TaskPool::new)
        .spawn(async move { bytes_hash(&hash_bytes) }).await;
    // 主场景打开时已冻结外链；后续编辑不能把外部更新静默当成原草稿的一部分。
    let external = match scene {
        Some((scene_hash, external)) => {
            if scene_hash != file_hash { return Err("主场景 GLB 已在外部修改，请重新打开".into()); }
            external
        }
        None => GlbExternalSnapshot::capture_async(&path, original.bytes.clone()).await?,
    };
    // 捕获外链期间 GLB 也可能被替换；两者都核对后才形成一张票据。
    let verify_original = original.clone();
    let verify_external = external.clone();
    IoTaskPool::get_or_init(TaskPool::new).spawn(async move {
        check_frozen_source(&path, &verify_original, &verify_external)
    }).await?;
    Ok(FrozenSource::from_file(original, file_hash, external))
}

/// 冻结草稿对应的磁盘原版；无草稿时与普通来源使用同一条冻结流程。
pub async fn freeze_baseline_async(
    root: &Path, draft: &SourceGlbEdits, relative: &str,
) -> Result<(Arc<Vec<u8>>, String, GlbExternalSnapshot), String> {
    let Some(version) = draft.version(relative).cloned() else {
        return freeze_source_async(root, draft, relative).await;
    };
    let root = root.to_owned();
    let relative = relative.to_owned();
    let draft = draft.clone();
    let (original, external) = version.originals();
    let hash = &version.original_hash;
    let io_original = original.clone();
    let io_external = external.clone();
    IoTaskPool::get_or_init(TaskPool::new).spawn(async move {
        let path = source_path_for_edits(&root, &relative, &draft).map_err(|error| error.to_string())?;
        check_frozen_source(&path, &io_original, &io_external)
    }).await?;
    Ok((original.bytes.clone(), source_content_hash(hash, external), external.clone()))
}

/// 只在后台复核候选冻结的原文件和外链，不重新编码。
pub async fn verify_mesh_version(edits: &SourceGlbEdits, root: &Path, path: &str) -> Result<(), String> {
    let expected = edits.version(path).ok_or("场景网格候选缺少来源版本")?;
    let actual = freeze_source_with_original(root, edits, path).await?;
    if !actual.same_version(expected) {
        return Err("场景网格候选的来源版本已变化".into());
    }
    Ok(())
}

/// 文件打开、草稿计算和发布共用同一份外链快照，最后按冻结的规范路径和原字节验正文。
pub fn check_frozen_source(
    path: &Path, original: &OriginalGlb, external: &GlbExternalSnapshot,
) -> Result<(), String> {
    let resources = external.check_disk();
    source_result(resources, verify_frozen_source(path, original))
}

fn verify_frozen_source(path: &Path, original: &OriginalGlb) -> Result<(), String> {
    let same_path = || path.canonicalize().ok().as_ref() == Some(&original.canonical);
    let unchanged = same_path() && file_matches_bytes(path, &original.bytes)
        .map_err(|error| format!("校验源 GLB {} 失败：{error}", path.display()))?;
    if !unchanged || !same_path() {
        return Err(format!("源 GLB 已在外部修改，请重开后再编辑：{}", path.display()));
    }
    Ok(())
}

/// 计算结束后必须重新核对编辑前冻结的原件，不能把计算后的文件当作基线。
pub struct SourceCheck(OriginalGlb, GlbExternalSnapshot);

impl SourceCheck {
    pub fn capture(source: &FrozenSource) -> Self {
        Self(source.original().clone(), source.external().clone())
    }

    pub fn verify(&self, root: &Path, relative: &str, before: &SourceGlbEdits) -> Result<(), String> {
        let path = source_path_for_edits(root, relative, before).map_err(|error| error.to_string())?;
        check_frozen_source(&path, &self.0, &self.1)
    }
}

// 测试直接等待同一后台流程，生产帧和任务不会同步阻塞线程。
#[cfg(any(test, feature = "test-support"))]
pub fn freeze_source(root: &Path, draft: &SourceGlbEdits, relative: &str)
    -> Result<(Arc<Vec<u8>>, String, GlbExternalSnapshot), String>
{
    bevy::tasks::block_on(freeze_source_async(root, draft, relative))
}

#[cfg(any(test, feature = "test-support"))]
pub fn freeze_bytes(root: &Path, draft: &SourceGlbEdits, relative: &str)
    -> Result<(Arc<Vec<u8>>, String), String>
{
    let (bytes, hash, _) = bevy::tasks::block_on(freeze_source_async(root, draft, relative))?;
    Ok((bytes, hash))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn frozen_source_rejects_path_and_streamed_content_changes() {
        let root = std::env::temp_dir().canonicalize().unwrap();
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let path = root.join(format!("feathrise-source-{}-{nonce}.glb", std::process::id()));
        let other = root.join(format!("feathrise-other-{}-{nonce}.glb", std::process::id()));
        struct TempFiles(PathBuf, PathBuf);
        impl Drop for TempFiles {
            fn drop(&mut self) { let _ = std::fs::remove_file(&self.0); let _ = std::fs::remove_file(&self.1); }
        }
        let _files = TempFiles(path.clone(), other.clone());
        let bytes = vec![7_u8; 100_000];
        std::fs::write(&path, &bytes).unwrap();
        std::fs::write(&other, &bytes).unwrap();
        let original = OriginalGlb { bytes: Arc::new(bytes.clone()), canonical: path.canonicalize().unwrap() };
        assert!(verify_frozen_source(&path, &original).is_ok());
        assert!(verify_frozen_source(&other, &original).is_err());
        let mut changed = bytes.clone();
        *changed.last_mut().unwrap() = 8;
        std::fs::write(&path, &changed).unwrap();
        assert!(verify_frozen_source(&path, &original).is_err());
        std::fs::write(&path, &bytes[..bytes.len() - 1]).unwrap();
        assert!(verify_frozen_source(&path, &original).is_err());
        let mut changed = bytes.clone();
        changed.push(7);
        std::fs::write(&path, &changed).unwrap();
        assert!(verify_frozen_source(&path, &original).is_err());
        std::fs::write(&path, &bytes).unwrap();
        assert!(verify_frozen_source(&path, &original).is_ok());
    }
}
