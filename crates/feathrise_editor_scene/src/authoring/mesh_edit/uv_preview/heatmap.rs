//! 每条扫描线只记录区间起止，最后统一着色。多层重叠的面不会逐层重填整幅预览。
use super::{Report, SIZE, Vec2};

pub(super) fn fill(
    bytes: &mut [u8],
    report: &Report,
    mesh: &super::WorldMesh,
    triangle: impl Fn(usize) -> Option<[Vec2; 3]>,
) {
    let mut spans = vec![[0i32; 2]; (SIZE + 1) * SIZE];
    let pixel = |edge: f32| ((edge - 0.5).ceil() as usize).min(SIZE);
    for (channel, selection) in [&report.overlap, &report.stretch].into_iter().enumerate() {
        for face in selection.iter().filter_map(|face| mesh.face_triangle_range(face)).flatten() {
            let Some(mut points) = triangle(face) else {
                continue;
            };
            points.sort_unstable_by(|a, b| a.y.total_cmp(&b.y));
            let [a, b, c] = points;
            for row in pixel(a.y)..pixel(c.y) {
                // 像素中心取样，边的纵向区间左闭右开，水平边不会进入除法。
                let y = row as f32 + 0.5;
                let column = |from: Vec2, to: Vec2| {
                    pixel(from.x + (to.x - from.x) * ((y - from.y) / (to.y - from.y)))
                };
                let outer = column(a, c);
                let inner = if y < b.y { column(a, b) } else { column(b, c) };
                let start = row * (SIZE + 1);
                spans[start + outer.min(inner)][channel] += 1;
                spans[start + outer.max(inner)][channel] -= 1;
            }
        }
    }
    for (line, row) in spans
        .chunks_exact(SIZE + 1)
        .zip(bytes.chunks_exact_mut(SIZE * 4))
    {
        let (mut overlap, mut stretch) = (0, 0);
        for (delta, pixel) in line.iter().zip(row.chunks_exact_mut(4)) {
            overlap += delta[0];
            stretch += delta[1];
            if overlap > 0 {
                pixel.copy_from_slice(&[186, 57, 67, 255]);
            } else if stretch > 0 {
                pixel.copy_from_slice(&[213, 139, 46, 255]);
            }
        }
    }
}
