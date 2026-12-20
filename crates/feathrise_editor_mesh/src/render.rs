//! 画笔、选区线框、形态偏移与固定像素的点标记只使用一份已核验的当帧几何。
use bevy::prelude::*;
use feathrise_editor_animation_model::gizmo::{presentation::AuthorToolGizmos, resources::Foreground};
use feathrise_editor_mesh_model::overlay::{Overlay, VertexWireSample};

pub(super) fn draw(frame: Overlay<'_>, mut gizmos: Gizmos<AuthorToolGizmos>, foreground: &mut Foreground) {
    let Overlay { camera, vertices, visible, selected, selected_elements,
        element_hover, morph_offset, mut wire } = frame;
    let depth_bias = gizmos.config.depth_bias;
    let dim = Color::srgb(0.20, 0.24, 0.29);
    let hovered = Color::srgb(1.0, 0.81, 0.36);
    for &([a, b], chosen, hover) in &visible.edges {
        let color = if chosen { selected } else if hover { hovered } else { dim };
        if chosen && let Some(delta) = morph_offset {
            for point in [vertices[a], vertices[b]] {
                gizmos.line(point, point + delta, selected);
            }
            gizmos.line(vertices[a] + delta, vertices[b] + delta, Color::WHITE);
        }
        gizmos.line(vertices[a], vertices[b], color);
        if VertexWireSample::ENABLED && let Some(sample) = wire.as_deref_mut() { sample.edge(vertices, [a, b]); }
    }
    if !visible.points.is_empty() {
        let mut canvas = foreground.canvas(camera.size * camera.inverse_scale);
        for &index in &visible.points {
            let point = vertices[index];
            let chosen = selected_elements.contains(index);
            if chosen && let Some(delta) = morph_offset {
                gizmos.line(point, point + delta, Color::WHITE);
            }
            let hover = element_hover == Some(index);
            // 固定像素圆点不随缩放变细；深色圆心与浅色描边在网格和明暗底色上都可辨认。
            let (color, rim, mut radius) = if chosen {
                (selected, 0.008, 4.5)
            } else if hover {
                (hovered, 0.008, 4.5)
            } else {
                (Color::srgb_u8(20, 22, 24), 0.40, 3.5)
            };
            if hover { radius += 0.75; }
            canvas.point_marker(camera, point, radius, color, rim, depth_bias);
        }
    }
}

pub(super) fn brush(foreground: &mut Foreground, size: Vec2, cursor: Vec2, radius: f32, ink: Color, previous: Option<Vec2>) {
    let mut canvas = foreground.canvas(size);
    let center = cursor * size;
    if let Some(previous) = previous {
        canvas.line(previous * size, center, radius * 2., ink.with_alpha(0.45));
    }
    let mut a = center + Vec2::X * radius;
    for index in 1..=64 {
        let b = center + Vec2::from_angle(std::f32::consts::TAU * index as f32 / 64.0) * radius;
        canvas.line(a, b, 3.0, Color::BLACK);
        canvas.line(a, b, 1.0, ink);
        a = b;
    }
    for axis in [Vec2::X, Vec2::Y] {
        canvas.line(center - axis * 3.0, center + axis * 3.0, 1.5, Color::WHITE);
    }
}
