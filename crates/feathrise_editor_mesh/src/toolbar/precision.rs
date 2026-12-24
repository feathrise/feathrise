//! 数值面板挂载在三种入口共用的工具栏，输入与拖动统一使用编辑器数值控件。
use super::*;
use feathrise_editor_mesh_model::precision::{Action, Mode, Pivot};
use feathrise_editor_ui::{NumericInputScrubConfig, NumericScrubFieldOptions, NumericValue,
    exact_float_input_spec, spawn_numeric_scrub_field};

pub(super) fn spawn(bar: &mut ChildSpawnerCommands, font: &Handle<Font>, row: &Node) {
    let add = |parent: &mut ChildSpawnerCommands, label, action, width| {
        button(parent, font, label, MeshEditAction::Precision(action), width, true, false)
    };
    bar.spawn((MeshEditInfo::PrecisionControls, Node { display: Display::None, ..row.clone() })).with_children(|panel| {
        panel.spawn(row.clone()).with_children(|modes| {
            for (label, mode) in [("平移 (m)", Mode::Translate), ("旋转 (°)", Mode::Rotate),
                ("缩放 (×)", Mode::Scale), ("坐标 (m)", Mode::Coordinates)] {
                add(modes, label, Action::Mode(mode), 72.);
            }
            add(modes, "重置数值", Action::Reset, 75.);
        });
        panel.spawn(row.clone()).with_children(|inputs| {
            for (axis, label) in ["X", "Y", "Z"].into_iter().enumerate() {
                let spec = exact_float_input_spec().with_step_buttons(false).with_live_update(false)
                    .with_replace_on_first_key(true);
                let mut options = NumericScrubFieldOptions::new(label, "", NumericValue::F32(0.), spec,
                    NumericInputScrubConfig::linear(0.01, 0.001, f32::MIN, f32::MAX, 1.));
                options.style.width = 106.;
                options.style.height = 25.;
                spawn_numeric_scrub_field(inputs, PrecisionAxis(axis), font.clone(), options);
            }
            add(inputs, "应用变换", Action::Apply, 92.);
        });
        let style = TextFont { font: font.clone().into(), font_size: 12.0.into(), ..default() };
        panel.spawn(row.clone()).with_children(|pivots| {
            pivots.spawn((editor_label("枢轴"), style.clone(), TextColor(colors::TEXT_MUTED), Pickable::IGNORE));
            for (label, pivot) in [("选区中心", Pivot::Selection), ("对象原点", Pivot::Object),
                ("世界原点", Pivot::World), ("自定枢轴", Pivot::Custom)] {
                add(pivots, label, Action::Pivot(pivot), 76.);
            }
        });
        panel.spawn((MeshEditInfo::PrecisionPosition, Text::default(), style, TextColor(colors::TEXT_ACCENT),
            Pickable::IGNORE, Node { width: percent(100), ..default() }));
        for (label, action) in [("读取选区", Action::ReadSelection), ("读取原点", Action::ReadObject),
            ("选区为原点", Action::OriginSelection), ("坐标为原点", Action::OriginCoordinates)] {
            add(panel, label, action, 91.);
        }
    });
}
