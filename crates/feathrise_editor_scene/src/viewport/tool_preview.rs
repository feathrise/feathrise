//! 作者工具当帧语义投影；输入、选择解析和编辑历史继续由原工具拥有。

pub(crate) mod foreground;

use super::{components::ViewportHost, context::{ActiveDocument, ViewportPointer}};
use bevy::{camera::visibility::RenderLayers, gizmos::config::{GizmoConfigGroup, GizmoConfigStore}, prelude::*};
pub(crate) use feathrise_editor_animation_model::gizmo::{
    presentation::AuthorToolGizmos, resources::{AuthorToolFrame, ToolRenderer},
};
use feathrise_editor_animation_model::gizmo::{
    presentation::{AuthorSpatialToolGizmos, AuthorTransformGizmos},
};

#[cfg(feature = "validation")]
pub(crate) fn line_count<T: GizmoConfigGroup>(world: &World) -> Option<usize> {
    use bevy::gizmos::{GizmoAsset, GizmoHandles};
    let handle = world.get_resource::<GizmoHandles>()?.handles()
        .get(&std::any::TypeId::of::<T>())?.as_ref()?;
    let mesh = world.get_resource::<Assets<GizmoAsset>>()?.get(handle)?;
    Some(mesh.buffer().buffer().list_positions.len() / 2)
}

pub(crate) fn install(app: &mut App) {
    app.init_resource::<AuthorToolFrame>()
        .init_gizmo_group::<AuthorToolGizmos>()
        .init_gizmo_group::<AuthorSpatialToolGizmos>()
        .init_gizmo_group::<AuthorTransformGizmos>()
        .add_systems(Startup, configure)
        .add_systems(First, clear)
        .add_systems(PostUpdate, (configure_host, super::placement_move::draw_pose_transform, draw)
            .chain().after(feathrise_editor_animation_model::assembly::AnimationSystems::Presentation));
}

fn clear(mut frame: ResMut<AuthorToolFrame>, mut foreground: ResMut<foreground::Foreground>) {
    frame.clear();
    foreground.clear();
}

#[test]
fn tool_layers_never_reveal_a_rigid_body_hidden_by_the_editor() {
    use avian3d::{debug_render::{PhysicsDebugPlugin, PhysicsGizmos}, prelude::RigidBody};
    use super::components::{DocumentCanvas, ViewportCanvas};

    let mut app = App::new();
    app.add_plugins(PhysicsDebugPlugin)
        .init_resource::<foreground::Foreground>()
        .init_gizmo_group::<AuthorToolGizmos>()
        .init_gizmo_group::<AuthorSpatialToolGizmos>()
        .init_gizmo_group::<AuthorTransformGizmos>()
        .add_systems(PostUpdate, configure_host);
    app.world_mut().resource_mut::<GizmoConfigStore>().config_mut::<PhysicsGizmos>().0.enabled = false;
    let canvas = app.world_mut().spawn((DocumentCanvas, ViewportCanvas(ViewportHost::Scene))).id();
    app.world_mut().run_schedule(PostUpdate); // 首次初始化后再模拟未保存预览接管正式刚体。
    let original = app.world_mut().spawn((RigidBody::Static, Visibility::Hidden)).id();
    for host in [ViewportHost::Scene, ViewportHost::Asset, ViewportHost::Scene] {
        app.world_mut().entity_mut(canvas).insert(ViewportCanvas(host));
        app.world_mut().run_schedule(PostUpdate);
        app.world_mut().run_schedule(PostUpdate); // 物理插件可能在下一帧才读到工具层变更。
        assert_eq!(app.world().get::<Visibility>(original), Some(&Visibility::Hidden));
        let store = app.world().resource::<GizmoConfigStore>();
        let asset_layer = feathrise_editor_core::constants::render_layers::SCENE_EDITOR_ASSET_PREVIEW_LAYER;
        assert_eq!(store.config::<AuthorTransformGizmos>().0.render_layers, RenderLayers::layer(
            if host == ViewportHost::Asset { asset_layer } else { super::SCENE_EDITOR_BRUSH_RENDER_LAYER }));
    }
}

#[test]
fn switching_documents_clears_scene_tools_before_the_asset_draws() {
    use feathrise_editor_core::{PresetWorkspaceTab, PresetWorkspaceState};
    use crate::{
        authoring::{EditorAuthoringSession, test_heightfield_draft}, resources::SceneEditorState,
        viewport::{SelectedWaterViewportState, components::{DocumentCanvas, ViewportCanvas},
            context::scene_document, draw_selected_water_highlight_frame},
    };
    let mut app = App::new();
    let session = EditorAuthoringSession { draft: Some(test_heightfield_draft(vec![0; 121].into())), ..default() };
    let mut water = SelectedWaterViewportState::default();
    water.set_still_water_center_for_tests(&session, "lake", Vec3::ZERO);
    app.insert_resource(SceneEditorState { open: true, ..default() }).insert_resource(water)
        .init_resource::<PresetWorkspaceState>().init_resource::<AuthorToolFrame>()
        .init_resource::<foreground::Foreground>().add_systems(First, clear)
        .add_systems(Update, draw_selected_water_highlight_frame.run_if(scene_document));
    let canvas = app.world_mut().spawn((DocumentCanvas, ViewportCanvas(ViewportHost::Scene))).id();
    for (tab, host, count) in [
        (PresetWorkspaceTab::Scene, ViewportHost::Scene, 1),
        (PresetWorkspaceTab::AssetPreview, ViewportHost::Scene, 0),
        (PresetWorkspaceTab::AssetPreview, ViewportHost::Asset, 0),
        (PresetWorkspaceTab::Scene, ViewportHost::Scene, 1),
    ] {
        app.world_mut().resource_mut::<PresetWorkspaceState>().active_tab = tab;
        app.world_mut().entity_mut(canvas).insert(ViewportCanvas(host));
        app.update();
        assert_eq!(app.world().resource::<AuthorToolFrame>().preview.items.len(), count);
    }
}

/// Bevy 每帧读取线条配置。Avian 0.8 却把整个配置表的变更当成刚体显隐指令，
/// 即使关闭调试也会重显已由编辑预览接管的旧实例。只改绘制参数时不发这个通知。
pub(crate) fn overlay_config<'a, G: GizmoConfigGroup>(
    store: &'a mut ResMut<GizmoConfigStore>,
) -> &'a mut bevy::gizmos::config::GizmoConfig {
    store.bypass_change_detection().config_mut::<G>().0
}

pub(crate) fn configure_host(
    document: ActiveDocument,
    mut foreground: ResMut<foreground::Foreground>,
    mut store: ResMut<GizmoConfigStore>,
) {
    // 网格、对象和工具的输出只跟随文档，不再由某一个绘制分支临时抢占宿主。
    let host = document.host().unwrap_or(ViewportHost::Scene);
    foreground.set_host(host);
    let layer = if host == ViewportHost::Asset {
        feathrise_editor_core::constants::render_layers::SCENE_EDITOR_ASSET_PREVIEW_LAYER
    } else { super::SCENE_EDITOR_BRUSH_RENDER_LAYER };
    let layers = RenderLayers::layer(layer);
    if store.config::<AuthorToolGizmos>().0.render_layers != layers {
        overlay_config::<AuthorToolGizmos>(&mut store).render_layers = layers.clone();
        overlay_config::<AuthorSpatialToolGizmos>(&mut store).render_layers = layers.clone();
        overlay_config::<AuthorTransformGizmos>(&mut store).render_layers = layers;
    }
}

fn configure(mut store: ResMut<GizmoConfigStore>) {
    let (config, _) = store.config_mut::<AuthorToolGizmos>();
    feathrise_scene::author_view::tools::configure(config, false);
    let (config, _) = store.config_mut::<AuthorSpatialToolGizmos>();
    feathrise_scene::author_view::tools::configure(config, true);
    let (config, _) = store.config_mut::<AuthorTransformGizmos>();
    feathrise_scene::author_view::tools::configure(config, false);
    config.depth_bias = -1.; // 单轴旋转与中心标记同样盖过物体表面。
}

fn draw(
    renderer: Res<ToolRenderer>,
    frame: Res<AuthorToolFrame>,
    pointer: ViewportPointer,
    snapshot: Option<Res<feathrise_editor_scene_model::embedded::EmbeddedSnapshotState>>,
    gizmos: Gizmos<AuthorToolGizmos>,
    spatial: Gizmos<AuthorSpatialToolGizmos>,
    transforms: Gizmos<AuthorTransformGizmos>,
    mut foreground: ResMut<foreground::Foreground>,
) {
    if frame.error.is_some() || snapshot.is_some_and(|state| state.enabled) {
        foreground.clear();
        return;
    }
    let camera = pointer.document_host().filter(|_| frame.has_transforms())
        .and_then(|host| pointer.current_frame(host)).map(|view| view.camera);
    (renderer.draw)(&frame, camera, gizmos, spatial, transforms, &mut foreground);
}
