//! 世界参考网格与真实落点分开计算。后者使用本次冻结的平移步长和吸附策略。
use bevy::prelude::*;
use feathrise_editor_core::{EditorSnapMode, viewport::EditorView};
use feathrise_editor_scene_model::selection::snapping::{EditorGridGizmos, EditorGridOutlineGizmos, GridMarker};
use feathrise_scene::author_view::GridView;

/// 一份坐标同时发给两层，芯线必须不透明，避免背景纹理/阴影和组画序改变其辨识度。
fn outlined_line(core: &mut Gizmos<EditorGridGizmos>, outline: &mut Gizmos<EditorGridOutlineGizmos>, start: Vec3, end: Vec3, color: Color) {
    outline.line(start, end, Color::srgb(0.035, 0.030, 0.024));
    core.line(start, end, color);
}

/// 两个实例统一根据实际投影与朝向生成世界原点参考网格。
pub(super) fn reference_grid(view: feathrise_editor_core::viewport::ViewportView, step: f32) -> Option<GridView> {
    if !step.is_finite() || step <= 0.0 { return None; }
    let rotation = view.rotation();
    let normal = rotation * Vec3::Z;
    if normal.y.abs() < 0.0001 && (view.orthographic || view.direction(0.0) != EditorView::Perspective) {
        // 精确轴视统一正负方向的世界平面；任意人物正面仍保持其实际朝向。
        let (normal, horizontal) = if normal.x.abs() > 0.999_999 {
            (Vec3::X, Vec3::Z)
        } else if normal.z.abs() > 0.999_999 {
            (Vec3::Z, Vec3::X)
        } else {
            (normal, rotation * Vec3::X)
        };
        Some(GridView {
            origin_stride: Vec3::ZERO.extend(step),
            plane: normal.extend(0.0),
            axis_u: horizontal.extend(0.0),
            axis_v: Vec4::Y,
        }.world_anchored())
    } else {
        Some(GridView::horizontal_world(step))
    }
}

pub(super) fn marker(input: GridMarker, gizmos: &mut Gizmos<EditorGridGizmos>, outline: &mut Gizmos<EditorGridOutlineGizmos>) {
    let GridMarker { snap, frozen, selected, control, building, building_step, point } = input;
    let translation_snap = frozen.unwrap_or_else(|| {
        let mut reference = snap;
        if building && (!snap.enabled || !snap.active(control)) && building_step > 0.0 {
            reference.translation_meters = building_step;
            reference.mode = EditorSnapMode::WorldGrid;
        }
        reference.translation_snap(control, selected.unwrap_or(Vec3::ZERO).to_array())
    });
    let radius = (translation_snap.step() * 0.2).clamp(0.05, 0.5);
    let color = Color::srgb(0.92, 0.72, 0.40);
    outlined_line(gizmos, outline, point - Vec3::X * radius, point + Vec3::X * radius, color);
    outlined_line(gizmos, outline, point - Vec3::Z * radius, point + Vec3::Z * radius, color);
}

#[cfg(test)]
mod tests {
    use super::*;
    fn grid(direction: EditorView, step: f32) -> Option<GridView> {
        let mut view = feathrise_editor_core::viewport::ViewportView::default();
        view.set_direction(direction, 0.0);
        reference_grid(view, step)
    }
    #[test]
    fn grid_keeps_world_origin_and_uses_the_configured_display_step() {
        let top_grid = grid(EditorView::Top, 0.5).unwrap();
        assert_eq!(top_grid.origin_stride, Vec4::new(0.0, 0.0, 0.0, 0.5));
        assert_eq!(top_grid.plane, Vec3::Y.extend(0.0));
        for step in [0.1, 1.0, 100.0] {
            let grid = grid(EditorView::Top, step).unwrap();
            assert_eq!(grid.origin_stride.truncate(), Vec3::ZERO);
            assert_eq!(grid.origin_stride.w, step);
            assert_eq!(grid.plane.w, 0.0);
        }
    }
    #[test]
    fn grid_supports_front_side_and_rejects_invalid_inputs() {
        let front = grid(EditorView::Front, 1.0).unwrap();
        let side = grid(EditorView::Side, 1.0).unwrap();
        assert!(front.plane.truncate().abs().distance(Vec3::Z) < 0.0001);
        assert!(side.plane.truncate().abs().distance(Vec3::X) < 0.0001);
        for step in [f32::NAN, f32::INFINITY, 0.0, -1.0] {
            assert!(grid(EditorView::Top, step).is_none());
        }
    }
}
