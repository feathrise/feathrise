//! 工作台的共享状态、组件及业务插件创建菜单和模态所需的公共工厂。

pub mod buttons;
mod components;
pub mod constants;
pub mod management_dialogs;
mod messages;
mod resources;
mod types;

pub use components::*;
pub use constants::STATUS_BAR_HEIGHT;
pub use messages::WorkbenchIntent;
pub use resources::*;
pub use types::*;

use bevy::{ecs::system::SystemParam, prelude::*, ui::RelativeCursorPosition, window::PrimaryWindow};

/// 只检查宿主登记的固定面板根，重叠时以实际绘制层级决定滚轮归属。
#[derive(SystemParam)]
pub struct WorkbenchFloatingPanels<'w, 's> {
    panels: Query<'w, 's,
        (Entity, &'static RelativeCursorPosition, &'static ComputedNode, &'static InheritedVisibility, &'static GlobalZIndex, Option<&'static ZIndex>),
        Or<(With<WorkbenchFloatingPanel>, With<StatusPopup>, With<ContextHelpPopup>)>,
    >,
    windows: Query<'w, 's, &'static Window, With<PrimaryWindow>>,
}

impl WorkbenchFloatingPanels<'_, '_> {
    pub fn hovered(&self) -> Option<Entity> {
        if self.windows.single().is_ok_and(|window| !window.focused) { return None; }
        // 以已完成布局的画面为准，关闭指令发出后，同帧滚轮仍留给原面板。
        self.panels.iter()
            .filter(|(_, cursor, node, visible, _, _)| visible.get() && !node.is_empty() && cursor.cursor_over())
            .max_by_key(|(_, _, _, _, layer, order)| (layer.0, order.map_or(0, |order| order.0)))
            .map(|(entity, _, _, _, _, _)| entity)
    }
}
