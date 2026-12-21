//! 把私有作者弹窗和文档切换投影为宿主可读取的状态。视口几何由独立插件在布局后统一采集。

use crate::resources::*;
use feathrise_editor_scene_model::standalone::{SceneHostInput, ViewportProjectionSet};
use feathrise_editor_core::PresetWorkspaceState;
use crate::ui::{
    asset_preview::{AssetPreviewWorkspace, gltf_tree},
    vegetation_preset_editor::activate_scene_tab,
};
use crate::workbench::WorkbenchHostPageState;
use bevy::prelude::*;

/// 固定的中央 GLB 标签始终使用作者画布，即使地图保留了工程 3D 模式。
pub fn central_glb_active(
    editor: Option<&SceneEditorState>,
    workspace: Option<&PresetWorkspaceState>,
    media: Option<&AssetPreviewWorkspace>,
    host_page: Option<&WorkbenchHostPageState>,
) -> bool {
    editor.is_some_and(|editor| editor.open)
        && !host_page.is_some_and(|page| page.active)
        && workspace.zip(media).is_some_and(|(workspace, media)| {
            gltf_tree::central_glb(media, workspace.active_tab).is_some()
        })
}

/// 工程 3D 按钮返回现有场景标签，媒体标签和导航按原工作区规则留存。
pub fn return_from_central_glb(world: &mut World) {
    if central_glb_active(
        world.get_resource(),
        world.get_resource(),
        world.get_resource(),
        world.get_resource(),
    ) {
        let _ = world.run_system_cached(activate_scene_tab);
    }
}

pub(crate) fn install(app: &mut App) {
    app.add_systems(PostUpdate, publish_modal.before(ViewportProjectionSet));
}

/// 模式切换当帧读取真实事务标记，不能使用上一帧几何投影放行保存或切换场景。
pub fn switch_pending(world: &World) -> bool {
    world
        .get_resource::<SceneEditorState>()
        .is_some_and(|editor| {
            editor.save_requested
                || editor.scene_transition_in_progress
                || editor.pending_scene_transition.is_some()
                || editor.unsaved_changes_confirmation_open()
        })
}

fn publish_modal(
    mut scene: ResMut<SceneHostInput>,
    editor: Option<Res<SceneEditorState>>,
    browser: Option<Res<SceneBrowserState>>,
    deletion: Option<Res<SceneDeletionTask>>,
    terrain: Option<Res<crate::authoring::TerrainExternalChangeState>>,
    menus: (
        Option<Res<crate::ui::asset_context_menu::AssetContextMenuState>>,
        Option<Res<crate::ui::scene_context_menu::SceneContextMenuState>>,
        Option<Res<crate::ui::scene_sidebar::SceneDirectoryMenuState>>,
        Option<Res<crate::ui::asset_preview::AssetTabMenuState>>,
        Option<Res<crate::ui::project_browser::ProjectBrowserPopup>>,
    ),
    settings: Option<Res<SceneEditorSettingsState>>,
) {
    // 原生子窗始终叠在 GPU 图层上。只有管理模态整窗让出，单帧拾取抑制仍显示游戏画面。
    scene.viewport_modal = menus.0.as_ref().is_some_and(|state| state.owns_mouse())
        || menus.1.as_ref().is_some_and(|state| state.owns_mouse())
        || menus.2.as_ref().is_some_and(|state| state.owns_mouse())
        || menus.3.as_ref().is_some_and(|state| state.owns_mouse())
        || menus.4.as_ref().is_some_and(|state| state.owns_mouse())
        || settings
            .as_ref()
            .is_some_and(|state| state.open || state.owns_mouse_this_frame)
        || browser
            .as_ref()
            .is_some_and(|browser| browser.dialog.is_some())
        || deletion
            .as_ref()
            .is_some_and(|deletion| deletion.confirmation.is_some())
        || terrain.as_ref().is_some_and(|terrain| terrain.modal_open())
        || editor.as_ref().is_none_or(|editor| {
            !editor.open
                || editor.new_scene_dialog_open
                || editor.unsaved_changes_confirmation_open()
                || editor.scene_transition_in_progress
        });
}

#[cfg(test)]
#[path = "viewport_overlay_tests.rs"]
mod overlay_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use feathrise_editor_embedded_preview::{install_play, viewport_projection::ViewportHostProjection};

    #[test]
    fn dirty_scene_switch_confirmation_owns_the_child_surface_until_dismissed() {
        let mut app = App::new();
        app.insert_resource(SceneEditorState {
            open: true,
            scene_switch_confirmation: Some(crate::types::SceneSwitchConfirmation {
                source_scene_id: None,
                source_revision: 1,
                global_revision: 0,
                target_scene_id: feathrise_scene_content::SceneId("MAP-switch".into()),
                target_display_name: "目标场景".into(),
                diagnostic: None,
                stage: crate::types::SceneSwitchStage::Choosing,
            }),
            ..default()
        });
        install(&mut app);
        install_play(&mut app);
        app.update();
        assert!(switch_pending(app.world()));
        assert!(app.world().resource::<ViewportHostProjection>().obscured);
        app.world_mut()
            .resource_mut::<SceneEditorState>()
            .scene_switch_confirmation = None;
        app.update();
        assert!(!switch_pending(app.world()));
        assert!(!app.world().resource::<ViewportHostProjection>().obscured);
    }

    #[test]
    fn author_gesture_keeps_game_visible_but_dialog_close_waits_for_silent_mouse_frame() {
        let mut app = App::new();
        app.insert_resource(SceneEditorState {
            open: true,
            ..default()
        })
        .init_resource::<SceneEditorSettingsState>()
        .init_resource::<SceneEditorNumericScrubMouseGuard>()
        .init_resource::<ButtonInput<MouseButton>>();
        install(&mut app);
        install_play(&mut app);
        app.world_mut()
            .resource_mut::<SceneEditorNumericScrubMouseGuard>()
            .advance(true, true, false);
        app.update();
        assert!(
            !app.world().resource::<ViewportHostProjection>().obscured,
            "手柄/刷子拥有鼠标不等于UI遮挡"
        );
        app.world_mut()
            .resource_mut::<SceneEditorSettingsState>()
            .open = true;
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Left);
        app.update();
        assert!(app.world().resource::<ViewportHostProjection>().obscured);
        app.world_mut()
            .resource_mut::<SceneEditorSettingsState>()
            .open = false;
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .release(MouseButton::Left);
        app.update();
        assert!(app.world().resource::<ViewportHostProjection>().obscured);
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .clear();
        app.update();
        assert!(!app.world().resource::<ViewportHostProjection>().obscured);
    }
}
