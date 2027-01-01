//! 外部作者文件与首次目录登记加入原场景事务；源冲突在暂存前与正式替换前各检查一次。

use super::transaction::PreparedWrite;
use super::DraftSaveError;
use crate::authoring::EditorSceneDraft;
use feathrise_scene_content::{
    SCENE_CATALOG_ASSET_PATH, SCENE_MANIFEST_FILE_NAME, SceneManifestAsset,
    authoring_io::{asset_path_collision_key, bytes_hash, compare_content_hash, file_hash, parse_json_bytes},
};
use std::path::{Path, PathBuf};

#[derive(Default)]
pub(super) struct DraftSourceSaveGuard {
    rejection: std::cell::Cell<Option<DraftSaveError>>,
    domain: Vec<(PathBuf, String)>, // 精确原字节版本，不与语义摘要混用。
    domain_target: Option<String>,  // 正文替换后不再比较旧源版本；路径键统一Windows普通/扩展拼写。
    vegetation: Option<(PathBuf, String)>, // 首次Clipmap补登记不能覆盖打开后外部修改的私有植被JSON。
    water: Option<(PathBuf, String)>,      // 首次Clipmap补登记同样保护既有或打开后新建的水域JSON。
    catalog: Option<(PathBuf, String)>,    // 首次登记防止覆盖外部目录编辑。
    manifest: Option<(PathBuf, String)>,
    placement_json: Option<(PathBuf, String)>,
    pub(super) manifest_source: Option<Vec<u8>>,
}

fn verify(path: &Path, expected: &str) -> Result<(), DraftSaveError> {
    let actual = file_hash(path).map_err(|message| DraftSaveError::from(message).with_read_failure(path))?;
    compare_content_hash(expected, &actual)
        .map_err(|message| DraftSaveError::from(message).with_conflict(path))
}

impl DraftSourceSaveGuard {
    /// 原发布回调只接受错误文本。单个同步事务保留精确拒绝项，失败后与 SDK 回滚证据合并。
    pub(super) fn remember(&self, error: DraftSaveError) -> String {
        let message = error.to_string();
        self.rejection.set(Some(error));
        message
    }

    pub(super) fn failure(&self, error: DraftSaveError) -> DraftSaveError {
        match self.rejection.take() {
            Some(rejected) => error.with_source_failure(rejected),
            None => error,
        }
    }

    pub(super) fn prepare(root: &Path, draft: &EditorSceneDraft) -> Result<Self, DraftSaveError> {
        let mut guard = Self::default(); // 各可选内容域共享同一个正式替换前守卫。
        if draft.placement_glb_hash.is_none() {
            // JSON 摆放候选会在 SDK 创建事务之前生成，须把打开时的版本带到最终替换门。
            let path = crate::authoring::files::safe_asset_path(root, &draft.placements_path())?;
            let expected = match &draft.placement_json_hash {
                Some(hash) => hash.clone(),
                None if draft.recovered_placements => return Err("恢复的摆放缺少源文件摘要".into()),
                None => file_hash(&path).map_err(|e| DraftSaveError::from(e).with_read_failure(&path))?,
            };
            if draft.recovered_placements { verify(&path, &expected)?; }
            guard.placement_json = Some((path, expected));
        }
        if let Some(index) = &draft.scene_index_name {
            use crate::authoring::files::safe_asset_path;
            let catalog_path = safe_asset_path(root, SCENE_CATALOG_ASSET_PATH)?;
            let manifest_path = safe_asset_path(root, &format!(
                "{}/{}", draft.folder.trim_end_matches('/'), SCENE_MANIFEST_FILE_NAME,
            ))?;
            let catalog_bytes = std::fs::read(&catalog_path).map_err(|e|
                DraftSaveError::from(format!("读取场景目录失败：{e}")).with_read_failure(&catalog_path))?;
            let bytes = std::fs::read(&manifest_path).map_err(|e|
                DraftSaveError::from(format!("读取场景清单失败：{e}")).with_read_failure(&manifest_path))?;
            let catalog = parse_json_bytes(&catalog_bytes).map_err(|e|
                DraftSaveError::from(format!("场景目录损坏：{e}")).with_read_failure(&catalog_path))?;
            let manifest: SceneManifestAsset = parse_json_bytes(&bytes).map_err(|e|
                DraftSaveError::from(format!("场景清单损坏：{e}")).with_read_failure(&manifest_path))?;
            feathrise_editor_scene_model::browser::scene_name::checked_position(
                &catalog, &manifest, &draft.scene_id, &draft.folder, true, index,
            ).map_err(|message| {
                let changed = if manifest.id != draft.scene_id || &manifest.display_name != index {
                    &manifest_path
                } else {
                    &catalog_path
                };
                DraftSaveError::from(message).with_conflict(changed)
            })?;
            if manifest.notes != draft.manifest.notes {
                return Err(DraftSaveError::from("场景备注已变化，请重新打开场景").with_conflict(&manifest_path));
            }
            guard.catalog = Some((catalog_path, bytes_hash(&catalog_bytes)));
            guard.manifest = Some((manifest_path, bytes_hash(&bytes)));
            guard.manifest_source = Some(bytes);
        }
        // 所有普通保存也基于同一份清单合并，按实际读取的原字节防止暂存期间被换掉。
        if guard.manifest.is_none() {
            let path = crate::authoring::files::safe_asset_path(root,
                &format!("{}/{}", draft.folder.trim_end_matches('/'), SCENE_MANIFEST_FILE_NAME))?;
            let hash = match std::fs::read(&path) {
                Ok(bytes) => {
                    let hash = bytes_hash(&bytes);
                    guard.manifest_source = Some(bytes);
                    hash
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => "missing".into(),
                Err(e) => return Err(DraftSaveError::from(format!("读取场景清单失败：{e}")).with_read_failure(&path)),
            };
            guard.manifest = Some((path, hash));
        }
        if let Some(expected) = &draft.manifest_hash {
            if let Some((path, current)) = &guard.manifest {
                compare_content_hash(expected, current).map_err(|e| DraftSaveError::from(e).with_conflict(path))?;
            }
        } else if draft.recovered_placements {
            return Err("恢复的场景缺少清单摘要".into());
        }
        let root_water = crate::authoring::terrain_documents::root_water::source(draft);
        let root_vegetation_hash = crate::authoring::terrain_documents::root_vegetation::source(draft)
            .and_then(|source| source.registration_source_hash); // 根槽停放时仍核验真正根文件。
        if let Some(expected) = root_vegetation_hash {
            // 旧Clipmap首次显式保存才增加源冲突检查。
            let path = root
                .join(&draft.folder)
                .join(feathrise_scene_content::SCENE_VEGETATION_FILE_NAME); // 与加载与保存使用同一标准私有文件。
            verify(&path, expected)?; // stage前拒绝旧内容被外部修改或新增。
            guard.vegetation = Some((path, expected.clone())); // 替换前再次核对同一原字节。
        } // 已登记植被维持原保存行为。
        if let Some(expected) = root_water.registration_source_hash {
            let path = crate::authoring::files::safe_scene_private_asset_path(
                root,
                &draft.folder,
                root_water.asset_path,
            )?;
            verify(&path, expected)?; // 原文件存在状态与SHA-256在任何暂存前核对。
            guard.water = Some((path, expected.clone()));
        }
        if guard.catalog.is_none() && (root_vegetation_hash.is_some()
            || root_water.registration_required
            || draft.boundary_catalog_registration_required)
        {
            // 任何新入口都不能丢并发目录编辑。
            let path = root.join(feathrise_scene_content::SCENE_CATALOG_ASSET_PATH); // 目录是事务最后写项。
            let hash = file_hash(&path).map_err(|e| DraftSaveError::from(e).with_read_failure(&path))?;
            guard.catalog = Some((path, hash)); // 冻结本批开始时完整目录版本。
        } // 后续编码合并最新目录，再次替换前检查仍未变化。
        if let Some(domain) = draft.domain.as_ref().filter(|domain| domain.dirty()) {
            let source = (domain.ops.guard)(root, &*domain.value)?;
            guard.domain_target = Some(asset_path_collision_key(
                &crate::authoring::files::safe_asset_path(root, domain.asset_path())?,
            ));
            guard.domain = source.files;
            if guard.catalog.is_none()
                && let Some(hash) = source.catalog_hash
            {
                guard.catalog = Some((
                    root.join(feathrise_scene_content::SCENE_CATALOG_ASSET_PATH),
                    hash,
                ));
            }
        }
        Ok(guard) // 返回全部需要保护的文档。
    }

    pub(super) fn check(&self, path: &Path) -> Result<(), String> {
        self.check_sources(path).map_err(|error| self.remember(error))
    }

    fn check_sources(&self, path: &Path) -> Result<(), DraftSaveError> {
        if let Some((target, expected)) = &self.placement_json && path == target {
            verify(target, expected)?;
        }
        if let Some((target, expected)) = &self.manifest && path == target {
            verify(target, expected)?;
        }
        if let Some((target, expected)) = &self.vegetation
            && path == target
        {
            // 植被写入后不重复拿旧摘要比较，其他文件替换只校验尚未发布的目录。
            verify(target, expected)?; // 防止stage期间的外部写入被覆盖。
        } // 失败由跨文件事务回滚已替换文件。
        if let Some((target, expected)) = &self.water
            && path == target
        {
            verify(target, expected)?; // stage到正式替换之间出现的外部水域修改必须使整批回滚。
        }
        for (target, expected) in &self.domain {
            let key = asset_path_collision_key(target);
            if asset_path_collision_key(path) == key || self.domain_target.as_ref() != Some(&key) {
                verify(target, expected)?;
            }
        }
        if let Some((target, expected)) = &self.catalog
            && (path == target || self.manifest.as_ref().is_none_or(|(manifest, _)| path == manifest))
        {
            // 主 GLB 的名称只在清单、目录发布时复核，避免每张地形纹理重复扫描全局目录。
            verify(target, expected)?;
        }
        Ok(()) // 最后目录替换之后不再调用钩子，检查的是同一原版本。
    }
}

pub(super) fn prepare_domain_write<'a>(
    root: &Path,
    draft: &'a EditorSceneDraft,
    writes: &mut Vec<PreparedWrite<'a>>,
) -> Result<Option<String>, String> {
    let Some(domain) = draft.domain.as_ref().filter(|domain| domain.dirty()) else {
        return Ok(None);
    };
    let (write, hash) = (domain.ops.prepare)(root, &*domain.value)?
        .ok_or("外部文档标记为未保存，但适配没有提供完整写项；为保护原文档，本次保存未开始")?;
    let canonical_root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let expected = crate::authoring::files::safe_asset_path(&canonical_root, domain.asset_path())?;
    let actual = write
        .path
        .strip_prefix(root)
        .map(|relative| canonical_root.join(relative))
        .unwrap_or_else(|_| write.path.clone());
    if feathrise_scene_content::authoring_io::asset_path_collision_key(&actual)
        != feathrise_scene_content::authoring_io::asset_path_collision_key(&expected)
    {
        return Err("外部作者适配返回的保存目标与当前文档路径不一致；原文件未改动".into());
    }
    writes.push(write);
    Ok(Some(hash))
}
