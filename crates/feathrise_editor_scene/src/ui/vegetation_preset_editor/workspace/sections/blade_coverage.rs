//! 当前草本档位的平面范围与径向剖面，全部以草稿的世界米数计算。

use bevy::prelude::*;
use feathrise_scene_content::BladePresetLod;

use super::super::widgets::{spawn_readonly, spawn_row, text_font};
use crate::ui::theme as colors;

const COVERAGE: Color = Color::srgb(0.67, 0.83, 0.48);
const FADE: Color = Color::srgb(0.40, 0.59, 0.34);
const WINDOW: Color = Color::srgb(0.49, 0.70, 0.70);
const PLOT: Color = Color::srgb(0.09, 0.13, 0.11);

struct Range {
    inner: f32,
    outer: f32,
    inner_end: f32,
    outer_start: f32,
    half_window: f32,
    limit: f32,
}

impl Range {
    fn new(lod: &BladePresetLod) -> Option<Self> {
        let inner = lod.inner_radius;
        let outer = lod.outer_radius;
        let half_window = lod.patch_extent() / 2.0;
        if ![inner, outer, half_window, lod.inner_fade_width, lod.outer_fade_width]
            .iter().all(|value| value.is_finite() && *value >= 0.0)
            || inner >= outer || half_window == 0.0
        {
            return None;
        }
        Some(Self {
            inner, outer, half_window,
            inner_end: if inner > 0.0 { (inner + lod.inner_fade_width).min(outer) } else { 0.0 },
            outer_start: (outer - lod.outer_fade_width).max(inner),
            limit: outer.max(half_window),
        })
    }

    fn percent(&self, distance: f32) -> f32 { distance / self.limit * 100.0 }
}

pub(super) fn meters(distance: f32) -> String {
    let value = format!("{distance:.2}");
    format!("{} m", value.trim_end_matches('0').trim_end_matches('.'))
}

pub(super) fn interval(lod: &BladePresetLod) -> String {
    format!("{} – {}", meters(lod.inner_radius).trim_end_matches(" m"), meters(lod.outer_radius))
}

/// 等比例的俯视图。圆用半径，候选方窗用一半边长参加同一归一化。
pub(super) fn spawn(parent: &mut ChildSpawnerCommands, font: &Handle<Font>, lod: &BladePresetLod) {
    let Some(range) = Range::new(lod) else {
        spawn_readonly(parent, font, "校正半径、淡变与格距后可查看覆盖范围", "");
        return;
    };
    parent.spawn((
        Node {
            width: Val::Percent(100.0), max_width: Val::Px(340.0), aspect_ratio: Some(1.0),
            align_self: AlignSelf::Center, flex_shrink: 0.0, border: UiRect::all(Val::Px(1.0)),
            border_radius: BorderRadius::all(Val::Px(4.0)), ..default()
        },
        BackgroundColor(PLOT), BorderColor::all(colors::COPPER_BORDER_WEAK),
    )).with_children(|plot| {
        let guide = BackgroundColor(Color::srgba(0.58, 0.72, 0.61, 0.14));
        plot.spawn((Node { position_type: PositionType::Absolute, top: Val::Percent(50.0), left: Val::Percent(4.0), width: Val::Percent(92.0), height: Val::Px(1.0), ..default() }, guide));
        plot.spawn((Node { position_type: PositionType::Absolute, top: Val::Percent(4.0), left: Val::Percent(50.0), width: Val::Px(1.0), height: Val::Percent(92.0), ..default() }, guide));
        let mut ring = |radius, edge, fill, circle| {
            let size = range.percent(radius) * 0.85; // 同一尺度，最大图形在画面中留有边距。
            if size > 0.0 {
                let inset = Val::Percent((100.0 - size) * 0.5);
                plot.spawn((
                    Node { position_type: PositionType::Absolute, top: inset, left: inset,
                        width: Val::Percent(size), height: Val::Percent(size), border: UiRect::all(Val::Px(1.0)),
                        border_radius: BorderRadius::all(Val::Px(if circle { 1000.0 } else { 0.0 })), ..default() },
                    BorderColor::all(edge), BackgroundColor(fill),
                ));
            }
        };
        ring(range.outer, COVERAGE, Color::srgba(0.47, 0.72, 0.33, 0.17), true);
        ring(range.inner, COVERAGE, PLOT, true);
        if range.inner_end > range.inner && range.inner_end < range.outer {
            ring(range.inner_end, FADE, Color::NONE, true);
        }
        if range.outer_start > range.inner && range.outer_start < range.outer {
            ring(range.outer_start, FADE, Color::NONE, true);
        }
        ring(range.half_window, WINDOW, Color::NONE, false);
    });
    spawn_row(parent, |row| {
        for (color, label) in [
            (COVERAGE, format!("覆盖半径 {}", interval(lod))),
            (FADE, format!("淡变宽度 {} / {}", meters(lod.inner_fade_width), meters(lod.outer_fade_width))),
            (WINDOW, format!("方窗边长 {}", meters(lod.patch_extent()))),
        ] {
            row.spawn((Text::new(label), text_font(font, 11.0), TextColor(color)));
        }
    });
}

pub(super) fn spawn_profile(parent: &mut ChildSpawnerCommands, font: &Handle<Font>, lod: &BladePresetLod) {
    let Some(range) = Range::new(lod) else { return; };
    spawn_readonly(parent, font, "径向覆盖区间", &interval(lod));
    parent.spawn((Node { width: Val::Percent(100.0), height: Val::Px(7.0), ..default() }, BackgroundColor(PLOT)))
        .with_children(|bar| {
            let mut band = |start, end, color| {
                if start < end {
                    bar.spawn((Node {
                        position_type: PositionType::Absolute, left: Val::Percent(range.percent(start)),
                        width: Val::Percent(range.percent(end - start)), height: Val::Percent(100.0), ..default()
                    }, BackgroundColor(color)));
                }
            };
            band(range.inner, range.outer, FADE);
            band(range.inner_end, range.outer_start, COVERAGE);
        });
    parent.spawn(Node { width: Val::Percent(100.0), justify_content: JustifyContent::SpaceBetween, ..default() })
        .with_children(|axis| {
            for label in ["0 m".to_owned(), meters(range.limit)] {
                axis.spawn((Text::new(label), text_font(font, 10.0), TextColor(colors::TEXT_MUTED)));
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blade_ring_and_square_are_drawn_on_the_same_scale() {
        let lod = BladePresetLod {
            name: "Near".into(), level: 0, mesh_path: String::new(), grid_side: 1345,
            spacing: 0.0875, inner_radius: 0.0, outer_radius: 46.0,
            inner_fade_width: 0.0, outer_fade_width: 10.0, seed: 0, snap_cells: 2,
        };
        let range = Range::new(&lod).unwrap();
        assert_eq!(meters(lod.patch_extent()), "117.6 m");
        assert_eq!(interval(&lod), "0 – 46 m");
        assert_eq!(range.percent(range.half_window), 100.0);
        assert!((range.percent(range.outer) - 100.0 * 92.0 / 117.6).abs() < 0.001);
        assert_eq!(range.outer_start, 36.0);
        assert!(Range::new(&BladePresetLod { outer_radius: 0.0, ..lod }).is_none());
    }
}
