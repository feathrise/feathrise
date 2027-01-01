//! 只在现有 IO 任务中读取同一轮场景文件。全部成功才交由场景按票据采用。
use std::sync::Arc;

use bevy::tasks::AsyncComputeTaskPool;
use feathrise_editor_assets::files::{read_exact_bytes, safe_asset_path, safe_scene_private_asset_path};
use feathrise_editor_scene_model::{
    io::{
        load::{LoadedScene, SceneLoadRequest},
        main_glb::MainSceneGlb,
    },
    placement_folders,
    source_glbs::SourceGlbEdits,
};
use feathrise_scene_content::SceneTerrainKind;
use feathrise_scene_glb::read_scene_placements;

use crate::main_glb::read_main_scene_glb;

mod height;

pub(super) async fn load_scene(request: SceneLoadRequest<'_>) -> Result<LoadedScene, String> {
    let SceneLoadRequest {
        root,
        folder,
        manifest,
        placement_path,
        placement_glb,
        boundaries,
        water_path,
        surface,
    } = request;
    let mut loaded = LoadedScene::default();
    // AssetServer 可能仍持有旧清单。只有实际采用的清单和原件内容一致时才承认恢复基线。
    // 未取得基线不改变普通打开行为，恢复适配器会明确报告无法安全留稿。
    loaded.manifest_hash = manifest_baseline(root, folder, manifest);
    let path = safe_asset_path(root, &placement_path)?;
    if placement_glb {
        let MainSceneGlb {
            standard_scene_name,
            placements,
            digest,
            motion,
            folders,
            external,
            placement_basis,
            ..
        } = read_main_scene_glb(path, placement_path.clone()).await?;
        if placements.scene_id != manifest.id {
            return Err("摆放 GLB 属于另一场景".into());
        }
        loaded.standard_scene_name = standard_scene_name;
        loaded.placements = Some(placements);
        loaded.folders = folders;
        loaded.motion = motion;
        loaded.placement_glb_hash = Some(digest.clone());
        loaded.source_glb_edits = SourceGlbEdits::for_scene(placement_path, digest, external)
            .with_placement_basis(placement_basis);
    } else {
        // 旧 JSON 也优先使用当前磁盘版本，避免整理文件后沿用过期缓存。
        match std::fs::read(&path) {
            Ok(bytes) => {
                let placements = read_scene_placements(&bytes, &placement_path)?;
                if placements.scene_id != manifest.id {
                    return Err("摆放文件属于另一场景".into());
                }
                loaded.folders = Arc::new(placement_folders::read_json(&bytes)?);
                // 原件可能在加载后被外部改写，恢复的基线必须来自本次解码的同一份字节。
                loaded.placement_json_hash = Some(feathrise_scene_content::authoring_io::bytes_hash(&bytes));
                loaded.placements = Some(placements);
            }
            // 缺席也是打开时观察到的状态。若作者首次保存前另一个工具创建了摆放文件，不得认领。
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                loaded.placement_json_hash = Some("missing".into());
            }
            Err(error) => return Err(format!("读取摆放文件夹 {} 失败：{error}", path.display())),
        }
    }
    if let Some(boundaries) = boundaries {
        let expected = manifest.id.clone();
        let bounds = manifest
            .world_bounds()
            .ok_or("场景世界范围无效，无法加载空气墙")?;
        // 完整点集的几何校验由 CPU 池承担，主线程只轮询总任务。
        loaded.boundaries = Some(
            AsyncComputeTaskPool::get()
                .spawn(async move {
                    boundaries.validate(&expected, bounds)?;
                    Ok::<_, String>(boundaries)
                })
                .await?,
        );
    }
    if let Some(layer) = manifest.puddles.as_ref() {
        layer.validate()?;
        let source = safe_scene_private_asset_path(root, folder, &layer.source_path)?;
        safe_scene_private_asset_path(root, folder, &layer.texture_path)?;
        let size = layer.resolution[0] as usize * layer.resolution[1] as usize;
        loaded.puddle_mask = Some(Arc::new(read_exact_bytes(&source, size, "积水潜力R8")?));
    }
    if let Some(water) = water_path {
        safe_scene_private_asset_path(root, folder, water)?;
    }
    // 只有旧 GLTF 高度单元 PNG 需要解码，不能将稀疏地形清单当成整图。
    if matches!(manifest.terrain.kind, SceneTerrainKind::Gltf)
        && let Some(relative) = manifest.terrain.height_texture_path.as_deref()
        && relative.to_ascii_lowercase().ends_with(".png")
    {
        let path = safe_asset_path(root, relative)?;
        loaded.heights = Some(Arc::new(height::read_height_vertices_png(
            &path,
            manifest.terrain.resolution,
        )?));
    }
    if let Some(surface) = surface {
        let texels = surface.resolution[0] as usize * surface.resolution[1] as usize;
        let weights = safe_asset_path(root, &surface.weight_source_path)?;
        let indices = safe_asset_path(root, &surface.index_source_path)?;
        // RGBA8 权重与小端 RGBA32 局部索引必须成对采用。
        loaded.surface_weights = Some(Arc::new(read_exact_bytes(
            &weights,
            texels * 4,
            "地表权重源",
        )?));
        loaded.surface_indices = Some(Arc::new(read_exact_bytes(
            &indices,
            texels * 16,
            "地表索引源",
        )?));
    }
    Ok(loaded)
}

fn manifest_baseline(root: &std::path::Path, folder: &str, manifest: &feathrise_scene_content::SceneManifestAsset)
    -> Option<String> {
    use feathrise_scene_content::{SCENE_MANIFEST_FILE_NAME, authoring_io::{bytes_hash, content_hash, parse_json_bytes}};
    let path = safe_asset_path(root, &format!("{}/{SCENE_MANIFEST_FILE_NAME}", folder.trim_end_matches('/'))).ok()?;
    let bytes = std::fs::read(path).ok()?;
    let disk = parse_json_bytes::<feathrise_scene_content::SceneManifestAsset>(&bytes).ok()?;
    (content_hash(&disk).ok()? == content_hash(manifest).ok()?).then(|| bytes_hash(&bytes))
}
