//! 同一保存批次的资产发布入口。摆放执行前先做只读计划，避免无变化时触发 Modified。

use bevy::prelude::Assets;
use feathrise_scene_content::{
    SceneContentRegistry, SceneId, SceneManifestAsset, ScenePlacementsAsset, SceneSurfaceAsset,
    SceneVegetationAsset, SceneWaterAsset,
};

pub type PublishAsset<T> = fn(Option<&SceneContentRegistry>, &SceneId, &T, &mut Assets<T>) -> bool;

#[derive(Clone, Copy)]
pub struct AssetPublisher {
    pub manifest: PublishAsset<SceneManifestAsset>,
    pub surface: PublishAsset<SceneSurfaceAsset>,
    pub vegetation: PublishAsset<SceneVegetationAsset>,
    pub water: PublishAsset<SceneWaterAsset>,
    pub plan_placements: fn(
        Option<&SceneContentRegistry>,
        &SceneId,
        &ScenePlacementsAsset,
        &Assets<ScenePlacementsAsset>,
        bool,
    ) -> SavedPlacementsPublishAction,
    /// 将已落盘摆放的所有权交给正式句柄，返回的旧版本由后台释放。
    pub placements: fn(
        Option<&SceneContentRegistry>,
        &SceneId,
        &mut Option<ScenePlacementsAsset>,
        &mut Assets<ScenePlacementsAsset>,
    ) -> Option<ScenePlacementsAsset>,
}

/// 保存完成后对正式摆放资产采取的唯一发布动作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SavedPlacementsPublishAction {
    None,    // 磁盘快照与已加载正式资产内容相同，不制造Modified或重复候选。
    Replace, // 唯一正式句柄已加载且内容不同，直接原位替换。
    Reload,  // 目录或资产仍未就绪，只能从刚落盘路径显式重载。
    Rebuild, // 上次正式采用失败但内容未变，请求运行时沿同一正式链路重试。
}

/// 比较反序列化后的完整摆放记录。名称等作者元数据变化也必须落盘并同步到已加载资产。
pub fn placement_documents_equal(
    left: &ScenePlacementsAsset,
    right: &ScenePlacementsAsset,
) -> bool {
    left.schema_version == right.schema_version
        && left.scene_id == right.scene_id
        && left.placements == right.placements
}
