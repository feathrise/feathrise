//! 工作台只对接世界就绪条件、离开时的观察记忆和现场工具的视图修改。
use super::{components::{ViewportCamera, ViewportCanvas, ViewportHost}, context::Views};
use crate::resources::{SceneEditorState, SceneEditorViewMemory, SceneEditorViewportState, SceneEditorWorldSession};
use bevy::prelude::*;
use feathrise_editor_core::viewport::ViewportControls;
use feathrise_editor_scene_model::viewport::{ViewportHosts, MountViewport};

#[cfg(test)]
pub(crate) use feathrise_editor_viewport_session::testing::{bind_editor_viewport_camera, setup_editor_viewport, sync_editor_viewport_render_size};

pub(crate) fn capture_hosts(
    mut current: ResMut<ViewportHosts>,
    viewport: Option<Res<SceneEditorViewportState>>,
    world: SceneEditorWorldSession,
    editor: Res<SceneEditorState>,
    mut memory: Option<ResMut<SceneEditorViewMemory>>,
    residency: Option<Res<feathrise_scene_core::residency::SceneResidencyActivity>>,
    standalone: Option<Res<crate::standalone::StandaloneEditorMode>>,
) {
    let hosts = ViewportHosts {
        ready: world.ready(),
        retained: residency.as_ref().is_some_and(|state| state.enabled && state.active.is_some()),
        standalone: standalone.is_some(),
    };
    if hosts.release_scene() && let (Some(memory), Some(viewport)) = (memory.as_mut(), viewport.as_deref()) {
        memory.remember(viewport, editor.view, editor.orthographic, editor.shading);
    }
    current.set_if_neq(hosts);
}

pub(crate) fn install(app: &mut App) {
    #[cfg(test)]
    if !app.is_plugin_added::<feathrise_editor_viewport_session::ViewportSessionPlugin>() {
        app.add_plugins(feathrise_editor_viewport_session::ViewportSessionPlugin);
    }
    app.init_resource::<super::navigation::ViewportNavigationState>()
        .add_systems(Update, capture_hosts.before(MountViewport)
            .in_set(crate::SceneEditorSystemSet::Tasks))
        .add_systems(Update, super::navigation::control_editor_viewport
            .after(crate::ui::asset_preview::AssetTabMenuInputSet)
            .after(crate::ui::asset_preview::AssetPreviewInputSet)
            .after(feathrise_editor_ui::animation_timeline::TimelineViewInputSet::Input)
            .after(crate::scene_browser::handle_scene_browser_input)
            .before(crate::ui::numeric_scrub_mouse_guard::update_scene_editor_numeric_scrub_mouse_guard)
            .in_set(crate::SceneEditorSystemSet::Input))
        .add_systems(Update, sync_viewport_cameras
            .after(crate::game_authoring::AssetPreviewLoading)
            .after(super::framing::apply_viewport_framing)
            .before(super::systems::sync_editor_viewport_camera)
            .in_set(crate::SceneEditorSystemSet::Cursor));
}

/// 场景和 GLB 均由这一系统应用公共快照，不再有第二个模型相机写入方。
pub(crate) fn sync_viewport_cameras(
    controls: Res<ViewportControls>,
    mut views: Views,
    canvases: Query<(&ViewportCanvas, &ComputedNode)>,
    mut cameras: Query<(&mut Transform, &mut Projection), With<ViewportCamera>>,
) {
    for (canvas, node) in &canvases {
        if node.is_empty() {
            continue;
        }
        let host = canvas.0;
        let Some(camera) = views.camera(host) else {
            continue;
        };
        let Some(mut view) = views.view(host) else {
            continue;
        };
        if host == ViewportHost::Asset {
            view.render_size = node.size().as_uvec2();
            let Some(bounds) = views
                .preview
                .as_ref()
                .and_then(|preview| preview.model_bounds)
            else {
                continue;
            };
            let center = bounds.minimum.midpoint(bounds.maximum);
            let half = (bounds.maximum - bounds.minimum).abs() * 0.5;
            view.set_bounds(center, half);
            if views
                .navigation
                .as_ref()
                .is_some_and(|navigation| !navigation.framed)
            {
                view.frame(center, half, node.size().as_uvec2());
                if let Some(navigation) = views.navigation.as_mut() {
                    navigation.framed = true;
                }
            }
        }
        if let Ok((transform, projection)) = cameras.get_mut(camera) {
            (controls.project)(view, node.size(), transform, projection);
        }
        views.set_view(host, view);
    }
}
