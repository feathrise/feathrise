//! 已落盘的作者快照只更新目录登记的原句柄。句柄尚未就绪时，由会话沿原路径显式重载。

use bevy::prelude::{Asset, Assets, Handle};
use feathrise_editor_scene_model::io::publish::{
    AssetPublisher, SavedPlacementsPublishAction, placement_documents_equal,
};
use feathrise_scene_content::{SceneContentRegistry, SceneId, ScenePlacementsAsset};

pub(super) const ASSETS: AssetPublisher = AssetPublisher {
    manifest: |registry, id, snapshot, assets| {
        replace(
            registry.and_then(|r| r.handles(id)).map(|h| &h.manifest),
            snapshot,
            assets,
        )
    },
    surface: |registry, id, snapshot, assets| {
        replace(
            registry
                .and_then(|r| r.handles(id))
                .and_then(|h| h.surface.as_ref()),
            snapshot,
            assets,
        )
    },
    vegetation: |registry, id, snapshot, assets| {
        replace(
            registry
                .and_then(|r| r.handles(id))
                .and_then(|h| h.vegetation.as_ref()),
            snapshot,
            assets,
        )
    },
    water: |registry, id, snapshot, assets| {
        replace(
            registry
                .and_then(|r| r.handles(id))
                .and_then(|h| h.water.as_ref()),
            snapshot,
            assets,
        )
    },
    plan_placements: plan_saved_placements_publish,
    placements: publish_saved_placements_asset,
};

/// 小型定义在主世界产生唯一一次 Modified。缺失目录项或资产时不建立第二个句柄。
fn replace<T: Asset + Clone>(
    handle: Option<&Handle<T>>,
    snapshot: &T,
    assets: &mut Assets<T>,
) -> bool {
    let Some(mut loaded) = handle.and_then(|handle| assets.get_mut(handle)) else {
        return false;
    };
    *loaded = snapshot.clone();
    true
}

/// 只读决定是否需要发布；`None`路径不会取得`AssetMut`，因此不会产生伪`Modified`。
fn plan_saved_placements_publish(
    registry: Option<&SceneContentRegistry>,
    scene_id: &SceneId,
    snapshot: &ScenePlacementsAsset,
    placements: &Assets<ScenePlacementsAsset>,
    retry_failed_runtime: bool,
) -> SavedPlacementsPublishAction {
    let Some(handle) = registry
        .and_then(|registry| registry.handles(scene_id))
        .map(|handles| &handles.placements)
    else {
        return SavedPlacementsPublishAction::Reload; // 目录未建立时只能让AssetServer重新取得正式文件身份。
    };
    let Some(loaded) = placements.get(handle) else {
        return SavedPlacementsPublishAction::Reload; // 已有句柄仍在加载时不能原位替换未知内容。
    };
    if !placement_documents_equal(loaded, snapshot) {
        SavedPlacementsPublishAction::Replace // 真实作者内容变化才允许取得AssetMut并触发Modified。
    } else if retry_failed_runtime {
        SavedPlacementsPublishAction::Rebuild // 原样重试通过显式请求，不靠无意义写回资产制造事件。
    } else {
        SavedPlacementsPublishAction::None // 内容无变化时同时跳过内存发布与文件reload。
    }
}

/// 把已经完整落盘的显式摆放快照发布到目录现有强句柄，让实例变换走正式隐藏候选重建。
fn publish_saved_placements_asset(
    registry: Option<&SceneContentRegistry>, // 目录提供当前场景唯一正式摆放句柄。
    scene_id: &SceneId,                      // 只允许更新本次保存成功的场景。
    snapshot: &mut Option<ScenePlacementsAsset>, // 正式句柄可用时才接管磁盘版本。
    placements: &mut Assets<ScenePlacementsAsset>, // 主世界资产只在IO任务完成后由主线程替换。
) -> Option<ScenePlacementsAsset> {
    let handle = registry
        .and_then(|registry| registry.handles(scene_id))
        .map(|handles| &handles.placements)?;
    snapshot.as_ref()?; // 缺少磁盘版本时也不取得AssetMut。
    let mut loaded = placements.get_mut(handle)?; // 句柄未就绪时交给AssetServer重载。
    Some(std::mem::replace(&mut *loaded, snapshot.take().unwrap())) // 只换所有权，旧版交后台回收。
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap; // 构造只含一个场景的确定性目录注册表。

    use feathrise_scene_content::{
        SCENE_SCHEMA_VERSION, SceneCatalogAsset, SceneContentHandles, SceneManifestAsset,
        ScenePlacementAssetTarget, ScenePlacementHeightMode, ScenePlacementRecord,
        ScenePortalsAsset,
    }; // 注册表必须保持与生产结构完全相同的类型。

    use super::*; // 直接验证摆放快照通过唯一句柄产生可见替换。

    #[test]
    fn saved_placements_replace_the_registered_asset_in_place() {
        let scene_id = SceneId::parse("MAP-placement-publish").expect("测试场景ID合法"); // 当前保存身份。
        let mut assets = Assets::<ScenePlacementsAsset>::default(); // 模拟主世界唯一资产表。
        let handle = assets.add(ScenePlacementsAsset {
            schema_version: 0, // 旧缓存值用于证明本次不是仅返回成功而未替换内容。
            scene_id: scene_id.clone(),
            placements: Vec::new(),
        });
        let registry = SceneContentRegistry {
            catalog: Handle::<SceneCatalogAsset>::default(), // 本纯测试不读取目录资产。
            revision: 1,
            scenes: BTreeMap::from([(
                scene_id.clone(),
                SceneContentHandles {
                    manifest: Handle::<SceneManifestAsset>::default(),
                    portals: Handle::<ScenePortalsAsset>::default(),
                    placements: handle.clone(), // 被测函数必须沿用这一唯一正式身份。
                    surface: None,
                    vegetation: None,
                    water: None,
                    characters_path: None, // 旧测试场景没有角色作者源。
                    boundaries: None,
                },
            )]),
            last_error: None,
        };
        let snapshot = ScenePlacementsAsset {
            schema_version: SCENE_SCHEMA_VERSION, // 模拟已经完整落盘的新作者快照。
            scene_id: scene_id.clone(),
            placements: Vec::new(),
        };

        assert!(
            (ASSETS.placements)(Some(&registry), &scene_id, &mut Some(snapshot), &mut assets,)
                .is_some()
        ); // 现有句柄已加载时不需要AssetServer reload兜底。
        assert_eq!(
            assets
                .get(&handle)
                .expect("唯一摆放句柄仍存在")
                .schema_version,
            SCENE_SCHEMA_VERSION,
        ); // 相同Handle现在读取到保存成功的完整新值。
    }

    #[test]
    fn unchanged_placements_never_request_asset_mutation_but_failed_runtime_can_rebuild() {
        let scene_id = SceneId::parse("MAP-placement-noop").expect("测试场景ID合法");
        let snapshot = ScenePlacementsAsset {
            schema_version: SCENE_SCHEMA_VERSION,
            scene_id: scene_id.clone(),
            placements: Vec::new(),
        };
        let mut assets = Assets::<ScenePlacementsAsset>::default();
        let handle = assets.add(snapshot.clone());
        let registry = SceneContentRegistry {
            catalog: Handle::<SceneCatalogAsset>::default(),
            revision: 1,
            scenes: BTreeMap::from([(
                scene_id.clone(),
                SceneContentHandles {
                    manifest: Handle::<SceneManifestAsset>::default(),
                    portals: Handle::<ScenePortalsAsset>::default(),
                    placements: handle,
                    surface: None,
                    vegetation: None,
                    water: None,
                    characters_path: None, // 旧测试场景没有角色作者源。
                    boundaries: None,
                },
            )]),
            last_error: None,
        };

        assert_eq!(
            (ASSETS.plan_placements)(Some(&registry), &scene_id, &snapshot, &assets, false),
            SavedPlacementsPublishAction::None,
        ); // 普通无变化保存不取得AssetMut，也不制造一次正式候选修订。
        assert_eq!(
            (ASSETS.plan_placements)(Some(&registry), &scene_id, &snapshot, &assets, true),
            SavedPlacementsPublishAction::Rebuild,
        ); // 失败重试沿显式请求恢复，不违反未变化资产禁止Modified的契约。
    }

    #[test]
    fn placement_target_change_is_real_saved_content_change() {
        let scene_id = SceneId::parse("MAP-placement-target-diff").expect("测试场景ID合法");
        let scene0 = ScenePlacementsAsset {
            schema_version: SCENE_SCHEMA_VERSION,
            scene_id: scene_id.clone(),
            placements: vec![ScenePlacementRecord {
                collision_layer: Default::default(),
                mesh_lod: None,
                terrain_binding: None,
                editor: Default::default(),
                terrain_patch: None,
                id: "plant-1".to_owned(),
                asset_path: "gltf/plant.glb".to_owned(),
                asset_target: ScenePlacementAssetTarget::Scene0,
                building_preset_id: None, // 植物发布差分夹具保持普通资产身份。
                courtyard: None,          // 独立摆放记录不属于任何院落副本。
                translation: [1.0, 2.0, 3.0],
                height_mode: ScenePlacementHeightMode::FixedHeight,
                terrain_offset: 0.0,
                yaw_degrees: 0.0,
                scale: [1.0, 1.0, 1.0],
            }],
        };
        let mut primitive = scene0.clone();
        primitive.placements[0].asset_target = ScenePlacementAssetTarget::Primitive {
            mesh: 6,
            primitive: 0,
            material: Some(3),
            collision: false,
        };

        assert!(!placement_documents_equal(&scene0, &primitive)); // 同路径同变换也必须发布新的可视目标。
    }
}
