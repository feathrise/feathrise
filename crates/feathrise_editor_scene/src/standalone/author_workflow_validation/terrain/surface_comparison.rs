//! 在本轮自有地形中用原笔刷绘制湿泥，记录与预设样面同配方的实际场景画面。

use super::{
    capture,
    resources::TerrainWorkflow,
    types::{Domain, Phase},
};
use crate::{
    authoring::EditorAuthoringSession,
    resources::{SceneEditorState, SceneEditorViewportState},
    types::{EditorTool, EditorView},
    viewport::{
        LayerCandidateState,
        modes::{self, ViewportMode, ViewportModeState},
    },
};
use bevy::{
    prelude::*,
    render::view::screenshot::{Screenshot, ScreenshotCaptured},
    tasks::{IoTaskPool, futures::check_ready},
};
use feathrise_scene_content::SurfacePresetRegistry;
use serde_json::{Value, json};
use std::{path::PathBuf, time::Duration};

const PRESET: &str = "wet_soil";
const SCREENSHOT: &str = "surface-preset-painted-scene.png";

#[derive(Resource)]
struct Capture(bevy::tasks::Task<Result<Option<Value>, String>>);

pub(super) fn center(state: &TerrainWorkflow) -> Vec3 {
    if state.surface_comparison
        && state.domain == Domain::Surface
        && let Some(raise) = state.proofs.first()
    {
        let ridge = Vec3::from_array(raise.start).midpoint(Vec3::from_array(raise.end));
        // 当前顶视的鼠标端点离镜头中心 4.18 米。按实测雕刻笔迹对准近侧端点，另一端落在平地。
        return Vec3::new(ridge.x, 0.0, ridge.z + 4.18);
    }
    state.domain.center()
}

pub(super) fn use_existing_layer(
    world: &mut World,
    state: &mut TerrainWorkflow,
) -> Result<(), String> {
    world.resource_scope(|world, session: Mut<EditorAuthoringSession>| {
        let (index, id) = session
            .draft
            .as_ref()
            .and_then(|draft| draft.surface.as_ref())
            .and_then(|surface| {
                surface
                    .layers
                    .iter()
                    .enumerate()
                    .find(|(_, layer)| layer.preset_id == PRESET)
            })
            .map(|(index, layer)| (index, layer.id.clone()))
            .ok_or("实刷对照缺少原湿泥作者层")?;
        let mut editor = world.resource_mut::<SceneEditorState>();
        // 绑定现有湿泥局部索引，保留树行选择与实际画布，不另建预设或作者层。
        crate::ui::surface_layers::bind_layer(index, Some(&id), &mut editor, &session)
            .ok_or("实刷对照的湿泥层未绑定")?;
        state.surface_layer = Some(id);
        Ok(())
    })
}

pub(super) fn frame_scene(world: &mut World, state: &TerrainWorkflow) -> Result<(), String> {
    let endpoints = state
        .first
        .zip(state.last)
        .ok_or("实刷对照缺少真实笔划端点")?;
    if (endpoints.0.y - endpoints.1.y).abs() < 0.05 {
        return Err(format!("湿泥笔划没有跨越高度变化：{endpoints:?}"));
    }
    // 公共选择模式会卸下笔刷；清空原选择后，正式青色作者蒙层也随之撤下。
    modes::validation_press_select(world)?;
    world
        .resource_mut::<LayerCandidateState>()
        .clear_for_scene_tree();
    let mut editor = world.resource_mut::<SceneEditorState>();
    editor.view = EditorView::Perspective;
    editor.orthographic = false;
    let mut view = world.resource_mut::<SceneEditorViewportState>();
    view.center = endpoints.0.midpoint(endpoints.1);
    view.extent = 15.0;
    view.yaw = 0.25;
    view.pitch = 0.95;
    Ok(())
}

pub(super) fn capture(world: &mut World, state: &mut TerrainWorkflow) -> Result<(), String> {
    if let Some(result) = world
        .get_resource_mut::<Capture>()
        .and_then(|mut capture| check_ready(&mut capture.0))
    {
        world.remove_resource::<Capture>();
        state.compare_pending = false;
        if let Some(proof) = result? {
            state.compare_proof = Some(proof);
            state.advance(Phase::Restore);
        }
        return Ok(());
    }
    if state.compare_pending
        || state.clock.phase.elapsed() < Duration::from_millis(180)
        || world.resource::<ViewportModeState>().mode != ViewportMode::Select
        || world.resource::<SceneEditorState>().tool != EditorTool::Inspect
        || !capture::ready(world, state)
    {
        return Ok(());
    }
    let view = world.resource::<SceneEditorViewportState>();
    let camera = world
        .get::<Camera>(view.camera)
        .ok_or("实刷对照相机已失效")?;
    let pose = world
        .get::<GlobalTransform>(view.camera)
        .ok_or("实刷对照没有相机姿态")?;
    let size = view.render_size.as_vec2();
    let logical = camera.logical_viewport_size().ok_or("实刷对照没有视口")?;
    let coordinates = [state.first, state.last]
        .into_iter()
        .map(|point| {
            camera
                .world_to_viewport(pose, point.ok_or("实刷对照缺少笔划探针")?)
                .map(|point| point * size / logical)
                .map_err(|error| error.to_string())
        })
        .collect::<Result<Vec<_>, _>>()?;
    let viewport = view._image.clone();
    let registry = world.resource::<SurfacePresetRegistry>();
    let preset = registry
        .resolve(PRESET)
        .ok_or("实刷对照的湿泥正式预设已失效")?;
    let recipe = json!({"preset_id": preset.id, "sources": [preset.base_color_texture_path,
        preset.normal_texture_path, preset.arm_height_texture_path],
        "projection": preset.projection, "tile_meters": preset.tile_meters});
    let directory = PathBuf::from(
        std::env::var_os("NEW_EDITOR_NATIVE_SMOKE_DIR").ok_or("实刷对照缺少独占输出目录")?,
    );
    world.spawn(Screenshot::image(viewport)).observe(
        move |event: On<ScreenshotCaptured>, mut commands: Commands| {
            let (image, path) = (event.image.clone(), directory.join(SCREENSHOT));
            let (coordinates, recipe) = (coordinates.clone(), recipe.clone());
            commands.insert_resource(Capture(IoTaskPool::get().spawn(async move {
                let rgb = image
                    .try_into_dynamic()
                    .map_err(|error| error.to_string())?
                    .to_rgb8();
                let warm_counts = coordinates
                    .iter()
                    .map(|point| {
                        let (x, y) = (point.x.round() as i32, point.y.round() as i32);
                        (-5..=5)
                            .flat_map(|dy| (-5..=5).map(move |dx| (x + dx, y + dy)))
                            .filter(|&(x, y)| {
                                x >= 0
                                    && y >= 0
                                    && x < rgb.width() as i32
                                    && y < rgb.height() as i32
                            })
                            .filter(|&(x, y)| {
                                let [r, g, b] = rgb.get_pixel(x as u32, y as u32).0;
                                r >= g && g >= b && r.saturating_sub(b) > 8
                            })
                            .count()
                    })
                    .collect::<Vec<_>>();
                if !warm_counts.iter().all(|&count| count >= 16) {
                    return Ok(None);
                }
                rgb.save(path).map_err(|error| error.to_string())?;
                Ok(Some(json!({"screenshot": SCREENSHOT, "preset": recipe,
                "painted_patch_warm_pixels": warm_counts, "lighting": "scene"})))
            })));
        },
    );
    state.compare_pending = true;
    Ok(())
}
