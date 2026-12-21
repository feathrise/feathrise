//! 场景右栏为权重工具提供唯一挂载点。
use bevy::{prelude::*, ui::RelativeCursorPosition};
use crate::{components::SceneEditorRightPanelScroll, ui::sidebars::{EditorRightSidebarTab, EditorSidebarTab, SceneEditorSidebarPage}};
use feathrise_editor_weights_model::WeightPanelScenes;
pub(crate) use feathrise_editor_weights_model::host::WeightToolBinding;
#[cfg(any(test, feature = "validation"))]
pub(super) use feathrise_editor_weights_model::components::Action;
#[cfg(feature = "validation")]
pub(super) use feathrise_editor_weights_model::components::Field;

/// 在原右栏页根合成布局，页签身份、滚轮命中和布局子树共用同一个实体。
pub(crate) fn sidebar_page(scenes: &WeightPanelScenes) -> impl Scene + use<> {
    let panel = (scenes.panel)();
    bsn! {
        SceneEditorSidebarPage(EditorSidebarTab::Right(EditorRightSidebarTab::Weights))
        SceneEditorRightPanelScroll RelativeCursorPosition::default() ScrollPosition::default()
        @panel
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::tooltips::{EditorTooltipTarget, TooltipAction};
    use feathrise_editor_core::viewport::ViewportMode;
    use feathrise_editor_scene_model::viewport::ViewportHost;
    use feathrise_editor_ui::viewport_tools::{Tool as ViewportTool, ToolRail};
    use feathrise_editor_weights::test_support::ViewportTools;
    use feathrise_editor_glb_model::weights::Tool;
    use bevy::ui::InteractionDisabled;

    #[test]
    fn weights_borrow_and_release_the_existing_document_tools() {
        use bevy::ecs::system::SystemState;
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default(), bevy::scene::ScenePlugin)).init_asset::<Image>();
        let world = app.world_mut();
        let rail = world.spawn_scene(crate::viewport::modes::mode_tools(ViewportHost::Asset)).unwrap().id();
        let buttons = [ViewportMode::Select, ViewportMode::Edit].map(|mode|
            world.query::<(Entity, &ViewportTool)>().iter(world).find(|(_, tool)| tool.0 == mode).unwrap().0);
        let mut state = SystemState::<(Commands, ViewportTools)>::new(world);
        let mut bind = |world: &mut World, mode, busy| {
            let (mut commands, mut tools) = state.get_mut(world).unwrap();
            tools.bind(&mut commands, Some((ViewportHost::Asset, mode)), busy);
            state.apply(world);
        };
        bind(world, ViewportMode::Select, false);
        assert_eq!(world.query::<&Action>().iter(world).count(), 2);
        assert_eq!(buttons.map(|e| *world.get::<Action>(e).unwrap()), [Action::Mode(Tool::Bone), Action::Edit]);
        assert_eq!(buttons.map(|e| world.get::<EditorTooltipTarget>(e).unwrap().0),
            [TooltipAction::WeightSelect, TooltipAction::WeightEdit]);
        bind(world, ViewportMode::Edit, true);
        assert_eq!(world.get::<ToolRail>(rail).unwrap().weights, Some(ViewportMode::Edit));
        assert!(buttons.iter().all(|&e| world.get::<InteractionDisabled>(e).is_some()));
        // 会话还在，文档已切换。旧的权重绑定和忙态都不能阻止对象工具。
        world.entity_mut(rail).insert(ViewportHost::Scene);
        bind(world, ViewportMode::Edit, true);
        assert!(world.get::<ToolRail>(rail).unwrap().weights.is_none());
        for entity in buttons {
            assert!(world.get::<Action>(entity).is_none() && world.get::<InteractionDisabled>(entity).is_none());
            let mode = world.get::<ViewportTool>(entity).unwrap().0;
            assert_eq!(world.get::<EditorTooltipTarget>(entity).unwrap().0, TooltipAction::ViewportMode(mode));
        }
    }

}
