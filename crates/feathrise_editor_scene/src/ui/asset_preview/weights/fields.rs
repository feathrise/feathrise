//! 共用画布工具栏上的权重参数挂载位置。
use bevy::prelude::*;
use feathrise_editor_weights_model::components::{Field, ParameterToolbar, Slot};

pub(crate) fn parameter_toolbar() -> impl Scene {
    bsn! {
        ParameterToolbar
        Node {
            display: Display::None,
            min_width: px(0),
            height: px(26),
            align_items: AlignItems::Center,
            column_gap: px(6),
            flex_grow: 1.0,
            flex_shrink: 0.0,
        }
        Children [@field_slot(Field::Radius)--@field_slot(Field::Strength)--@field_slot(Field::Amount)]
    }
}

fn field_slot(field: Field) -> impl Scene {
    // 半径和强度作为同一组换行。保留三位半径和 100.00% 的读数空间，
    // 单独输入目标权重时仍为更长的标题留宽。
    let width = px(if field == Field::Amount { 160 } else { 116 });
    bsn! {
        ~{Slot(field)}
        Node {
            display: Display::None,
            height: px(26),
            min_width: width,
            max_width: px(220),
            flex_basis: width,
            flex_grow: 1.0,
            flex_shrink: 0.0,
        }
    }
}
