//! 显式独立编辑器验收夹具：原坐标创建→原保存按钮→原正式交接，不维护另一套保存逻辑。

use feathrise_editor_ui::UiInteraction;
#[path = "validation_fixture_scene_tools.rs"]
mod scene_tools;
#[path = "geometry_unification_validation/mod.rs"]
mod geometry_unification;
#[path = "chunk_lod_validation.rs"]
mod chunk_lod;
#[path = "scene_tree_validation/wind_zone_timing.rs"]
mod frame_timing;
#[path = "plane_validation.rs"]
mod plane;
#[cfg(feature = "validation")]
#[path = "scene_tree_validation.rs"]
pub(super) mod scene_tree;
#[cfg(feature = "validation")]
#[path = "save_drafts.rs"]
pub mod save_drafts;
#[cfg(test)]
#[path = "validation_fixture_tests.rs"]
mod tests;
pub use super::author_workflow_validation::AuthorWorkflowProof;
use super::author_workflow_validation::blender_mesh;
#[cfg(feature = "validation")]
pub use blender_mesh::blender_source_fixture;
pub use scene_tools::{SceneToolProof, PaintSourceProof};
pub(super) use scene_tools::open_scene_tree;
pub(crate) use chunk_lod::{reveal_property_control, ui_visible};
pub use geometry_unification::GeometryUnificationProof;
#[cfg(feature = "validation")]
pub use scene_tree::{SurfaceTreeStartup, install_surface_layer_fill_validation};

#[cfg(feature = "validation")]
pub use feathrise_editor_workbench::status_bar::types::{StatusAction, StatusTextRole};

/// 读已布局且可见的原状态栏，不以后台资源代替用户实际看到的文字。
#[cfg(feature = "validation")]
pub fn status_text(world: &mut World, role: StatusTextRole) -> Option<String> {
    use feathrise_editor_workbench::status_bar::components::StatusText;
    world.query::<(Entity, &StatusText, &Text)>().iter(world)
        .find(|(entity, text, _)| text.0 == role && ui_visible(world, *entity))
        .map(|(_, _, text)| text.0.clone())
}

#[cfg(feature = "validation")]
pub fn status_button(world: &mut World, action: StatusAction) -> Option<Entity> {
    use feathrise_editor_workbench::status_bar::components::StatusButton;
    world.query::<(Entity, &StatusButton)>().iter(world)
        .find(|(entity, button)| button.0 == action && ui_visible(world, *entity))
        .map(|(entity, _)| entity)
}

#[cfg(feature = "validation")]
/// 两份验收文件都在使用中的材质之前插入同名闲置项，显式检验文件范围和引用重排。
pub fn add_unused_material(doc: &mut serde_json::Value, scene_bin: Option<&[u8]>) -> Result<(), String> {
    use serde_json::json;
    doc["materials"].as_array_mut().ok_or("验收文件缺少材质")?.insert(0, json!({"name":"验收闲置材质"}));
    for mesh in doc["meshes"].as_array_mut().ok_or("验收文件缺少网格")? {
        for primitive in mesh["primitives"].as_array_mut().ok_or("验收文件缺少图元")? {
            if let Some(index) = primitive["material"].as_u64() { primitive["material"] = json!(index + 1); }
        }
    }
    if let Some(binary) = scene_bin {
        let hash = feathrise_editor_animation_model::data::GlbStructure::scene_geometry_hash(doc, binary);
        let marker = doc["nodes"].as_array_mut().ok_or("验收主文件缺少节点")?.iter_mut()
            .find(|node| node["extras"]["feathrise_geometry_hash"].is_string()).ok_or("未找到主场景配方摘要")?;
        marker["extras"]["feathrise_geometry_hash"] = json!(hash);
    }
    Ok(())
}

/// 自有夹具专项只形成待保存的真实作者修改；完成后宿主继续使用原 Save 与 F12。
pub fn request_geometry_unification(world: &mut World) -> Result<(), String> { geometry_unification::request(world) }
pub fn geometry_unification_result(world: &World) -> Option<GeometryUnificationProof> { geometry_unification::result(world) }
pub fn verify_geometry_unification_saved(asset_root: &std::path::Path, proof: &GeometryUnificationProof) -> Result<(), String> {
    geometry_unification::verify_saved(asset_root, proof)
}

use crate::{
    authoring::{
        DraftSaveTask, EditorAuthoringSession, EditorCommand,
        WaterFileHandoff,
        basic_shapes::{BasicShapeState, CuboidCreationRequest},
    },
    components::SceneEditorActionButton,
    resources::SceneEditorState,
    types::EditorAction,
};
#[cfg(feature = "validation")]
pub(crate) use feathrise_editor_file_manager_model::validation::key_state;
pub(crate) use feathrise_editor_file_manager_model::validation::window_event;
use bevy::prelude::*;
#[cfg(feature = "validation")]
use bevy::input::{ButtonState, keyboard::{Key, KeyboardInput}};
use feathrise_scene_content::{SceneId, ScenePlacementAssetTarget};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

const POSITION: [f32; 3] = [4.0, 1.0, 0.0];

/// 布局验收须等到操作系统的客户区与 Bevy 的请求一致，再读取实际控件和截图。
#[cfg(feature = "validation")]
pub(super) fn native_window(window: Entity) -> Result<(UVec2, bool), String> {
    bevy::winit::WINIT_WINDOWS.with_borrow(|windows| windows.get_window(window).map(|window| {
        let size = window.inner_size();
        (UVec2::new(size.width, size.height), window.is_maximized())
    })).ok_or_else(|| "布局验收缺少原生主窗口".into())
}

/// 窗口后端可能覆盖合成事件。场景和模型验收都要求窗口与画布实际采到同一物理像素。
#[cfg(feature = "validation")]
pub(crate) fn canvas_sampled_cursor<C: Component>(world: &mut World, window: Entity, cursor: bevy::math::DVec2) -> bool {
    use bevy::ui::{RelativeCursorPosition, UiGlobalTransform};
    let expected = cursor.round().as_vec2();
    if world.get::<Window>(window).and_then(Window::physical_cursor_position) != Some(expected) {
        return false;
    }
    world.query_filtered::<(&UiGlobalTransform, &ComputedNode, &RelativeCursorPosition), With<C>>()
        .single(world).is_ok_and(|(layout, node, sampled)| {
            sampled.cursor_over() && sampled.normalized.is_some()
                && sampled.normalized == node.normalize_point(*layout, expected)
        })
}

/// 截图前同时核对原数值根和它已布局的可见文字，避免在属性回显消息尚未消费时取证。
#[cfg(feature = "validation")]
pub fn numeric_displayed(world: &mut World, root: Entity, expected: f32) -> bool {
    use feathrise_editor_ui::{NumericInputConfig, NumericInputDisplayText, NumericInputValue, format_numeric_value};
    let (Some(value), Some(config)) = (world.get::<NumericInputValue>(root), world.get::<NumericInputConfig>(root))
        else { return false; };
    if value.0.as_f32() != Some(expected) { return false; }
    let display = format_numeric_value(value.0, config.0);
    world.query::<(Entity, &NumericInputDisplayText, &Text)>().iter(world)
        .any(|(entity, label, text)| label.root == root && text.as_str() == display && ui_visible(world, entity))
}

/// 等真实属性框获得焦点后，走窗口文本和回车提交，避免切帧时把数值投给旧姿势。
#[cfg(feature = "validation")]
pub fn type_numeric(world: &mut World, entity: Option<Entity>, text: &str) -> Result<bool, String> {
    if entity.is_none() || world.resource::<feathrise_editor_ui::ActiveNumericInput>().entity != entity {
        return Ok(false);
    }
    let window = world.query_filtered::<Entity, With<bevy::window::PrimaryWindow>>()
        .single(world).map_err(|error| error.to_string())?;
    let key = Key::Character(text.into());
    window_event(world, KeyboardInput { window, key_code: KeyCode::Digit2, logical_key: key.clone(),
        state: ButtonState::Pressed, repeat: false, text: Some(text.into()) });
    key_state(world, window, KeyCode::Digit2, key, ButtonState::Released);
    key_state(world, window, KeyCode::Enter, Key::Enter, ButtonState::Pressed);
    key_state(world, window, KeyCode::Enter, Key::Enter, ButtonState::Released);
    Ok(true)
}

/// 使用已绑定当前标签的正式顶栏按钮，临时按钮会被公共工作区判作过期手势。
pub(super) fn press_preset_save(world: &mut World) -> bool {
    let save = world.query_filtered::<(Entity, &SceneEditorActionButton), Without<bevy::ui::InteractionDisabled>>()
        .iter(world)
        .find_map(|(entity, action)| (action.0 == EditorAction::Save && ui_visible(world, entity)).then_some(entity));
    let Some(save) = save else { return false; };
    world.entity_mut(save).insert(feathrise_editor_ui::EditorButtonClick::triggered());
    true
}

/// 暂停在显式保存或场景切换阶段，仍从真实请求入口排队并执行原派发检查。
pub fn request_waiting_saved_play(world: &mut World, waiting_for_save: bool) {
    use bevy::ecs::system::RunSystemOnce;

    world.init_resource::<super::StandaloneEditorMode>();
    world.init_resource::<EditorAuthoringSession>();
    world.init_resource::<SceneEditorState>();
    {
        let mut editor = world.resource_mut::<SceneEditorState>();
        editor.save_requested = waiting_for_save;
        editor.scene_transition_in_progress = !waiting_for_save;
    }
    world.run_system_once(|mut play: super::StandalonePlayRequest, mut editor: ResMut<SceneEditorState>| {
        assert!(play.request(&mut editor));
    }).unwrap();
    world.run_system_once(super::systems::publish_saved_play).unwrap();
}

/// 安装权限独立于可变阶段资源；resource_scope暂时借出Fixture时，嵌套原动作仍属同一验收。
#[derive(Resource)]
struct FixtureInstalled;

/// 固定文本只属于本轮自有验收工程，不参与游戏加载的场景/预设源。
pub const CLOSE_DOCUMENT_PATH: &str = crate::ui::asset_preview::documents::validation::PATH;

/// 实窗关闭回归先用原环境作者入口建立真实草稿，再模拟界面脏标记提前清零。
pub const CLOSE_SCENE_SKYBOX_YAW: f32 = 37.0;

pub fn edit_close_scene_with_stale_dirty_marker(world: &mut World) -> Result<u64, String> {
    if !world.contains_resource::<FixtureInstalled>() {
        return Err("场景保存验收未安装".into());
    }
    world.resource_scope(|world, mut session: Mut<EditorAuthoringSession>| {
        let mut editor = world.resource_mut::<SceneEditorState>();
        let draft = session.draft.as_ref().filter(|draft| {
            draft.scene_id.as_str() == "M1-SAMPLE" && editor.selected_scene_id.as_ref() == Some(&draft.scene_id)
        }).ok_or("场景关闭验收必须持有本轮样例草稿")?;
        if editor.dirty || editor.save_requested || session.saving || session.has_scene_data_changes() {
            return Err("场景关闭验收要求先完成原场景保存".into());
        }
        let before = draft.manifest.environment.clone();
        let mut after = before.clone();
        after.skybox_yaw_degrees = CLOSE_SCENE_SKYBOX_YAW;
        after.validate()?;
        crate::authoring::commit_environment_change(&mut session, &mut editor, before, after, "关闭验收环境草稿");
        if !editor.dirty || !session.has_scene_data_changes() {
            return Err("原环境编辑没有生成待保存场景数据".into());
        }
        editor.dirty = false; // 仅注入截图中的脏标记分歧，仍由原保存系统写盘与产生成功回执。
        Ok(session.successful_save_sequence)
    })
}

pub fn close_scene_save_sequence(world: &World, pending_data: bool) -> Option<u64> {
    let editor = world.get_resource::<SceneEditorState>()?;
    let session = world.get_resource::<EditorAuthoringSession>()?;
    let draft = session.draft.as_ref()?;
    (draft.scene_id.as_str() == "M1-SAMPLE" && editor.selected_scene_id.as_ref() == Some(&draft.scene_id)
        && draft.manifest.environment.skybox_yaw_degrees == CLOSE_SCENE_SKYBOX_YAW
        && !editor.dirty && !editor.save_requested && !session.saving && session.has_scene_data_changes() == pending_data)
        .then_some(session.successful_save_sequence)
}

pub fn request_close_document(world: &mut World) -> Result<(), String> {
    if !world.contains_resource::<FixtureInstalled>() { return Err("普通文档验收未安装".into()); }
    crate::ui::asset_preview::documents::validation::open(world)
}

pub fn close_document_ready(world: &World) -> Result<bool, String> {
    if !world.contains_resource::<FixtureInstalled>() { return Err("普通文档验收未安装".into()); }
    crate::ui::asset_preview::documents::validation::ready(world)
}

pub fn edit_close_document(world: &mut World) -> Result<serde_json::Value, String> {
    if !world.contains_resource::<FixtureInstalled>() { return Err("普通文档验收未安装".into()); }
    crate::ui::asset_preview::documents::validation::edit(world)
}

pub fn close_document_snapshot(world: &World) -> Option<serde_json::Value> {
    if !world.contains_resource::<FixtureInstalled>() { return None; }
    crate::ui::asset_preview::documents::validation::snapshot(world)
}

/// 语言专项已在宿主确认独占工程，仅开启普通文档探针，不启动场景验收驱动。
#[cfg(feature = "validation")]
pub fn install_locale_document_probe(app: &mut App) {
    app.insert_resource(FixtureInstalled);
}

#[cfg(feature = "validation")]
pub fn redo_locale_document(world: &mut World) -> Result<(), String> {
    if !world.contains_resource::<FixtureInstalled>() {
        return Err("普通文档验收未安装".into());
    }
    crate::ui::asset_preview::documents::validation::redo(world)
}

/// 只有正式作者事务的回执才能完成；宿主可写入自己的验收报告，不持有私有作者资源。
#[derive(Clone, Debug, serde::Serialize)]
pub struct SavedEditProof {
    pub scene_id: String,
    pub source_project_root: PathBuf,
    pub source_asset_root: PathBuf,
    pub new_placement_id: Option<String>,
    pub translation: [f32; 3],
    pub original_save_sequence: u64,
    pub final_save_sequence_before: u64,
    pub successful_save_sequence: u64,
    /// 保留顶栏本轮场景保存的完整写入范围，供宿主与独立重开的文件对照。
    #[cfg(feature = "validation")]
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub save_files: Vec<serde_json::Value>,
    #[cfg(feature = "validation")]
    final_ticket: u64,
    /// 整平地基先写高度，再保存场景。两次回执分别核验，即使两张票的数值相同。
    #[cfg(feature = "validation")]
    #[serde(skip_serializing_if = "Option::is_none")]
    height_ticket: Option<u64>,
    pub author_revision_before: u64,
    pub author_revision_after: u64,
    pub draft_clean: bool,
    pub handoff_complete: bool,
    pub complete: bool,
    pub error: Option<String>,
    pub scene_tools: Option<SceneToolProof>,
    pub geometry_unification: Option<GeometryUnificationProof>,
    pub author_tools: Option<AuthorWorkflowProof>,
    pub chunk_lod: Option<serde_json::Value>,
    pub plane: Option<serde_json::Value>,
    pub blender_mesh: Option<serde_json::Value>,
    pub scene_tree: Option<serde_json::Value>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Idle,
    Creating,
    #[cfg(feature = "validation")]
    SceneTree(scene_tree::Step),
    Plane,
    BlenderMesh,
    ChunkLod,
    GeometryUnification,
    SceneTools,
    AuthorTools,
    SaveButton,
    SavePulse,
    Saving,
    #[cfg(feature = "validation")]
    SourceGlbAfterSave,
    Complete,
    Failed,
}

#[derive(Resource)]
struct Fixture {
    phase: Phase,
    proof: Option<SavedEditProof>,
    scene_id: Option<SceneId>,
    count_before: usize,
    save_button: Option<Entity>,
    click_pulse: Option<Entity>,
    started_at: Instant,
}

/// 普通会话不安装资源或帧系统；必须同时显式提供隔离验收目录和SAVE=1。
pub fn install(app: &mut App) -> bool {
    if std::env::var_os("NEW_EDITOR_NATIVE_SMOKE_DIR").is_none()
        || std::env::var("NEW_EDITOR_NATIVE_SMOKE_SAVE").as_deref() != Ok("1")
    {
        return false;
    }
    if super::author_workflow_validation::animation_edit_only() {
        super::author_workflow_validation::install(app);
        app.insert_resource(FixtureInstalled);
        return false; // 此专项只写独立动画资产，不启动场景新增摆放与水域交接。
    }
    if !app.world().contains_resource::<Fixture>() {
        scene_tools::install(app);
        geometry_unification::install(app);
        super::author_workflow_validation::install(app);
        app.insert_resource(FixtureInstalled).insert_resource(Fixture {
            phase: Phase::Idle,
            proof: None,
            scene_id: None,
            count_before: 0,
            save_button: None,
            click_pulse: None,
            started_at: Instant::now(),
        })
        .add_systems(Last, drive);
    }
    true
}

fn primary_focus(world: &mut World) -> Option<bool> {
    world.query_filtered::<&Window, With<bevy::window::PrimaryWindow>>()
        .single(world).ok().map(|window| window.focused)
}

/// 在原场景 3D 画布就绪后请求一次保存验收；默认新增底面贴地的 2 米立方体。
pub fn request_edit_and_save(world: &mut World, scene_id: &str) -> Result<(), String> {
    if !world.contains_resource::<Fixture>() {
        return Err("保存验收夹具未显式启用".into());
    }
    if world.resource::<Fixture>().phase != Phase::Idle {
        return Err("本实例的保存验收已经请求，不能重复添加对象".into());
    }
    if !super::preview_ready_for(world, scene_id) {
        return Err("原场景作者3D尚未就绪".into());
    }
    if let Some(reason) = super::saved_play_blocker(world) {
        return Err(reason);
    }
    let map = SceneId::parse(scene_id)?;
    let paths = feathrise_editor_core::editor_project_paths().ok_or("验收实例未绑定独立工程来源")?;
    #[cfg(feature = "validation")]
    if scene_tree::enabled() {
        scene_tree::preflight(paths.project_root(), &map)?;
        // 后台启动的夹具可能没有焦点。只在首次派发前补发窗口事件，后续失焦测试仍走原输入门。
        if primary_focus(world) == Some(false) {
            eprintln!("场景树验收开始时主窗口未聚焦，正在投递夹具焦点事件");
            crate::ui::file_manager_validation::fixture_focus(world);
        }
    }
    #[cfg(feature = "validation")]
    let choose_glb = scene_tree::enabled() && scene_tree::choose_glb_only();
    #[cfg(not(feature = "validation"))]
    let choose_glb = false;
    #[cfg(feature = "validation")]
    let without_cube = choose_glb || (scene_tree::enabled()
        && (scene_tree::blender_handoff_only() || scene_tree::materials_only() || scene_tree::placement_copy_only() || scene_tree::history_only()));
    #[cfg(not(feature = "validation"))]
    let without_cube = choose_glb;
    let session = world.resource::<EditorAuthoringSession>();
    let draft = session.draft.as_ref().ok_or("原场景草稿未就绪")?;
    let count_before = draft.placements.placements.len();
    let revision = session.revision;
    let sequence = session.successful_save_sequence;
    let save_button = world
        .query::<(Entity, &SceneEditorActionButton)>()
        .iter(world)
        .find_map(|(entity, action)| (action.0 == EditorAction::Save).then_some(entity))
        .ok_or("原保存场景按钮尚未生成")?;
    // Blender 往返在原位保留外链目标，坐标创建入口负责新增用于对照的同伴。
    let position = if blender_mesh::enabled() { blender_mesh::PEER_POSITION } else { POSITION };
    // 选入与 Blender 交接专项只操作各自的模型，保持其余场景与保存基线干净。
    if !without_cube {
        if plane::enabled() {
            crate::ui::terrain_objects::validation_request_plane(world, POSITION)?;
        } else {
            let mut shapes = world.get_resource_mut::<BasicShapeState>().ok_or("原基础网格作者系统未安装")?;
            if shapes.creation_request.is_some() { return Err("原网格创建槽已经占用".into()); }
            shapes.creation_identity = Some((map.clone(), revision));
            shapes.creation_request = Some(CuboidCreationRequest {
                layer: Default::default(),
                target: ScenePlacementAssetTarget::DEFAULT_CUBOID, position: Some(Vec3::from_array(position)),
            });
        }
    }
    let mut fixture = world.resource_mut::<Fixture>();
    fixture.phase = Phase::Creating;
    #[cfg(feature = "validation")]
    if without_cube {
        fixture.phase = Phase::SceneTree(scene_tree::Step::Open);
    }
    fixture.scene_id = Some(map);
    fixture.count_before = count_before;
    fixture.save_button = Some(save_button);
    fixture.started_at = Instant::now();
    fixture.proof = Some(SavedEditProof {
        scene_id: scene_id.into(),
        source_project_root: paths.project_root().to_owned(),
        source_asset_root: paths.asset_root().to_owned(),
        new_placement_id: None,
        translation: position,
        original_save_sequence: sequence,
        final_save_sequence_before: sequence,
        successful_save_sequence: sequence,
        #[cfg(feature = "validation")]
        save_files: Vec::new(),
        #[cfg(feature = "validation")]
        final_ticket: 0,
        #[cfg(feature = "validation")]
        height_ticket: None,
        author_revision_before: revision,
        author_revision_after: revision,
        draft_clean: false,
        handoff_complete: false,
        complete: false,
        error: None,
        scene_tools: None,
        geometry_unification: None,
        author_tools: None,
        chunk_lod: None,
        plane: None,
        blender_mesh: None,
        scene_tree: None,
    });
    Ok(())
}

pub fn result(world: &World) -> Option<SavedEditProof> {
    world.get_resource::<Fixture>()?.proof.clone()
}

pub fn author_tools_enabled() -> bool {
    super::author_workflow_validation::enabled()
}

pub fn begin_animation_edit(world: &mut World) -> Result<(), String> {
    if !super::author_workflow_validation::animation_edit_only()
        || !super::author_workflow_validation::begin(world)?
    {
        return Err("动画编辑窗口验收未显式启用".into());
    }
    Ok(())
}

pub fn advance_animation_edit(world: &mut World) -> Option<AuthorWorkflowProof> {
    super::author_workflow_validation::animation_edit_only()
        .then(|| super::author_workflow_validation::advance(world))
        .flatten()
}

/// 只读验收图真正打开的作者文档，用于退出后重开核对。
pub fn current_author_snapshot(world: &World) -> Option<serde_json::Value> {
    if std::env::var_os("NEW_EDITOR_NATIVE_SMOKE_DIR").is_none() {
        return None;
    }
    let session = world.get_resource::<EditorAuthoringSession>()?;
    let draft = session.draft.as_ref()?;
    let large_fixture = blender_mesh::enabled();
    #[cfg(feature = "validation")]
    let large_fixture = large_fixture || scene_tree::mesh_stress();
    if draft.scene_id.as_str() != "M1-SAMPLE"
        || (!large_fixture && draft.placements.placements.len() > 16)
        || draft
            .manifest
            .terrains
            .as_ref()
            .is_some_and(|objects| objects.len() > 4)
        || draft
            .water
            .as_ref()
            .is_some_and(|water| water.rivers.len() > 4)
    {
        return None;
    }
    Some(
        serde_json::json!({"scene_id":draft.scene_id.as_str(),"terrains":draft.manifest.terrains,
        "skybox_yaw_degrees":draft.manifest.environment.skybox_yaw_degrees,
        "placements":draft.placements.placements,"surface":draft.surface,"vegetation":draft.vegetation,
        "water":draft.water,"root_vegetation":crate::authoring::terrain_documents::root_vegetation::source(draft)
            .and_then(|source|source.vegetation),
        "focused_terrain":draft.terrain_documents.active.as_ref().map(|active|active.definition.id.as_str())}),
    )
}

/// 重开记录只在同一摆放的正式碰撞已经能回答物理查询时采样。
pub fn current_author_runtime_snapshot(world: &mut World) -> Option<serde_json::Value> {
    let mut snapshot = current_author_snapshot(world)?;
    if let Some(record) = blender_mesh::saved_model(world) {
        snapshot["blender_mesh_collision"] = blender_mesh::saved_collision(world, &record)?;
    }
    if std::env::var("FEATHRISE_PLANE_VALIDATION").as_deref() == Ok("surface") {
        let draft = world.resource::<EditorAuthoringSession>().draft.as_ref()?;
        if let Some(record) = draft.placements.placements.iter().find(|r|
            r.translation == POSITION && r.asset_path == draft.placements_path()).cloned() {
            snapshot["plane_collision"] = plane::collision(world, &record)?;
        }
    }
    #[cfg(feature = "validation")]
    if std::env::var("FEATHRISE_SCENE_TREE_REOPEN_VALIDATION").as_deref() == Ok("1") {
        snapshot["reopened_source_node"] = scene_tree::reopened_source_position(world)?;
    }
    Some(snapshot)
}

/// 同一有限验收World的内容与真实历史元数据；不复制命令正文、整条历史或像素来证明恢复。
pub fn recovery_author_snapshot(world: &World) -> Option<serde_json::Value> {
    if !world.contains_resource::<FixtureInstalled>() { return None; }
    let author = current_author_snapshot(world)?;
    let session = world.get_resource::<EditorAuthoringSession>()?;
    Some(serde_json::json!({
        "author": author,
        "revision": session.revision,
        "undo_len": session.undo.len(),
        "redo_len": session.redo.len(),
        "undo_tail": session.undo.last().map(|command| history_identity(command, 0)),
        "redo_tail": session.redo.last().map(|command| history_identity(command, 0)),
        "scope": "same_world_history_metadata_and_bounded_current_document"
    }))
}

fn history_identity(command: &EditorCommand, depth: u8) -> serde_json::Value {
    // 只读末条记录的种类和固定对象身份；相同App内比较，不把该内部种类编号当文件协议。
    let kind = format!("{:?}", std::mem::discriminant(command));
    match command {
        EditorCommand::TerrainCanvas {id, command} if depth < 4 => serde_json::json!({
            "kind": kind, "terrain": id.as_str(), "inner": history_identity(command, depth + 1)
        }),
        EditorCommand::RootWater(inner) if depth < 4 => serde_json::json!({
            "kind": kind, "inner": history_identity(inner, depth + 1)
        }),
        EditorCommand::PlacementAdded(record) | EditorCommand::PlacementRemoved {record, ..} => {
            serde_json::json!({"kind":kind,"placement":record.id})
        }
        EditorCommand::PlacementChanged {before, ..} => serde_json::json!({"kind":kind,"placement":before.id}),
        _ => serde_json::json!({"kind":kind}),
    }
}

/// 重开验收通过原画布选择入口读取已保存私有文档；不直接填充草稿或把文件值冒充World采用。
pub fn focus_validation_document(world: &mut World) -> Result<bool, String> {
    if std::env::var_os("NEW_EDITOR_NATIVE_SMOKE_DIR").is_none() {
        return Err("未显式启用原生验收".into());
    }
    use crate::authoring::terrain_documents::{self, TerrainDocumentTask};
    use crate::ui::terrain_objects::TerrainObjectsEditorState;
    let session = world.resource::<EditorAuthoringSession>();
    let draft = session.draft.as_ref().ok_or("原场景草稿尚未载入")?;
    if draft.scene_id.as_str() != "M1-SAMPLE" {
        return Err("重开验收不能选择其他场景画布".into());
    }
    let target = draft
        .manifest
        .terrains
        .as_ref()
        .and_then(|objects| objects.first())
        .map(|object| object.id.clone())
        .ok_or("示例场景缺少地形画布")?;
    if draft
        .terrain_documents
        .active
        .as_ref()
        .is_some_and(|active| active.definition.id == target)
        && terrain_documents::canvas_writable(session, world.resource::<SceneEditorState>())
    {
        return Ok(true);
    }
    if draft.terrain_documents.loading {
        return Ok(false);
    }
    let accepted = world.resource_scope(|world, session: Mut<EditorAuthoringSession>| {
        world.resource_scope(|world, mut task: Mut<TerrainDocumentTask>| {
            terrain_documents::request_focus(
                &mut task,
                &mut world.resource_mut::<TerrainObjectsEditorState>(),
                session.draft.as_ref().unwrap(),
                &target,
            )
        })
    });
    if accepted {
        world.resource_mut::<SceneEditorState>().terrain_canvas_target = Some(target);
    }
    Ok(false)
}

/// 仅已显式启用的有限夹具可返回原场景页；调用者负责在原Input消费后清理脉冲实体。
pub fn request_scene_tab(world: &mut World) -> Result<Entity, String> {
    if !world.contains_resource::<FixtureInstalled>() {
        return Err("保存验收夹具未显式启用，不能代发场景标签动作".into());
    }
    use crate::ui::vegetation_preset_editor::{PresetEditorAction, PresetEditorButton};
    // 与原场景标签同一入口，不改活动页、相机或技能标签；真实Presentation决定场景预览何时恢复。
    Ok(world
        .spawn((
            PresetEditorButton(PresetEditorAction::ActivateSceneTab),
            feathrise_editor_ui::EditorButtonClick::triggered(),
            UiInteraction::Pressed,
        ))
        .id())
}

fn fail(fixture: &mut Fixture, reason: impl Into<String>) {
    fixture.phase = Phase::Failed;
    if let Some(proof) = fixture.proof.as_mut() {
        proof.error = Some(reason.into());
    }
}

/// 只读固定资源、一个末尾作者记录和一个保存按钮；真正写盘、派生及交接仍由原后台任务完成。
fn drive(world: &mut World) {
    world.resource_scope(|world, mut fixture: Mut<Fixture>| {
        if let Some(entity) = fixture.click_pulse.take()
            && let Ok(mut button) = world.get_entity_mut(entity)
        {
            button.insert((UiInteraction::None, feathrise_editor_ui::EditorButtonClick::default()));
        } // 原Input已消费上一帧单次释放脉冲，不能在后续Changed中重复保存。
        if matches!(fixture.phase, Phase::Idle | Phase::Complete | Phase::Failed) { return; }
        let budget = if super::author_workflow_validation::enabled() { 600 } else { 180 };
        // 百件专项包含所有摆放的编辑同步与强制重载两轮等待。
        #[cfg(feature = "validation")]
        let budget = if scene_tree::mesh_stress() { 600 } else { budget };
        if fixture.started_at.elapsed() > Duration::from_secs(budget) {
            let phase = fixture.phase;
            #[cfg(feature = "validation")]
            let detail = if matches!(phase, Phase::SceneTree(scene_tree::Step::NativeMesh(_) | scene_tree::Step::BlenderHandoff(_))) {
                let mesh = world.get_resource::<crate::authoring::mesh_edit::MeshEditState>();
                let mesh = mesh.map_or_else(|| "无网格状态".into(), |mesh| format!(
                    "编辑 {}，输入就绪 {}，手势 {}，等待确认 {}；{}", mesh.active(), mesh.input_ready(), mesh.moving(),
                    mesh.committing(), mesh.validation_motion_status()));
                let projection = world.get_resource::<crate::ui::scene_source_glb::SceneProjection>()
                    .map_or_else(|| "无场景投影".into(), |projection| projection.validation_status(world));
                format!("；网格状态：{mesh}；场景投影：{projection}")
            } else if matches!(phase, Phase::SceneTree(scene_tree::Step::History)) {
                scene_tree::history::diagnostic(world)
            } else { String::new() };
            #[cfg(not(feature = "validation"))]
            let detail = String::new();
            fail(&mut fixture, format!("原编辑保存验收超时（{phase:?}）：{}{detail}", super::author_status(world).unwrap_or("未知状态")));
            return;
        }
        let map = fixture.scene_id.clone().expect("活跃夹具必须冻结场景");
        let session = world.resource::<EditorAuthoringSession>();
        let editor = world.resource::<SceneEditorState>();
        if editor.selected_scene_id.as_ref() != Some(&map)
            || session.draft.as_ref().is_none_or(|draft| draft.scene_id != map)
        {
            fail(&mut fixture, "保存验收期间作者场景身份发生变化"); return;
        }
        match fixture.phase {
            Phase::Creating => {
                let proof = fixture.proof.as_ref().expect("活跃夹具必须有证据");
                let record = session.draft.as_ref().and_then(|draft| draft.placements.placements.last());
                let accepted = record.filter(|record| {
                    session.draft.as_ref().is_some_and(|draft| draft.placements.placements.len() == fixture.count_before + 1)
                        && session.revision != proof.author_revision_before && editor.dirty
                        && record.asset_target == if plane::enabled() { plane::target() } else { ScenePlacementAssetTarget::DEFAULT_CUBOID }
                        && record.translation == proof.translation
                        && matches!(session.undo.last(), Some(EditorCommand::PlacementAdded(added)) if added.id == record.id)
                });
                if let Some(record) = accepted {
                    let record = record.clone();
                    let id = record.id.clone();
                    let revision = session.revision;
                    let proof = fixture.proof.as_mut().unwrap();
                    proof.new_placement_id = Some(id.clone());
                    proof.author_revision_after = revision;
                    #[cfg(feature = "validation")]
                    if scene_tree::enabled() {
                        fixture.phase = Phase::SceneTree(scene_tree::Step::Open);
                        return;
                    }
                    if plane::enabled() {
                        plane::begin(world, record);
                        fixture.phase = Phase::Plane;
                        return;
                    }
                    if blender_mesh::enabled() {
                        match blender_mesh::begin(world, record) {
                            Ok(()) => fixture.phase = Phase::BlenderMesh,
                            Err(error) => fail(&mut fixture, error),
                        }
                        return;
                    }
                    match chunk_lod::begin(world, &id) {
                        Ok(true) => { fixture.phase = Phase::ChunkLod; return; }
                        Ok(false) => {}
                        Err(error) => { fail(&mut fixture, error); return; }
                    }
                    begin_geometry_unification(world, &mut fixture);
                } else if !plane::enabled() && world.resource::<BasicShapeState>().creation_request.is_none() {
                    let detail = format!("{}，修订 {} → {}，阻止拾取 {}，保存中 {}",
                        editor.status, proof.author_revision_before, session.revision, editor.suppress_world_pick_this_frame, session.saving);
                    fail(&mut fixture, format!("原坐标创建未受理：{detail}，主窗口焦点 {:?}", primary_focus(world)));
                }
            }
            #[cfg(feature = "validation")]
            Phase::SceneTree(mut step) => {
                let fixture = &mut *fixture;
                let proof = fixture.proof.as_mut().unwrap();
                match scene_tree::advance(world, &mut step, proof.new_placement_id.as_deref().unwrap_or_default(),
                    &mut proof.author_revision_after, &mut fixture.click_pulse) {
                    Ok(Some(tree)) => {
                        proof.scene_tree = Some(tree);
                        if scene_tree::choose_glb_only() {
                            let session = world.resource::<EditorAuthoringSession>();
                            let added = scene_tree::chosen_glb::record(world).filter(|record| {
                                session.draft.as_ref().is_some_and(|draft|
                                    draft.placements.placements.len() == fixture.count_before + 1)
                                    && matches!(session.undo.last(), Some(EditorCommand::PlacementAdded(added)) if added.id == record.id)
                            });
                            let Some(record) = added else {
                                fail(fixture, "场景树选择 GLB 未产生一条新增摆放及其撤销记录");
                                return;
                            };
                            proof.new_placement_id = Some(record.id.clone());
                            proof.translation = record.translation;
                            fixture.phase = Phase::SaveButton;
                        } else if scene_tree::subdivision::enabled() {
                            proof.final_save_sequence_before = proof.scene_tree.as_ref().unwrap()["startup"]["before"].as_u64().unwrap();
                            fixture.phase = Phase::Saving;
                        } else if scene_tree::mesh_drag_save() {
                            // 只等松手后的快捷键回执。若请求丢失，禁止通过末尾保存按钮补写。
                            fixture.phase = Phase::Saving;
                        } else if scene_tree::air_wall_only() || scene_tree::cube_mesh_only() || scene_tree::native_mesh_only()
                            || scene_tree::blender_handoff_only() || scene_tree::materials_only() || scene_tree::placement_copy_only() || scene_tree::history_only() {
                            fixture.phase = Phase::SaveButton;
                        } else {
                            begin_geometry_unification(world, fixture);
                        }
                    }
                    Ok(None) => fixture.phase = Phase::SceneTree(step),
                    Err(error) => fail(fixture, error),
                }
            }
            Phase::Plane => {
                if let Some(result) = plane::advance(world) {
                    match result {
                        Ok(proof) => {
                            fixture.proof.as_mut().unwrap().plane = Some(proof);
                            begin_geometry_unification(world, &mut fixture);
                        }
                        Err(error) => fail(&mut fixture, error),
                    }
                }
            }
            Phase::BlenderMesh => {
                if let Some(result) = blender_mesh::advance(world) {
                    match result {
                        Ok(proof) => {
                            fixture.proof.as_mut().unwrap().blender_mesh = Some(proof);
                            begin_geometry_unification(world, &mut fixture);
                        }
                        Err(error) => fail(&mut fixture, error),
                    }
                }
            }
            Phase::ChunkLod => {
                if let Some(result) = chunk_lod::advance(world) {
                    match result {
                        Ok(proof) => {
                            fixture.proof.as_mut().unwrap().chunk_lod = Some(proof);
                            begin_geometry_unification(world, &mut fixture);
                        }
                        Err(error) => fail(&mut fixture, error),
                    }
                }
            }
            Phase::SceneTools => {
                scene_tools::advance(world);
                if let Some(proof) = scene_tools::report(world) {
                    let error = proof.error.clone();
                    let complete = proof.complete;
                    fixture.proof.as_mut().unwrap().scene_tools = Some(proof);
                    if let Some(error) = error { fail(&mut fixture, error); }
                    else if complete {
                        fixture.proof.as_mut().unwrap().author_revision_after = world.resource::<EditorAuthoringSession>().revision;
                        begin_author_tools(world, &mut fixture);
                    }
                }
            }
            Phase::GeometryUnification => {
                if let Some(proof) = geometry_unification_result(world) {
                    let error = proof.error.clone();
                    let complete = proof.complete;
                    fixture.proof.as_mut().unwrap().geometry_unification = Some(proof);
                    if let Some(error) = error { fail(&mut fixture, error); }
                    else if complete { begin_scene_tools(world, &mut fixture); }
                }
            }
            Phase::AuthorTools => {
                if let Some(proof) = super::author_workflow_validation::advance(world) {
                    let error = proof.error.clone();
                    let complete = proof.complete;
                    fixture.proof.as_mut().unwrap().author_tools = Some(proof);
                    if let Some(error) = error { fail(&mut fixture, error); }
                    else if complete { fixture.phase = Phase::SaveButton; }
                }
            }
            Phase::SaveButton => {
                // 专业页可重建场景工具栏；只采用当前原按钮，等待Presentation恢复，不重用旧Entity。
                let Some(entity) = world.query::<(Entity, &SceneEditorActionButton)>().iter(world)
                    .find_map(|(entity, action)| (action.0 == EditorAction::Save).then_some(entity)) else { return; };
                fixture.save_button = Some(entity);
                fixture.proof.as_mut().unwrap().author_revision_after = world.resource::<EditorAuthoringSession>().revision;
                if world.get::<bevy::ui::InteractionDisabled>(entity).is_some()
                    || world.get_resource::<crate::resources::SceneEditorNumericScrubMouseGuard>()
                        .is_some_and(|guard| guard.blocked())
                { return; }
                if world.get::<SceneEditorActionButton>(entity).is_none() {
                    fail(&mut fixture, "原保存按钮已被重建，未发送陈旧按钮动作"); return;
                }
                // 专项可为画布切换执行中途保存；最终按钮必须获得自己的新回执，不能借用较早的成功序号。
                let proof = fixture.proof.as_mut().unwrap();
                proof.final_save_sequence_before = world.resource::<EditorAuthoringSession>().successful_save_sequence;
                #[cfg(feature = "validation")]
                if scene_tree::placement_copy_only() || scene_tree::history_only() {
                    if !crate::ui::asset_preview::documents::validation::bound_to_scene(world, entity) { return; }
                    proof.height_ticket = scene_tree::history_only().then(||
                        world.resource::<crate::authoring::SparseTerrainAuthoringState>().validation_ticket());
                    proof.final_ticket = world.resource::<DraftSaveTask>().ticket.wrapping_add(1);
                }
                world.entity_mut(entity).insert((UiInteraction::Pressed, feathrise_editor_ui::EditorButtonClick::triggered()));
                fixture.click_pulse = Some(entity);
                fixture.phase = Phase::SavePulse;
            }
            Phase::SavePulse | Phase::Saving => {
                let sequence = session.successful_save_sequence;
                let proof = fixture.proof.as_mut().unwrap();
                proof.successful_save_sequence = sequence;
                if sequence == proof.final_save_sequence_before {
                    let pending = editor.save_requested || session.saving
                        || world.get_resource::<DraftSaveTask>().is_some_and(|task| task.task.is_some());
                    if pending { fixture.phase = Phase::Saving; }
                    else { fail(&mut fixture, format!("原场景保存未完成：{}", editor.status)); }
                    return;
                }
                if let Some(reason) = world.get_resource::<WaterFileHandoff>()
                    .and_then(|handoff| handoff.unresolved_reason_for(&map))
                {
                    fail(&mut fixture, format!("原保存正式交接失败：{reason}")); return;
                }
                let clean = !editor.dirty && !editor.save_requested && !session.saving
                    && !session.has_scene_data_changes();
                let handoff = world.get_resource::<WaterFileHandoff>()
                    .is_some_and(|handoff| handoff.pending_for(&map, session.water_revision, session.terrain_revision));
                proof.draft_clean = clean;
                proof.handoff_complete = !handoff;
                if clean && !handoff {
                    #[cfg(feature = "validation")]
                    if scene_tree::subdivision::enabled() {
                        let cube = proof.new_placement_id.as_deref().unwrap_or_default();
                        let startup = &mut proof.scene_tree.as_mut().unwrap()["startup"];
                        match scene_tree::subdivision::after_save(world, cube, startup) {
                            Ok(true) => {}
                            Ok(false) => { fixture.phase = Phase::Saving; return; }
                            Err(error) => { fail(&mut fixture, error); return; }
                        }
                    }
                    #[cfg(feature = "validation")]
                    if scene_tree::placement_copy_only() || scene_tree::history_only() {
                        match super::save_receipts::scene_save_files(world, &proof.scene_id,
                            proof.author_revision_after, proof.final_ticket, proof.height_ticket) {
                            Ok(Some(files)) => proof.save_files = files,
                            Ok(None) => { fixture.phase = Phase::Saving; return; }
                            Err(error) => { fail(&mut fixture, error); return; }
                        }
                    }
                    if let Some(blender) = proof.blender_mesh.as_mut() {
                        let Some(record) = blender_mesh::saved_model(world) else {
                            fail(&mut fixture, "场景保存后失去 Blender 模型记录"); return;
                        };
                        let Some(collision) = blender_mesh::saved_collision(world, &record) else {
                            fixture.phase = Phase::Saving; return;
                        };
                        blender["saved_collision"] = collision;
                    }
                    #[cfg(feature = "validation")]
                    if scene_tree::source_glb_entry_enabled() {
                        fixture.phase = Phase::SourceGlbAfterSave;
                        return;
                    }
                    #[cfg(feature = "validation")]
                    if scene_tree::placement_copy_only() {
                        let Some(summary) = scene_tree::saved_summary(world) else {
                            fixture.phase = Phase::Saving;
                            return;
                        };
                        proof.scene_tree.as_mut().unwrap()["startup"]["placement_copy"]["saved_summary"] = summary.into();
                    }
                    proof.complete = true;
                    fixture.phase = Phase::Complete;
                } else { fixture.phase = Phase::Saving; }
            }
            #[cfg(feature = "validation")]
            Phase::SourceGlbAfterSave => match scene_tree::advance_saved_source_glb(world) {
                Ok(Some(tree)) => {
                    let proof = fixture.proof.as_mut().unwrap();
                    proof.scene_tree = Some(tree);
                    proof.complete = true;
                    fixture.phase = Phase::Complete;
                }
                Ok(None) => {}
                Err(error) => fail(&mut fixture, error),
            },
            _ => {}
        }
    });
}

fn begin_author_tools(world: &mut World, fixture: &mut Fixture) {
    match super::author_workflow_validation::begin(world) {
        Ok(true) => fixture.phase = Phase::AuthorTools,
        Ok(false) => fixture.phase = Phase::SaveButton,
        Err(error) => fail(fixture, error),
    }
}

fn begin_scene_tools(world: &mut World, fixture: &mut Fixture) {
    match scene_tools::begin(world) {
        Ok(true) => fixture.phase = Phase::SceneTools,
        Ok(false) => begin_author_tools(world, fixture),
        Err(error) => fail(fixture, error),
    }
}

fn begin_geometry_unification(world: &mut World, fixture: &mut Fixture) {
    if std::env::var("FEATHRISE_GEOMETRY_UNIFICATION_VALIDATION").as_deref() != Ok("1") {
        begin_scene_tools(world, fixture);
        return;
    }
    match request_geometry_unification(world) {
        Ok(()) => fixture.phase = Phase::GeometryUnification,
        Err(error) => fail(fixture, error),
    }
}
