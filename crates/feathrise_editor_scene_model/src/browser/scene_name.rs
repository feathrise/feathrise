//! 资料编辑和整图保存共享工程索引与主 GLB 的名称冲突规则。
use feathrise_scene_content::{SceneCatalogAsset, SceneId, SceneManifestAsset};

/// 清单和目录只允许从同一份打开时的名称迁移。目录中的同名场景仍按稳定 ID 区分。
pub fn checked_position(
    catalog: &SceneCatalogAsset,
    manifest: &SceneManifestAsset,
    id: &SceneId,
    folder: &str,
    placements_glb: bool,
    index_name: &str,
) -> Result<usize, String> {
    let mut entries = catalog.scenes.iter().enumerate().filter(|(_, entry)| &entry.id == id);
    let (position, entry) = entries.next().ok_or("场景已从目录移除")?;
    if entries.next().is_some() || &manifest.id != id || entry.folder != folder
        || entry.placements_glb != placements_glb
    {
        return Err("场景归属或目录已变化，请重新打开场景".into());
    }
    if entry.display_name != index_name || manifest.display_name != index_name {
        return Err("场景目录或清单名称已变化，请核对两处索引后重新打开场景".into());
    }
    Ok(position)
}

/// 普通保存只接受已采用的主文件名称。显式改名还可从当前准确的标准名称发起。
pub fn check_main_name(
    standard: Option<String>, adopted: &str, requested: &str,
) -> Result<(), String> {
    if let Some(name) = standard
        && name != adopted && name != requested
    {
        return Err(format!(
            "主 GLB 场景名称已变为“{name}”，请重新打开场景并保存以同步目录和清单"
        ));
    }
    Ok(())
}
