//! 场景、GLB、天空卡片和分镜使用同一相机工厂，渲染目标始终由所属实例持有。
use feathrise_editor_scene_model::viewport::*;
use feathrise_editor_core::viewport::SceneEditorCamera;
use feathrise_editor_animation_model::media::{AssetPreviewCamera, AssetPreviewLight, AssetPreviewState, SceneEditorOwnedEntity};
use feathrise_scene_core::constants::render_layers::{
    AIR_WALL_GAMEPLAY_LAYER, AIR_WALL_OUTLINE_GAMEPLAY_LAYER, CELESTIAL_AUTHORING_LAYER,
    PORTAL_EFFECT_LAYER, WEATHER_EFFECT_LAYER,
}; // 普通作者相机接收天体远景、正式传送点与天气层；应用对象由适配器显式追加。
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

/// 构造独立作者相机的公共集合；应用可追加自己的模型层，不能连带开启F1调试轮廓。
pub fn editor_viewport_render_layers(application: Option<&EditorApplicationViewLayers>) -> RenderLayers {
    let layers = RenderLayers::from_layers(&[
        0,                             // 地形、植被、水面和普通场景内容。
        SCENE_EDITOR_BRUSH_RENDER_LAYER, // 笔刷与边界作者辅助图形。
        PORTAL_EFFECT_LAYER,           // 当前场景正式传送范围与竖直光束，仍排除战斗技能层。
        WEATHER_EFFECT_LAYER,          // 正式云幕与Hanabi雨丝，不复制假预览效果。
        CELESTIAL_AUTHORING_LAYER,     // 动态太阳/月亮只进入F12离屏视图，不串入背后的玩法相机。
    ]);
    let layers = if let Some(application) = application { layers.union(&application.camera) } else { layers };
    layers.without(AIR_WALL_GAMEPLAY_LAYER)
    .without(AIR_WALL_OUTLINE_GAMEPLAY_LAYER) // F12只使用自己的作者轮廓，两种F1显示均不串入。
}

/// 两种宿主通过同一工厂创建相机；各自 RTT 是同时显示独立内容所需的实例数据。
fn spawn_camera(
    commands: &mut Commands,
    images: &mut Assets<Image>,
    host: ViewportHost,
    layers: RenderLayers,
) -> (Entity, Handle<Image>) {
    let (camera, image) = spawn_offscreen_camera(commands, images, UVec2::ONE, layers, false);
    // 风摆跟随当前文档相机，两个内容源使用同一份渲染配置。
    commands.entity(camera).insert((ViewportCamera(host), author_wind_preview(false)));
    (camera, image)
}

/// 交互视口与短时截图共用离屏目标和三维渲染配置，只有交互实例注册输入宿主。
pub fn spawn_offscreen_camera(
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

pub fn setup_editor_viewport(
    mut commands: Commands,
    mut images: ResMut<Assets<Image>>,
    surfaces: Query<(Entity, &ViewportSurface, Option<&ViewportNode>)>,
    viewport: Option<Res<SceneEditorViewportState>>,
    mut asset: Option<ResMut<AssetPreviewState>>,
    hosts: Res<ViewportHosts>,
    application: Option<Res<EditorApplicationViewLayers>>,
    mut layers: Query<&mut RenderLayers, With<SceneEditorCamera>>,
) {
    if hosts.release_scene() {
        if let Some(viewport) = viewport.as_ref() {
            commands.entity(viewport.camera).try_despawn();
            images.remove(viewport._image.id());
            commands.remove_resource::<SceneEditorViewportState>();
        }
    }
    for (surface, host, node) in &surfaces {
        // 所有渲染表面都把指针交给工作台画布，手势只由画布处理一次。
        let focus = FocusPolicy::Pass;
        let existing = match host.0 {
            ViewportHost::Scene => viewport.as_ref().map(|viewport| viewport.camera),
            ViewportHost::Asset => asset.as_ref().and_then(|asset| asset.camera),
        };
        if host.0 == ViewportHost::Scene && !hosts.ready {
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
                let mut next = editor_viewport_render_layers(application.as_deref());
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
                editor_viewport_render_layers(application.as_deref())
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
                    feathrise_scene::DynamicClipmapAuthoringView {
                        focus_xz: Vec2::ZERO,
                        focus_y: 0.0,
                    },
                ));
                if hosts.standalone {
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

pub fn bind_editor_viewport_camera(
    viewport: Option<Res<SceneEditorViewportState>>,
    asset: Option<Res<AssetPreviewState>>,
    cameras: Query<&Camera, With<ViewportCamera>>,
    mut nodes: Query<(
        &ComputedNode,
        &ViewportSurface,
        &mut ViewportNode,
    )>,
) {
    for (computed, surface, mut node) in &mut nodes {
        let next = match surface.0 {
            ViewportHost::Scene => viewport.as_ref().map(|v| v.camera),
            ViewportHost::Asset => asset.as_ref().and_then(|v| v.camera),
        }.filter(|camera| {
            !computed.is_empty() && cameras.get(*camera).is_ok_and(|camera| camera.is_active)
        });
        if node.camera != next {
            node.camera = next;
        }
    }
}

pub fn sync_editor_viewport_render_size(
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
