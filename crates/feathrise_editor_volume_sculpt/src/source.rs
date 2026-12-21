//! 打开与保存使用同一份密度、派生几何、格距和覆盖范围校验，不能借旧载体替换外部改动。
use feathrise_scene_content::ScenePlacementTerrainPatch;
use feathrise_terrain::{parse_dynamic_terrain_glb, volume::sparse::*};
use std::sync::Arc;

pub(super) fn decode_checked(
    bytes: &[u8],
    budget: Arc<VolumeMemoryBudget>,
) -> Result<VolumeSource, String> {
    let source = decode_author_volume_glb(bytes, budget)?;
    // 外部改网格而未改密度不能被下一笔悄悄覆盖；重开必须证明缓存和作者源同代。
    if !matches!(source, VolumeSource::Paged(_))
        && build_author_volume_mesh(&source)? != parse_dynamic_terrain_glb(bytes)?
    {
        return Err("三维雕刻源与 GLB 网格不一致，不能覆盖外部文件".into());
    }
    Ok(source)
}

pub(super) fn check_patch(
    patch: &ScenePlacementTerrainPatch,
    footprint: &[[[f32; 2]; 2]],
    paged: Option<&paged::PagedVolume>,
) -> Result<(), String> {
    if !patch.sculpted_volume || patch.streamed_volume != paged.is_some() {
        return Err("体积版本与作者流送声明不一致".into());
    }
    if let Some(version) = paged
        && patch.volume_cell_size != Some(version.cell_size)
    {
        return Err("流送作者格距与版本不一致".into());
    }
    if !patch
        .cutout
        .iter()
        .chain(&patch.cutouts)
        .map(|h| [h.min, h.max])
        .eq(footprint.iter().copied())
    {
        return Err("三维雕刻源尺寸与自动替换区域不一致".into());
    }
    Ok(())
}
