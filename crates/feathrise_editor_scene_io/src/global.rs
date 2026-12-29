//! 全局环境单文件和场景联合保存共用同一文件事务。

use feathrise_editor_assets::files::workspace_asset_root;
use feathrise_editor_scene_model::io::save::DraftSaveError;
use feathrise_scene_content::{WORLD_ENVIRONMENT_ASSET_PATH, WorldEnvironmentAsset};
use feathrise_scene_save::authoring_transaction::{PreparedWrite, commit_prepared_writes};

/// 只修改全局配置时使用单文件原子事务，不构建或预检任何场景派生内容。
pub(super) fn save_global_environment(asset: &WorldEnvironmentAsset) -> Result<(), DraftSaveError> {
    asset.validate()?; // 数值或版本错误必须发生在首个 stage 前。
    let root = workspace_asset_root(); // 与联合事务使用同一真实 assets 根。
    let writes = vec![PreparedWrite::json(
        root.join(WORLD_ENVIRONMENT_ASSET_PATH), // 固定常量目标不接受用户路径输入。
        asset,
    )];
    commit_prepared_writes(writes)
        .map_err(|failure| DraftSaveError::from_transaction(&root, failure)) // 即使单文件替换失败也保留统一回滚诊断。
}
