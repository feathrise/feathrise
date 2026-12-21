//! 场景保存完成后原位发布正式资产，将未保存预览交给传送点插件接替。
pub(crate) use feathrise_editor_scene_model::portals::PortalPreviewHandoff;

use bevy::ecs::system::SystemParam; // 保存主系统通过一个参数组读取传送发布三项资源。
use bevy::prelude::*; // Assets、Commands、Entity与Resource等ECS类型。
use feathrise_scene_content::{SceneContentRegistry, SceneId, ScenePortalsAsset}; // 正式目录唯一句柄与保存完成快照。
use feathrise_scene::ScenePortalRuntimeStatus; // 只有严格新Ready修订才能回收预览。

/// 保存完成帧使用的传送资产、正式采用证据和预览交接写侧。
#[derive(SystemParam)]
pub(crate) struct PortalSavePublish<'w> {
    pub(super) assets: ResMut<'w, Assets<ScenePortalsAsset>>, // 原位替换目录唯一正式传送图资产。
    pub(super) runtime: Res<'w, ScenePortalRuntimeStatus>,    // 冻结发布前成功修订作为严格交接基线。
    pub(super) handoff: ResMut<'w, PortalPreviewHandoff>,   // 正式新Ready前继续持有可见作者预览。
}

/// 把已经完整落盘的传送图快照发布到目录唯一强句柄，立即触发正式运行时热更新。
pub(super) fn publish_saved_portals_asset(
    registry: Option<&SceneContentRegistry>, // 目录提供本场景唯一正式传送图句柄。
    scene_id: &SceneId,                        // 只允许更新本次保存成功的场景。
    snapshot: &ScenePortalsAsset,            // 与磁盘原子事务完全相同的完整传送图。
    portals: &mut Assets<ScenePortalsAsset>, // 主世界资产只能在IO任务完成后由主线程替换。
) -> bool {
    let Some(handle) = registry
        .and_then(|registry| registry.handles(scene_id))
        .map(|handles| &handles.portals)
    else {
        return false; // 新场景目录句柄尚未建立时由调用方显式reload正式路径。
    };
    let Some(mut loaded) = portals.get_mut(handle) else {
        return false; // 句柄仍在异步加载时不能创建第二份资产身份。
    };
    *loaded = snapshot.clone(); // AssetMut发布Modified，传送运行时下一次解析会生成完整正式实体。
    true // 已原位发布时禁止再发一次路径reload制造重复传送修订。
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap; // 构造最小正式目录和精确预览映射。

    use feathrise_scene_content::{
        SceneCatalogAsset, SceneContentHandles, SceneManifestAsset, ScenePlacementsAsset, SceneSurfaceAsset,
        SceneVegetationAsset, SceneWaterAsset,
    }; // 测试注册表字段保持与生产结构一致。

    use super::*; // 直接验证发布和严格新修订交接门。

    #[test]
    fn saved_portals_replace_the_registered_asset_in_place() {
        let scene_id = SceneId::parse("MAP-portal-publish").expect("测试场景ID合法"); // 当前保存身份。
        let mut assets = Assets::<ScenePortalsAsset>::default(); // 模拟主世界唯一传送资产表。
        let handle = assets.add(ScenePortalsAsset {
            schema_version: 0,      // 旧缓存值用于证明实际发生替换。
            scene_id: scene_id.clone(), // 旧资产仍属于同一场景。
            portals: Vec::new(),    // 测试无需构造跨场景目标。
        });
        let registry = SceneContentRegistry {
            catalog: Handle::<SceneCatalogAsset>::default(), // 本测试不读取目录资产本体。
            revision: 1,                                   // 目录已经完成一次采用。
            scenes: BTreeMap::from([(
                scene_id.clone(), // 唯一场景映射到上方同一传送强句柄。
                SceneContentHandles {
                    manifest: Handle::<SceneManifestAsset>::default(), // 测试不读取清单。
                    portals: handle.clone(), // 被测函数必须原位替换这一句柄。
                    placements: Handle::<ScenePlacementsAsset>::default(), // 测试不读取摆放。
                    surface: None::<Handle<SceneSurfaceAsset>>, // 测试不包含地表。
                    vegetation: None::<Handle<SceneVegetationAsset>>, // 测试不包含植被。
                    water: None::<Handle<SceneWaterAsset>>, // 测试不包含水域。
                    characters_path: None,        // 旧测试场景没有角色作者源。
                    boundaries: None,        // 测试不包含边界。
                },
            )]),
            last_error: None, // 目录当前有效。
        };
        let saved = ScenePortalsAsset {
            schema_version: feathrise_scene_content::SCENE_SCHEMA_VERSION,      // 保存后的格式版本与旧缓存不同。
            scene_id: scene_id.clone(), // 快照身份必须与目录目标一致。
            portals: Vec::new(),    // 空图也必须能够正式发布。
        };

        assert!(publish_saved_portals_asset(
            Some(&registry), // 使用目录唯一句柄。
            &scene_id,         // 只替换当前保存场景。
            &saved,          // 模拟IO已经完整落盘的快照。
            &mut assets,     // 主世界资产表原位修改。
        ));
        assert_eq!(
            assets
                .get(&handle)
                .expect("正式传送句柄仍存在")
                .schema_version,
            saved.schema_version
        ); // 相同Handle现在必须读取到保存后的新快照。
    }

}
