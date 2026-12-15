//! 选面与 UV 诊断复用一份扫描线差分。多层重叠只填一次，红色重叠和橙色拉伸优先。

use super::{DVec2, MeshSelection, Report, WorldMesh, check_cancel};
use std::sync::atomic::AtomicBool;

pub(super) fn fill(bytes: &mut [u8], size: usize, report: Option<&Report>, selected: &MeshSelection,
    mesh: &WorldMesh, triangle: impl Fn(usize) -> Option<[DVec2; 3]>, cancel: &AtomicBool)
    -> Result<(), String>
{
    if selected.is_empty() && report.is_none() { return Ok(()); }
    let mut spans = vec![[0i32; 3]; (size + 1) * size];
    let pixel = |edge: f64| ((edge * size as f64 - 0.5).ceil() as usize).min(size);
    for owner in 0..mesh.faces().len() {
        check_cancel(cancel)?;
        let channel = if report.is_some_and(|r| r.overlap.contains(owner)) { 0 }
            else if report.is_some_and(|r| r.stretch.contains(owner)) { 1 }
            else if selected.contains(owner) { 2 } else { continue; };
        let Some(triangles) = mesh.face_triangle_range(owner) else { continue; };
        for face in triangles {
            let Some(mut points) = triangle(face) else { continue; };
            points.sort_unstable_by(|a, b| a.y.total_cmp(&b.y));
            let [a, b, c] = points;
            for row in pixel(a.y)..pixel(c.y) {
                // 像素中心取样，纵向区间左闭右开，水平边不会进入除法。
                let y = (row as f64 + 0.5) / size as f64;
                let column = |from: DVec2, to: DVec2| {
                    pixel(from.x + (to.x - from.x) * ((y - from.y) / (to.y - from.y)))
                };
                let outer = column(a, c);
                let inner = if y < b.y { column(a, b) } else { column(b, c) };
                let start = row * (size + 1);
                spans[start + outer.min(inner)][channel] += 1;
                spans[start + outer.max(inner)][channel] -= 1;
            }
        }
    }
    for (line, row) in spans.chunks_exact(size + 1).zip(bytes.chunks_exact_mut(size * 4)) {
        check_cancel(cancel)?;
        let (mut overlap, mut stretch, mut active) = (0, 0, 0);
        for (delta, pixel) in line.iter().zip(row.chunks_exact_mut(4)) {
            overlap += delta[0];
            stretch += delta[1];
            active += delta[2];
            if overlap > 0 { pixel[..3].copy_from_slice(&[186, 57, 67]); }
            else if stretch > 0 { pixel[..3].copy_from_slice(&[213, 139, 46]); }
            else if active > 0 {
                for (value, tint) in pixel[..3].iter_mut().zip([255u16, 201, 106]) {
                    *value = ((u16::from(*value) * 2 + tint) / 3) as u8;
                }
            }
        }
    }
    Ok(())
}
