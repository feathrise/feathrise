//! 场景、子场景、玩法和地表统一按射线深度排序，后台只持有本次点击的完整快照。
use super::gameplay::GameplayHits;
use bevy::{prelude::*, tasks::{AsyncComputeTaskPool, Task}};
use feathrise_editor_scene_model::selection::query::*;
use feathrise_editor_domain_api::{scene_interaction::SceneInteractionSnapshot,layer_query::{PickBatch, PickResult}};
use feathrise_editor_surface_model::vegetation::VegetationCompiler;
use feathrise_scene_content::SceneVegetationAsset;
use std::{collections::BTreeMap,sync::Arc};

fn surface_hits(canvas: &Canvas, world: Option<Vec3>, distance: f32) -> Vec<LayerCandidate> {
    // 单像素固定四槽，无整图扫描。
    let Some(world) = world else {
        return Vec::new();
    }; // 没有真实地面命中就没有地表候选。
    let Some(surface) = canvas.surface.as_ref() else {
        return Vec::new();
    }; // 不造地形伪作者层。
    let Some((indices, weights)) = canvas
        .indices
        .as_ref()
        .zip(canvas.weights.as_ref())
    else {
        return Vec::new();
    }; // 配对源同时有效。
    let min = Vec2::from_array(canvas.min); // 所点网格的源局部范围，不是空场景容器的1米占位范围。
    let max = Vec2::from_array(canvas.max);
    let uv = (Vec2::new(world.x, world.z) - min) / (max - min); // 与高度/笔刷同坐标。
    if !uv.is_finite()
        || uv.cmplt(Vec2::ZERO).any()
        || uv.cmpgt(Vec2::ONE).any()
        || surface.resolution.contains(&0)
    {
        return Vec::new();
    } // 不夹紧场景外落点。
    let x = (uv.x * surface.resolution[0].saturating_sub(1) as f32).round() as usize; // 最近纹素。
    let z = (uv.y * surface.resolution[1].saturating_sub(1) as f32).round() as usize; // 最近行。
    let Some(pixel) = z
        .checked_mul(surface.resolution[0] as usize)
        .and_then(|row| row.checked_add(x))
    else {
        return Vec::new();
    }; // 防御坏尺寸。
    let mut candidates: Vec<LayerCandidate> = Vec::with_capacity(4); // 每像素最多四层贡献。
    for slot in 0..4 {
        // 固定成本。
        let Some(weight) = pixel
            .checked_mul(4)
            .and_then(|p| weights.get(p + slot))
            .copied()
            .filter(|w| *w > 0)
        else {
            continue;
        }; // 零权重不命中。
        let Some(offset) = pixel.checked_mul(16).and_then(|p| p.checked_add(slot * 4)) else {
            continue;
        }; // RGBA32索引偏移。
        let Some(bytes) = indices.get(offset..offset + 4) else {
            continue;
        }; // 严格检查源边界。
        let index = u32::from_le_bytes(bytes.try_into().expect("四字节切片")) as usize; // 与正式索引图同字节序。
        let Some(layer) = surface.layers.get(index).filter(|layer| canvas.surface_visibility.visible(&layer.id)) else {
            continue;
        }; // 与正式着色一致，隐藏、停用或失效的作者槽不产生视口候选。
        let target = LayerTarget::Surface(layer.id.clone()); // 同预设不同作者层保留独立身份。
        if !candidates.iter().any(|c| c.target == target) {
            candidates.push(LayerCandidate {
                author_index: Some(index),
                target,
                label: format!("地表 · {}", layer.label),
                rank: 2,
                distance: 255.0 - weight as f32,
            });
        } // 权重更高的地表优先。
    }
    candidates.sort_by(|a, b| a.distance.total_cmp(&b.distance)); // 同面仍先显示贡献更高的地表。
    for candidate in &mut candidates { candidate.distance = distance; }
    candidates // 排序对外只比较真实射线深度，不把纹素权重当成空间米数。
}

pub(super) fn schedule(batch: PickBatch) -> Task<PickResult> {
    let PickBatch { key, request, canvas, hidden_vegetation, asset, compiler } = batch;
    let filter = key.filter;
    AsyncComputeTaskPool::get().spawn(async move {
        let mut request = request;
        let mut canvas = canvas;
        if let Some((definition, hidden)) = canvas.vegetation.as_mut().zip(hidden_vegetation.as_deref()) {
            hide_layers_in_preview(definition, hidden);
        } // 重用组解析，隐藏竞争的上层后允许拾取新露出的下层。
        if let Some(ground) = &request.terrain_ground && let Some((id, point)) = ground.ray_visible(request.ray.origin, *request.ray.direction, &request.hidden_terrains) {
            request.world = Some(point);
            request.hit_terrain = request.terrain_objects.iter().position(|object| object.id == id).map(|index| (id, index));
            if request.preferred.is_none() { request.vegetation_world = Some(Vec2::new(point.x, point.z)); }
            let depth = request.ray.origin.distance(point) + 0.02;
            request.placement_candidates.retain(|candidate| candidate.distance <= depth);
            request.water_candidates.retain(|candidate| candidate.distance <= depth);
        }
        let local = request.world.map(|point| canvas.inverse.transform_point3(point));
        let distance = request.world.map_or(f32::MAX, |point| request.ray.origin.distance(point));
        let vegetation_world = request.vegetation_world.map(|point| {
            let local = canvas.inverse.transform_point3(Vec3::new(point.x, 0.0, point.y)); Vec2::new(local.x, local.z)
        });
        let author_matches = request.terrain_objects.is_empty()
            || request.hit_terrain.as_ref().is_some_and(|(id, _)| canvas.terrain.as_ref() == Some(id));
        let surfaces = if author_matches && matches!(filter, SelectionFilter::All | SelectionFilter::Surface) {
            surface_hits(&canvas, local, distance)
        } else { Vec::new() };
        // 一个worker负责该点击完整候选。
        let candidates = collect_candidates(
            &key, &request, surfaces, author_matches.then_some(canvas.vegetation).flatten().zip(compiler), canvas.densities,
            asset, canvas.min, canvas.max, vegetation_world,
        ); // 跨规模迭代只在后台。
        (key, request, candidates) // 不借用Commands/Assets/World。
    })
}

fn collect_candidates(
    key: &Identity,
    request: &Request,
    mut candidates: Vec<LayerCandidate>,
    vegetation: Option<(SceneVegetationAsset, VegetationCompiler)>,
    densities: BTreeMap<String, Arc<Vec<u8>>>,
    domain: Option<Arc<SceneInteractionSnapshot>>,
    min: [f32; 2],
    max: [f32; 2],
    vegetation_world: Option<Vec2>,
) -> Vec<LayerCandidate> {
    if key.filter == SelectionFilter::All && let Some(ground) = &request.terrain_ground
        && let Some((id, point)) = ground.ray_visible(request.ray.origin, *request.ray.direction, &request.hidden_terrains)
        && let Some((index, object)) = request.terrain_objects.iter().enumerate().find(|(_, object)| object.id == id) {
        candidates.push(LayerCandidate { author_index: Some(index), target: LayerTarget::TerrainObject(id.as_str().to_owned()),
            label: format!("网格 · {}", object.display_name), rank: 3, distance: request.ray.origin.distance(point) });
    }
    // 纯数据计算。
    if matches!(key.filter, SelectionFilter::All | SelectionFilter::Gameplay) {
        candidates.extend(
            request
                .gameplay
                .visible_candidates(request.ray, request.world),
        ); // 与所有作者类型共用稳定距离排序和地形遮挡门。
    }
    if matches!(
        key.filter,
        SelectionFilter::All | SelectionFilter::Placements
    ) {
        candidates.extend(request.placement_candidates.iter().cloned()); // 资产与作者层一起排序，不提前消费点击。
    }
    if matches!(key.filter, SelectionFilter::All | SelectionFilter::Water) {
        candidates.extend(request.water_candidates.iter().cloned()); // 水面与其他真实命中共同排序，不提前返回最近水体。
    }
    if matches!(
        key.filter,
        SelectionFilter::All | SelectionFilter::Domain
    ) {
        // 明确筛选才搜索角色。
        for (id, label, distance) in
            domain.as_ref().map_or_else(Vec::new, |snapshot| (snapshot.pick)(request.ray, request.world, request.radius))
        {
            candidates.push(LayerCandidate {
                author_index: None,
                target: LayerTarget::Domain(id),
                label: format!("{} · {label}", domain.as_ref().map_or("", |snapshot| snapshot.label)),
                rank: 0,
                distance,
            });
        } // 每层去重由角色空间域完成。
    }
    if matches!(
        key.filter,
        SelectionFilter::All | SelectionFilter::Vegetation
    ) {
        // 实际贡献的草地是同深度地表的覆盖层；没有贡献、隐藏或被竞争淘汰的作者层不列出。
        if let Some(((vegetation, compiler), world)) = vegetation.as_ref().zip(vegetation_world) {
            // 植被作者画布只接受真实地面落点。
            if let Some(authoring) = vegetation.authoring.as_ref() {
                // 原正式层不伪装唯一作者来源。
                let contributors: std::collections::HashSet<_> =
                    (compiler.contributors)(vegetation, &densities, min, max, world)
                        .into_iter()
                        .collect(); // 后台解析真实贡献后常数查询。
                for (index, layer) in authoring.layers.iter().enumerate() {
                    // 同预设多个作者层分别返回。
                    if !layer.enabled
                        || layer.opacity <= 0.0
                        || !authoring
                            .groups
                            .iter()
                            .any(|g| g.id == layer.group_id && g.enabled)
                    {
                        continue;
                    } // 隐藏组/图层均不参与。
                    if !contributors.contains(&layer.id) {
                        continue;
                    } // 被覆盖的作者层不误入候选。
                    let strong = request.preferred.is_some_and(|id| {
                        vegetation.layers.iter().any(|output| {
                            output.id == layer.output_layer_id
                                && output.runtime_layer_id
                                    == Some(
                                        id & !feathrise_editor_monitor_model::EDITOR_VEGETATION_PREVIEW_LAYER_BIT,
                                    )
                        })
                    }); // 冠层真实Mesh优先于地表。
                    candidates.push(LayerCandidate {
                        author_index: Some(index),
                        target: LayerTarget::Vegetation(layer.id.clone()),
                        label: format!(
                            "植被 · {}{}",
                            layer.label,
                            if layer.locked { "（锁定）" } else { "" }
                        ),
                        rank: if strong { 0 } else { 1 },
                        distance: if strong { request.preferred_distance.unwrap_or(f32::MAX) }
                            else { request.world.map_or(f32::MAX, |point| request.ray.origin.distance(point)) },
                    }); // 锁定允许查看不解锁。
                }
            }
        }
    }
    if matches!(key.filter, SelectionFilter::All | SelectionFilter::Placements) { candidates.extend(request.subscenes.candidates(request.ray, request.world)); }
    candidates.sort_by(|a, b| {
        a.distance.total_cmp(&b.distance)
            .then_with(|| a.rank.cmp(&b.rank))
    }); // 稳定排序保留同距离作者定义顺序。
    let mut seen = std::collections::BTreeSet::new();
    candidates.retain(|candidate| match &candidate.target { LayerTarget::Subscene(id) => seen.insert(id.clone()), _ => true });
    candidates // 无人为候选数量截断。
}
