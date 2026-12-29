//! 后台笔触连续性和地形关联解析，不读取场景可变状态。
use bevy::prelude::*;
use feathrise_editor_scene_model::terrain::{GroundHit, GroundRay};
use feathrise_editor_scene_queries::terrain::GroundTrace;
use feathrise_editor_scene_queries::terrain_ground::TerrainGroundSnapshot;
use {feathrise_scene::ClipmapGroundHit, feathrise_scene_queries::TerrainObjectRaySnapshot};
use feathrise_scene_content::{ScenePortalRecord, TerrainId, TerrainObjectTransform};
use std::collections::BTreeSet;

/// 输入只保留已校验同会话、同笔、同相机的前一点。下层与体积命中仍须在当前快照重新计算。
pub(crate) fn trace(
    ground: &TerrainGroundSnapshot,
    hidden: &BTreeSet<TerrainId>,
    ray: GroundRay,
) -> GroundTrace {
    let (visible, complete) = ground.visibility_with::<TerrainObjectRaySnapshot>(ray.origin, ray.direction, hidden);
    // 冷页时保留悬停，遮挡候选未完成前禁止向下层写入。
    let paint_visible = ray.paint.is_some() && complete.is_ok();
    let Some((terrain, point)) = visible else { return GroundTrace { visible: None, complete }; };
    let lower_layer = ground.support(point.x, point.z, None).is_none_or(|top| (top - point.y).abs() > 0.01);
    // 命中分类、落笔和笔画连续性只冻结一次同一对象，避免重复克隆碰撞体或高度页。
    let query = ground.object_query(&terrain).map(TerrainObjectRaySnapshot::from);
    let volume_surface = query.as_ref().is_some_and(|query|
        query.ray_hit_is_three_dimensional(ray.origin, ray.direction, point));
    let paint_point = query.as_ref().filter(|_| paint_visible).and_then(|query| author_point(query, point, volume_surface));
    let paint_from = paint_point.and_then(|point| connected_from(ground, query.as_ref()?, hidden, &terrain, point, &ray));
    GroundTrace {
        visible: Some(GroundHit { terrain, point, lower_layer, volume_surface, paint_point, paint_from }),
        complete,
    }
}

fn author_point(
    query: &TerrainObjectRaySnapshot,
    point: Vec3,
    volume_surface: bool,
) -> Option<Vec3> {
    match query {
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
    query: &TerrainObjectRaySnapshot,
    hidden: &BTreeSet<TerrainId>,
    terrain: &TerrainId,
    point: Vec3,
    ray: &GroundRay,
) -> Option<Vec3> {
    let (owner, previous) = ray.previous.as_ref()?;
    if owner != terrain { return None; }
    let previous = *previous;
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
