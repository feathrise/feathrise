//! 为公共模型视口提供当前地图已经采用的水面照明。离开样品时归还相机与场景光源。
use bevy::{camera::visibility::RenderLayers, core_pipeline::Skybox, light::AmbientLight,
    pbr::AtmosphereSettings, prelude::*};
use feathrise_atmosphere::WorldCelestialLight;
use feathrise_editor_core::constants::render_layers::SCENE_EDITOR_ASSET_PREVIEW_LAYER;
use crate::{components::SceneEditorCamera, resources::SceneEditorWorldSession,
    ui::asset_preview::{AssetPreviewState, types::AssetPreviewCamera}};
use super::WaterPresetLivePreviewRuntime;

#[derive(Component)]
pub(in crate::ui::water_preset_editor) struct SampleSunlight;

/// 源相机已经完成天空或 IBL 的异步加载，只共享已采用组件与句柄，无需再次加载。
fn mirror<C: Component + Clone>(target: &mut EntityCommands, source: Option<Ref<C>>, present: bool, first: bool) {
    if let Some(source) = source {
        if first || !present || source.is_changed() { target.insert((*source).clone()); }
    } else if present { target.remove::<C>(); }
}

pub(in crate::ui::water_preset_editor) fn sync_live_preview_lighting(
    mut commands: Commands,
    world: SceneEditorWorldSession,
    preview: Res<AssetPreviewState>,
    runtime: Res<WaterPresetLivePreviewRuntime>,
    sources: Query<(&Camera, Option<Ref<AmbientLight>>, Option<Ref<DistanceFog>>, Option<Ref<Skybox>>,
        Option<Ref<EnvironmentMapLight>>, Option<Ref<AtmosphereSettings>>), With<SceneEditorCamera>>,
    mut cameras: Query<(Entity, &mut Camera, &Projection, Has<AmbientLight>, Has<DistanceFog>, Has<Skybox>,
        Has<EnvironmentMapLight>, Has<AtmosphereSettings>), (With<AssetPreviewCamera>, Without<SceneEditorCamera>)>,
    mut lights: Query<(Entity, &mut RenderLayers, Has<SampleSunlight>), With<WorldCelestialLight>>,
    mut previous: Local<Option<(ClearColorConfig, bool)>>,
) {
    let Ok((id, mut camera, projection, ambient, fog, sky, ibl, atmosphere)) = cameras.single_mut() else { return; };
    let active = preview.render_visible && runtime.root.is_some() && preview.embedded_root == runtime.root;
    if !active && previous.is_none() { return; }
    let source = (active && world.ready()).then(|| sources.single().ok()).flatten();
    for (entity, mut layers, added) in &mut lights {
        if source.is_some() && !layers.iter().any(|layer| layer == SCENE_EDITOR_ASSET_PREVIEW_LAYER) {
            *layers = layers.clone().with(SCENE_EDITOR_ASSET_PREVIEW_LAYER);
            commands.entity(entity).insert(SampleSunlight);
        } else if source.is_none() && added {
            *layers = layers.clone().without(SCENE_EDITOR_ASSET_PREVIEW_LAYER);
            commands.entity(entity).remove::<SampleSunlight>();
        }
    }
    let mut target = commands.entity(id);
    if !active {
        if let Some((clear, _)) = previous.take() { camera.clear_color = clear; }
        target.remove::<(AmbientLight, DistanceFog, Skybox, EnvironmentMapLight, AtmosphereSettings)>();
        return;
    }
    let entered_scene = source.is_some();
    let first = previous.is_none_or(|(_, in_scene)| in_scene != entered_scene);
    let (original_clear, old_scene) = previous.get_or_insert((camera.clear_color, false));
    *old_scene = entered_scene;
    if let Some((scene, light, haze, background, reflections, air)) = source {
        if first || !clear_matches(camera.clear_color, scene.clear_color) { camera.clear_color = scene.clear_color; }
        mirror(&mut target, light, ambient, first);
        mirror(&mut target, haze, fog, first);
        mirror(&mut target, background, sky, first);
        mirror(&mut target, reflections, ibl, first);
        mirror(&mut target, air.filter(|_| matches!(projection, Projection::Perspective(_))), atmosphere, first);
    } else {
        // 空工程也可辨认水色与透明度。退出时公共窗口恢复自己的灯光。
        if first { camera.clear_color = *original_clear; }
        if first || !ambient { target.insert(AmbientLight { brightness: 3200.0, ..default() }); }
        if fog || sky || ibl || atmosphere { target.remove::<(DistanceFog, Skybox, EnvironmentMapLight, AtmosphereSettings)>(); }
    }
}

fn clear_matches(a: ClearColorConfig, b: ClearColorConfig) -> bool {
    match (a, b) {
        (ClearColorConfig::Default, ClearColorConfig::Default) | (ClearColorConfig::None, ClearColorConfig::None) => true,
        (ClearColorConfig::Custom(a), ClearColorConfig::Custom(b)) => a == b,
        _ => false,
    }
}
