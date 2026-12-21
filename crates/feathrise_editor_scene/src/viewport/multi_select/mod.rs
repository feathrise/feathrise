//! 文档视口对象选择。手势、框选和呈现共用，场景摆放与 GLB 树分别持有已发布的选集。

mod capture;
mod input;
mod ownership;
mod presentation;
mod resources;
#[cfg(test)]
mod source_frame_tests;
pub(crate) use input::{advance_multi_selection, handle_multi_select_pointer};
pub(crate) use input::{box_filter, publish_primary};
pub(crate) use ownership::sync_multi_selection_ownership;
pub(crate) use feathrise_editor_scene_model::selection::multi::{MultiSelectionBadge, MultiSelectionRectangle};
pub(crate) use presentation::{draw_multi_selection, sync_multi_selection_ui};
pub(crate) use resources::{PlacementSelectionSet, SelectedMember};
pub(crate) use feathrise_editor_scene_model::selection::multi::MAX_SELECTED;
pub(super) const REFRESH_BUDGET: usize = 16; // 结构或作者换代时局部复核已选集合，不扫描场景。

/// 直接驱动一个输入帧的场景夹具也使用正式文档画布；各测试自行决定何时推进后台选集。
#[cfg(test)]
pub(crate) fn selection_pointer(app: &mut bevy::prelude::App, node: bevy::prelude::Entity, point: bevy::prelude::Vec2) {
    use bevy::{ecs::system::RunSystemOnce, prelude::*, ui::RelativeCursorPosition};
    if app.world().get::<super::components::DocumentCanvas>(node).is_none() {
        crate::authoring::test_support::attach_scene_viewport_navigation(app, node);
    }
    let world = app.world_mut();
    world.run_system_once(super::instances::sync_viewport_cameras).unwrap();
    world.get_mut::<RelativeCursorPosition>(node).unwrap().normalized = Some(point);
    world.run_system_once(handle_multi_select_pointer).unwrap();
    world.resource_mut::<ButtonInput<MouseButton>>().clear();
    world.resource_mut::<ButtonInput<KeyCode>>().clear();
}
