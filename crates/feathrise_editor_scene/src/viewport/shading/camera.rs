//! 原作者控件只发布固定相机参数；附件租约与GPU实现由两种3D方式共同使用。
use super::{resources::ModelSurfaceDisplay, types::{ShadingMode, ViewportShading}};
use crate::{resources::SceneEditorState, ui::asset_preview::AssetPreviewNavigation};
use crate::components::SceneEditorCamera;
use crate::{ui::asset_preview::{AssetPreviewState, types::{AssetPreviewContent, AssetPreviewPhase}}, viewport::components::{ViewportCamera, ViewportHost}};
use bevy::{camera::{Hdr, Projection}, light::{Atmosphere, atmosphere::ScatteringMedium}, pbr::AtmosphereSettings, prelude::*};
use feathrise_atmosphere::{WorldCelestialLight, WorldCelestialLightKind};
use super::components::ShadingView;
use crate::ui::asset_preview::types::AssetPreviewLight;

/// 两个宿主共用参数编码，着色源分别取自各自的活动文档。
fn shading_view(state: ViewportShading) -> ShadingView {
    let mode = match state.mode {
        ShadingMode::Wireframe => 0.0,
        ShadingMode::Solid => 1.0,
        ShadingMode::MaterialPreview => 2.0,
        ShadingMode::Rendered => 3.0,
    };
    ShadingView {
        options: Vec4::new(mode, state.cavity as u8 as f32, state.normals as u8 as f32, state.background as u8 as f32),
        wire: Vec4::new(state.xray as u8 as f32, state.studio as u8 as f32, 0., 0.),
    }
}

pub(super) fn sync(
    world: &mut World,
    mut cameras: Local<Option<QueryState<(Entity, Option<&ViewportCamera>), Or<(With<ViewportCamera>, With<SceneEditorCamera>)>>>>,
) {
    let mut desired = shading_view(world.resource::<SceneEditorState>().shading);
    if let Some(request) = world.get_resource::<feathrise_scene::MeshLodInspection>()
        .and_then(|inspection| inspection.request)
    {
        // 复用游戏预览的真实三角线管线，始终绘制已经采用的 Mesh3d，不使用作者边界编码。
        if request.triangles {
            desired = feathrise_scene::author_view::ShadingView::mesh_triangles();
        } else if desired.options.x == 0.0 {
            desired.options.x = 3.0; // 从普通线框进入对照时，关闭三角线即可用同一实体渲染条件测量。
        }
    }
    let asset = world.get_resource::<AssetPreviewState>().is_some_and(|preview| preview.render_visible
        && matches!(preview.content, AssetPreviewContent::Model { phase: AssetPreviewPhase::Ready, .. }));
    let asset_view = asset.then(|| {
        let embedded = world.resource::<AssetPreviewState>().embedded_model;
        if let Some(source) = embedded.and_then(|key| world.get_resource::<feathrise_editor_core::PresetWorkspaceState>()
            .and_then(|workspace| world.get_resource::<crate::ui::vegetation_preset_editor::VegetationPresetEditorState>()?.mesh_preview(workspace.active_tab)).filter(|source| source.key == key)) {
            return Some(if source.wire { ShadingView::mesh_triangles() } else { shading_view(ViewportShading { background: false, ..default() }) });
        }
        let mut view = shading_view(world.get_resource::<AssetPreviewNavigation>()
            .map_or_else(default, |navigation| navigation.view.shading));
        if let Some(surface) = world.get_resource::<ModelSurfaceDisplay>() {
            view.wire.w = (u8::from(surface.flat) | (u8::from(surface.triangles) << 1)) as f32;
        }
        Some(view)
    }).flatten();
    let entities: Vec<_> = cameras
        .get_or_insert_with(|| world.query_filtered::<(Entity, Option<&ViewportCamera>), Or<(With<ViewportCamera>, With<SceneEditorCamera>)>>())
        .iter(world)
        .map(|(entity, host)| (entity, host.map_or(ViewportHost::Scene, |host| host.0)))
        .collect();
    for (camera, host) in entities {
        let view = if host == ViewportHost::Scene { Some(desired) } else { asset_view };
        feathrise_scene::author_view::apply_shading(world, camera, view);
    }
}

/// 资产没有场景天气数据，内容适配只为公共相机提供默认灯光和大气。
#[derive(Component)]
pub(super) struct SourceSky { introduced_hdr: bool }

pub(super) fn sync_source_environment(
    mut commands: Commands,
    preview: Option<Res<AssetPreviewState>>,
    cameras: Query<(Entity, &ViewportCamera, &Camera, &Projection, Option<&ShadingView>, Option<&SourceSky>,
        Has<AtmosphereSettings>, Has<Hdr>)>,
    atmospheres: Query<(), With<Atmosphere>>,
    source_views: Query<&crate::ui::asset_preview::EmbeddedPreviewView>,
    world: crate::resources::SceneEditorWorldSession,
    mut media_assets: Option<ResMut<Assets<ScatteringMedium>>>,
    world_lights: Query<(&WorldCelestialLight, &DirectionalLight, &Transform), Without<AssetPreviewLight>>,
    mut source_light: Query<(&mut DirectionalLight, &mut Transform), (With<AssetPreviewLight>, Without<ViewportCamera>)>,
) {
    // 地表样块的两种投影需要同一固定照明，避免跟随时间变化的场景太阳遮住陡坡纹理。
    let use_source_sky = preview.as_ref().is_some_and(|preview| preview.render_visible
        && preview.embedded_root.is_none()
        && matches!(preview.content, AssetPreviewContent::Model { phase: AssetPreviewPhase::Ready, .. }));
    for (entity, host, camera, projection, shading, sky, has_settings, has_hdr) in &cameras {
        if host.0 != ViewportHost::Asset { continue; }
        let perspective = camera.is_active && use_source_sky && matches!(projection, Projection::Perspective(_));
        let wants_sky = perspective && shading.is_none_or(|view| view.options.x >= 0.5 && view.options.w > 0.5);
        if wants_sky && !has_settings {
            if atmospheres.is_empty() {
                let Some(assets) = &mut media_assets else { continue; };
                commands.spawn((Name::new("WorldDynamicAtmosphere"), Atmosphere::earth(assets.add(ScatteringMedium::earth(256, 256)))));
            }
            commands.entity(entity).insert((AtmosphereSettings::default(), SourceSky { introduced_hdr: !has_hdr }));
        } else if !wants_sky && let Some(sky) = sky {
            let mut camera = commands.entity(entity);
            camera.remove::<(AtmosphereSettings, SourceSky)>();
            if sky.introduced_hdr { camera.remove::<Hdr>(); }
        }
        if let Ok((mut light, mut transform)) = source_light.single_mut() {
            let sun = perspective.then(|| world_lights.iter().find(|(celestial, _, _)|
                celestial.kind() == WorldCelestialLightKind::Sun)).flatten();
            let (color, illuminance, rotation) = sun.map_or(
                (Color::WHITE, 13_000.0, Quat::from_euler(EulerRot::YXZ, -0.75, -0.85, 0.0)),
                |(_, light, transform)| (light.color, light.illuminance, transform.rotation));
            // 样品接入真实天体光时归还固定资产灯，避免叠加；空工程仍使用正常工作灯。
            let use_scene_light = world.ready() && preview.as_ref().and_then(|p| p.embedded_root)
                .and_then(|root| source_views.get(root).ok()).is_some_and(|view| view.scene_lighting);
            let illuminance = if use_scene_light { 0.0 } else { illuminance };
            if light.color != color || light.illuminance != illuminance { light.color = color; light.illuminance = illuminance; }
            if transform.rotation != rotation { transform.rotation = rotation; }
        }
    }
}
