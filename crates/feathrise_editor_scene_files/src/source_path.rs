//! 来源编辑、保存、永久删除共用同一个文件归属检查。只在已有后台文件任务中调用。
use feathrise_editor_assets::files::{AssetFileSnapshot, check_standalone_glb};
use feathrise_editor_scene_model::io::save::DraftSaveError;
use feathrise_editor_scene_model::source_glbs::{SourceGlbEdits, deletion::GlbDeletion, source_asset_path};
use std::path::{Path, PathBuf};

pub fn source_path(root: &Path, relative: &str) -> Result<PathBuf, String> {
    source_path_impl(root, relative, false).map_err(|error| error.to_string())
}

pub(super) fn source_path_for_edits(root: &Path, relative: &str, edits: &SourceGlbEdits) -> Result<PathBuf, DraftSaveError> {
    source_path_impl(root, relative, edits.scene_baseline(relative).is_some())
}

fn source_path_impl(root: &Path, relative: &str, allow_scene: bool) -> Result<PathBuf, DraftSaveError> {
    // 只把通过相对路径校验的工程内目标交给回执，不能把重定向后的外部路径当成写项。
    let path = source_asset_path(root, relative)?;
    // 受摆放协议管理的主场景 GLB 由场景保存器生成，直接写文件会丢失摆放身份。
    if !allow_scene {
        check_standalone_glb(&path).map_err(|e| DraftSaveError::from(e).with_conflict(&path))?;
    }
    let canonical_root = root
        .canonicalize()
        .map_err(|error| DraftSaveError::from(format!("无法解析资产目录：{error}")).with_read_failure(&path))?;
    let canonical = path.canonicalize().map_err(|error| {
        let failure = DraftSaveError::from(format!("无法打开源 GLB {relative}：{error}"));
        if error.kind() == std::io::ErrorKind::NotFound {
            failure.with_conflict(&path)
        } else {
            failure.with_read_failure(&path)
        }
    })?;
    let actual = canonical
        .strip_prefix(&canonical_root)
        .ok()
        .map(|part| part.to_string_lossy().replace('\\', "/"));
    if actual.as_deref() != Some(relative) {
        return Err(DraftSaveError::from(format!("源 GLB 路径必须直达工程资产：{relative}")).with_conflict(&path));
    }
    Ok(path)
}

fn deletion_source(root: &Path, relative: String) -> Result<(PathBuf, AssetFileSnapshot), String> {
    let path = source_path(root, &relative)?;
    if !path.is_file() { return Err(format!("源 GLB 不是普通文件：{relative}")); }
    let source = AssetFileSnapshot::capture(root, relative)?;
    // 读取摘要时新增的清单会把独立文件收为主场景，原删除授权随即失效。
    check_standalone_glb(&path)?;
    Ok((path, source))
}

/// 仅读取版本，异步结果由原摆放事务核对后才能进入历史。
pub fn capture_deletion(root: &Path, placement_id: String, relative: String) -> Result<GlbDeletion, String> {
    let (_, source) = deletion_source(root, relative)?;
    Ok(GlbDeletion { placement_id, source })
}

/// 准备与实际删除时都要验证，不能用保存前的判断代替最终复核。
pub fn verify_deletion(root: &Path, deletion: &GlbDeletion) -> Result<PathBuf, String> {
    let (path, source) = deletion_source(root, deletion.relative().to_owned())?;
    if source != deletion.source {
        return Err(format!("源 GLB 已在外部修改，请重开后再编辑：{}", path.display()));
    }
    Ok(path)
}
