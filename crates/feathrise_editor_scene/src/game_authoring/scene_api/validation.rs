//! 显式验收仅访问原按钮和原系统顺序；生产门面不公开私有UI组件或相机系统参数。
use crate::{
    authoring::EditorAuthoringSession,
    components::{SceneEditorActionButton, SceneEditorBrushSlider, SceneEditorBrushSliderKind},
    resources::SceneEditorState,
    types::EditorTool,
    ui::sidebars::{EditorLeftSidebarTab, EditorSidebarTab, SceneEditorSidebarTabButton},
};
use bevy::{ecs::schedule::IntoSystemSet, prelude::*};
use feathrise_editor_ui::NumericInputDisabled;
use feathrise_environment::terrain_surface::{
    TerrainSurfaceExtension, TerrainSurfacePhase, TerrainSurfaceRenderStats,
};
use feathrise_scene::{SparseClipmapSurfaceMaterial, TerrainObjectResource};
use feathrise_scene_core::residency::SceneInstanceOwner;

pub use crate::{
    standalone::validation_fixture::SurfaceTreeStartup, types::EditorAction,
    viewport::modes::ViewportMode,
};

pub use crate::standalone::author_workflow_validation::{
    advance_surface_comparison, begin_surface_comparison, install_surface_comparison,
};

/// 返回当前真实存在、已布局且未禁用的动作按钮，不在验收中临时生成动作实体。
pub fn action_button(world: &mut World, action: EditorAction) -> Option<Entity> {
    world
        .query_filtered::<
            (Entity, &SceneEditorActionButton, &ComputedNode),
            Without<bevy::ui::InteractionDisabled>,
        >()
        .iter(world)
        .find(|(_, button, node)| button.0 == action && node.size().min_element() > 0.)
        .map(|(entity, _, _)| entity)
}

/// 与真实UI一致，验收的点击请求也只存活一帧，后续可用性仍由原输入系统决定。
pub fn invalidate_action_clicks(world: &mut World) {
    for mut click in world
        .query_filtered::<&mut feathrise_editor_ui::EditorButtonClick, With<SceneEditorActionButton>>(
        )
        .iter_mut(world)
    {
        click.invalidate();
    }
}

/// 只暴露原系统的调度身份，保证输入源先于真实相机射线，不另造相机同步系统。
pub fn camera_sync_set() -> impl SystemSet {
    crate::viewport::sync_editor_viewport_camera.into_system_set()
}

/// 当前正式多地形光标的就绪门与点击票据；用于等待真实悬停并解释被取消的按下。
pub fn ground_cursor_snapshot(world: &World) -> serde_json::Value {
    crate::authoring::terrain_ground::cursor_validation_snapshot(world)
}

pub type ActiveSurfaceMaterial = (u32, AssetId<SparseClipmapSurfaceMaterial>, TerrainSurfaceExtension);

/// 读取原地形实体上的正式绑定。稀疏 Clipmap 原地更新包装材质，须取实际内层绑定而不能只比较句柄。
pub fn active_surface_material(world: &mut World) -> Option<ActiveSurfaceMaterial> {
    use bevy::ecs::system::RunSystemOnce;
    world.run_system_once(|session: Res<EditorAuthoringSession>,
        surfaces: TerrainObjectResource<TerrainSurfaceRenderStats>,
        assets: Res<Assets<SparseClipmapSurfaceMaterial>>,
        materials: Query<(&SceneInstanceOwner, &MeshMaterial3d<SparseClipmapSurfaceMaterial>),
            With<feathrise_scene::DynamicSceneTerrainPrimitive>>| {
        let draft = session.draft.as_ref()?;
        let terrain = draft.terrain_documents.active.as_ref()?;
        let (instance, stats) = surfaces.for_saved_object(&draft.scene_id, &terrain.definition.id)?;
        if stats.phase != TerrainSurfacePhase::Active {
            return None;
        }
        let (_, material) = materials.iter().find(|(owner, _)| owner.0 == instance)?;
        Some((stats.generation, material.0.id(), assets.get(&material.0)?.base.extension.clone()))
    }).ok().flatten()
}

/// 先走真实模块页签，再用真实地表与视口编辑按钮武装笔刷。
pub fn sculpt_module_button(world: &mut World) -> Option<Entity> {
    world
        .query::<(Entity, &SceneEditorSidebarTabButton, &ComputedNode)>()
        .iter(world)
        .find_map(|(entity, tab, node)| {
            (tab.0 == EditorSidebarTab::Left(EditorLeftSidebarTab::Terrain) && !node.is_empty())
                .then_some(entity)
        })
}

pub fn press_surface_brush_mode(world: &mut World) -> Result<Option<Entity>, String> {
    let Some(entity) = crate::ui::terrain_sidebar::surface_page_button(world) else {
        return Ok(None);
    };
    crate::viewport::modes::validation_press_mode(world, ViewportMode::Edit)?;
    world
        .entity_mut(entity)
        .insert(feathrise_editor_ui::EditorButtonClick::triggered());
    Ok(Some(entity))
}

/// 首开专项只使用此页签，不调用视口编辑、拾取或地形选中入口。
pub fn surface_page_button(world: &mut World) -> Option<Entity> {
    crate::ui::terrain_sidebar::surface_page_button(world)
}

pub(crate) fn require_clean_surface_startup(world: &World) -> Result<&EditorAuthoringSession, String> {
    let session = world.resource::<EditorAuthoringSession>();
    let editor = world.resource::<SceneEditorState>();
    if editor.dirty || !session.undo.is_empty() || editor.save_requested
        || world.resource::<crate::viewport::modes::ViewportModeState>().mode != ViewportMode::Select
    {
        return Err("地表首开专项的视口已退出选择模式或作者草稿已修改".into());
    }
    Ok(session)
}

fn require_untouched_surface_startup(world: &World) -> Result<&EditorAuthoringSession, String> {
    let session = require_clean_surface_startup(world)?;
    if world.resource::<crate::viewport::LayerCandidateState>().selected.is_some() {
        return Err("地表首开专项已有选择".into());
    }
    Ok(session)
}

pub fn check_surface_startup_before_open(world: &World) -> Result<(), String> {
    let session = require_untouched_surface_startup(world)?;
    let draft = session.draft.as_ref().ok_or("首开专项缺少原场景草稿")?;
    let Some([terrain]) = draft.manifest.terrains.as_deref() else {
        return Err("首开专项需要唯一独立地形".into());
    };
    if !terrain.enabled || terrain.surface_path.is_none()
        || draft.terrain_documents.active.is_some() || draft.terrain_documents.loading
        || draft.surface.is_some() || world.resource::<SceneEditorState>().terrain_canvas_target.is_some()
    {
        return Err("首开专项需要有已保存地表、尚未载入作者画布的初始场景".into());
    }
    Ok(())
}

pub fn observe_surface_startup(world: &mut World) -> Result<Option<serde_json::Value>, String> {
    let session = require_untouched_surface_startup(world)?;
    let Some(draft) = session.draft.as_ref() else { return Ok(None); };
    let Some(canvas) = draft.terrain_documents.active.as_ref() else { return Ok(None); };
    let Some(surface) = draft.surface.as_ref() else { return Ok(None); };
    let [layer] = surface.layers.as_slice() else {
        return Err("首开专项需要恰好一条已保存地表层".into());
    };
    if layer.preset_id != "wet_soil" || canvas.definition.surface_path.is_none()
        || draft.surface_indices.is_none() || draft.surface_weights.is_none()
    {
        return Err("首开专项未载入湿泥定义与成对作者源".into());
    }
    let (scene, revision, terrain, layer_id) = (
        draft.scene_id.clone(), session.surface_revision, canvas.definition.id.clone(), layer.id.clone(),
    );
    let row = crate::ui::surface_layers::visible_layer_text(world, &scene, revision, &layer_id);
    Ok(row.map(|label| serde_json::json!({
        "initial_canvas_unfocused": true,
        "scene_id": scene.as_str(),
        "terrain_id": terrain.as_str(),
        "layer_id": layer_id,
        "preset_id": "wet_soil",
        "visible_row": label,
    })))
}

/// 只读取绘制系统实际消费的地表半径及其公共滑块实体，禁止用验收状态覆盖数值。
pub fn surface_brush_radius(world: &mut World) -> Option<(Entity, f32)> {
    let editor = world.resource::<SceneEditorState>();
    if editor.tool != EditorTool::Surface {
        return None;
    }
    let radius = editor.brush_radius;
    world
        .query_filtered::<
            (Entity, &SceneEditorBrushSlider, &ComputedNode),
            Without<NumericInputDisabled>,
        >()
        .iter(world)
        .find_map(|(entity, slider, node)| {
            (slider.0 == SceneEditorBrushSliderKind::Radius && !node.is_empty())
                .then_some((entity, radius))
        })
}
