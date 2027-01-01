//! 独立体素的密度与三维字段共用源身份和不可变版本的发布事务。
use bevy::tasks::IoTaskPool;
use feathrise_editor_assets::files::safe_asset_path;
use feathrise_scene_content::*;
use feathrise_scene_save::authoring_transaction::commit_prepared_writes_checked;
use std::path::{Path, PathBuf};

pub(super) fn read_source(
    root: &Path,
    relative: &str,
    limit: usize,
) -> Result<(Vec<u8>, String), String> {
    use std::io::Read;
    let path = safe_asset_path(root, relative)?;
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > limit {
        return Err("作者源超过本次后台读取预算".into());
    }
    let digest = authoring_io::bytes_hash(&bytes);
    Ok((bytes, digest))
}

pub(super) fn read_voxel(
    root: &Path,
    descriptor: &SceneVoxelTerrainDescriptor,
    owner: &SceneId,
    terrain: &TerrainId,
) -> Result<(SceneVoxelTerrainSource, Vec<u8>), String> {
    // 仅二进制密度块和字段页受格式大小约束。另存清单时还需要这份原始 JSON。
    let path = safe_asset_path(root, &descriptor.source_path)?;
    let bytes = std::fs::read(&path).map_err(|e| format!("{}：{e}", path.display()))?;
    let source: SceneVoxelTerrainSource = authoring_io::parse_json_bytes(&bytes)
        .map_err(|e| format!("{}：{e}", path.display()))?;
    source.validate()?;
    if &source.scene_id != owner
        || &source.terrain_id != terrain
        || source.cell_size_meters != descriptor.cell_size_meters
        || source.min != descriptor.min
        || source.max != descriptor.max
    {
        return Err("体素作者源身份或规格已换代".into());
    }
    Ok((source, bytes))
}

/// 先发布内容寻址的块或字段，最后同事务发布源清单。回执成功才可替换草稿中的版本路径。
pub(super) async fn publish(
    root: PathBuf,
    mut object: SceneTerrainObject,
    version: String,
    raw: Vec<u8>,
    mut files: Vec<(String, Vec<u8>)>,
    next: SceneVoxelTerrainSource,
) -> Result<SceneTerrainObject, String> {
    let target = format!(
        "{}/versions/{version}.scene_voxel_source.json",
        object.private_folder(&next.scene_id)
    );
    let output = target.clone();
    let descriptor = object.voxel.as_mut().ok_or("缺少独立体素作者源")?;
    let original = descriptor.source_path.clone();
    IoTaskPool::get()
        .spawn(async move {
            let source = safe_asset_path(&root, &original)?;
            next.validate()?;
            let digest = authoring_io::bytes_hash(&raw);
            files.push((output, authoring_io::edit_json_bytes(&source, &raw, &next)?));
            let mut writes = Vec::new();
            for (path, bytes) in files {
                let path = safe_asset_path(&root, &path)?;
                let existing = authoring_io::file_hash(&path)?;
                if existing == "missing" {
                    writes.push(authoring_transaction::PreparedWrite::new(path, bytes));
                } else if existing != authoring_io::bytes_hash(&bytes) {
                    return Err("不可变体素版本路径已被其他作者占用".into());
                }
            }
            // 复用已存在且相同的全部块时没有逐项提交回调，也要核对原始清单。
            if writes.is_empty() {
                return authoring_io::compare_content_hash(
                    &digest,
                    &authoring_io::file_hash(&source)?,
                );
            }
            commit_prepared_writes_checked(writes, move |_, path| {
                authoring_io::compare_content_hash(&digest, &authoring_io::file_hash(&source)?)?;
                authoring_io::compare_content_hash("missing", &authoring_io::file_hash(path)?)
            })
            .map_err(|failure| failure.message().to_owned())
        })
        .await?;
    descriptor.source_path = target;
    Ok(object)
}
