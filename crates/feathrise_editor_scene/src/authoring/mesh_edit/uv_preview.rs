//! GLB 面选区 UV 小窗。共享两个视口的一份后台栅格结果，仅按源版本和选区变化重绘。

use super::{MeshEditState, mesh_geometry::WorldMesh, native_source::{NativeOrigin, NativeSource}, selection::MeshSelection};
use bevy::{
    asset::RenderAssetUsages, prelude::*,
    render::render_resource::{Extent3d, TextureDimension, TextureFormat},
    tasks::{AsyncComputeTaskPool, Task, futures::check_ready},
};
use std::sync::{Arc, Weak};

#[derive(Component)]
pub(crate) struct MeshUvPreview;

#[derive(Default)]
pub(super) struct Cache {
    source: Weak<NativeSource>,
    graph: Weak<super::material_nodes::Graph>,
    selected: MeshSelection,
    pending: Option<Task<Result<Image, String>>>,
    image: Handle<Image>,
}

pub(super) fn sync(state: Res<MeshEditState>, mut images: Option<ResMut<Assets<Image>>>,
    mut views: Query<&mut ImageNode, With<MeshUvPreview>>, mut cache: Local<Cache>)
{
    let Some(images) = images.as_deref_mut() else { return; };
    let current = state.surface_source().filter(|_| state.surface_open() && !state.paint_open() && !state.moving());
    let graph = state.nodes_open().then_some(&state.surface.nodes.graph);
    let same = current.is_some_and(|source| cache.source.ptr_eq(&Arc::downgrade(source)))
        && if let Some(graph) = graph { cache.graph.ptr_eq(&Arc::downgrade(graph)) }
            else { cache.graph.ptr_eq(&Weak::new()) && cache.selected.same_snapshot(&state.selected) };
    // 只跑一份，旧选区尚未画完时不继续排队。每次采用都核对当前工作台的源和选区指针。
    if let Some(done) = cache.pending.as_mut().and_then(check_ready) {
        cache.pending = None;
        if same && let Ok(image) = done { cache.image = images.add(image); }
    }
    if !same {
        cache.image = default();
        if cache.pending.is_none() {
            cache.source = Weak::new();
            if let (Some(source), Some(mesh)) = (current, state.world_mesh.as_ref()) {
                cache.source = Arc::downgrade(source);
                // 小窗二选一。节点的纹理预览与选区无关，切换上游时仍须拒绝旧图。
                cache.graph = graph.map(Arc::downgrade).unwrap_or_default();
                let graph = graph.cloned();
                cache.selected = state.selected.clone();
                let (source, mesh, selection) = (source.clone(), mesh.clone(), state.selected.clone());
                cache.pending = Some(AsyncComputeTaskPool::get().spawn(async move {
                    if let Some(graph) = graph { Ok(graph.preview()) } else { draw(&source, &mesh, &selection) }
                }));
            }
        }
    }
    for mut view in &mut views {
        if view.image != cache.image {
            view.image = cache.image.clone();
            view.color = if cache.image == Handle::default() { Color::NONE } else { Color::WHITE };
        }
    }
}

fn draw(source: &NativeSource, mesh: &WorldMesh, selected: &MeshSelection) -> Result<Image, String> {
    let NativeOrigin::Asset { document, .. } = &source.origin else { return Err("没有 GLB 文档".into()); };
    let uv = document.inspect_structure(|draft| (0..source.primitives.len())
        .map(|i| draft.primitive_uv(source.node, i)).collect::<Result<Vec<_>, _>>())?;
    let faces = mesh.source_faces().ok_or("所选节点没有原始三角")?;
    // 计算时采用双精度，合法但远超单位方格的 UV 也能缩放到视图内，线段步数始终受像素宽度约束。
    let mut min = bevy::math::DVec2::ZERO;
    let mut max = bevy::math::DVec2::ONE;
    for point in uv.iter().flatten().flatten() {
        if !point.is_finite() { return Err("UV 坐标无效".into()); }
        min = min.min(point.as_dvec2());
        max = max.max(point.as_dvec2());
    }
    const SIZE: usize = 224;
    let scale = (SIZE - 8) as f64 / (max - min).max_element();
    let center = (max + min) * 0.5;
    let project = |point: Vec2| ((point.as_dvec2() - center) * scale).as_vec2() + Vec2::splat(SIZE as f32 * 0.5);
    let tile = Rect::from_corners(project(Vec2::ZERO), project(Vec2::ONE));
    let mut bytes = vec![0; SIZE * SIZE * 4];
    for (i, pixel) in bytes.chunks_exact_mut(4).enumerate() {
        let point = Vec2::new((i % SIZE) as f32, (i / SIZE) as f32);
        let light = ((point - tile.min) * (8. / tile.width().max(1.))).floor().element_sum() as u32 % 2 == 0;
        pixel.copy_from_slice(&if !tile.contains(point) { [17, 20, 29, 255] }
            else if light { [58, 67, 80, 255] } else { [41, 49, 61, 255] });
    }
    // 选中边最后绘制，避免相邻的未选中面盖住高亮。GLB 和图片均以左上为原点。
    for (active, color) in [(false, [157, 186, 207, 255]), (true, [255, 184, 85, 255])] {
        for (i, face) in faces.iter().enumerate() {
            if selected.contains(i) != active { continue; }
            let Some(uv) = &uv[face.primitive] else { continue; };
            let [a, b, c] = face.corners.map(|corner| project(uv[corner]));
            for (start, end) in [(a, b), (b, c), (c, a)] {
                let steps = (end - start).abs().max_element().ceil().max(1.) as usize;
                for step in 0..=steps {
                    let point = start.lerp(end, step as f32 / steps as f32).round().as_uvec2();
                    let index = (point.y as usize * SIZE + point.x as usize) * 4;
                    bytes[index..index + 4].copy_from_slice(&color);
                }
            }
        }
    }
    Ok(Image::new(Extent3d { width: SIZE as u32, height: SIZE as u32, depth_or_array_layers: 1 },
        TextureDimension::D2, bytes, TextureFormat::Rgba8UnormSrgb, RenderAssetUsages::default()))
}
