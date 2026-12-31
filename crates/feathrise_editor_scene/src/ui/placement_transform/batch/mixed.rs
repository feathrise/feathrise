//! 混合字段只覆盖空闲时的数值和进度显示。聚焦、缓冲、拖动和提交仍全部由公共数字框处理。

use bevy::prelude::*;
use feathrise_editor_ui::{
    ActiveNumericInputScrub, NumericInputDisabled, NumericInputDisplayText, NumericInputEditState,
    NumericInputProgressFill, NumericInputValue, localization::EditorLocale,
};

#[derive(Component)]
pub(crate) struct MixedNumber;

pub(crate) fn install(app: &mut App) {
    app.add_systems(PostUpdate, present.before(bevy::ui::UiSystems::Prepare));
}

fn present(
    locale: Option<Res<EditorLocale>>, scrub: Option<Res<ActiveNumericInputScrub>>,
    mixed: Query<Entity, With<MixedNumber>>, mut removed: RemovedComponents<MixedNumber>,
    fields: Query<(&Children, &NumericInputEditState, &NumericInputValue, Has<NumericInputDisabled>, Has<MixedNumber>)>,
    mut texts: Query<&mut Text, With<NumericInputDisplayText>>,
    mut fills: Query<&mut Node, With<NumericInputProgressFill>>,
    mut dragging: Local<Option<Entity>>,
) {
    let active = scrub.and_then(|scrub| scrub.entity);
    if *dragging != active { *dragging = None; }
    // 只访问混合字段及刚解绑字段的直属子节点，不遍历其他属性。解绑时原控件的 Rebind 负责回填真值。
    for root in mixed.iter().chain(removed.read()) {
        let Ok((children, edit, value, disabled, is_mixed)) = fields.get(root) else { continue; };
        // 单击聚焦和右拖倍率不能泄露种子。数值真正拖动后，即使回到原点也继续显示当前值。
        if active == Some(root) && !disabled && value.0 != edit.previous_value { *dragging = Some(root); }
        // 字符缓冲在提交前不写 NumericInputValue，键入和退格时继续隐藏旧进度。
        let mask_fill = is_mixed && (disabled || *dragging != Some(root));
        let placeholder = mask_fill && (disabled || !edit.editing || !edit.edited);
        for child in children.iter() {
            if let Ok(mut fill) = fills.get_mut(child) {
                let display = if mask_fill { Display::None } else { Display::Flex };
                if fill.display != display { fill.display = display; }
            } else if placeholder && let Ok(mut text) = texts.get_mut(child) {
                let label = locale.as_deref().copied().unwrap_or_default().text("batch.mixed");
                if text.0 != label { text.0 = label.to_owned(); }
            }
        }
    }
}
