//! 单层与跨地形笔刷共用 R8 写侧。整次刷印一次分派，每个像素直接复用体素场响应。
use feathrise_editor_surface_model::vegetation::DensityBrush;

pub(super) fn paint(brush: DensityBrush<'_>) -> bool {
    let DensityBrush { density, width, bounds, radius, erase, amount, flow_exposure, before } = brush;
    let mut changed = false;
    for z in bounds.min_z..=bounds.max_z {
        for x in bounds.min_x..=bounds.max_x {
            let dx = (x as f32 - bounds.center_x) * bounds.step_x;
            let dz = (z as f32 - bounds.center_z) * bounds.step_z;
            let distance = (dx * dx + dz * dz).sqrt();
            if distance > radius {
                continue;
            }
            let index = (z as u32 * width + x as u32) as usize;
            let old = density[index];
            let target = if erase { 0.0 } else { 255.0 };
            let factor = feathrise_terrain::volume::sparse::paged::field_paint_response(
                amount,
                flow_exposure,
                1.0 - distance / radius,
            );
            let next = (old as f32 + (target - old as f32) * factor).round() as u8;
            if next != old {
                before.entry(index).or_insert(old);
                density[index] = next;
                changed = true;
            }
        }
    }
    changed
}
