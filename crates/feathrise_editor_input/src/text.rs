//! 官方字段的选区、候选保护和主窗口输入法仲裁。各业务只提供可编辑性。

use bevy::{ecs::system::SystemParam, input_focus::InputFocus, prelude::*, window::{Ime, PrimaryWindow}};
use feathrise_editor_core::{EditorTextInput, EditorTextInputGuard};
use feathrise_editor_ui::ActiveNumericInput;

#[derive(SystemParam)]
pub struct ImeTarget<'w, 's> {
    numeric: Res<'w, ActiveNumericInput>,
    focus: Res<'w, InputFocus>,
    inputs: Query<'w, 's, (), (With<EditorTextInput>, With<bevy::text::EditableText>)>,
    windows: Query<'w, 's, &'static mut Window, With<PrimaryWindow>>,
}

impl ImeTarget<'_, '_> {
    /// 业务焦点全部更新后，只有当前真正聚焦的官方文本框可以打开候选窗口。
    pub fn sync(&mut self, editable: bool) {
        let enabled = editable && self.numeric.entity.is_none()
            && self.focus.get().is_some_and(|entity| self.inputs.contains(entity));
        set_ime_enabled(&mut self.windows, enabled);
    }
}

pub fn set_ime_enabled(
    windows: &mut Query<&mut Window, With<PrimaryWindow>>,
    enabled: bool,
) {
    let Ok(mut window) = windows.single_mut() else {
        return;
    };
    // 候选位置由官方 EditableText 布局按文字光标更新，不能用鼠标位置覆盖。
    if window.ime_enabled != enabled {
        window.ime_enabled = enabled; // 最终仲裁每帧运行，但稳定焦点不反复标记Window变化。
    }
}

pub fn style_fields(
    mut commands: Commands,
    fields: Query<Entity, (Added<EditorTextInput>, With<bevy::text::EditableText>)>,
) {
    // 仅处理新建字段，稳定帧不扫描或重写界面。
    use feathrise_editor_ui::colors; // 沿用主菜单已验证的水墨铜金视觉令牌。
    for entity in &fields {
        // 新建表单字段数量由当前活动分区决定。
        commands.entity(entity).insert(bevy::text::TextCursorStyle {
            // 官方控件需要显式光标样式才能统一绘制选区。
            color: colors::TEXT_ACCENT, // 铜金光标保持现有姓名框视觉。
            selection_color: colors::SELECT_BG_HOVER, // 聚焦选区沿用原界面选择色。
            unfocused_selection_color: colors::SELECT_BG, // 失焦选区使用弱选择底色。
            selection_radius: 0.0,
            selected_text_color: Some(colors::TEXT_PRIMARY), // 选中文字仍使用米白主文字色。
        }); // 不改字体、文字内容或业务状态。
    } // 每个实体只在首次加入时设置一次。
} // 官方布局继续负责真实光标尺寸与滚动。

pub fn collect_ime_guard(
    // 在 Update 业务系统前记录本帧是否有候选事件。
    mut events: MessageReader<Ime>, // 独立只读消息游标不影响官方输入插件。
    mut guard: ResMut<EditorTextInputGuard>, // 每帧重新计算，候选结束后自然恢复快捷键。
    focus: Res<bevy::input_focus::InputFocus>, // 候选跨帧停留期间也必须保护保存按钮。
    inputs: Query<&bevy::text::EditableText>, // 查询当前官方预编辑状态，不保存候选副本。
) {
    // 官方插件仍独占预编辑、提交、选区与剪贴板处理。
    guard.block_shortcuts = events.read().any(|event| {
        // 本帧存在任意组合事件就保护业务快捷键。
        matches!(
            event,
            Ime::Preedit { .. } | Ime::Commit { .. } | Ime::Disabled { .. }
        ) // 包括取消与提交的末帧。
    }); // 输入法启用通知本身不阻止普通操作。
    events.clear(); // any 短路后仍推进全部消息，不能把旧事件带到下一帧。
    guard.block_shortcuts |= focus
        .get()
        .and_then(|entity| inputs.get(entity).ok())
        .is_some_and(|text| text.is_composing()); // 没有新IME事件时仍保护正在选择的候选。
} // 完成输入法与表单快捷键边界。
