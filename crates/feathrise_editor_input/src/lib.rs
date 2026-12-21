//! 编辑器输入归属、焦点仲裁与命令资格。场景和宿主只采样实际业务状态。

pub mod availability;
pub mod keyboard;
pub mod pointer;
pub mod text;

use bevy::{input_focus::InputFocus, prelude::*, window::Ime};
use feathrise_editor_core::EditorTextInputGuard;

/// 工程窗口和空工作台共用一个组合输入游标，先于各领域读取快捷键。
pub struct EditorInputPlugin;

impl Plugin for EditorInputPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<EditorTextInputGuard>()
            .init_resource::<InputFocus>()
            .add_message::<Ime>()
            .add_systems(PreUpdate, text::collect_ime_guard.after(bevy::input::InputSystems));
    }
}
