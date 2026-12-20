//! 原生 Rust 界面与旧 BSN 文档共用控件树、画布、交互预览和后台编辑。
mod canvas;
mod components;
mod edit;
mod fields;
mod input;
mod view;

use bevy::prelude::*;
use feathrise_editor_documents_model::ui_layout::{LayoutEditor, LayoutHeader, LayoutInput, LayoutSystems, UiLayouts};
use feathrise_ui_bsn::UiLayoutAction;

pub(super) const EDITOR: LayoutEditor = LayoutEditor { install, edit: edit::prepare };

/// 宿主负责声明输入、任务和呈现的相对顺序，控件只在独立工作台挂载一次。
fn install(app: &mut App) {
    app.init_resource::<UiLayouts>()
        .init_resource::<LayoutInput>()
        .init_resource::<LayoutHeader>()
        .add_message::<UiLayoutAction>()
        .add_systems(Update, (input::buttons, canvas::input).chain().in_set(LayoutSystems::Input))
        .add_systems(Update, (view::mount, view::present).chain().in_set(LayoutSystems::Display))
        .add_systems(PostUpdate, view::fit_canvas.before(bevy::ui::UiSystems::Layout));
}
