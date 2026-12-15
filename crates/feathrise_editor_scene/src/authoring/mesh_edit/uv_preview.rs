//! GLB 面选区 UV 小窗。两个宿主只持有一份后台任务，换选区时复用源坐标和诊断结果。

mod checks;
mod heatmap;
pub(super) use checks::Inspection;

use super::{MeshEditState, mesh_geometry::{WorldMesh, uv::Report}, native_source::NativeSource, selection::MeshSelection};
use bevy::{
    asset::RenderAssetUsages, math::DVec2, prelude::*,
    render::render_resource::{Extent3d, TextureDimension, TextureFormat},
    tasks::{AsyncComputeTaskPool, Task, futures::check_ready},
};
use std::sync::{Arc, Weak};

const SIZE: usize = 224;

#[derive(Component)]
pub(crate) struct MeshUvPreview;

struct Layout {
    uv: Vec<Option<Vec<Vec2>>>,
    center: DVec2,
    scale: f64,
}

struct Frame {
    image: Image,
    layout: Option<Arc<Layout>>,
    report: Option<Arc<Report>>,
}

#[derive(Default)]
pub(super) struct Cache {
    source: Weak<NativeSource>,
    mesh: Weak<WorldMesh>,
    graph: Weak<super::material_nodes::Graph>,
    selected: MeshSelection,
    checking: bool,
    layout: Option<Arc<Layout>>,
    pending: Option<Task<Result<Frame, String>>>,
    image: Handle<Image>,
}

pub(super) fn sync(mut state: ResMut<MeshEditState>, mut images: Option<ResMut<Assets<Image>>>,
    mut views: Query<&mut ImageNode, With<MeshUvPreview>>, mut cache: Local<Cache>)
{
    let Some(images) = images.as_deref_mut() else { return; };
    let current = state.surface_source().filter(|_| state.surface_open() && !state.paint_open() && !state.moving())
        .cloned().zip(state.surface_mesh().cloned());
    let graph = state.nodes_open().then(|| state.surface.nodes.graph.clone());
    let checking = state.checking_uv();
    let same_source = current.as_ref().is_some_and(|(source, mesh)|
        cache.source.as_ptr() == Arc::as_ptr(source) && cache.mesh.as_ptr() == Arc::as_ptr(mesh));
    let same = same_source && cache.checking == checking
        && if let Some(graph) = &graph { cache.graph.as_ptr() == Arc::as_ptr(graph) }
            else { cache.graph.ptr_eq(&Weak::new()) && cache.selected.same_snapshot(&state.selected) };
    // 报告只依赖源和工作网格；选区不同的旧图不能上屏，但可复用同源坐标及检查结果。
    if let Some(done) = cache.pending.as_mut().and_then(check_ready) {
        cache.pending = None;
        if same_source {
            if let Ok(frame) = &done && frame.layout.is_some() { cache.layout = frame.layout.clone(); }
            if cache.checking && checking && state.uv_result().is_none() {
                let result = done.as_ref().map_err(Clone::clone)
                    .and_then(|frame| frame.report.clone().ok_or_else(|| "没有 UV 检查结果".into()));
                state.surface.inspection.published = Some(checks::Published {
                    source: cache.source.clone(), mesh: cache.mesh.clone(), result,
                });
            }
            if same && let Ok(frame) = done { cache.image = images.add(frame.image); }
        }
    }
    if !same {
        cache.image = default();
        if cache.pending.is_none() {
            if !same_source { cache.layout = None; }
            cache.source = Weak::new();
            if let Some((source, mesh)) = current {
                cache.source = Arc::downgrade(&source);
                cache.mesh = Arc::downgrade(&mesh);
                cache.graph = graph.as_ref().map(Arc::downgrade).unwrap_or_default();
                cache.selected = state.selected.clone();
                cache.checking = checking;
                let selection = state.selected.clone();
                let document = state.surface_document().cloned();
                let layout = cache.layout.clone();
                let existing = state.uv_result().and_then(|report| report.as_ref().ok()).cloned();
                cache.pending = Some(AsyncComputeTaskPool::get().spawn(async move {
                    if let Some(graph) = graph {
                        return Ok(Frame { image: graph.preview(), layout: None, report: None });
                    }
                    let layout = match layout { Some(data) => data, None => Arc::new(Layout::load(&source, document.as_deref().ok_or("没有 GLB 文档")?)?) };
                    let faces = mesh.source_faces().ok_or("所选节点没有原始三角")?;
                    let report = checking.then(|| existing.unwrap_or_else(||
                        Arc::new(Report::analyze(faces, &source.primitives, &layout.uv).editing_faces(&mesh))));
                    let image = draw(&layout, &mesh, faces, &selection, report.as_deref());
                    Ok(Frame { image, layout: Some(layout), report })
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

impl Layout {
    fn load(source: &NativeSource, document: &feathrise_editor_animation_model::data::AnimationDocument) -> Result<Self, String> {
        let uv = document.inspect_structure(|draft| (0..source.primitives.len())
            .map(|i| draft.primitive_uv(source.node, i)).collect::<Result<Vec<_>, _>>())?;
        // 双精度归一化，远超单位方格的 UV 也不会扩大栅格循环。
        let (mut min, mut max) = (DVec2::ZERO, DVec2::ONE);
        for point in uv.iter().flatten().flatten() {
            if !point.is_finite() { return Err("UV 坐标无效".into()); }
            min = min.min(point.as_dvec2());
            max = max.max(point.as_dvec2());
        }
        Ok(Self { uv, center: (max + min) * 0.5, scale: (SIZE - 8) as f64 / (max - min).max_element() })
    }
}

fn draw(layout: &Layout, mesh: &WorldMesh, faces: &[super::mesh_geometry::NativeFaceSource], selected: &MeshSelection,
    report: Option<&Report>) -> Image
{
    let project = |point: Vec2| ((point.as_dvec2() - layout.center) * layout.scale).as_vec2() + Vec2::splat(SIZE as f32 * 0.5);
    let triangle = |face: &super::mesh_geometry::NativeFaceSource| {
        let uv = layout.uv[face.primitive].as_ref()?;
        Some(face.corners.map(|corner| project(uv[corner])))
    };
    let tile = Rect::from_corners(project(Vec2::ZERO), project(Vec2::ONE));
    let mut bytes = vec![0; SIZE * SIZE * 4];
    for (i, pixel) in bytes.chunks_exact_mut(4).enumerate() {
        let point = Vec2::new((i % SIZE) as f32, (i / SIZE) as f32);
        let light = ((point - tile.min) * (8. / tile.width().max(1.))).floor().element_sum() as u32 % 2 == 0;
        pixel.copy_from_slice(&if !tile.contains(point) { [17, 20, 29, 255] }
            else if light { [58, 67, 80, 255] } else { [41, 49, 61, 255] });
    }
    if let Some(report) = report { heatmap::fill(&mut bytes, report, mesh, |i| triangle(&faces[i])); }
    // 选中边最后绘制，避免相邻的未选中面盖住高亮。GLB 和图片均以左上为原点。
    for (active, color) in [(false, [157, 186, 207, 255]), (true, [255, 184, 85, 255])] {
        for (i, face) in faces.iter().enumerate() {
            let Some(owner) = mesh.triangle_face(i) else { continue; };
            if selected.contains(owner) != active { continue; }
            let Some([a, b, c]) = triangle(face) else { continue; };
            let color = if !active && report.is_some_and(|r| r.collapsed.contains(owner)) { [233, 136, 255, 255] } else { color };
            let Some(indices) = mesh.native_triangle(i) else { continue; };
            let boundary = mesh.faces()[owner].indices();
            for (side, (start, end)) in [(a, b), (b, c), (c, a)].into_iter().enumerate() {
                if boundary.len() > 3 && !boundary.iter().enumerate().any(|(j, &v)|
                    v as usize == indices[side] && boundary[(j + 1) % boundary.len()] as usize == indices[(side + 1) % 3]) {
                    continue;
                }
                let steps = (end - start).abs().max_element().ceil().max(1.) as usize;
                for step in 0..=steps {
                    let point = start.lerp(end, step as f32 / steps as f32).round().as_uvec2();
                    let index = (point.y as usize * SIZE + point.x as usize) * 4;
                    bytes[index..index + 4].copy_from_slice(&color);
                }
            }
        }
    }
    Image::new(Extent3d { width: SIZE as u32, height: SIZE as u32, depth_or_array_layers: 1 },
        TextureDimension::D2, bytes, TextureFormat::Rgba8UnormSrgb, RenderAssetUsages::default())
}
