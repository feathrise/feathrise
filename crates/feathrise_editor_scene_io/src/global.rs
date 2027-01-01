//! 全局环境单文件和场景联合保存共用同一文件事务。

use feathrise_editor_assets::files::{check_confirmed_target, workspace_asset_root};
use feathrise_editor_scene_model::io::save::DraftSaveError;
use feathrise_scene_content::{
    WORLD_ENVIRONMENT_ASSET_PATH, WorldEnvironmentAsset,
    authoring_io::{bytes_hash, edit_json_bytes},
};
use feathrise_scene_save::authoring_transaction::{PreparedWrite, commit_prepared_writes_checked};
use std::{fs, io::ErrorKind, path::Path};

/// 只修改全局配置时使用单文件原子事务，不构建或预检任何场景派生内容。
pub(super) fn save_global_environment(asset: &WorldEnvironmentAsset) -> Result<(), DraftSaveError> {
    let root = workspace_asset_root();
    let (write, baseline) = prepare(&root, asset)?;
    publish(&root, write, &baseline)
}

fn prepare<'a>(root: &Path, asset: &'a WorldEnvironmentAsset) -> Result<(PreparedWrite<'a>, String), DraftSaveError> {
    asset.validate()?;
    let path = root.join(WORLD_ENVIRONMENT_ASSET_PATH);
    // 合并扩展和生成发布凭据必须使用同一份原文，不能在暂存时再读取可能已被改动的原件。
    match fs::read(&path) {
        Ok(original) => {
            let baseline = bytes_hash(&original);
            let write = PreparedWrite::deferred(path.clone(), move || edit_json_bytes(&path, &original, asset));
            Ok((write, baseline))
        }
        Err(e) if e.kind() == ErrorKind::NotFound => Ok((PreparedWrite::json(path, asset), "missing".into())),
        Err(e) => Err(DraftSaveError::from(format!("读取{}失败：{e}", path.display())).with_read_failure(&path)),
    }
}

fn publish(root: &Path, write: PreparedWrite<'_>, baseline: &str) -> Result<(), DraftSaveError> {
    let mut conflict = None;
    commit_prepared_writes_checked(vec![write], |_, path| {
        check_confirmed_target(path, baseline, || Ok(())).inspect_err(|_| conflict = Some(path.to_owned()))
    }).map_err(|failure| {
        let error = DraftSaveError::from_transaction(root, failure);
        match conflict {
            Some(path) => error.with_conflict(&path),
            None => error,
        }
    })
}

#[cfg(test)]
#[test]
fn global_environment_preserves_extensions_and_rejects_conflicting_sources() {
    use feathrise_editor_glb_edit::data::tests::TemporaryDirectory;
    use feathrise_scene_content::authoring_io::read_json_file;
    let dir = TemporaryDirectory::new();
    let root = &dir.0;
    let path = root.join(WORLD_ENVIRONMENT_ASSET_PATH);
    let mut asset = WorldEnvironmentAsset::default();
    let (first, baseline) = prepare(root, &asset).unwrap();
    publish(root, first, &baseline).unwrap();
    let mut original = serde_json::to_value(&asset).unwrap();
    original["celestial_lighting"]["vendor"] = serde_json::json!({"source": "tool-a", "id": "precise"});
    let data = format!("\u{feff}{}", original.to_string().replace("\"precise\"", "18446744073709551615999"));
    fs::write(&path, &data).unwrap();
    asset.celestial_lighting.azimuth_offset_degrees = 37.0;
    let (pending, baseline) = prepare(root, &asset).unwrap();
    let external = data.replace("tool-a", "tool-b");
    fs::write(&path, &external).unwrap();
    let conflict = publish(root, pending, &baseline).unwrap_err();
    assert!(conflict.conflict_path().is_some() && conflict.rollback_complete());
    assert_eq!(fs::read_to_string(&path).unwrap(), external);

    let (fresh, baseline) = prepare(root, &asset).unwrap();
    publish(root, fresh, &baseline).unwrap();
    let saved = fs::read_to_string(&path).unwrap();
    assert!(saved.starts_with('\u{feff}') && saved.contains("tool-b") && saved.contains("18446744073709551615999"));
    assert_eq!(read_json_file::<WorldEnvironmentAsset>(&path).unwrap(), asset);
    let duplicate = saved.replacen('{', r#"{"x":1,"\u0078":2,"#, 1);
    fs::write(&path, &duplicate).unwrap();
    let (bad, baseline) = prepare(root, &asset).unwrap();
    assert!(publish(root, bad, &baseline).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), duplicate);
}
