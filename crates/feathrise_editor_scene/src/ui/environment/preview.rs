//! 环境卡片使用同一个天空视窗。运行场景取原生大气，方案取自己的配方，主 KTX2 直接按立方体方向采样。

use bevy::{
    asset::{LoadState, load_internal_asset, uuid_handle},
    camera::visibility::RenderLayers,
    light::{Atmosphere, SunDisk},
    pbr::AtmosphereSettings,
    prelude::*,
    render::{RenderApp, render_resource::{AsBindGroup, TextureDimension, TextureSampleType, TextureUsages, TextureViewDimension}},
    shader::ShaderRef,
    ui::CalculatedClip,
    ui_render::UiMaterialPlugin,
};
use feathrise_editor_core::constants::render_layers::SCENE_EDITOR_SKY_LIGHT_LAYER;
use feathrise_atmosphere::{WorldCelestialLight, WeatherOutput, WorldClock, dynamic_day_night_factor};
use feathrise_editor_ui::{localization::EditorLocale, metrics};
use feathrise_scene_content::{ActiveDynamicScene, DEFAULT_SCENE_SKYBOX_BRIGHTNESS, EnvironmentSimulation};
use feathrise_scene_core::constants::render_layers::{CELESTIAL_AUTHORING_LAYER, WEATHER_EFFECT_LAYER};

use super::{SharedEnvironment, inspector::{active_draft, font}, library::{EnvironmentPage, EnvironmentPageState}};
use crate::{
    authoring::{EditorAuthoringSession, GlobalEnvironmentAuthoringState}, components::SceneEditorCamera,
    resources::SceneEditorState, ui::sidebars::{EditorRightSidebarTab, SceneEditorSidebarState},
};

#[derive(Clone, Debug, PartialEq)]
pub(super) enum SkySource { Scene, Profile(String) }

#[derive(Component, Clone)]
#[require(CubeRequest)]
pub(crate) struct SkyPreview {
    pub(super) source: SkySource,
    page: EnvironmentPage,
}

/// 异步加载期间保留本卡请求。切换来源或滚出可见范围立即放开。
#[derive(Component, Default)]
struct CubeRequest(Option<Handle<Image>>);

pub(super) fn sky_view(source: SkySource, page: EnvironmentPage, node: Node) -> impl Scene {
    let preview = SkyPreview { source, page };
    bsn! { ~{preview} ~{node} Pickable::IGNORE
        Children [ Text("") @font(metrics::FONT_HINT) TextColor(Color::WHITE)
            Node { position_type: PositionType::Absolute, right: px(4), bottom: px(2), max_width: percent(100) }
            TextShadow::default() Pickable::IGNORE ] }
}

const SHADER: Handle<Shader> = uuid_handle!("75233b68-1853-43e7-9da8-42df5653ab2c");

#[derive(Asset, TypePath, AsBindGroup, Clone, Debug, PartialEq)]
pub(crate) struct SkyMaterial {
    /// x 为昼夜进度，y 为云量，z 为云运动速度，w 为时角。
    #[uniform(0)]
    atmosphere: Vec4,
    /// x 为采样主 Cube 的开关，y、z 为旋转正余弦，w 为作者亮度相对值。
    #[uniform(1)]
    skybox: Vec4,
    #[texture(2, dimension = "cube")]
    #[sampler(3)]
    cube: Option<Handle<Image>>,
}

impl UiMaterial for SkyMaterial {
    fn fragment_shader() -> ShaderRef { SHADER.into() }
}

pub(crate) fn install(app: &mut App) {
    if app.get_sub_app(RenderApp).is_none() { return; }
    load_internal_asset!(app, SHADER, "sky_preview.wesl",
        |source, _| Shader::from_wesl(source, "embedded://feathrise_editor_scene/ui/environment/sky_preview.wesl"));
    app.add_plugins(UiMaterialPlugin::<SkyMaterial>::default())
        .add_systems(Update, (sync_previews, sync_capture_lighting).chain()
            .after(super::refresh_shared_environment).after(super::sync_profile_cards));
}

#[derive(Component)]
struct SkyCapture(Handle<Image>);

#[derive(Component)]
struct SkyLight;

const CAPTURE_SIZE: UVec2 = UVec2::new(384, 144);

/// 小窗按实际天体的世界方向、光色和照度渲染大气。预览灯单独位于卡片层，避免为卡片绘制场景的级联阴影。
fn sync_capture_lighting(mut commands: Commands, mut camera: Query<&mut Transform, (With<SkyCapture>, Without<SkyLight>)>,
    sources: Query<(&GlobalTransform, &DirectionalLight, Option<&SunDisk>, &InheritedVisibility), With<WorldCelestialLight>>,
    mut previews: Query<(Entity, &mut Transform, &mut DirectionalLight, &mut SunDisk), (With<SkyLight>, Without<WorldCelestialLight>)>,
) {
    let source = camera.single_mut().ok().and_then(|pose| {
        let sun = sources.iter().filter(|(_, light, _, visible)| visible.get() && light.illuminance > 0.)
            .max_by(|a, b| a.1.illuminance.total_cmp(&b.1.illuminance))?;
        Some((pose, sun))
    });
    let Some((mut pose, (direction, light, disk, _))) = source else {
        for (entity, ..) in &previews { commands.entity(entity).despawn(); }
        return;
    };
    // 让当前天体出现在画面偏右处，调时间时朝向仍取自真实日月轨迹。
    let facing = Transform::IDENTITY.looking_to(*direction.back(), Vec3::Y).rotation
        * Quat::from_rotation_y(0.22) * Quat::from_rotation_x(-0.075);
    if pose.rotation != facing { pose.rotation = facing; }
    let disk = disk.unwrap_or(&SunDisk::EARTH);
    let rotation = direction.rotation();
    if let Ok((_, mut transform, mut fill, mut visible_disk)) = previews.single_mut() {
        if transform.rotation != rotation { transform.rotation = rotation; }
        if fill.color != light.color || fill.illuminance != light.illuminance {
            fill.color = light.color;
            fill.illuminance = light.illuminance;
        }
        if visible_disk.angular_size != disk.angular_size || visible_disk.intensity != disk.intensity {
            *visible_disk = disk.clone();
        }
    } else {
        commands.spawn((SkyLight, Transform::from_rotation(rotation), Visibility::Visible, RenderLayers::layer(SCENE_EDITOR_SKY_LIGHT_LAYER),
            DirectionalLight { color: light.color, illuminance: light.illuminance, shadow_maps_enabled: false, ..default() }, disk.clone()));
    }
}

/// 使用原编辑视口的相机工厂、当前世界的大气和天气层。所有可见卡片最多共享一次离屏渲染。
fn capture_sky(factory: &feathrise_editor_core::viewport::OffscreenCamera, commands: &mut Commands, images: &mut Assets<Image>, origin: Vec3,
    camera: &mut Query<(Entity, &SkyCapture, &mut Transform), Without<SceneEditorCamera>>,
) -> Handle<Image> {
    let pose = Transform::from_translation(origin).looking_to(Vec3::new(0.84, 0.49, -0.28), Vec3::Y);
    if let Ok((_, target, mut transform)) = camera.single_mut() {
        if transform.translation != origin { transform.translation = origin; }
        return target.0.clone();
    }
    let layers = RenderLayers::from_layers(&[WEATHER_EFFECT_LAYER, CELESTIAL_AUTHORING_LAYER, SCENE_EDITOR_SKY_LIGHT_LAYER]);
    let (entity, image) = (factory.spawn)(commands, images, CAPTURE_SIZE, layers, true);
    commands.entity(entity).insert((Name::new("环境卡片天空相机"), SkyCapture(image.clone()), pose,
        Projection::Perspective(PerspectiveProjection { fov: 0.64, far: 100_000., ..default() }),
        AtmosphereSettings::default(), Msaa::Off));
    image
}

fn sampleable_cube(image: &Image) -> bool {
    let desc = &image.texture_descriptor;
    desc.dimension == TextureDimension::D2 && desc.size.depth_or_array_layers == 6
        && desc.size.width > 0 && desc.size.width == desc.size.height
        && desc.format.sample_type(None, None) == Some(TextureSampleType::Float { filterable: true })
        && desc.usage.contains(TextureUsages::TEXTURE_BINDING)
        && image.asset_usage.contains(bevy::asset::RenderAssetUsages::RENDER_WORLD)
        && image.texture_view_descriptor.as_ref().and_then(|view| view.dimension) == Some(TextureViewDimension::Cube)
}

fn in_view(node: &ComputedNode, transform: &UiGlobalTransform, clip: Option<&CalculatedClip>) -> bool {
    !node.is_empty() && clip.is_none_or(|clip| clip.rects().is_some_and(|rects| rects.iter().all(|clip| {
        let center = clip.world_to_clip_local.transform_point2(transform.translation);
        !clip.rect.intersect(Rect::from_center_size(center, node.size())).is_empty()
    })))
}

impl SkyMaterial {
    fn recipe(sim: EnvironmentSimulation, live: Option<(&WorldClock, &WeatherOutput)>) -> Self {
        let mut start = WorldClock::default();
        start.set_hour(sim.hour);
        let (clock, cover) = live.map_or_else(|| {
            // 未运行的方案没有自然天气历史，按本方案从晴天到目标天气的过渡显示云量。
            let cover = [0.05, 0.05, 0.75, 0.90, 1.0, 0.45].get(sim.weather_mode_index as usize).copied().unwrap_or(0.05);
            (&start, 0.05 + (cover - 0.05) * sim.weather_transition)
        }, |(clock, weather)| (clock, weather.cloud_cover));
        let speed = if sim.paused { 0. } else { 0.5 + sim.wind_grade.unwrap_or(3.) * 0.12 };
        Self { atmosphere: Vec4::new(dynamic_day_night_factor(clock), cover, speed, clock.hour_wrapped() / 24.),
            skybox: Vec4::ZERO, cube: None }
    }

    fn cubemap(image: Handle<Image>, yaw: f32, brightness: f32) -> Self {
        let (sin, cos) = yaw.to_radians().sin_cos();
        Self { atmosphere: Vec4::ZERO, skybox: Vec4::new(1., sin, cos, brightness / DEFAULT_SCENE_SKYBOX_BRIGHTNESS), cube: Some(image) }
    }
}

/// 验收通过实际显示的材质或相机取得截图位置，支持不同窗口大小和界面缩放。
#[cfg(feature = "validation")]
pub(crate) fn displayed_rect(world: &mut World, profile: Option<&str>, cube: Option<&str>) -> Option<Rect> {
    let mut nodes = world.query::<(&SkyPreview, &ComputedNode, &UiGlobalTransform, Option<&CalculatedClip>,
        Option<&MaterialNode<SkyMaterial>>, Option<&ImageNode>)>();
    let mut cameras = world.query::<&SkyCapture>();
    // 等本次新建的小窗灯真正进入可见集，首帧的清屏色不能作为大气画面取证。
    if cube.is_none() && !world.query_filtered::<&ViewVisibility, With<SkyLight>>().iter(world).any(|v| v.get()) { return None; }
    let materials = world.get_resource::<Assets<SkyMaterial>>()?;
    nodes.iter(world).find_map(|(preview, layout, position, clip, material, image)| {
        let id = match &preview.source { SkySource::Scene => None, SkySource::Profile(id) => Some(id.as_str()) };
        if id != profile || !in_view(layout, position, clip) { return None; }
        let matches = match cube {
            Some(path) => material.and_then(|m| materials.get(&m.0))?.cube.as_ref()?.path()?.path() == std::path::Path::new(path),
            None => image?.image == cameras.single(world).ok()?.0,
        };
        matches.then(|| Rect::from_center_size(position.translation, layout.size()))
    })
}

fn sync_previews(
    mut commands: Commands, (editor, factory): (Res<SceneEditorState>, Res<feathrise_editor_core::viewport::OffscreenCamera>), sidebar: Res<SceneEditorSidebarState>,
    state: Res<EnvironmentPageState>, session: Res<EditorAuthoringSession>, global: Res<GlobalEnvironmentAuthoringState>,
    shared: Res<SharedEnvironment>, active: Option<Res<ActiveDynamicScene>>,
    runtime: (Res<WorldClock>, Option<Res<WeatherOutput>>, Option<Res<EditorLocale>>),
    assets: Res<AssetServer>, mut images: ResMut<Assets<Image>>, mut materials: ResMut<Assets<SkyMaterial>>,
    cameras: (Query<&Transform, With<SceneEditorCamera>>, Query<(), With<Atmosphere>>),
    mut capture: Query<(Entity, &SkyCapture, &mut Transform), Without<SceneEditorCamera>>,
    mut nodes: Query<(Entity, &SkyPreview, &mut CubeRequest, &ComputedNode, &UiGlobalTransform, Option<&CalculatedClip>,
        Option<&MaterialNode<SkyMaterial>>, Option<&ImageNode>, &Children)>,
    (mut texts, mut was_open): (Query<&mut Text>, Local<bool>),
) {
    let open = editor.open && sidebar.right == EditorRightSidebarTab::Environment;
    if !open && !*was_open { return; }
    *was_open = open;
    let draft = active_draft(&editor, &session);
    let resolved = shared.value();
    let scene = resolved.map(|r| &r.environment).or_else(|| draft.map(|d| &d.manifest.environment));
    let active_scene = draft.is_some_and(|d| active.as_deref().and_then(|a| a.scene_id.as_ref()) == Some(&d.scene_id));
    let origin = cameras.0.single().ok().filter(|_| !cameras.1.is_empty()).map(|pose| pose.translation);
    let locale = runtime.2.as_deref().copied().unwrap_or_default();
    let mut target = None;
    for (entity, preview, mut requested, layout, transform, clip, material, displayed_image, children) in &mut nodes {
        let visible = open && state.page == preview.page && in_view(layout, transform, clip);
        if !visible && requested.0.is_none() && material.is_none() && displayed_image.is_none() { continue; }
        let settings = visible.then(|| match &preview.source {
            SkySource::Scene => scene.map(|env| (env.simulation.unwrap_or_default(), env.skybox_path.as_deref(),
                env.skybox_yaw_degrees, env.skybox_brightness, active_scene)),
            SkySource::Profile(id) => global.draft.library.profiles.get(id).map(|p| {
                let env = &p.appearance;
                (env.simulation, env.skybox_path.as_deref(), env.skybox_yaw_degrees, env.skybox_brightness,
                    active_scene && resolved.and_then(|r| r.profile_id.as_ref()) == Some(id))
            }),
        }).flatten();
        let mut label = "";
        let mut image = None;
        let mut paint = None;
        if let Some((sim, path, yaw, brightness, live)) = settings {
            if let Some(path) = path {
                if requested.0.as_ref().and_then(|h| h.path()).map(|p| p.path()) != Some(std::path::Path::new(path)) {
                    requested.0 = Some(assets.load(path.to_owned()));
                }
                let handle = requested.0.as_ref().unwrap();
                match images.get(handle) {
                    Some(cube) if sampleable_cube(cube) => {
                        paint = Some(SkyMaterial::cubemap(handle.clone(), yaw, brightness));
                        label = "天空盒预览";
                    }
                    Some(_) => label = "天空盒不可用",
                    None if matches!(assets.load_state(handle.id()), LoadState::Failed(_)) => label = "天空盒不可用",
                    None => label = "天空盒加载中",
                }
            } else if live && let Some(origin) = origin {
                image = Some(target.get_or_insert_with(|| capture_sky(&factory, &mut commands, &mut images, origin, &mut capture)).clone());
            } else {
                paint = Some(SkyMaterial::recipe(sim, runtime.1.as_deref().filter(|_| live).map(|w| (&*runtime.0, w))));
            }
        }
        if settings.is_none_or(|(_, path, ..)| path.is_none()) && requested.0.is_some() { requested.0 = None; }
        if let Some(image) = image {
            // 按卡片宽高比裁切同一帧天空，窄栏和宽栏均铺满，太阳保持圆形。
            let size = CAPTURE_SIZE.as_vec2();
            let region = Rect::from_center_size(size * 0.5, layout.size() * (size / layout.size()).min_element());
            if displayed_image.is_none_or(|shown| shown.image != image || shown.rect != Some(region)) {
                commands.entity(entity).insert(ImageNode { image, rect: Some(region), image_mode: NodeImageMode::Stretch, ..default() });
            }
        } else if displayed_image.is_some() { commands.entity(entity).remove::<ImageNode>(); }
        if let Some(paint) = paint {
            if let Some(material) = material {
                if materials.get(&material.0) != Some(&paint) && let Some(mut dst) = materials.get_mut(&material.0) { *dst = paint; }
            } else { commands.entity(entity).insert(MaterialNode(materials.add(paint))); }
        } else if material.is_some() { commands.entity(entity).remove::<MaterialNode<SkyMaterial>>(); }
        if let Ok(mut text) = texts.get_mut(children[0]) {
            let label = locale.editor_label(label);
            if text.as_str() != label { **text = label.to_owned(); }
        }
    }
    if target.is_none() && let Ok((entity, _, _)) = capture.single() { commands.entity(entity).despawn(); }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_uses_the_active_celestial_light_without_world_shadows() {
        let mut app = App::new();
        app.add_systems(Update, sync_capture_lighting);
        let source = app.world_mut().spawn((WorldCelestialLight::new(9_000., Color::WHITE, Color::BLACK),
            DirectionalLight { illuminance: 9_000., shadow_maps_enabled: true, ..default() }, InheritedVisibility::VISIBLE)).id();
        let camera = app.world_mut().spawn((SkyCapture(Handle::default()), Transform::default())).id();
        app.update();
        let world = app.world_mut();
        let mut lights = world.query_filtered::<(&DirectionalLight, &RenderLayers), With<SkyLight>>();
        let (light, layer) = lights.single(world).unwrap();
        assert_eq!(light.illuminance, 9_000.);
        assert!(!light.shadow_maps_enabled);
        assert_eq!(*layer, RenderLayers::layer(SCENE_EDITOR_SKY_LIGHT_LAYER));
        world.entity_mut(camera).despawn();
        app.update();
        assert!(lights.iter(app.world()).next().is_none());
        assert!(app.world().get::<DirectionalLight>(source).unwrap().shadow_maps_enabled);
    }

    #[test]
    fn preview_only_binds_a_sampleable_cube_and_honors_its_rotation_and_brightness() {
        use bevy::render::render_resource::{TextureFormat, TextureViewDescriptor};
        let mut cube = Image::default();
        assert!(!sampleable_cube(&cube));
        cube.texture_descriptor.size.depth_or_array_layers = 6;
        cube.texture_view_descriptor = Some(TextureViewDescriptor { dimension: Some(TextureViewDimension::Cube), ..default() });
        assert!(sampleable_cube(&cube));
        cube.texture_descriptor.format = TextureFormat::Rgba8Uint;
        assert!(!sampleable_cube(&cube));
        let material = SkyMaterial::cubemap(Handle::default(), 90., DEFAULT_SCENE_SKYBOX_BRIGHTNESS * 0.5);
        assert!(material.skybox.abs_diff_eq(Vec4::new(1., 1., 0., 0.5), 0.00001));
    }
}
