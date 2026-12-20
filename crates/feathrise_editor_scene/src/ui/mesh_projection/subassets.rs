//! 所有 GLB 调用方先等待同一根资产及依赖，按需解析 Scene0。

use bevy::{gltf::Gltf, prelude::*};
use bevy::asset::{
    // 根、子资产及递归依赖状态共同决定是否可安全采用。
    DependencyLoadState,          // 直接依赖失败必须立即诊断。
    LoadState,                    // 根资产仍采用Bevy正式异步状态。
    RecursiveDependencyLoadState, // 间接纹理或缓冲失败不能假装一直加载。
    UntypedAssetId,               // Mesh与StandardMaterial共用一个只读状态检查入口。
};

/// 同时检查根、直接依赖和递归依赖，调用方继续非阻塞轮询等待态。
pub(in crate::ui) fn asset_ready(
    server: &AssetServer, // 当前唯一AssetServer。
    id: UntypedAssetId,   // 具体Gltf、Mesh或StandardMaterial身份。
    description: &str,    // 错误文案中的作者可读对象。
) -> Result<bool, String> {
    let Some((root, dependencies, recursive)) = server.get_load_states(id) else {
        return Ok(false); // 刚登记句柄时尚无状态，不执行同步读取。
    };
    match root {
        LoadState::Failed(error) => Err(format!("{description}加载失败：{error}")), // 保留真实加载器原因。
        _ if matches!(dependencies, DependencyLoadState::Failed(_)) => {
            Err(format!("{description}的直接依赖加载失败")) // 缓冲或纹理错误立即停止本次采用。
        }
        _ if matches!(recursive, RecursiveDependencyLoadState::Failed(_)) => {
            Err(format!("{description}的递归依赖加载失败")) // 深层依赖同样不等待超时。
        }
        _ => Ok(server.is_loaded_with_dependencies(id)), // 只有完整依赖就绪才向后推进。
    }
}

/// 所有完整预览只请求一次 GLTF。根加载中再请求 #Scene0 会强制重读同一文件，产生伪热更。
pub(crate) fn scene0(server: &AssetServer, gltfs: &Assets<Gltf>, gltf: &Handle<Gltf>)
    -> Result<Option<Handle<bevy::world_serialization::WorldAsset>>, String> {
    if !asset_ready(server, gltf.id().untyped(), "GLTF源文件")? { return Ok(None); }
    let scene = gltfs.get(gltf).ok_or("已加载的 GLTF 根已失效")?.scenes.first()
        .ok_or("该 GLTF 没有 Scene0")?;
    Ok(asset_ready(server, scene.id().untyped(), "Scene0")?.then(|| scene.clone()))
}
