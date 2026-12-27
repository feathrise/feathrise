//! 场景、子场景、玩法和地表统一按射线深度排序，后台只持有本次点击的完整快照。
use super::gameplay::GameplayHits;
use bevy::{prelude::*, tasks::{AsyncComputeTaskPool, Task}};
use feathrise_editor_scene_model::selection::query::*;
use feathrise_editor_scene_queries::layer_query::{PickBatch, PickResult, Request};
use feathrise_scene::ClipmapGroundHit;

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

pub(super) fn schedule(mut batch: PickBatch) -> Task<PickResult> {
    AsyncComputeTaskPool::get().spawn(async move {
        let result = collect_candidates(&mut batch);
        // 回执沿用原点击身份。缺页和失败没有可发布的候选，主线程也不能据此清空正式选择。
        batch.request.incomplete = result.as_ref().err().copied();
        (batch.key, batch.request, result.unwrap_or_default())
    })
}

/// 实际落点、遮挡、画布和地形候选共用一次严格求交，不能将悬停的部分命中直接提交。
fn resolve_ground(request: &mut Request) -> Result<(), ClipmapGroundHit> {
    let ray = request.ray;
    request.hit_terrain = None;
    request.world = if let Some(ground) = &request.terrain_ground {
        ground.ray_visible_checked(ray.origin, *ray.direction, &request.hidden_terrains)?.map(|(id, point)| {
            request.hit_terrain = request.terrain_objects.iter().position(|object| object.id == id).map(|index| (id, index));
            point
        })
    } else if !request.terrain_objects.is_empty() {
        if request.terrain_objects.iter().any(|object| object.enabled && !request.hidden_terrains.contains(&object.id)) {
            return Err(ClipmapGroundHit::WaitingForHeight);
        }
        None // 全部隐藏时不借用根地面。
    } else if let Some(ground) = request.ground_stamp.clipmap() {
        match ground.ray_intersection(ray.origin, *ray.direction) {
            ClipmapGroundHit::Hit(point) => Some(point),
            ClipmapGroundHit::Miss => None,
            status => return Err(status),
        }
    } else {
        return Ok(()); // 纯 GLB 场景允许没有地形，原有网格命中仍然有效。
    };
    if let Some(point) = request.world {
        let depth = ray.origin.distance(point) + 0.02;
        request.placement_candidates.retain(|candidate| candidate.distance <= depth);
        request.water_candidates.retain(|candidate| candidate.distance <= depth);
        if request.preferred_distance.is_some_and(|distance| distance > depth) {
            // 逐株冠层也不能穿过前景地形。清除强命中后按本次地面落点采样作者层。
            request.preferred = None;
            request.preferred_distance = None;
        }
    }
    if request.preferred.is_none() { request.vegetation_world = request.world.map(|point| point.xz()); }
    Ok(())
}

fn collect_candidates(batch: &mut PickBatch) -> Result<Vec<LayerCandidate>, ClipmapGroundHit> {
    let PickBatch { key, request, canvas, hidden_vegetation, asset: domain, compiler } = batch;
    resolve_ground(request)?;
    let subscenes = if matches!(key.filter, SelectionFilter::All | SelectionFilter::Placements) {
        request.subscenes.candidates(request.ray, request.world)?
    } else { Vec::new() };
    if let Some((definition, hidden)) = canvas.vegetation.as_mut().zip(hidden_vegetation.as_deref()) {
        hide_layers_in_preview(definition, hidden);
    }
    let local = request.world.map(|point| canvas.inverse.transform_point3(point));
    let distance = request.world.map_or(f32::MAX, |point| request.ray.origin.distance(point));
    let author_matches = request.terrain_objects.is_empty()
        || request.hit_terrain.as_ref().is_some_and(|(id, _)| canvas.terrain.as_ref() == Some(id));
    let mut candidates = if author_matches && matches!(key.filter, SelectionFilter::All | SelectionFilter::Surface) {
        surface_hits(canvas, local, distance)
    } else { Vec::new() };
    if key.filter == SelectionFilter::All && let Some((id, index)) = &request.hit_terrain
        && let Some(object) = request.terrain_objects.get(*index) {
        candidates.push(LayerCandidate { author_index: Some(*index), target: LayerTarget::TerrainObject(id.as_str().to_owned()),
            label: format!("网格 · {}", object.display_name), rank: 3, distance });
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
        if author_matches && let (Some(vegetation), Some(compiler), Some(point)) =
            (canvas.vegetation.as_ref(), compiler.as_ref(), request.vegetation_world) {
            let world = canvas.inverse.transform_point3(Vec3::new(point.x, 0.0, point.y)).xz();
            // 植被作者画布只接受真实地面落点。
            if let Some(authoring) = vegetation.authoring.as_ref() {
                // 原正式层不伪装唯一作者来源。
                let contributors: std::collections::HashSet<_> =
                    (compiler.contributors)(vegetation, &canvas.densities, canvas.min, canvas.max, world)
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
    candidates.extend(subscenes);
    candidates.sort_by(|a, b| {
        a.distance.total_cmp(&b.distance)
            .then_with(|| a.rank.cmp(&b.rank))
    }); // 稳定排序保留同距离作者定义顺序。
    let mut seen = std::collections::BTreeSet::new();
    candidates.retain(|candidate| match &candidate.target { LayerTarget::Subscene(id) => seen.insert(id.clone()), _ => true });
    Ok(candidates) // 无人为候选数量截断。
}

#[test]
fn mesh_only_click_needs_no_ground_but_a_visible_terrain_requires_one() {
    use feathrise_scene_content::{SceneId, SceneTerrainDescriptor, SceneTerrainKind, SceneTerrainObject, TerrainId};

    let key = Identity { scene_id: SceneId::parse("MAP-glb").unwrap(), revision: 1,
        placement_derived_pose_revision: 0, domain_hash: String::new(), generation: 1,
        ticket: 1, filter: SelectionFilter::Placements };
    let mesh = LayerTarget::Placement("mesh".into());
    let request = Request {
        identity: key.clone(), ticket: key.ticket, additive: false, ray: Ray3d::new(Vec3::Y, Dir3::NEG_Y),
        pixel: Vec2::ZERO, world: None, radius: 1., preferred: None, preferred_distance: None,
        vegetation_world: None, gameplay: default(), subscenes: default(), ground_stamp: default(), placement_stamp: None,
        canvas_terrain: None, canvas_definition: None, water_canvas_definition: None, hit_terrain: None,
        terrain_ground: None, incomplete: None, terrain_objects: default(), hidden_terrains: default(),
        placement_candidates: vec![LayerCandidate { target: mesh.clone(), author_index: None,
            label: "网格".into(), distance: 2., rank: 0 }],
        placement_hits: default(), water_candidates: default(),
    };
    let canvas = Canvas { terrain: None, inverse: Mat4::IDENTITY, min: [0.; 2], max: [1.; 2],
        surface: None, surface_visibility: default(), indices: None, weights: None,
        vegetation: None, densities: default() };
    let mut batch = PickBatch { key, request, canvas, hidden_vegetation: None, asset: None, compiler: None };
    assert_eq!(collect_candidates(&mut batch).unwrap()[0].target, mesh);

    let id = TerrainId::parse("hill").unwrap();
    batch.request.terrain_objects = [SceneTerrainObject {
        id: id.clone(), enabled: true, display_name: "山坡".into(), transform: default(),
        terrain: SceneTerrainDescriptor { kind: SceneTerrainKind::SparseClipmap, ..SceneTerrainDescriptor::empty() },
        world_min: [-1.; 2], world_max: [1.; 2], clipmap_stitches: default(), mesh_lod: None,
        voxel: None, surface_path: None, vegetation_path: None, water_path: None, puddles: None,
    }].into();
    assert!(matches!(collect_candidates(&mut batch), Err(ClipmapGroundHit::WaitingForHeight)));
    batch.request.placement_candidates.clear(); // 没有后层命中时也不能将这次点击提交为空白。
    assert!(matches!(collect_candidates(&mut batch), Err(ClipmapGroundHit::WaitingForHeight)));
    batch.request.hidden_terrains = std::sync::Arc::new([id].into());
    assert!(collect_candidates(&mut batch).unwrap().is_empty());
}
