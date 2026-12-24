//! 点选、悬停和框选统一使用当前相机与同一工作网格，跨近面的边按真实可见部分命中。
use bevy::{math::DVec3, prelude::*};
use feathrise_editor_animation_model::gizmo::GizmoCamera;
use feathrise_editor_mesh_model::{
    MeshElementKind, check_cancel, geometry::WorldMesh, gesture::{BoxInput, BoxSelection, BoxStep},
    selection::MeshSelection, tools::MeshEditAction,
};
use std::sync::atomic::{AtomicBool, Ordering};

const HIT_RADIUS: f32 = 10.;

pub(super) fn update_box(selection: &mut BoxSelection, input: BoxInput<'_>) -> BoxStep {
    let BoxInput { camera, mouse, primary_active, keys, request, press, cursor } = input;
    let confirm = request == Some(MeshEditAction::Confirm) || keys.just_pressed(KeyCode::Enter);
    let cancel = request == Some(MeshEditAction::Cancel) || keys.just_pressed(KeyCode::Escape)
        || mouse.any_just_pressed([MouseButton::Middle, MouseButton::Right])
        || selection.start.is_some() && !confirm && !primary_active
        || selection.camera != camera;
    keys.clear_just_pressed(KeyCode::KeyB);
    keys.clear_just_pressed(KeyCode::Enter);
    if cancel {
        keys.clear_just_pressed(KeyCode::Escape);
        return BoxStep::Cancel("已取消框选，保留原选择");
    }
    if selection.start.is_none() && let Some(start) = press {
        selection.start = Some(start);
        selection.add = keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]);
        selection.subtract = keys.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]);
    }
    if let Some(at) = cursor { selection.current = Some(at); }
    if !confirm && !(selection.start.is_some() && mouse.just_released(MouseButton::Left)) {
        return BoxStep::Pending;
    }
    // 显式确认可以沿用移出画布前的矩形，鼠标松手则必须命中画布。
    let end = if confirm { selection.current } else { cursor };
    match selection.start.zip(end) {
        Some((start, end)) => BoxStep::Apply { start, end },
        None if confirm => BoxStep::Cancel("框选已结束，保留原选择"),
        None => BoxStep::Cancel("框选在视口外释放，保留原选择"),
    }
}

pub(super) fn pick(mesh: &WorldMesh, kind: MeshElementKind, camera: GizmoCamera, cursor: Vec2,
    cancel: Option<&AtomicBool>) -> Option<usize> {
    pick_target(mesh, kind, camera, cursor, None, cancel).map(|(i, _)| i)
}

/// 点选与移动吸附共用投影、线段透视插值和遮挡规则。吸附跳过随手势变形的元素，
/// 但不能透过前景面去找被遮挡的目标。返回实际世界落点，避免对边和面取中心。
pub(crate) fn pick_target(mesh: &WorldMesh, kind: MeshElementKind, camera: GizmoCamera, cursor: Vec2,
    moving: Option<&MeshSelection>, cancel: Option<&AtomicBool>) -> Option<(usize, Vec3)> {
    if !cursor.is_finite() {
        return None;
    }
    if kind == MeshElementKind::Face {
        let hit = mesh.surface_hit(camera, cursor, Mat4::IDENTITY, cancel)?;
        let face = mesh.triangle_face(hit.triangle)?;
        if moving.is_some_and(|mask| mesh.faces()[face].indices().iter().any(|&v| mask.contains(v as usize))) {
            return None;
        }
        return Some((face, hit.point()));
    }
    let logical = camera.size * camera.inverse_scale;
    let pointer = cursor * logical;
    let radius = Vec2::splat(HIT_RADIUS) / logical;
    let mut nearest = None;
    mesh.visit_while(kind, camera, cursor - radius, cursor + radius, |index| {
        if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) { return false; }
        let candidate = match kind {
            MeshElementKind::Vertex => {
                if moving.is_some_and(|mask| mask.contains(index)) { return true; }
                let point = mesh.vertices[index];
                camera.project(point).map(|screen| (point.as_dvec3(), screen))
            }
            MeshElementKind::Edge => {
                if moving.is_some_and(|mask| mesh.edges()[index].iter().any(|&v| mask.contains(v))) { return true; }
                edge_pick_point(mesh, index, camera, logical, pointer)
            }
            MeshElementKind::Face => unreachable!(),
        };
        let Some((point, screen)) = candidate else { return true; };
        let distance = pointer.distance(screen * logical);
        if distance <= HIT_RADIUS
            && nearest.is_none_or(|(best_index, best, _)| (distance, index) < (best, best_index))
            && mesh.visible_at(camera, point, screen, cancel)
        {
            nearest = Some((index, distance, point.as_vec3()));
        }
        true
    });
    nearest.map(|(i, _, point)| (i, point))
}

fn edge_pick_point(
    mesh: &WorldMesh,
    index: usize,
    camera: GizmoCamera,
    logical: Vec2,
    pointer: Vec2,
) -> Option<(DVec3, Vec2)> {
    let indices = mesh.edges()[index];
    let [start, end] = indices.map(|vertex| camera.clip(mesh.vertices[vertex]).as_dvec4());
    if !start.is_finite() || !end.is_finite() {
        return None;
    }
    let (mut first, mut last) = (0.0_f64, 1.0_f64);
    // 反向深度两侧都按齐次坐标裁剪，保留穿过近/远平面后仍可点击的边。
    for (a, b) in [(start.z, end.z), (start.w - start.z, end.w - end.z)] {
        if a < 0.0 && b < 0.0 {
            return None;
        }
        if a < 0.0 {
            first = first.max(a / (a - b));
        } else if b < 0.0 {
            last = last.min(a / (a - b));
        }
    }
    if first >= last {
        return None;
    }
    let a = start.lerp(end, first);
    let b = start.lerp(end, last);
    if a.w <= 0.0 || b.w <= 0.0 {
        return None;
    }
    let screen = |p: bevy::math::DVec4| {
        Vec2::new((p.x / p.w) as f32, (-p.y / p.w) as f32) * 0.5
    };
    let screen_start = screen(a);
    let edge = (screen(b) - screen_start) * logical;
    let squared = edge.length_squared();
    if !squared.is_finite() || squared < 0.01 {
        return None;
    }
    let t = ((pointer - screen_start * logical).dot(edge) / squared).clamp(0.0, 1.0);
    let cursor = screen_start + edge / logical * t;
    if pointer.distance_squared(cursor * logical) > HIT_RADIUS * HIT_RADIUS {
        return None;
    }
    // 用屏幕比例与透视 w 反算源边参数，遮挡射线锚在共享 BVH 的真实边上。
    let t = f64::from(t);
    let along = t * a.w / ((1.0 - t) * b.w + t * a.w);
    let t = first + (last - first) * along;
    let point = mesh.vertices[indices[0]].as_dvec3().lerp(mesh.vertices[indices[1]].as_dvec3(), t);
    Some((point, cursor))
}

/// 框内点、边中点或可见面标记才被纳入；与绘制共用真实面片代表点。
pub(super) fn in_box(
    mesh: &WorldMesh,
    kind: MeshElementKind,
    camera: GizmoCamera,
    start: Vec2,
    end: Vec2,
    cancel: &AtomicBool,
) -> Result<MeshSelection, String> {
    check_cancel(cancel)?;
    if !start.is_finite() || !end.is_finite() { return Ok(MeshSelection::default()); }
    let min = start.min(end);
    let max = start.max(end);
    let mut selection = MeshSelection::default();
    mesh.visit_while(kind, camera, min, max, |index| {
        if cancel.load(Ordering::Relaxed) { return false; }
        // 点/边先筛投影框再查遮挡；大网格的小框不为框外元素发射射线。
        let in_box = |screen: Vec2| screen.cmpge(min).all() && screen.cmple(max).all();
        let match_selection = if kind == MeshElementKind::Face {
            mesh.visible_representative_checked(kind, index, camera, Some(cancel))
                .and_then(|point| camera.project(point)).is_some_and(in_box)
        } else {
            let point = mesh.center(kind, index);
            camera.project(point).is_some_and(|screen| {
                in_box(screen) && mesh.visible_at(camera, point.as_dvec3(), screen, Some(cancel))
            })
        };
        if match_selection {
            selection.insert(index);
        }
        true
    });
    check_cancel(cancel)?;
    Ok(selection)
}
