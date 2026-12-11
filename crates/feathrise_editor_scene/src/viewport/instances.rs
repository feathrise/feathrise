//! 公共三维视口实例的相机、RTT、尺寸和观察同步；宿主只提供内容及生命周期。

use super::{
    author_wind_preview,
    components::{ViewportCamera, ViewportCanvas, ViewportHost, ViewportSurface},
    context::Views,
    view_memory::remember_editor_viewport,
};
use crate::{
    components::{SceneEditorCamera, SceneEditorOwnedEntity},
    resources::{
        SceneEditorState, SceneEditorViewMemory, SceneEditorViewportState, SceneEditorWorldSession,
    },
    ui::asset_preview::{
        AssetPreviewState,
        types::{AssetPreviewCamera, AssetPreviewLight},
    },
};
use bevy::{
    camera::{
        CameraOutputMode, Hdr, Projection, RenderTarget, RenderTargetInfo, visibility::RenderLayers,
    },
    prelude::*,
    render::render_resource::{
        Extent3d, TextureDescriptor, TextureDimension, TextureFormat, TextureUsages,
    },
    ui::{FocusPolicy, widget::ViewportNode},
};
use feathrise_editor_core::{EditorApplicationViewLayers, viewport::ViewportView};

pub(crate) fn install(app: &mut App) {
    app.init_resource::<super::navigation::ViewportNavigationState>()
        .add_systems(Update, setup_editor_viewport
            .before(crate::game_authoring::AssetPreviewLoading)
            .in_set(crate::SceneEditorSystemSet::Tasks))
        .add_systems(Update, super::navigation::control_editor_viewport
            .after(crate::ui::asset_preview::AssetTabMenuInputSet)
            .after(crate::ui::asset_preview::AssetPreviewInputSet)
            .after(crate::scene_browser::handle_scene_browser_input)
            .before(crate::ui::numeric_scrub_mouse_guard::update_scene_editor_numeric_scrub_mouse_guard)
            .in_set(crate::SceneEditorSystemSet::Input))
        .add_systems(Update, sync_viewport_cameras
            .after(crate::game_authoring::AssetPreviewLoading)
            .after(super::framing::apply_viewport_framing)
            .before(super::systems::sync_editor_viewport_camera)
            .in_set(crate::SceneEditorSystemSet::Cursor));
}

/// 两种宿主通过同一工厂创建相机；各自 RTT 是同时显示独立内容所需的实例数据。
fn spawn_camera(
    commands: &mut Commands,
    images: &mut Assets<Image>,
    host: ViewportHost,
    layers: RenderLayers,
) -> (Entity, Handle<Image>) {
    let (camera, image) = spawn_offscreen_camera(commands, images, UVec2::ONE, layers, false);
    commands.entity(camera).insert(ViewportCamera(host));
    (camera, image)
}

/// 交互视口与短时截图共用离屏目标和三维渲染配置，只有交互实例注册输入宿主。
pub(crate) fn spawn_offscreen_camera(
    commands: &mut Commands,
    images: &mut Assets<Image>,
    size: UVec2,
    layers: RenderLayers,
    is_active: bool,
) -> (Entity, Handle<Image>) {
    let image = images.add(Image {
        data: None,
        texture_descriptor: TextureDescriptor {
            label: Some("editor_viewport_target"),
            size: Extent3d {
                width: size.x,
                height: size.y,
                depth_or_array_layers: 1,
            },
            dimension: TextureDimension::D2,
            format: TextureFormat::Bgra8UnormSrgb,
            mip_level_count: 1,
            sample_count: 1,
            usage: TextureUsages::TEXTURE_BINDING
                | TextureUsages::COPY_DST
                | TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        },
        ..default()
    });
    let mut transform = Transform::default();
    let mut projection = Projection::Perspective(default());
    ViewportView::default().apply(1.0, &mut transform, &mut projection);
    let camera = commands
        .spawn((
            Name::new("公共三维编辑视口相机"),
            SceneEditorOwnedEntity,
            feathrise_scene_core::view::DeferredRasterAuxiliaryCamera,
            Camera3d::default(),
            Hdr,
            offscreen_camera(is_active),
            RenderTarget::from(image.clone()),
            projection,
            transform,
            layers,
        ))
        .id();
    (camera, image)
}

fn offscreen_camera(is_active: bool) -> Camera {
    let clear_color = ClearColorConfig::Custom(Color::srgb(0.16, 0.18, 0.17));
    Camera {
        order: -3,
        is_active,
        clear_color,
        output_mode: CameraOutputMode::Write { blend_state: None, clear_color },
        ..default()
    }
}

pub(crate) fn setup_editor_viewport(
    mut commands: Commands,
    mut images: ResMut<Assets<Image>>,
    surfaces: Query<(Entity, &ViewportSurface, Option<&ViewportNode>)>,
    viewport: Option<Res<SceneEditorViewportState>>,
    mut asset: Option<ResMut<AssetPreviewState>>,
    world: SceneEditorWorldSession,
    editor: Res<SceneEditorState>,
    mut memory: Option<ResMut<SceneEditorViewMemory>>,
    residency: Option<Res<feathrise_scene_core::residency::SceneResidencyActivity>>,
    standalone: Option<Res<crate::standalone::StandaloneEditorMode>>,
    application: Option<Res<EditorApplicationViewLayers>>,
    mut layers: Query<&mut RenderLayers, With<SceneEditorCamera>>,
) {
    let ready = world.ready();
    if !ready
        && !residency
            .as_ref()
            .is_some_and(|state| state.enabled && state.active.is_some())
    {
        if let Some(viewport) = viewport.as_ref() {
            if let Some(memory) = memory.as_mut() {
                remember_editor_viewport(memory, &editor, viewport);
            }
            commands.entity(viewport.camera).try_despawn();
            images.remove(viewport._image.id());
            commands.remove_resource::<SceneEditorViewportState>();
        }
    }
    for (surface, host, node) in &surfaces {
        // 场景 surface 本身就是交互画布；资产 surface 是画布内的图像子节点。
        let focus = if host.0 == ViewportHost::Scene {
            FocusPolicy::Block
        } else {
            FocusPolicy::Pass
        };
        let existing = match host.0 {
            ViewportHost::Scene => viewport.as_ref().map(|viewport| viewport.camera),
            ViewportHost::Asset => asset.as_ref().and_then(|asset| asset.camera),
        };
        if host.0 == ViewportHost::Scene && !ready {
            continue;
        }
        if let Some(camera) = existing {
            if node.is_none() {
                commands
                    .entity(surface)
                    .insert((ViewportNode::new(camera), focus));
            }
            if host.0 == ViewportHost::Scene
                && let Ok(mut current) = layers.get_mut(camera)
            {
                let mut next = super::systems::editor_viewport_render_layers(application.as_deref());
                // 分批骨架仅在完整候选发布时切换；常规视口同步不能抹掉它的前台层。
                for layer in feathrise_editor_core::constants::render_layers::SCENE_EDITOR_WEIGHT_SKELETON_LAYERS {
                    if current.intersects(&RenderLayers::layer(layer)) {
                        next = next.with(layer);
                    }
                }
                if *current != next {
                    *current = next;
                }
            }
            continue;
        }
        let render_layers = match host.0 {
            ViewportHost::Scene => {
                super::systems::editor_viewport_render_layers(application.as_deref())
            }
            ViewportHost::Asset => RenderLayers::layer(
                feathrise_editor_core::constants::render_layers::SCENE_EDITOR_ASSET_PREVIEW_LAYER,
            ),
        };
        let (camera, image) = spawn_camera(&mut commands, &mut images, host.0, render_layers);
        commands
            .entity(surface)
            .insert((ViewportNode::new(camera), focus));
        match host.0 {
            ViewportHost::Scene => {
                commands.entity(camera).insert((
                    SceneEditorCamera,
                    feathrise_atmosphere::WeatherPreviewCamera,
                    // 风摆播放标记只归场景离屏相机，开关状态与相机生存期一致。
                    author_wind_preview(false),
                    feathrise_scene::DynamicClipmapAuthoringView {
                        focus_xz: Vec2::ZERO,
                        focus_y: 0.0,
                    },
                ));
                if standalone.is_some() {
                    commands
                        .entity(camera)
                        .insert(feathrise_scene::SceneRuntimeObserver);
                }
                let view = ViewportView::default();
                commands.insert_resource(SceneEditorViewportState {
                    _image: image,
                    camera,
                    center: view.center,
                    scene_center: view.scene_center,
                    scene_half_extents: view.scene_half_extents,
                    extent: 1_200.0,
                    yaw: view.yaw,
                    pitch: view.pitch,
                    framed_scene_id: None,
                    render_size: UVec2::ONE,
                });
            }
            ViewportHost::Asset => {
                commands.entity(camera).insert(AssetPreviewCamera);
                if let Some(asset) = asset.as_mut() {
                    asset.camera = Some(camera);
                    asset._render_target = Some(image);
                    // GLB 没有场景环境，来源适配仅提供资产专层的照明数据。
                    let light = commands.spawn((Name::new("资产内容主光"), AssetPreviewLight, SceneEditorOwnedEntity,
                        DirectionalLight { illuminance: 13_000.0, shadow_maps_enabled: false, ..default() },
                        Transform::from_rotation(Quat::from_euler(EulerRot::YXZ, -0.75, -0.85, 0.0)), Visibility::Hidden,
                        RenderLayers::layer(feathrise_editor_core::constants::render_layers::SCENE_EDITOR_ASSET_PREVIEW_LAYER),
                    )).id();
                    asset.light = Some(light);
                }
            }
        }
    }
}

/// 场景和 GLB 均由这一系统应用公共快照，不再有第二个模型相机写入方。
pub(crate) fn sync_viewport_cameras(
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
        if let Ok((mut transform, mut projection)) = cameras.get_mut(camera) {
            // 稳定画面不发布 Changed，避免骨骼、权重与渲染监听被空刷新；镜头内容覆盖仍可在下帧归还。
            let mut next_transform = *transform;
            let mut next_projection = projection.clone();
            view.apply(
                node.size().x / node.size().y.max(1.0),
                &mut next_transform,
                &mut next_projection,
            );
            transform.set_if_neq(next_transform);
            // Bevy 的无限反向 Z 透视矩阵不包含远平面，视锥裁剪另读 far。
            if std::mem::discriminant(&*projection) != std::mem::discriminant(&next_projection)
                || projection.far() != next_projection.far()
                || projection.get_clip_from_view() != next_projection.get_clip_from_view()
            {
                *projection = next_projection;
            }
        }
        views.set_view(host, view);
    }
}

pub(crate) fn bind_editor_viewport_camera(
    views: Views,
    cameras: Query<&Camera, With<ViewportCamera>>,
    mut nodes: Query<(
        &ComputedNode,
        &ViewportSurface,
        &mut ViewportNode,
    )>,
) {
    for (computed, surface, mut node) in &mut nodes {
        let next = views.camera(surface.0).filter(|camera| {
            !computed.is_empty() && cameras.get(*camera).is_ok_and(|camera| camera.is_active)
        });
        if node.camera != next {
            node.camera = next;
        }
    }
}

pub(crate) fn sync_editor_viewport_render_size(
    mut viewport: Option<ResMut<SceneEditorViewportState>>,
    mut cameras: Query<(
        Entity,
        &ViewportCamera,
        &RenderTarget,
        &mut Camera,
        &mut Projection,
    )>,
    images: Res<Assets<Image>>,
) {
    for (entity, host, target, mut camera, mut projection) in &mut cameras {
        let RenderTarget::Image(target) = target else {
            continue;
        };
        let Some(image) = images.get(&target.handle) else {
            continue;
        };
        let size = image.size();
        // 驻留相机保留各自 RTT；只有当前场景实例可发布活动视口尺寸。
        if host.0 == ViewportHost::Scene
            && let Some(viewport) = viewport
                .as_mut()
                .filter(|viewport| viewport.camera == entity)
        {
            if viewport.render_size != size {
                viewport.render_size = size;
            }
        }
        if camera.physical_target_size() == Some(size) {
            continue;
        }
        if let Some(rect) = &mut camera.viewport {
            rect.clamp_to_size(size);
        }
        camera.computed.target_info = Some(RenderTargetInfo {
            physical_size: size,
            scale_factor: target.scale_factor,
        });
        if let Some(size) = camera
            .logical_viewport_size()
            .filter(|size| size.min_element() > 0.0)
        {
            projection.update(size.x, size.y);
            camera.computed.clip_from_view = camera.sub_camera_view.as_ref().map_or_else(
                || projection.get_clip_from_view(),
                |sub_view| projection.get_clip_from_view_for_sub(sub_view),
            );
        }
    }
}
