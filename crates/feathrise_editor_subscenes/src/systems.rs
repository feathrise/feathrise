//! 引用增删校验与名称变更共用父场景的引用集合。后台只读取来源，不改写源场景。
use bevy::tasks::{AsyncComputeTaskPool, IoTaskPool};
use feathrise_editor_scene_model::subscenes::{ReferenceTask, References};
use feathrise_scene_content::{
    SceneCatalogAsset, SceneId, SceneInstanceId, SceneInstancePlacement, SceneManifestAsset,
    SCENE_CATALOG_ASSET_PATH, authoring_io::read_json_file, validate_saved_scene_instances,
};

fn validate_add(manifest: SceneManifestAsset) -> Result<(), String> {
    let root = feathrise_editor_core::workspace_asset_root();
    let _lock = feathrise_scene_content::ContentAuthorLock::acquire(&root)?; // 与源图保存和删除共享正式作者锁。
    let catalog: SceneCatalogAsset = read_json_file(&root.join(SCENE_CATALOG_ASSET_PATH))?;
    validate_saved_scene_instances(&root, &catalog, &manifest).map(|_| ())
}

pub(super) fn add(
    mut manifest: SceneManifestAsset, mut record: SceneInstancePlacement, duplicate: bool,
) -> ReferenceTask {
    IoTaskPool::get().spawn(async move {
        let mut references = manifest.subscenes.to_vec();
        if duplicate {
            record.transform.translation[0] += 2.0;
        }
        references.push(record);
        let references: References = references.into();
        manifest.subscenes = references.clone();
        validate_add(manifest)?;
        Ok(references)
    })
}

pub(super) fn rename(
    scene: SceneId, references: References, index: usize, name: String,
) -> ReferenceTask {
    AsyncComputeTaskPool::get().spawn(async move {
        let mut references = references.to_vec();
        let record = references.get_mut(index).ok_or("子场景引用已失效")?;
        record.label = name;
        feathrise_scene_content::validate_scene_instances(&scene, &references)?;
        Ok(references.into())
    })
}

pub(super) fn numeric(
    references: &[SceneInstancePlacement], id: &SceneInstanceId, field: usize, value: f32,
) -> Option<References> {
    if !value.is_finite() || field > 3 { return None; }
    let mut records = references.to_vec();
    let record = records.iter_mut().find(|record| &record.id == id)?;
    if field < 3 { record.transform.translation[field] = value; }
    else { record.transform.yaw_degrees = value.rem_euclid(360.0); }
    record.transform.validate().ok()?;
    Some(records.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subscene_numeric_edit_preserves_the_source_and_sibling_references() {
        let source = SceneId::parse("source").unwrap();
        let before = ["first", "second"].map(|id| SceneInstancePlacement {
            id: SceneInstanceId::parse(id).unwrap(),
            source_scene_id: source.clone(),
            label: id.to_owned(),
            transform: Default::default(),
        });
        let id = &before[1].id;
        let after = numeric(&before, id, 3, -45.).unwrap();
        assert_eq!(after[0], before[0]);
        assert_eq!(after[1].source_scene_id, source);
        assert_eq!(after[1].transform.yaw_degrees, 315.);
        assert_eq!(before[1].transform.yaw_degrees, 0.);
        assert!(numeric(&before, id, 0, f32::NAN).is_none());
        assert!(numeric(&before, id, 4, 1.).is_none());
    }
}
