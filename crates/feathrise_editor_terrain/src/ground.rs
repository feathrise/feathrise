//! 后台承托快照重建、笔触连续性和地形关联解析，不读取场景可变状态。
use bevy::prelude::*;
use feathrise_editor_scene_model::{
    EditorTool,
    terrain::{GroundHit, GroundRay},
    terrain_ground::{TerrainGroundSnapshot, SurfaceInput},
};
use feathrise_scene::{ClipmapGroundHit, TerrainObjectRaySnapshot};
use feathrise_scene_content::{SceneId, ScenePortalRecord, SceneTerrainObject, TerrainId, TerrainObjectTransform};
use std::{collections::BTreeSet, sync::Arc};

/// 仅页缓存换代时保留代次，真实几何变化必须重新校核关联对象。
pub(crate) fn refresh(
    current: Option<Arc<TerrainGroundSnapshot>>,
    scene_id: SceneId,
    revision: u64,
    objects: Arc<[SceneTerrainObject]>,
    inputs: Vec<SurfaceInput>,
) -> Result<Arc<TerrainGroundSnapshot>, String> {
    let mut generation = 1;
    if let Some(current) = current.filter(|old| old.scene_id == scene_id) {
        let same_size = current.versions.len() == inputs.len();
        if current.revision == revision && same_size && current.versions.iter()
            .zip(&inputs).all(|(version, (_, _, other))| version == other)
        {
            return Ok(current);
        }
        let same_content = same_size && current.versions.iter()
            .zip(&inputs).all(|(version, (_, _, other))| version.same_content(other));
        generation = if same_content { current.generation } else { current.generation.wrapping_add(1) };
    }
    let mut result = TerrainGroundSnapshot::build(scene_id, revision, objects, inputs)?;
    Arc::get_mut(&mut result).unwrap().generation = generation;
    Ok(result)
}

/// 输入只保留已校验同会话、同笔、同相机的前一点。下层与体积命中仍须在当前快照重新计算。
pub(crate) fn trace(
    ground: &TerrainGroundSnapshot,
    hidden: &BTreeSet<TerrainId>,
    ray: GroundRay,
) -> Option<GroundHit> {
    let (visible, paint_visible) = if matches!(ray.paint, Some(EditorTool::Vegetation | EditorTool::Surface)) {
        // 冷页或另一对象换代时重新核对整条射线。候选缺页只允许保留悬停，不能写入可能被挡住的下层。
        match ground.ray_visible_checked(ray.origin, ray.direction, hidden) {
            Ok(visible) => (visible, true),
            Err(_) => (ground.ray_visible(ray.origin, ray.direction, hidden), false),
        }
    } else {
        (ground.ray_visible(ray.origin, ray.direction, hidden), ray.paint.is_some())
    };
    let (terrain, point) = visible?;
    let lower_layer = ground.support(point.x, point.z, None).is_none_or(|top| (top - point.y).abs() > 0.01);
    let volume_surface = ground.object_query(&terrain).is_some_and(|query|
        query.ray_hit_is_three_dimensional(ray.origin, ray.direction, point));
    let paint_point = paint_visible.then(|| author_point(ground, &terrain, point, volume_surface)).flatten();
    let paint_from = paint_point.and_then(|point| connected_from(ground, hidden, &terrain, point, &ray));
    Some(GroundHit { terrain, point, lower_layer, volume_surface, paint_point, paint_from })
}

fn author_point(
    ground: &TerrainGroundSnapshot,
    terrain: &TerrainId,
    point: Vec3,
    volume_surface: bool,
) -> Option<Vec3> {
    match ground.object_query(terrain)? {
        TerrainObjectRaySnapshot::Clipmap(snapshot, frame) => {
            // 只用这次真实最近面的来源，后方贴得很近的洞面也不能拿走高度面的二维资格。
            if volume_surface {
                return None;
            }
            let local = frame.to_local(point);
            match snapshot.sample_authoritative_surface(local.xz()) {
                ClipmapGroundHit::Hit(point) => Some(frame.to_world(point)),
                _ => None,
            }
        }
        TerrainObjectRaySnapshot::Mesh(..) => Some(point),
    }
}

fn connected_from(
    ground: &TerrainGroundSnapshot,
    hidden: &BTreeSet<TerrainId>,
    terrain: &TerrainId,
    point: Vec3,
    ray: &GroundRay,
) -> Option<Vec3> {
    let (owner, previous) = ray.previous.as_ref()?;
    if owner != terrain { return None; }
    let previous = *previous;
    let query = ground.object_query(terrain)?;
    // 沿原真实承托层追踪完整线段；缺页、洞口、网格空隙和另一层都不能借两个端点补线。
    let ClipmapGroundHit::Hit(target) = query.sample_support_along_surface(previous, point.xz())
    else {
        return None;
    };
    if target.distance(point) > 0.01 {
        return None;
    }
    ground
        .paint_segment_unobstructed(
            terrain,
            previous,
            point,
            ray.camera,
            ray.orthographic,
            hidden,
        )
        .then_some(previous)
}

/// 同一快照同时校验源点、方向和安全到达点。失败时整个候选和外部文档一同丢弃。
pub(crate) fn follow_portals(
    ground: &TerrainGroundSnapshot,
    records: &mut [ScenePortalRecord],
) -> Result<(), String> {
    for record in records {
        if let Some(binding) = record.terrain_binding.as_ref() {
            let pose = ground.bindings.resolve(binding)?;
            record.position = pose.translation;
            record.arrow_degrees = pose.yaw_degrees;
            if record.arrival_terrain_binding.is_none() {
                let (id, y) = ground
                    .support_identity(
                        record.arrival[0],
                        record.arrival[2],
                        Some(record.arrival[1] + 0.5),
                    )?
                    .ok_or_else(|| {
                        format!(
                            "传送点{}的安全到达位置没有真实承托面，请调整到达点",
                            record.id
                        )
                    })?;
                record.arrival[1] = y;
                record.arrival_terrain_binding = Some(ground.bind(
                    &id,
                    TerrainObjectTransform {
                        translation: record.arrival,
                        yaw_degrees: 0.,
                        scale: [1.; 3],
                        ..Default::default()
                    },
                )?);
            }
        }
        if let Some(binding) = record.arrival_terrain_binding.as_ref() {
            record.arrival = ground.bindings.resolve(binding)?.translation;
        }
    }
    Ok(())
}
