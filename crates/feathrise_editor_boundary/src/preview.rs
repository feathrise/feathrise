//! 视口只保留一个辅助面池与一个裁剪任务，正在编辑的墙优先于后台筛选结果。

mod cache;
mod faces;

use bevy::prelude::*;
use feathrise_editor_scene_model::{
    boundary::{BoundaryFrame, BoundaryPreview, BoundaryShape},
    viewport::plane_pointer::SceneEditorBrushGizmos,
};

pub(super) fn renderer() -> BoundaryPreview {
    let mut pool = faces::Pool::default();
    let mut cache = cache::PreviewCache::default();
    BoundaryPreview(Box::new(move |frame, output| {
        let mut faces = faces::Faces { output, pool: &mut pool };
        faces.begin();
        draw(frame, &mut cache, &mut faces);
        faces.end();
    }))
}

fn draw(frame: BoundaryFrame<'_>, cache: &mut cache::PreviewCache, faces: &mut faces::Faces) {
    let BoundaryFrame {
        document, revision, viewport, sketch, cursor_segment, show_all, selected, hovered,
        moving, pose, outline,
    } = frame;
    outline.clear();
    // 草稿使用正式墙的面材质，临时描线提示落点和墙高。
    if let Some(sketch) = sketch
        && let Some(&last) = sketch.points.last()
    {
        let tint = Color::srgb(1.0, 0.74, 0.20);
        let shape = BoundaryShape::from(sketch);
        faces.output.gizmos.sphere(Vec3::new(last[0], shape.top, last[1]), 0.28, tint);
        let segments = sketch.points.windows(2).rev().take(256).map(|pair| (pair[0], pair[1]));
        for (start, end) in cursor_segment.into_iter().chain(segments) {
            let _ = faces.segment(start, end, shape);
            draw_wall_outline(&mut faces.output.gizmos, start, end, shape, tint);
        }
    }
    let Some(document) = document else {
        cache.invalidate();
        return; // 专用静态场景没有数据驱动边界。
    };
    // 点边面操作中的选中墙先占用绘制池；后台裁剪还在计算时仍能连续绘制。
    let editing = selected.filter(|_| moving.is_some_and(|(mesh, pose)|
        faces.moving_surface(mesh.clone(), *pose).is_some()));
    let preferred = selected.or(hovered);
    let center = viewport
        .as_deref()
        .map_or(Vec2::ZERO, |view| view.center.xz());
    let radius = viewport.as_deref().map_or(10_000.0, |view| {
        view.extent * 4.0 * (view.render_size.x as f32 / view.render_size.y.max(1) as f32).max(1.0)
    }); // 保守包含当前轨道视野，后台剔除远处墙段。
    cache.update(
        document,
        revision,
        center,
        radius,
        preferred,
    );

    for (&path_index, segments) in cache.paths() {
        if editing == Some(path_index) || (!show_all && selected != Some(path_index)) { continue; }
        let Some(path) = document.paths.get(path_index).filter(|path| path.visible) else {
            continue;
        };

        let outlined = selected == Some(path_index);
        let pose = pose(path_index, path);
        if let Some(surface) = &path.surface {
            let transform = pose.map_or_else(|| surface.transform(), |pose| pose.surface_transform(surface));
            let face = faces.surface(&surface.geometry, transform);
            if outlined { outline.extend(face); }
            continue;
        }
        let shape = pose.map_or_else(|| BoundaryShape::from(path), |pose| pose.shape(path));
        for &segment in segments {
            let Some(&start) = path.points.get(segment) else { continue; };
            let Some(&end) = path.points.get((segment + 1) % path.points.len()) else { continue; };
            let (a, b) = pose.map_or((start, end), |pose| (pose.point(start), pose.point(end)));
            let face = faces.segment(a, b, shape);
            if outlined { outline.extend(face); }
        }
    }
}

/// 标出绘制中的墙高和端点，正式墙由公共对象与网格元素选择绘制高亮。
fn draw_wall_outline(gizmos: &mut Gizmos<SceneEditorBrushGizmos>, a: [f32;2], b: [f32;2], wall: BoundaryShape, color: Color) {
    let top = |point: [f32;2]| Vec3::new(point[0],wall.top,point[1]);
    let a = top(a);
    let b = top(b);
    gizmos.line(a, b, color);
    gizmos.line(a.with_y(wall.bottom), b.with_y(wall.bottom), color);
    gizmos.line(a, a.with_y(wall.bottom), color);
    gizmos.line(b, b.with_y(wall.bottom), color);
}
