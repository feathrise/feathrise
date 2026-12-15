//! 视口纹理只覆盖当前可见方格。拖动只平移选中编辑面的 UV，未选邻面继续显示原面角。

use super::{DVec2, Image, Layout, Projection, Report, Request, Vec2, WorldMesh, check_cancel, heatmap,
    layout::NONE, pick::clip};
use bevy::{asset::RenderAssetUsages, render::render_resource::{Extent3d, TextureDimension, TextureFormat}};
use std::sync::atomic::AtomicBool;

pub(super) fn draw(layout: &Layout, mesh: &WorldMesh, camera: Projection, input: &Request,
    report: Option<&Report>, cancel: &AtomicBool) -> Result<Image, String> {
    let size = input.size;
    let mut bytes = vec![0; size * size * 4];
    let coordinate = |index: usize| ((index as f64 + 0.5) / size as f64 - 0.5) / camera.scale;
    for (y, row) in bytes.chunks_exact_mut(size * 4).enumerate() {
        check_cancel(cancel)?;
        let v = camera.center.y + coordinate(y);
        for (x, pixel) in row.chunks_exact_mut(4).enumerate() {
            let u = camera.center.x + coordinate(x);
            pixel[..3].copy_from_slice(&if !(0.0..1.0).contains(&u) || !(0.0..1.0).contains(&v) { [17, 20, 29] }
                else if ((u * 8.) as usize + (v * 8.) as usize) % 2 == 0 { [58, 67, 80] }
                else { [41, 49, 61] });
        }
    }
    let faces = mesh.source_faces().ok_or("缺少原生面角")?;
    let triangle = |i: usize| {
        let mut points = layout.triangle(&faces[i], camera)?;
        if input.offset != Vec2::ZERO && input.selected.contains(mesh.triangle_face(i)?) {
            let offset = input.offset.as_dvec2() * camera.scale;
            for point in &mut points { *point += offset; }
        }
        Some(points)
    };
    heatmap::fill(&mut bytes, size, report, &input.selected, mesh, triangle, cancel)?;
    // 每像素的 alpha 临时记录覆盖次序，保证接缝和选边不会被后来遍历到的邻面覆盖。
    for (i, edges) in layout.edges.iter().enumerate() {
        check_cancel(cancel)?;
        let Some(points) = triangle(i) else { continue; };
        let owner = mesh.triangle_face(i).ok_or("缺少编辑面")?;
        for (side, &edge) in edges.iter().enumerate() {
            if edge == NONE { continue; }
            let color = if input.edges.contains(edge) { [92, 233, 255, 5] }
                else if layout.seams.contains(edge) { [255, 94, 119, 4] }
                else if input.selected.contains(owner) { [255, 184, 85, 3] }
                else if report.is_some_and(|r| r.collapsed.contains(owner)) { [233, 136, 255, 2] }
                else { [157, 186, 207, 1] };
            line(&mut bytes, size, points[side], points[(side + 1) % 3], color);
        }
    }
    if let Some(rect) = input.marquee {
        let (a, c) = (rect.min.as_dvec2(), rect.max.as_dvec2());
        let (b, d) = (DVec2::new(c.x, a.y), DVec2::new(a.x, c.y));
        for (start, end) in [(a, b), (b, c), (c, d), (d, a)] {
            line(&mut bytes, size, start, end, [210, 236, 255, 6]);
        }
    }
    for pixel in bytes.chunks_exact_mut(4) { pixel[3] = 255; }
    Ok(Image::new(Extent3d { width: size as u32, height: size as u32, depth_or_array_layers: 1 },
        TextureDimension::D2, bytes, TextureFormat::Rgba8UnormSrgb, RenderAssetUsages::default()))
}

fn line(bytes: &mut [u8], size: usize, a: DVec2, b: DVec2, color: [u8; 4]) {
    let Some(points) = clip(a, b, DVec2::ZERO, DVec2::ONE) else { return; };
    let [a, b] = points.map(|p| p * (size - 1) as f64);
    let steps = (b - a).abs().max_element().ceil().max(1.) as usize;
    let radius = usize::from(color[3] >= 3 && color[3] <= 5);
    for step in 0..=steps {
        let [x, y] = a.lerp(b, step as f64 / steps as f64).round().to_array().map(|v| v as usize);
        for row in y.saturating_sub(radius)..=(y + radius).min(size - 1) {
            for col in x.saturating_sub(radius)..=(x + radius).min(size - 1) {
                let base = (row * size + col) * 4;
                if bytes[base + 3] < color[3] { bytes[base..base + 4].copy_from_slice(&color); }
            }
        }
    }
}
