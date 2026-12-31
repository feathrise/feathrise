//! 场景保存事务的纯编码、私有水JSON目标解析与可选目录快照辅助逻辑。

use std::path::{Path, PathBuf}; // 水域JSON必须解析为当前场景私有目录内的确定目标。

use feathrise_scene_content::{
    SCENE_CATALOG_ASSET_PATH, SCENE_SCHEMA_VERSION, SceneCatalogAsset, authoring_io::parse_json_bytes,
}; // 首次水域或边界保存把新目录字节纳入同一回滚事务。

use super::super::files::safe_scene_private_asset_path; // 自定义水JSON仍受当前场景私有目录约束。
use super::super::resources::EditorSceneDraft; // 可选目录登记读取保存任务冻结的完整草稿。
use super::transaction::encode_json_bytes; // 全局目录也必须在首个暂存文件创建前完成序列化。

#[cfg(test)]
pub(super) fn encode_heights(values: &[u16]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(values.len() * 2);
    for value in values {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    bytes
}

/// 同步主文件名称时只覆盖实际变化的字段。保留未修改的作者 JSON、未来字段和其他场景。
pub(super) fn encode_name_sync<T: serde::Serialize + serde::de::DeserializeOwned>(
    path: &Path, bytes: &[u8], next: &T, catalog_position: Option<usize>,
) -> Result<Vec<u8>, String> {
    let mut raw: serde_json::Value = parse_json_bytes(bytes).map_err(|e| e.to_string())?;
    let target = match catalog_position {
        Some(position) => &mut raw["scenes"][position],
        None => &mut raw,
    };
    let current: T = serde_json::from_value(target.clone()).map_err(|e| e.to_string())?;
    let before = serde_json::to_value(current).map_err(|e| e.to_string())?;
    let after = serde_json::to_value(next).map_err(|e| e.to_string())?;
    let fields = target.as_object_mut().ok_or("场景索引格式无效")?;
    for key in before.as_object().ok_or("场景索引格式无效")?.keys() {
        if after.get(key).is_none() { fields.remove(key); }
    }
    for (key, value) in after.as_object().ok_or("场景索引格式无效")? {
        if before.get(key) != Some(value) { fields.insert(key.clone(), value.clone()); }
    }
    encode_json_bytes(path, &raw)
}

pub(super) fn needs_catalog(draft: &EditorSceneDraft) -> bool {
    crate::authoring::terrain_documents::root_vegetation::source(draft)
        .is_some_and(|source| source.registration_source_hash.is_some())
        || crate::authoring::terrain_documents::root_water::source(draft).registration_required
        || draft.boundary_catalog_registration_required
        || draft.scene_name_pending()
        || draft.domain.as_ref().is_some_and(|domain| domain.registration_required())
}

/// 场景名称同步和首次登记共用目录快照，实际替换由整批事务最后执行。
pub(super) fn prepare_optional_catalog_bytes(
    root: &std::path::Path,
    draft: &EditorSceneDraft,
) -> Result<Option<(PathBuf, Vec<u8>)>, super::DraftSaveError> {
    if !needs_catalog(draft) {
        return Ok(None); // 没有新增入口时不读取也不重写全局目录。
    }
    let root_water = crate::authoring::terrain_documents::root_water::source(draft);
    // 私有网格的植被入口由terrain对象记录持有，不能借活动槽把它登记成场景根植被。
    let root_vegetation_registration = crate::authoring::terrain_documents::root_vegetation::source(draft)
        .is_some_and(|source| source.registration_source_hash.is_some());
    let catalog_path = root.join(SCENE_CATALOG_ASSET_PATH);
    let conflict = |message: &str| super::DraftSaveError::from(message).with_conflict(&catalog_path);
    let bytes = std::fs::read(&catalog_path)
        .map_err(|error| format!("读取场景目录{}失败：{error}", catalog_path.display()))?;
    let mut catalog: SceneCatalogAsset = parse_json_bytes(&bytes)
        .map_err(|error| format!("解析场景目录{}失败：{error}", catalog_path.display()))?;
    if catalog.schema_version != SCENE_SCHEMA_VERSION {
        return Err(format!(
            "场景目录版本{}与编辑器版本{}不一致",
            catalog.schema_version, SCENE_SCHEMA_VERSION
        ).into());
    }
    let position = catalog
        .scenes
        .iter()
        .position(|entry| entry.id == draft.scene_id)
        .ok_or_else(|| format!("场景目录不存在{}", draft.scene_id))?;
    let entry = &mut catalog.scenes[position];
    if let Some(domain) = draft.domain.as_ref().filter(|domain| domain.registration_required()) {
        (domain.ops.register)(&*domain.value, entry)?;
    } // 只有实际安装的外部作者能登记自己的文档，普通场景保留旧入口。

    if root_vegetation_registration {
        // 补登记前拒绝外部工具已经改向其他文件的目录入口。
        let path = format!(
            "{}/{}",
            draft.folder.trim_end_matches('/'),
            feathrise_scene_content::SCENE_VEGETATION_FILE_NAME
        ); // 与实际私有JSON写入目标严格一致。
        if entry.folder != draft.folder
            || entry
                .vegetation_path
                .as_ref()
                .is_some_and(|current| current != &path)
        {
            // 不覆盖打开后外部移动或重新登记。
            return Err(conflict("场景植被目录入口已被外部修改，请重新打开场景后保存")); // 整批尚未暂存，原作者文档完整保留。
        } // 同路径登记可安全复用。
        entry.vegetation_path = Some(path); // JSON与作者R8全部写入后最后发布目录。
    } // 失败继续保留草稿登记责任。
    if root_water.registration_required {
        if entry.folder != draft.folder
            || entry
                .water_path
                .as_ref()
                .is_some_and(|current| current != root_water.asset_path)
        {
            return Err(conflict("场景水域目录入口已被外部修改，请重新打开场景后保存"));
        } // 允许外部恰好登记相同路径，但文件摘要守卫仍会验证内容未改变。
        entry.water_path = Some(root_water.asset_path.to_owned()); // 根水和私有网格分别保存，目录只登记真正的场景根路径。
    }
    if draft.boundary_catalog_registration_required {
        let path = draft.boundary_asset_path();
        // 路径必须和同批正文一致；打开草稿后外部迁移目录或另行登记时保留原目录。
        if entry.folder.trim_end_matches('/') != draft.folder.trim_end_matches('/')
            || entry.boundary_path.as_ref().is_some_and(|current| current != &path)
        {
            return Err(conflict("场景空气墙目录入口已被外部修改，请重新打开场景后保存"));
        }
        entry.boundary_path = Some(path); // 目录仍在正文完成后最后发布。
    }
    let bytes = if draft.scene_name_pending() {
        if !entry.placements_glb || entry.folder != draft.folder
            || draft.scene_index_name.as_ref() != Some(&entry.display_name)
        {
            return Err(conflict("场景目录名称或来源已变化，请重新打开场景"));
        }
        entry.display_name.clone_from(&draft.manifest.display_name);
        encode_name_sync(&catalog_path, &bytes, entry, Some(position))?
    } else {
        encode_json_bytes(&catalog_path, &catalog)?
    };
    Ok(Some((catalog_path, bytes)))
}

pub(super) fn resolve_water_json_output_path(
    root: &Path,
    folder: &str,
    water_asset_path: &str,
    water_present: bool,
) -> Result<Option<PathBuf>, String> {
    water_present
        .then(|| safe_scene_private_asset_path(root, folder, water_asset_path))
        .transpose()
}
