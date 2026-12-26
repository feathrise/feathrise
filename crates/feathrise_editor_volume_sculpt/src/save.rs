//! 自动 GLB 先核验作者源与实际网格，再在联合事务持锁时核对摆放、目录、流送对象和字节身份。
use feathrise_editor_assets::files::safe_asset_path;
use feathrise_editor_scene_model::terrain::author_folder;
use feathrise_editor_scene_queries::volume_sculpt::{VerifiedVolume, VolumeSaveFile};
use feathrise_scene_content::{
    SceneManifestAsset, ScenePlacementsAsset, SceneTerrainKind, TerrainId, authoring_io,
    authoring_transaction::PreparedWrite,
};
use feathrise_terrain::volume::sparse::{
    MAX_AUTHOR_VOLUME_GLB_BYTES, VolumeSource, paged::validate_roots,
};
use std::{collections::BTreeSet, io::Read, path::Path, sync::Arc};

pub(super) fn verify(files: &[VolumeSaveFile]) -> Result<Vec<VerifiedVolume>, String> {
    if files.len() > feathrise_scene_content::MAX_TERRAIN_CUTOUTS
        || files
            .iter()
            .try_fold(0usize, |n, f| n.checked_add(f.bytes.len()))
            .is_none_or(|n| n > 64 * 1024 * 1024)
    {
        return Err("三维保存文件超过32项或64MiB总字节预算".into());
    }
    files
        .iter()
        .map(|file| {
            if file.bytes.len() > MAX_AUTHOR_VOLUME_GLB_BYTES {
                return Err("三维输出超过32MiB预算".into());
            }
            let hash = authoring_io::bytes_hash(&file.bytes);
            let source = super::source::decode_checked(&file.bytes, Arc::default())?;
            Ok(VerifiedVolume {
                bytes: file.bytes.clone(),
                hash,
                footprint: source.footprint(),
                paged: if let VolumeSource::Paged(v) = source {
                    Some(v)
                } else {
                    None
                },
            })
        })
        .collect()
}

pub(super) fn prepare_verified<'a>(
    root: &Path,
    scene_folder: &str,
    manifest: &SceneManifestAsset,
    placements: &ScenePlacementsAsset,
    files: &[VolumeSaveFile],
    verified: &[VerifiedVolume],
    outputs: &mut Vec<PreparedWrite<'a>>,
) -> Result<(), String> {
    if files.len() > feathrise_scene_content::MAX_TERRAIN_CUTOUTS || verified.len() != files.len() {
        return Err("三维保存文件预算或CPU证明数量无效".into());
    }
    if placements.scene_id != manifest.id {
        return Err("体积作者源与摆放不属于同一场景".into());
    }
    let mut ids = BTreeSet::new();
    for (file, proof) in files.iter().zip(verified) {
        let record = placements
            .placements
            .iter()
            .find(|r| r.id == file.placement_id)
            .ok_or("三维输出没有当前摆放记录")?;
        if !ids.insert(&file.placement_id)
            || file.path != record.asset_path
            || !record
                .terrain_patch
                .as_ref()
                .is_some_and(|p| p.sculpted_volume)
            || file.bytes.len() > MAX_AUTHOR_VOLUME_GLB_BYTES
            || !Arc::ptr_eq(&file.bytes, &proof.bytes)
        {
            return Err("三维输出身份、作者类型或字节预算无效".into());
        }
        let patch = record.terrain_patch.as_ref().unwrap();
        // 保存可以晚于画布切换。必须由这份摆放真正绑定的地形解析目录，不能套用当前活动画布。
        let id = patch.terrain_id.clone().unwrap_or_else(TerrainId::legacy);
        let folder = if let Some(objects) = &manifest.terrains {
            let object = objects
                .iter()
                .find(|o| o.id == id && o.terrain.kind == SceneTerrainKind::SparseClipmap)
                .ok_or("三维雕刻缺少所属的 Clipmap 地形")?;
            author_folder(object, &manifest.id, scene_folder)
        } else if id == TerrainId::legacy() {
            scene_folder.to_owned()
        } else {
            return Err("旧场景不能绑定另一份地形私有源".into());
        };
        if file.path != format!("{folder}/volume_sculpt/v-{}.glb", proof.hash) {
            return Err(
                "三维输出必须位于所属地形的 volume_sculpt 私有目录，并绑定完整文件摘要".into(),
            );
        }
        super::source::check_patch(patch, &proof.footprint, proof.paged.as_ref())?;
        if let Some(paged) = &proof.paged {
            validate_roots(
                &safe_asset_path(root, &format!("{folder}/volume_sculpt/objects"))?,
                paged,
            )?;
        }
        let path = safe_asset_path(root, &file.path)?;
        if path.exists() {
            let existing = std::fs::File::open(&path).map_err(|e| e.to_string())?;
            if existing.metadata().map_err(|e| e.to_string())?.len() != file.bytes.len() as u64 {
                return Err("三维摘要路径已经存在不同内容，禁止覆盖外部资产".into());
            }
            let mut bytes = Vec::new();
            existing
                .take(MAX_AUTHOR_VOLUME_GLB_BYTES as u64 + 1)
                .read_to_end(&mut bytes)
                .map_err(|e| e.to_string())?;
            if bytes.as_slice() != file.bytes.as_slice() {
                return Err("三维摘要路径已经存在不同内容，禁止覆盖外部资产".into());
            }
            continue; // 完全相同的历史版本复用磁盘文件，避免无效热更。
        }
        outputs.push(PreparedWrite::shared(path, file.bytes.clone()));
    }
    Ok(())
}
