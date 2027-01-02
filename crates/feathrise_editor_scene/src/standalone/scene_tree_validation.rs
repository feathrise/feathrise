//! 原生窗口验收场景树换选与来源定位，沿用原保存和截图。

use super::{open_scene_tree, ui_visible};
use crate::standalone::scene_format_validation::{tree_branch_arrow, tree_icon_offset, tree_row_glyph};
use crate::{
    authoring::{EditorAuthoringSession, EditorCommand},
    components::{SceneBrowserDragPreview, SceneBrowserDragPreviewText, SceneEditorRightPanelScroll},
    resources::{SceneEditorState, SceneEditorViewportState},
    ui::{
        external_files::platform_path,
        file_manager::{FileManagerState, FileRow},
        file_manager_validation::{mouse, move_cursor, pointer_click, right_click},
        gltf_browser::{content::Kind, EditorGltfBrowserEntry, EditorGltfBrowserEntryKind, EditorGltfBrowserState, PlacementTreeDrag,
            SceneEditorGltfBrowserList, SceneEditorGltfBrowserRow, SceneEditorGltfBrowserRowText, SceneTreeRootRow},
        scene_context_menu::{SceneMenuAction, SceneObjectKey, SceneObjectRow, SceneObjectTarget, press_action_for_validation,
            visible_action_for_validation, visible_rename_controls_for_validation},
        scene_objects,
        scene_source_glb::{source_name_input_for_validation, source_position_field_for_validation},
    },
    viewport::modes::{self, ViewportMode, ViewportModeState},
};
use bevy::{
    input::{ButtonState, keyboard::{Key, KeyboardInput}},
    prelude::*,
    render::view::screenshot::{Screenshot, ScreenshotCaptured},
    tasks::{IoTaskPool, Task, futures::check_ready},
    window::PrimaryWindow,
};
use feathrise_scene_content::SceneId;
use feathrise_editor_ui::{EditorButtonClick, NumericInputCommitOutcome, NumericInputCommitSource, NumericInputCommitted, NumericInputValue, NumericValue};
use serde_json::{Value, json};
use std::{fs, path::{Path, PathBuf}};

#[path = "scene_tree_validation/air_wall.rs"]
mod air_wall;
#[path = "scene_tree_validation/native_mesh.rs"]
mod native_mesh;
#[path = "scene_mesh_instances.rs"]
mod mesh_instances;
pub(super) use mesh_instances::stress as mesh_stress;
#[path = "scene_tree_validation/blender_handoff.rs"]
mod blender_handoff;
#[path = "scene_tree_validation/native_mesh_dense.rs"]
mod native_mesh_dense;
#[path = "scene_tree_validation/creation.rs"]
mod creation;
#[path = "scene_tree_validation/chosen_glb.rs"]
pub(super) mod chosen_glb;
#[path = "scene_tree_validation/source_glb_entry.rs"]
pub(in crate::standalone) mod source_glb_entry;
#[path = "scene_source_mesh_entry.rs"]
mod source_mesh_entry;
pub(super) use source_mesh_entry::advance_saved_source_glb;
#[path = "scene_tree_validation/environment.rs"]
mod environment;
#[path = "scene_tree_validation/follow.rs"]
mod follow;
#[path = "scene_tree_validation/history.rs"]
pub(super) mod history;
#[path = "scene_tree_validation/loose.rs"]
mod loose;
#[path = "scene_tree_validation/materials.rs"]
mod materials;
#[path = "scene_tree_validation/placement_copy.rs"]
mod placement_copy;
pub(super) use placement_copy::saved_summary;
#[path = "scene_tree_validation/lights.rs"]
mod lights;
#[path = "scene_tree_validation/wind_zone.rs"]
mod wind_zone;
#[path = "scene_tree_validation/still_water.rs"]
mod still_water;
#[path = "scene_tree_validation/surface.rs"]
mod surface;
pub use surface::SurfaceTreeStartup;
#[path = "scene_tree_validation/surface_fill.rs"]
mod surface_fill;
pub use surface_fill::install as install_surface_layer_fill_validation;

const MODEL: &str = "sample-model";
const ASSET_PATH: &str = "scene/probe.glb";
const MAIN_MODEL: &str = "scene-tree-main-native-mesh";
const MAIN_ASSET_PATH: &str = "scenes/M1-SAMPLE/scene.glb";
const MESH: &str = "ProjectAssetQuad";
const GROUP: &str = "验收组";
const PRIVATE_TERRAIN: &str = "starter-ground";
const PRIVATE_LAYER: &str = "scene-tree-private-grass";
const GLB_ICON: &str = "icons/editor/tree_glb.png";
const TERRAIN_ICON: &str = "icons/editor/tree_terrain.png";
// 场景树首层是可选中的对象。网格图标属于展开后的子行。
const OBJECT_ICON: &str = "icons/editor/tree_object.png";
const SOURCE_SPACES: [&str; 3] = ["源 GLB", "当前场景", "世界"];
const SOURCE_X_VALUES: [f32; 3] = [1.75, 6.75, 6.75];
const WORLD_X_EDIT: f32 = 7.5;
const COORDINATE_SCREENSHOT: &str = "scene-tree-glb-coordinates.png";
const CUBE_PROPERTIES_SCREENSHOT: &str = "scene-tree-cube-properties.png";
const DRAG_PREVIEW_SCREENSHOT: &str = "scene-tree-drag-preview.png";
const RENAMED_NODE: &str = "验收网格";
const RENAMED_FOLDER: &str = "验收文件夹";
const FOLDER_PARENT: &str = "验收目标";
const CREATED_CHILD: &str = "验收子文件夹";
const NESTED_FOLDER_SCREENSHOT: &str = "scene-tree-nested-folder.png";

#[derive(Resource)]
struct StartupScreenshot(Task<Result<(), String>>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Step {
    Open,
    AirWall(air_wall::Step),
    NativeMesh(native_mesh::Step),
    BlenderHandoff(blender_handoff::Step),
    SelectMainMesh { press: u8, frame: u8, before: [u32; 4] },
    MainMeshFocused([u32; 4]),
    Environment(environment::Step),
    Follow(follow::Step),
    History,
    CreateWindZone(creation::Stage),
    StartupTreeReady,
    StartupScreenshot,
    Loose(loose::Stage),
    Materials(materials::Stage),
    PlacementCopy(placement_copy::Stage),
    StillWater(still_water::Step),
    StillWaterScreenshot,
    SelectCube,
    CubeProperties,
    CubePropertiesScreenshot,
    Move,
    SelectRoot { press: u8, frame: u8, before: [u32; 4] },
    RootFocused([u32; 4]),
    CheckSourceInfo(u8),
    ExpandRoot(u8),
    SelectMesh(u8),
    Verify,
    SourceSpace { index: usize, frame: u8 },
    VerifySourceSpace(usize),
    SourceSpaceScreenshot,
    SourceSpaceEdited,
    OpenMeshApply(u8),
    ApplyMeshScale(u8),
    MeshScaleApplied,
    RenameMesh(u8),
    MeshRenamed,
    DragPreview(u8),
    DragScreenshot,
    DragFinished,
    GroupName { press: u8, frame: u8, before: [u32; 4] },
    GroupFocused { frame: u8, before: [u32; 4] },
    RenameFolder(u8),
    FolderRenamed,
    ChildFolderMenu(u8),
    ChildFolderAction(u8),
    ChildFolderName(u8),
    ChildFolderCreated,
    CreateObjects(creation::Stage),
    ChosenGlb(chosen_glb::Check),
    SourceGlbEntry,
    DragFolder { drop: FolderDrop, frame: u8 },
    FolderDropped(FolderDrop),
    NestedFolderScreenshot,
    RestoreMesh,
    CreateLights(creation::Stage),
    SelectSourceMesh,
    OpenMenu(u8),
    ChooseLocate,
    Locate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FolderDrop { IntoParent, ToRoot, SaveInsideParent }

impl FolderDrop {
    fn parent(self) -> Option<&'static str> {
        (self != Self::ToRoot).then_some(FOLDER_PARENT)
    }

    fn next(self) -> Option<Self> {
        match self {
            Self::IntoParent => Some(Self::ToRoot),
            Self::ToRoot => Some(Self::SaveInsideParent),
            Self::SaveInsideParent => None,
        }
    }
}

pub(super) fn enabled() -> bool {
    std::env::var("FEATHRISE_SCENE_TREE_VALIDATION").as_deref() == Ok("1")
}

pub(super) fn materials_only() -> bool {
    std::env::var("FEATHRISE_SCENE_TREE_STARTUP_VALIDATION").as_deref() == Ok("materials")
}

pub(super) fn placement_copy_only() -> bool {
    std::env::var("FEATHRISE_SCENE_TREE_STARTUP_VALIDATION").as_deref() == Ok("placement-copy")
}

fn startup_enabled() -> bool {
    std::env::var("FEATHRISE_SCENE_TREE_STARTUP_VALIDATION").as_deref() == Ok("1")
}

fn lights_only() -> bool {
    std::env::var("FEATHRISE_SCENE_TREE_STARTUP_VALIDATION").as_deref() == Ok("lights")
}

fn rect_light_only() -> bool {
    std::env::var("FEATHRISE_SCENE_TREE_STARTUP_VALIDATION").as_deref() == Ok("rect-light")
}

fn wind_zone_only() -> bool {
    std::env::var("FEATHRISE_SCENE_TREE_STARTUP_VALIDATION").as_deref() == Ok("wind-zone")
}

pub(super) fn cube_mesh_only() -> bool {
    matches!(std::env::var("FEATHRISE_SCENE_TREE_STARTUP_VALIDATION").as_deref(), Ok("mesh-drag" | "mesh-drag-save" | "mesh-subdivision"))
}

pub(super) use air_wall::subdivision;

pub(super) fn mesh_drag_save() -> bool {
    std::env::var("FEATHRISE_SCENE_TREE_STARTUP_VALIDATION").as_deref() == Ok("mesh-drag-save")
}

pub(super) fn air_wall_only() -> bool {
    std::env::var("FEATHRISE_SCENE_TREE_STARTUP_VALIDATION").as_deref() == Ok("air-wall")
}

fn follow_only() -> bool {
    std::env::var("FEATHRISE_SCENE_TREE_STARTUP_VALIDATION").as_deref() == Ok("follow")
}

pub(super) fn history_only() -> bool {
    std::env::var("FEATHRISE_SCENE_TREE_STARTUP_VALIDATION").as_deref() == Ok("history")
}

pub(super) fn native_mesh_only() -> bool {
    matches!(std::env::var("FEATHRISE_SCENE_TREE_STARTUP_VALIDATION").as_deref(), Ok("mesh" | "mesh-single" | "mesh-recipe" | "main-mesh" | "mesh-dense"))
}

pub(super) fn blender_handoff_only() -> bool {
    std::env::var("FEATHRISE_SCENE_TREE_STARTUP_VALIDATION").as_deref() == Ok("mesh-blender")
}

fn dense_mesh_only() -> bool {
    std::env::var("FEATHRISE_SCENE_TREE_STARTUP_VALIDATION").as_deref() == Ok("mesh-dense")
}

fn multi_mesh_source() -> bool {
    std::env::var("FEATHRISE_SCENE_TREE_STARTUP_VALIDATION").as_deref() == Ok("mesh")
        && std::env::var_os("FEATHRISE_SCENE_MESH_SOURCE").is_some()
}

fn recipe_mesh_only() -> bool {
    std::env::var("FEATHRISE_SCENE_TREE_STARTUP_VALIDATION").as_deref() == Ok("mesh-recipe")
}

// SDK 生成的场景 GLB 在第一个对象前有一个场景标记节点。
fn probe_mesh_node() -> usize { usize::from(recipe_mesh_only()) }

fn matches_native_mesh(mesh: &crate::ui::gltf_browser::EditorGltfMeshSelection) -> bool {
    if recipe_mesh_only() { return mesh.node_index == Some(1) && mesh.mesh_index.is_some(); }
    if dense_mesh_only() || multi_mesh_source() { mesh.node_index == Some(0) && mesh.mesh_index.is_some() }
    // 入口夹具各有一个带网格的对象。未命名网格仍可按节点和网格编号定位。
    else if choose_glb_only() { mesh.node_index.is_some() && mesh.mesh_index.is_some() }
    else { mesh.mesh_name == MESH }
}

fn main_mesh_only() -> bool {
    std::env::var("FEATHRISE_SCENE_TREE_STARTUP_VALIDATION").as_deref() == Ok("main-mesh")
}

pub(super) fn choose_glb_only() -> bool {
    matches!(std::env::var("FEATHRISE_SCENE_TREE_STARTUP_VALIDATION").as_deref(), Ok("glb" | "skinned-glb" | "glb-roundtrip"))
}

fn source_roundtrip() -> bool {
    std::env::var("FEATHRISE_SCENE_TREE_STARTUP_VALIDATION").as_deref() == Ok("glb-roundtrip")
}

pub(super) fn source_glb_entry_enabled() -> bool {
    source_roundtrip() || std::env::var("FEATHRISE_SCENE_TREE_OPEN_GLB_VALIDATION").as_deref() == Ok("1")
}

pub(super) fn preflight(project: &Path, scene: &SceneId) -> Result<(), String> {
    if source_glb_entry_enabled() && !choose_glb_only() {
        return Err("源 GLB 入口验收必须使用 glb 或 skinned-glb 场景树夹具".into());
    }
    let output = PathBuf::from(std::env::var_os("NEW_EDITOR_NATIVE_SMOKE_DIR").ok_or("场景树验收缺少输出目录")?);
    let work = output.parent().ok_or("场景树验收缺少独占工作目录")?;
    let owner: Value = serde_json::from_slice(&fs::read(work.join(".feathrise-native-validation-owner.json"))
        .map_err(|error| error.to_string())?).map_err(|error| error.to_string())?;
    if owner["schema"] != 1 || owner["purpose"] != "ordinary-author-boundary-validation"
        || owner["work_root"] != json!(work) || project != work.join("独立工程 A")
        || scene.as_str() != "M1-SAMPLE"
    {
        return Err("场景树验收只接受本轮独占工程 A 的中性样例".into());
    }
    Ok(())
}

pub(super) fn reopened_source_position(world: &mut World) -> Option<Value> {
    use feathrise_editor_animation_model::types::EmbeddedNodeIndex;
    use feathrise_scene::ScenePlacementInstance;

    let paths = feathrise_editor_core::editor_project_paths()?;
    let scene = SceneId::parse("M1-SAMPLE").ok()?;
    if choose_glb_only() {
        let mut proof = chosen_glb::reopened(world, paths.project_root(), &scene)?;
        if source_roundtrip() {
            proof["instances"] = source_mesh_entry::instances(world)?;
        }
        return Some(proof);
    }
    preflight(paths.project_root(), &scene).ok()?;
    if placement_copy_only() { return placement_copy::reopened(world); }
    if history_only() { return history::reopened(world); }
    if blender_handoff_only() { return blender_handoff::reopened(world); }
    if native_mesh_only() { return mesh_instances::reopened(world); }
    if cube_mesh_only() {
        let draft = world.resource::<EditorAuthoringSession>().draft.as_ref()?;
        let cube = draft.placements.placements.iter().find(|record|
            record.translation == super::POSITION && record.asset_path == draft.placements_path()
                && !record.asset_target.is_builtin_mesh())?;
        let node = draft.motion.main_file()?.scene_node(&cube.id)?;
        let mut proof = json!({"cube":cube.id, "node":node.index});
        if subdivision::enabled() {
            let id = cube.id.clone();
            proof["visible"] = json!(subdivision::visible(world, &id)?);
            if !open_scene_tree(world).ok()? || !subdivision::buttons_ready(world, &id) { return None; }
            proof["row_controls"] = json!(id);
        }
        return Some(proof);
    }
    if air_wall_only() { return Some(json!({"air_walls": air_wall::walls(world)?})); }
    if environment::enabled() {
        return Some(json!({"reopened_environment": environment::reopened(world, &scene)?}));
    }
    if follow_only() {
        return follow::reopened(world);
    }
    if materials_only() {
        let instance = world.query::<&ScenePlacementInstance>().iter(world).find(|item|
            item.scene_id() == &scene && item.id() == MODEL && item.asset_path() == ASSET_PATH && item.is_active())?;
        let draft = world.resource::<EditorAuthoringSession>().draft.as_ref()?;
        draft.placements.placements.iter().find(|r| r.id == MAIN_MODEL && matches!(r.asset_target,
            feathrise_scene_content::ScenePlacementAssetTarget::Primitive { material: Some(0), .. }))?;
        return Some(json!({"placement":instance.id()}));
    }
    if loose::removal_only() {
        if !open_scene_tree(world).ok()? || !loose::visible(world, "验收独立节点") { return None; }
        let instance = world.query::<&ScenePlacementInstance>().iter(world).find(|item|
            item.scene_id() == &scene && item.id() == MODEL && item.asset_path() == ASSET_PATH && item.is_active())?;
        return Some(json!({"placement":instance.id(), "loose_removed_visible":loose::visible(world, "123")}));
    }
    if lights_only() { return Some(json!({"reopened_local_lights": lights::rendered(world)?})); }
    if rect_light_only() { return Some(json!({"reopened_rect_light": lights::rendered_rect(world)?})); }
    if wind_zone_only() { return Some(json!({"reopened_wind_zone": wind_zone::adopted(world)?})); }
    let draft = world.resource::<EditorAuthoringSession>().draft.as_ref()?;
    let folders = &draft.object_folders;
    let restored_glbs = [(creation::ROOT_GLB, ""), (creation::NESTED_GLB, creation::ROOT_FOLDER)]
        .into_iter().all(|(name, group)| draft.placements.placements.iter().any(|record|
            record.editor.name == name && record.editor.group == group && record.asset_target.is_scene0()));
    let restored_picked = draft.placements.placements.iter().any(|record|
        record.asset_path == ASSET_PATH && record.editor.group == creation::ROOT_FOLDER && record.asset_target.is_scene0());
    let folder_parent = folders.parent(RENAMED_FOLDER)?.to_owned();
    let child_parent = folders.parent(CREATED_CHILD)?.to_owned();
    let folder_members = world.resource::<EditorGltfBrowserState>().entries.iter().find_map(|entry| {
        match &entry.kind {
            EditorGltfBrowserEntryKind::Group { name, count, .. } if name == FOLDER_PARENT && entry.depth == 0 => Some(*count),
            _ => None,
        }
    })?;
    let root = world.query::<(Entity, &ScenePlacementInstance)>().iter(world).find_map(|(entity, instance)| {
        (instance.scene_id() == &scene && instance.id() == MODEL && instance.asset_path() == ASSET_PATH
            && instance.is_active()).then_some(entity)
    })?;
    let local_lights = lights::rendered(world)?;
    let mut children = world.query::<&Children>();
    // 针对新进程实际采用的资产实例取数，避免用磁盘回读结果冒充重开后的世界坐标。
    children.query(world).iter_descendants(root).find_map(|entity| {
        if world.get::<EmbeddedNodeIndex>(entity)?.0 != 0 { return None; }
        Some(json!({"placement": MODEL, "local_x": world.get::<Transform>(entity)?.translation.x,
            "world_x": world.get::<GlobalTransform>(entity)?.translation().x,
            "reopened_folder_parent": folder_parent, "reopened_folder_members": folder_members,
            "reopened_loose_visible": loose::visible(world, "验收独立节点"),
            "reopened_created_child_parent": child_parent, "reopened_empty_glbs": restored_glbs,
            "reopened_picked_glb": restored_picked, "reopened_local_lights":local_lights, "reopened_still_water": still_water::proof(world)}))
    })
}

pub(super) fn advance(
    world: &mut World,
    step: &mut Step,
    cube: &str,
    revision: &mut u64,
    pulse: &mut Option<Entity>,
) -> Result<Option<Value>, String> {
    let session = world.resource::<EditorAuthoringSession>();
    if session.revision != *revision && !((follow_only() || history_only()) && matches!(step, Step::Open))
        && !matches!(step, Step::SourceSpaceEdited | Step::MeshScaleApplied | Step::MeshRenamed
        | Step::FolderRenamed | Step::ChildFolderCreated | Step::CreateObjects(_) | Step::CreateLights(_) | Step::FolderDropped(_) | Step::StillWater(_) | Step::Loose(_) | Step::Materials(_)
        | Step::AirWall(_) | Step::NativeMesh(_) | Step::BlenderHandoff(_) | Step::PlacementCopy(_) | Step::Environment(_) | Step::Follow(_) | Step::History | Step::CreateWindZone(_))
    {
        return Err(format!("切换视口工具和树行选择不应修改场景修订：{step:?}，{} → {}", *revision, session.revision));
    }
    let selected = world.resource::<EditorGltfBrowserState>().selected_placement_id.as_deref();
    let mode = world.resource::<ViewportModeState>().mode;
    let transform_enabled = world.resource::<SceneEditorState>().placement_transform_enabled;
    match *step {
        Step::Open => {
            if environment::enabled() {
                *step = Step::Environment(environment::Step::begin());
                return Ok(None);
            }
            if open_scene_tree(world)? {
                *step = if air_wall_only() || cube_mesh_only() {
                    Step::AirWall(air_wall::Step::SelectObject(0))
                } else if lights_only() {
                    if !crate::authoring::local_lights::AVAILABLE { return Err("当前 SDK 不支持局部灯具验收".into()); }
                    Step::CreateLights(creation::begin_lights())
                } else if rect_light_only() {
                    if !crate::authoring::local_lights::RECT_AVAILABLE { return Err("当前 SDK 不支持矩形面光源验收".into()); }
                    Step::CreateLights(creation::begin_rect_light())
                } else if wind_zone_only() {
                    if !crate::authoring::wind_zones::AVAILABLE { return Err("当前 SDK 不支持局部风区验收".into()); }
                    Step::CreateWindZone(creation::begin_wind_zone())
                } else if choose_glb_only() {
                    Step::CreateObjects(creation::begin())
                } else if blender_handoff_only() {
                    Step::BlenderHandoff(blender_handoff::begin(world)?)
                } else if materials_only() {
                    Step::Materials(materials::Stage::Show(0))
                } else if placement_copy_only() {
                    Step::PlacementCopy(placement_copy::begin(world)?)
                } else if history_only() {
                    history::begin(world, false)?;
                    Step::History
                } else if follow_only() {
                    Step::Follow(follow::begin(world, revision))
                } else if main_mesh_only() {
                    Step::SelectMainMesh { press: 0, frame: 0, before: camera_pose(world) }
                } else { Step::StartupTreeReady };
            }
        }
        Step::AirWall(mut action) => {
            let proof = air_wall::advance(world, &mut action, cube, revision)?;
            *step = Step::AirWall(action);
            return Ok(proof.map(|startup| json!({"startup":startup})));
        }
        Step::Environment(mut current) => {
            let proof = environment::advance(world, &mut current)?;
            *revision = world.resource::<EditorAuthoringSession>().revision;
            *step = Step::Environment(current);
            return Ok(proof);
        }
        Step::History => {
            let proof = history::advance(world)?;
            *revision = world.resource::<EditorAuthoringSession>().revision;
            return Ok(proof.map(|proof| json!({"startup":{"history":proof}})));
        }
        Step::Follow(mut current) => {
            let proof = follow::advance(world, &mut current, revision)?;
            *step = Step::Follow(current);
            return Ok(proof.map(|proof| json!({"startup":{"follow":proof}})));
        }
        Step::NativeMesh(mut current) => {
            let proof = mesh_instances::advance(world, &mut current)?;
            *revision = world.resource::<EditorAuthoringSession>().revision;
            *step = Step::NativeMesh(current);
            return Ok(proof);
        }
        Step::BlenderHandoff(mut current) => {
            let proof = blender_handoff::advance(world, &mut current)?;
            *revision = world.resource::<EditorAuthoringSession>().revision;
            *step = Step::BlenderHandoff(current);
            return Ok(proof);
        }
        Step::SelectMainMesh { press, frame, before } => {
            // 与普通场景树一样，通过真实行点击选择和聚焦主 GLB 原生节点。
            let row = tree_object_row(world,
                |target, slot, browser| matches_placement_row(target, slot, browser, MAIN_MODEL, false),
                |entry| entry.display_name.contains("主场景原生建模验收"));
            if let Some(name) = row.and_then(|row| row_name(world, row)) {
                *step = match click_control(world, name, frame)? {
                    Some(frame) => Step::SelectMainMesh { press, frame, before },
                    None if press == 0 => Step::SelectMainMesh { press: 1, frame: 0, before },
                    None => Step::MainMeshFocused(before),
                };
            }
        }
        Step::MainMeshFocused(before) if selected == Some(MAIN_MODEL) && camera_pose(world) != before => {
            *step = Step::NativeMesh(native_mesh::begin());
        }
        Step::StartupTreeReady => {
            if !startup_enabled() && !loose::removal_only() {
                *step = Step::SelectCube;
            } else if startup_tree_visible(world, cube)? {
                request_screenshot(world, "scene-tree-startup.png")?;
                *step = Step::StartupScreenshot;
            }
        }
        Step::StartupScreenshot => {
            if let Some(result) = world.get_resource_mut::<StartupScreenshot>()
                .and_then(|mut capture| check_ready(&mut capture.0))
            {
                result?;
                world.remove_resource::<StartupScreenshot>();
                *step = Step::Loose(loose::Stage::Show(0));
            }
        }
        Step::Materials(mut stage) => {
            let proof = materials::advance(world, &mut stage, revision, pulse)?;
            *step = Step::Materials(stage);
            return Ok(proof);
        }
        Step::PlacementCopy(mut stage) => {
            let proof = placement_copy::advance(world, &mut stage, revision, pulse)?;
            *step = Step::PlacementCopy(stage);
            return Ok(proof);
        }
        Step::Loose(mut stage) => {
            *step = if loose::advance(world, &mut stage, revision, pulse)? {
                // 手动清理在移除之前完成，不能用第二次手动清理掩盖保存时的残留。
                if loose::removal_only() { Step::CreateObjects(creation::Stage::Menu(creation::Case::RemoveSaved(0), 0)) }
                else { Step::StillWater(still_water::Step::Click(0, 0)) }
            } else { Step::Loose(stage) };
        }
        Step::StillWater(mut action) => {
            if still_water::advance(world, &mut action, revision)? {
                request_screenshot(world, still_water::SCREENSHOT)?;
                *step = Step::StillWaterScreenshot;
            } else {
                *step = Step::StillWater(action);
            }
        }
        Step::StillWaterScreenshot => {
            if let Some(result) = world.get_resource_mut::<StartupScreenshot>()
                .and_then(|mut capture| check_ready(&mut capture.0))
            {
                result?;
                world.remove_resource::<StartupScreenshot>();
                *step = Step::SelectCube;
            }
        }
        Step::SelectCube => {
            if let Some(row) = click_row(world, cube, false) {
                *pulse = Some(row);
                *step = if startup_enabled() { Step::CubeProperties } else { Step::Move };
            }
        }
        Step::CubeProperties if selected == Some(cube) => {
            if visible_text(world, "仅此摆放") && named_button(world, "应用变换").is_some() {
                request_screenshot(world, CUBE_PROPERTIES_SCREENSHOT)?;
                *step = Step::CubePropertiesScreenshot;
            }
        }
        Step::CubePropertiesScreenshot => {
            if let Some(result) = world.get_resource_mut::<StartupScreenshot>().and_then(|mut capture| check_ready(&mut capture.0)) {
                result?;
                world.remove_resource::<StartupScreenshot>();
                *step = Step::Move;
            }
        }
        Step::Move if selected == Some(cube) => {
            *pulse = Some(modes::validation_press_mode(world, ViewportMode::Move)?);
            *step = Step::SelectRoot { press: 0, frame: 0, before: camera_pose(world) };
        }
        Step::SelectRoot { press, frame, before } if mode == ViewportMode::Move && transform_enabled => {
            if press == 1 && frame == 0
                && (selected != Some(MODEL) || camera_pose(world) != before || !branch_collapsed(world, MODEL)?)
            {
                return Err("首次点击 GLB 名称应只选中，保留相机和折叠状态".into());
            }
            if let Some(row) = scene_row(world, MODEL, false) && let Some(name) = row_name(world, row) {
                *step = match click_control(world, name, frame)? {
                    Some(frame) => Step::SelectRoot { press, frame, before },
                    None if press == 0 => Step::SelectRoot { press: 1, frame: 0, before },
                    None => Step::RootFocused(before),
                };
            }
        }
        Step::RootFocused(before) if camera_pose(world) != before => {
            if selected != Some(MODEL) || !branch_collapsed(world, MODEL)? {
                return Err("双击 GLB 名称取景应保留原选择和折叠状态".into());
            }
            *step = Step::CheckSourceInfo(0);
        }
        Step::CheckSourceInfo(frame) if selected == Some(MODEL) => {
            // 来源已移到变换下方。通过原折叠按钮展开整件信息，核对可见路径后再到树中选节点。
            if frame == 0 && properties_show_path(world)? {
                *step = Step::ExpandRoot(0);
            } else if let Some(toggle) = crate::ui::asset_preview::validation_object_info_toggle(world)
                && crate::ui::asset_preview::validation_item_fields(world) == ["来源信息"]
            {
                if ui_visible(world, toggle) {
                    *step = Step::CheckSourceInfo(click_control(world, toggle, frame)?.unwrap_or_default());
                } else {
                    super::reveal_property_control(world, toggle)?;
                }
            }
        }
        Step::ExpandRoot(frame) if selected == Some(MODEL) => {
            if mode != ViewportMode::Move || !transform_enabled {
                return Err("场景树根行选择改变了移动工具".into());
            }
            if frame == 0 && !branch_collapsed(world, MODEL)? {
                return Err("GLB 必须等待点击展开箭头".into());
            }
            if let Some(row) = scene_row(world, MODEL, false) {
                let arrow = row_arrow(world, row)?;
                *step = click_control(world, arrow, frame)?.map_or(Step::SelectMesh(0), Step::ExpandRoot);
            }
        }
        Step::SelectMesh(frame) => {
            if selected != Some(MODEL) {
                return Err("点击 GLB 展开箭头改变了名称选择".into());
            }
            if let Some(row) = scene_row(world, MODEL, true) && let Some(name) = row_name(world, row) {
                *step = click_control(world, name, frame)?.map_or(Step::Verify, Step::SelectMesh);
            }
        }
        Step::Verify => {
            if mode != ViewportMode::Move || !transform_enabled {
                return Err("场景树网格选择改变了移动工具".into());
            }
            let browser = world.resource::<EditorGltfBrowserState>();
            if selected == Some(MODEL) && let Some(mesh) = &browser.selection
                && mesh.placement_id == MODEL && matches_native_mesh(mesh)
                // SDK 创建的网格可以无名，建模入口按已装载的节点核验，不要求可持久化的名称绑定。
                && (mesh.valid || native_mesh_only() && browser.unnamed_mesh(mesh).is_some())
            {
                *step = if native_mesh_only() {
                    Step::NativeMesh(native_mesh::begin())
                } else if startup_enabled() {
                    let Some((_, active)) = source_position_field_for_validation(world) else { return Ok(None); };
                    if active != SOURCE_SPACES[0] { return Err("源网格默认坐标应为源 GLB".into()); }
                    if !source_hierarchy_visible(world)? { return Ok(None); }
                    if world.resource::<crate::ui::sidebars::SceneEditorSidebarState>().right
                        != crate::ui::sidebars::EditorRightSidebarTab::Scene {
                        return Err("单击外部 GLB 源对象节点应显示场景坐标编辑栏".into());
                    }
                    let fields = crate::ui::asset_preview::validation_item_fields(world);
                    if !["来源信息", "复制路径", "CoordinateParent", "Mesh0"].iter().all(|name| fields.iter().any(|value| value == name)) {
                        return Ok(None); // 公共摘要与坐标控件须同时呈现同一源对象。
                    }
                    Step::SourceSpace { index: 0, frame: 0 }
                } else {
                    Step::GroupName { press: 0, frame: 0, before: camera_pose(world) }
                };
            }
        }
        Step::SourceSpace { index, frame } => {
            if let Some(button) = named_button(world, SOURCE_SPACES[index]) {
                *step = click_control(world, button, frame)?.map_or(Step::VerifySourceSpace(index),
                    |frame| Step::SourceSpace { index, frame });
            }
        }
        Step::VerifySourceSpace(index) => {
            // 顶层场景与世界同值。分别核对真实采用的档位，防止两个按钮误走同一分支也通过。
            if let Some((field, active)) = source_position_field_for_validation(world)
                && active == SOURCE_SPACES[index]
                && world.get::<NumericInputValue>(field).and_then(|value| value.0.as_f32()) == Some(SOURCE_X_VALUES[index])
            {
                // 三档坐标改变数值参考，写回目标必须始终是同一个源节点。
                for label in ["源节点", "变换写回 probe.glb，影响该源节点的全部引用。", "坐标系 · 切换坐标系不改变写入范围"] {
                    if !visible_text(world, label) { return Err(format!("切到 {active} 后未显示「{label}」")); }
                }
                if index + 1 < SOURCE_SPACES.len() {
                    *step = Step::SourceSpace { index: index + 1, frame: 0 };
                } else {
                    request_screenshot(world, COORDINATE_SCREENSHOT)?;
                    *step = Step::SourceSpaceScreenshot;
                }
            }
        }
        Step::SourceSpaceScreenshot => {
            if let Some(result) = world.get_resource_mut::<StartupScreenshot>()
                .and_then(|mut capture| check_ready(&mut capture.0))
            {
                result?;
                world.remove_resource::<StartupScreenshot>();
                let (entity, label) = source_position_field_for_validation(world).ok_or("真实源网格 X 字段已失效")?;
                if label != "世界" { return Err("世界坐标字段未采用".into()); }
                // 复用实际数字框的正式提交协议，源编辑和随后场景保存仍由原系统执行。
                world.write_message(NumericInputCommitted { entity, value: NumericValue::F32(WORLD_X_EDIT),
                    outcome: NumericInputCommitOutcome::Accepted, source: NumericInputCommitSource::Text,
                    changed: true, edited: true });
                *step = Step::SourceSpaceEdited;
            }
        }
        Step::SourceSpaceEdited => {
            if session.revision != *revision {
                if session.revision != revision.wrapping_add(1)
                    || !matches!(session.undo.last(), Some(EditorCommand::SourceGlbsChanged { .. }))
                {
                    return Err("一次世界 X 提交应形成一笔源 GLB 编辑".into());
                }
                let pick = world.resource::<feathrise_editor_animation_model::request::GlbTreeSelection>();
                if !matches!(pick.properties.as_ref().and_then(|p| p.local), Some(feathrise_editor_animation_model::request::GlbNodeTransform::Trs(pose))
                    if (pose.translation.x - 1.25).abs() < 0.0001) { return Ok(None); }
                *revision = session.revision;
                *step = Step::OpenMeshApply(0);
            }
        }
        Step::OpenMeshApply(frame) => {
            if let Some(button) = named_button(world, "应用变换") {
                *step = click_control(world, button, frame)?.map_or(Step::ApplyMeshScale(0), Step::OpenMeshApply);
            }
        }
        Step::ApplyMeshScale(frame) => {
            if let Some(button) = named_button(world, "缩放") {
                // 原点击在松手后的更新立即收起菜单，从释放请求起就等待业务回执。
                *step = click_control(world, button, frame)?.filter(|frame| *frame < 3)
                    .map_or(Step::MeshScaleApplied, Step::ApplyMeshScale);
            }
        }
        Step::MeshScaleApplied | Step::MeshRenamed if session.revision != *revision => {
            if session.revision != revision.wrapping_add(1)
                || !matches!(session.undo.last(), Some(EditorCommand::SourceGlbsChanged { .. }))
            { return Err("应用和改名各应形成一笔源 GLB 编辑".into()); }
            if *step == Step::MeshRenamed && !world.resource::<feathrise_editor_animation_model::request::GlbTreeSelection>()
                .properties.as_ref().is_some_and(|properties| properties.name == RENAMED_NODE) { return Ok(None); }
            *revision = session.revision;
            *step = if *step == Step::MeshScaleApplied { Step::RenameMesh(0) } else { Step::DragPreview(0) };
        }
        Step::RenameMesh(frame) => {
            if let Some(input) = source_name_input_for_validation(world)
                && press_rename(world, input, RENAMED_NODE, frame)?
            {
                *step = if frame == 2 { Step::MeshRenamed } else { Step::RenameMesh(frame + 1) };
            }
        }
        Step::DragPreview(frame) => {
            let Some(source) = scene_row(world, MODEL, false) else { return Ok(None); };
            let Some(target) = folder_row(world, GROUP) else { return Ok(None); };
            let point = if frame < 2 { source } else { target };
            let (window, position) = pointer_context(world, point)?;
            move_cursor(world, window, position);
            if frame < 3 {
                if frame == 1 {
                    if world.get::<feathrise_editor_ui::UiInteraction>(source) != Some(&feathrise_editor_ui::UiInteraction::Hovered) {
                        return Ok(None); // 窗口鼠标事件可能晚一帧到达，收到原生悬停后才按下。
                    }
                    mouse(world, window, bevy::input::ButtonState::Pressed);
                }
                *step = Step::DragPreview(frame + 1);
            } else {
                let (fill, edge) = crate::ui::scene_sidebar::tree_row_colors(false, true, feathrise_editor_ui::UiInteraction::None);
                if world.get::<BackgroundColor>(target) != Some(&BackgroundColor(fill))
                    || world.get::<BorderColor>(target) != Some(&edge)
                    || world.get::<Node>(target).map(|node| node.border) != Some(UiRect::all(px(1)))
                    || !drag_preview_visible(world)
                    || !world.query_filtered::<&Text, With<SceneBrowserDragPreviewText>>().iter(world)
                        .any(|text| text.0.contains(MODEL))
                {
                    return Ok(None); // 持续悬停，等待真实落点样式与浮层采用同一帧的指针输入。
                }
                request_screenshot(world, DRAG_PREVIEW_SCREENSHOT)?;
                *step = Step::DragScreenshot;
            }
        }
        Step::DragScreenshot => {
            if let Some(result) = world.get_resource_mut::<StartupScreenshot>().and_then(|mut task| check_ready(&mut task.0)) {
                result?;
                world.remove_resource::<StartupScreenshot>();
                let source = scene_row(world, MODEL, false).ok_or("拖动源已丢失")?;
                let (window, position) = pointer_context(world, source)?;
                // 在源行释放，验证无效落点撤回浮层且不产生摆放修改。
                move_cursor(world, window, position);
                mouse(world, window, bevy::input::ButtonState::Released);
                *step = Step::DragFinished;
            }
        }
        Step::DragFinished => {
            if drag_preview_visible(world) {
                return Err("松手后拖动浮层应当收起".into());
            }
            *step = Step::GroupName { press: 0, frame: 0, before: camera_pose(world) };
        }
        Step::GroupName { press, frame, before } => {
            if !branch_collapsed(world, GROUP)? || branch_collapsed(world, MODEL)? {
                return Err("选择组名应保留 GLB 与组原有的展开状态".into());
            }
            if press == 1 && frame == 0
                && (world.resource::<EditorGltfBrowserState>().selected_group.as_deref() != Some(GROUP)
                    || camera_pose(world) != before)
            {
                return Err("首次点击组名应只选组并保留相机".into());
            }
            let Some(row) = folder_row(world, GROUP) else { return Ok(None); };
            let Some(name) = row_name(world, row) else { return Ok(None); };
            // 双击真实名称，确保图标命中区扩大后仍能选中并取景。
            *step = match click_control(world, name, frame)? {
                Some(frame) => Step::GroupName { press, frame, before },
                None if press == 0 => Step::GroupName { press: 1, frame: 0, before },
                None => Step::GroupFocused { frame: 0, before },
            };
        }
        Step::GroupFocused { frame, before } => {
            let viewport = world.resource::<SceneEditorViewportState>();
            // 两成员位于 X=24 和 X=36；命中中间区域证明使用了合并范围。
            if (27.0..33.0).contains(&viewport.center.x) && camera_pose(world) != before {
                if frame == 0 && (!branch_collapsed(world, GROUP)? || branch_collapsed(world, MODEL)?) {
                    return Err("双击组名定位不应改变两支的展开状态".into());
                }
                if let Some(row) = folder_row(world, GROUP) {
                    let Some(icon) = tree_row_glyph(world, row) else { return Ok(None); };
                    if frame >= 3 && branch_collapsed(world, GROUP)? { return Ok(None); }
                    let next = if startup_enabled() { Step::RenameFolder(0) } else { Step::RestoreMesh };
                    // 实际点击类型图标，打开刚刚选中的文件夹。
                    *step = click_control(world, icon, frame)?
                        .map_or(next, |frame| Step::GroupFocused { frame, before });
                }
            }
        }
        Step::RenameFolder(frame) => {
            if let Some(input) = scene_objects::name_input_for_validation(world)
                && press_rename(world, input, RENAMED_FOLDER, frame)?
            {
                *step = if frame == 2 { Step::FolderRenamed } else { Step::RenameFolder(frame + 1) };
            }
        }
        Step::FolderRenamed if session.revision != *revision => {
            if session.revision != revision.wrapping_add(1)
                || !matches!(session.undo.last(), Some(EditorCommand::SceneObjectsChanged(_)))
            { return Err("文件夹改名应形成一笔场景对象历史".into()); }
            *revision = session.revision;
            *step = Step::ChildFolderMenu(0);
        }
        Step::ChildFolderMenu(frame) => {
            let Some(row) = folder_row(world, RENAMED_FOLDER) else { return Ok(None); };
            *step = right_click_tree(world, Some(row), row, frame)?.map_or(Step::ChildFolderAction(0), Step::ChildFolderMenu);
        }
        Step::ChildFolderAction(frame) => {
            if let Some(button) = visible_action_for_validation(world, SceneMenuAction::NewPlacementFolder)
                && let Some(next) = click_control(world, button, frame)?
            {
                // 菜单项在松开后换成名称框，下一阶段等待新的控件出现。
                *step = if frame == 2 { Step::ChildFolderName(0) } else { Step::ChildFolderAction(next) };
            }
        }
        Step::ChildFolderName(frame) => {
            if let Some((input, button)) = visible_rename_controls_for_validation(world) {
                if frame == 0 { set_test_name(world, input, CREATED_CHILD)?; }
                if let Some(next) = click_control(world, button, frame)? {
                    *step = if frame == 2 { Step::ChildFolderCreated } else { Step::ChildFolderName(next) };
                }
            }
        }
        Step::ChildFolderCreated if session.revision != *revision => {
            if session.revision != revision.wrapping_add(1)
                || !matches!(session.undo.last(), Some(EditorCommand::PlacementFolderMoved(_)))
                || session.draft.as_ref().and_then(|draft| draft.object_folders.parent(CREATED_CHILD)) != Some(RENAMED_FOLDER)
            { return Err("右键新建的子文件夹应随所在文件夹写入一笔历史".into()); }
            if folder_row(world, CREATED_CHILD).is_some() {
                *revision = world.resource::<EditorAuthoringSession>().revision;
                *step = Step::CreateObjects(creation::begin());
            }
        }
        Step::CreateObjects(mut stage) => {
            *step = if creation::advance(world, &mut stage, cube, revision, pulse)? {
                if loose::removal_only() { return Ok(Some(json!({"startup":{"removed":loose::REMOVE_IDS}}))); }
                if choose_glb_only() { Step::ChosenGlb(default()) }
                else { Step::DragFolder { drop: FolderDrop::IntoParent, frame: 0 } }
            } else { Step::CreateObjects(stage) };
        }
        Step::ChosenGlb(mut frame) => {
            if let Some(proof) = chosen_glb::visible_proof(world, &mut frame)? {
                if source_glb_entry_enabled() {
                    source_glb_entry::begin(world, proof)?;
                    *step = Step::SourceGlbEntry;
                } else {
                    return Ok(Some(json!({"startup": proof})));
                }
            } else {
                *step = Step::ChosenGlb(frame);
            }
        }
        Step::SourceGlbEntry => return source_glb_entry::advance_dirty(world),
        Step::DragFolder { drop, frame } => {
            let point = match (frame, drop.parent()) {
                (0 | 1, _) => folder_row(world, RENAMED_FOLDER),
                (_, Some(name)) => folder_row(world, name),
                (_, None) => main_scene_row(world),
            };
            let Some(point) = point else { return Ok(None); };
            *step = drag_tree_rows(world, point, frame)?
                .map_or(Step::FolderDropped(drop), |frame| Step::DragFolder { drop, frame });
        }
        Step::FolderDropped(drop) => {
            let draft = session.draft.as_ref().ok_or("整夹拖放失去场景草稿")?;
            if session.revision != *revision {
                if session.revision != revision.wrapping_add(1)
                    || !matches!(session.undo.last(), Some(EditorCommand::PlacementFolderMoved(_)))
                    || draft.object_folders.parent(RENAMED_FOLDER) != drop.parent()
                { return Err("整夹拖放需要恰好一笔历史和明确的目标父级".into()); }
                *revision = session.revision;
            }
            if draft.object_folders.parent(RENAMED_FOLDER) == drop.parent() && folder_rows_reparented(world, drop) {
                if let Some(next) = drop.next() {
                    *step = Step::DragFolder { drop: next, frame: 0 };
                } else {
                    request_screenshot(world, NESTED_FOLDER_SCREENSHOT)?;
                    *step = Step::NestedFolderScreenshot;
                }
            }
        }
        Step::NestedFolderScreenshot => {
            if let Some(result) = world.get_resource_mut::<StartupScreenshot>().and_then(|mut task| check_ready(&mut task.0)) {
                result?;
                world.remove_resource::<StartupScreenshot>();
                *step = Step::RestoreMesh;
            }
        }
        Step::RestoreMesh => {
            let folder = if startup_enabled() { RENAMED_FOLDER } else { GROUP };
            if world.resource::<EditorGltfBrowserState>().selected_group.as_deref() != Some(folder) {
                return Err("点击文件夹图标改变了选中的组".into());
            }
            if branch_collapsed(world, folder) == Ok(false) {
                // 先完成整夹拖放，两盏新增灯的树行不会挤走原夹具的拖放目标。
                *step = if startup_enabled() && crate::authoring::local_lights::AVAILABLE {
                    Step::CreateLights(creation::begin_lights())
                } else { Step::SelectSourceMesh };
            }
        }
        Step::CreateLights(mut stage) => {
            *step = if creation::advance(world, &mut stage, cube, revision, pulse)? {
                if lights_only() {
                    return Ok(Some(json!({"startup":{"glb_menu":{"local_lights_supported":true},
                        "dragged_local_lights":lights::rendered(world).ok_or("手柄编辑后的实际灯具参数不符")?}})));
                }
                if rect_light_only() {
                    return Ok(Some(json!({"startup":{
                        "rect_light":lights::rendered_rect(world).ok_or("矩形面光源的实际参数不符")?}})));
                }
                Step::SelectSourceMesh
            } else { Step::CreateLights(stage) };
        }
        Step::CreateWindZone(mut stage) => {
            if creation::advance(world, &mut stage, cube, revision, pulse)? {
                let mut startup = json!({"wind_zone":wind_zone::adopted(world).ok_or("风区实际采用失败")?});
                if let Some(report) = wind_zone::render::take_report(world) { startup["wind_render"] = report; }
                return Ok(Some(json!({"startup":startup})));
            }
            *step = Step::CreateWindZone(stage);
        }
        Step::SelectSourceMesh => {
            if let Some(row) = click_row(world, MODEL, true) {
                *pulse = Some(row);
                *step = Step::OpenMenu(0);
            }
        }
        Step::OpenMenu(frame) => {
            let Some(row) = scene_row(world, MODEL, true) else { return Ok(None); };
            *step = right_click_tree(world, Some(row), row, frame)?.map_or(Step::ChooseLocate, Step::OpenMenu);
        }
        Step::ChooseLocate => {
            if let Some(button) = press_action_for_validation(world, SceneMenuAction::RevealGlb) {
                *pulse = Some(button);
                *step = Step::Locate;
            }
        }
        Step::Locate => {
            if mode != ViewportMode::Move || !transform_enabled || selected != Some(MODEL) {
                return Err("定位 GLB 改变了场景选择或移动工具".into());
            }
            if file_window_shows_source(world)? {
                let folder = if startup_enabled() { RENAMED_FOLDER } else { GROUP };
                if branch_collapsed(world, folder)? || branch_collapsed(world, MODEL)? {
                    return Err("切回网格和定位 GLB 文件应保留展开的分支".into());
                }
                let glb_menu = json!({
                    "local_lights_supported":crate::authoring::local_lights::AVAILABLE,
                    "source_staged_for_permanent_deletion": creation::DELETED_GLB,
                    "created_main_plane_at_scene_center": true,
                    "created_main_cuboid_at_local_origin": true,
                    "created_source_cuboid_at_local_origin": true,
                    "created_source_cuboid_and_undone": true,
                    "removed_without_deleting_source_and_undone": true,
                    "existing_glb_added_from_picker": true,
                    "creation_submenu_beside_unchanged_main": true,
                    "creation_submenu_screenshot": creation::CREATION_MENU_SCREENSHOT,
                });
                let tree_layout = json!({
                    "main_glb_icons_indented_14_px": true,
                    "terrain_and_object_icons_aligned": true,
                    "height_terrain_has_one_caption": true,
                    "source_mesh_indented_14_px": true,
                    "initial_glb_arrows_visible": true,
                });
                return Ok(Some(json!({
                    "viewport_mode": format!("{mode:?}"),
                    "previous_placement": cube,
                    "selected_placement": MODEL,
                    "selected_mesh": MESH,
                    "asset_path_shown_in_properties": ASSET_PATH,
                    "file_window_selected": ASSET_PATH,
                    "scene_revision": *revision,
                    "selected_names_without_expansion": true,
                    "model_double_click_focused_while_folded": true,
                    "branch_arrows_preserved_selection": true,
                    "folder_icon_opened_branch": true,
                    "group_focused_center": world.resource::<SceneEditorViewportState>().center.to_array(),
                    "startup": startup_enabled().then(|| json!({
                        "vegetation_layer": PRIVATE_LAYER,
                        "terrain": PRIVATE_TERRAIN,
                        "terrain_canvas_unloaded": true,
                        "mesh_rows_below_vegetation": true,
                        "layout": tree_layout,
                        "terrain_icon": TERRAIN_ICON,
                        "tree_glb_icon": GLB_ICON,
                        "file_glb_icon": GLB_ICON,
                        "screenshot": "scene-tree-startup.png",
                        "still_water": still_water::proof(world),
                        "still_water_screenshot": still_water::SCREENSHOT,
                        "source_coordinates": {
                            "labels": SOURCE_SPACES,
                            "x_meters": SOURCE_X_VALUES,
                            "switch_preserved_author_revision": true,
                            "edited_world_x": WORLD_X_EDIT,
                            "screenshot": COORDINATE_SCREENSHOT,
                        },
                        "cube_properties_screenshot": CUBE_PROPERTIES_SCREENSHOT,
                        "source_name": RENAMED_NODE,
                        "folder_name": RENAMED_FOLDER,
                        "created_child_folder": CREATED_CHILD,
                        "root_folder_from_blank": creation::ROOT_FOLDER,
                        "empty_glbs": [creation::ROOT_GLB, creation::NESTED_GLB],
                        "glb_menu": glb_menu,
                        "empty_folder_delete_and_undo": true,
                        "cube_deleted_and_undone": true,
                        "main_scene_animation_deleted": true,
                        "mesh_transferred_to_folded_glb_and_undone": true,
                        "animation_layout_screenshot": "scene-tree-animation-alignment.png",
                        "source_folder_create_and_delete": true,
                        "drag_preview_screenshot": DRAG_PREVIEW_SCREENSHOT,
                    })),
                })));
            }
        }
        _ => {}
    }
    Ok(None)
}

fn startup_tree_visible(world: &mut World, cube: &str) -> Result<bool, String> {
    let draft = world.resource::<EditorAuthoringSession>().draft.as_ref().ok_or("首屏验收缺少作者草稿")?;
    if draft.terrain_documents.active.is_some() {
        return Err("首屏植被目录依赖已载入的地形编辑画布".into());
    }
    let Some(plant) = world.query::<(Entity, &SceneObjectRow)>().iter(world).find_map(|(entity, row)| {
        let target = row.0.as_ref()?;
        matches!(&target.key, SceneObjectKey::Vegetation { terrain: Some(terrain), id, output: false, cold: Some(_), .. }
            if terrain.as_str() == PRIVATE_TERRAIN && id == PRIVATE_LAYER && ui_visible(world, entity))
            .then_some(entity)
    }) else { return Ok(false); };
    let Some(terrain) = world.query::<(Entity, &SceneObjectRow)>().iter(world).find_map(|(entity, row)| {
        matches!(&row.0.as_ref()?.key, SceneObjectKey::Terrain { id, .. }
            if id.as_str() == PRIVATE_TERRAIN && ui_visible(world, entity)).then_some(entity)
    }) else { return Ok(false); };
    let Some((config, _)) = world.query::<(Entity, &Name)>().iter(world)
        .find(|(entity, name)| name.as_str() == "场景配置" && ui_visible(world, *entity)) else { return Ok(false); };
    let Some(root) = main_scene_row(world) else { return Ok(false); };
    let Some(model) = scene_row(world, MODEL, false) else { return Ok(false); };
    let Some(cuboid) = scene_row(world, cube, false) else { return Ok(false); };
    let Some(cube_icon) = row_icon(world, cuboid, OBJECT_ICON) else { return Ok(false); };
    let Some(terrain_icon) = row_icon(world, terrain, TERRAIN_ICON) else { return Ok(false); };
    let Some(root_icon) = row_icon(world, root, GLB_ICON) else { return Ok(false); };
    let Some(model_icon) = row_icon(world, model, GLB_ICON) else { return Ok(false); };
    let Some(root_arrow) = tree_branch_arrow(world, root) else { return Ok(false); };
    let Some(model_arrow) = tree_branch_arrow(world, model) else { return Ok(false); };
    let logical_size = |entity| world.get::<ComputedNode>(entity)
        .map(|node| node.size() * node.inverse_scale_factor()).unwrap_or_default();
    let arrow_size_matches = |arrow, path| {
        use crate::ui::scene_sidebar::{TREE_CAPTION_GAP, TREE_DISCLOSURE_ICON_SIZE, TREE_DISCLOSURE_WIDTH, TREE_ICON_SIZE};
        let Some(icon) = row_icon(world, arrow, path) else { return false; };
        let hit_width = TREE_DISCLOSURE_WIDTH + TREE_ICON_SIZE + TREE_CAPTION_GAP;
        (logical_size(arrow).x - hit_width).abs() < 1.1
            && (logical_size(icon) - Vec2::splat(TREE_DISCLOSURE_ICON_SIZE)).abs().max_element() < 1.1
    };
    let arrows_match = arrow_size_matches(root_arrow, "icons/editor/tree_collapse.png")
        && arrow_size_matches(model_arrow, "icons/editor/tree_expand.png");
    let mut children = world.query::<&Children>();
    let terrain_captions = children.query(world).iter_descendants(terrain).filter(|&entity| {
        world.get::<Text>(entity).is_some_and(|text| !text.as_str().trim().is_empty()) && ui_visible(world, entity)
    }).count();
    let has_heading = world.query::<(Entity, &Text)>().iter(world)
        .any(|(entity, text)| text.as_str() == "网格对象" && ui_visible(world, entity));
    let position = |entity| world.get::<UiGlobalTransform>(entity).unwrap().translation;
    let name = world.get::<Children>(root).into_iter().flat_map(|children| children.iter())
        .flat_map(|child| world.get::<Children>(child).into_iter().flat_map(|children| children.iter()))
        .find_map(|child| world.get::<Text>(child)).map(|text| text.as_str());
    Ok(name.is_some_and(|name| name.contains("scene.glb"))
        && !has_heading
        && terrain_captions == 1
        && position(config).y < position(root).y
        && position(root).y < position(plant).y
        && position(plant).y < position(cuboid).y && position(cuboid).y < position(model).y
        && arrows_match
        && tree_icon_offset(world, root_icon, cube_icon).is_some_and(|offset| (offset - 14.0).abs() < 1.1)
        && [terrain_icon, model_icon].into_iter().all(|icon| {
            tree_icon_offset(world, cube_icon, icon).is_some_and(|offset| offset.abs() < 1.1)
        }))
}

fn request_screenshot(world: &mut World, name: &str) -> Result<(), String> {
    request_target_screenshot(world, name, Screenshot::primary_window())
}

fn request_target_screenshot(world: &mut World, name: &str, screenshot: Screenshot) -> Result<(), String> {
    request_checked_screenshot(world, name, screenshot, |_| Ok(()))
}

fn request_checked_screenshot(world: &mut World, name: &str, screenshot: Screenshot,
    check: impl Fn(&image::DynamicImage) -> Result<(), String> + Clone + Send + Sync + 'static,
) -> Result<(), String> {
    let output = PathBuf::from(std::env::var_os("NEW_EDITOR_NATIVE_SMOKE_DIR").ok_or("首屏截图缺少独占目录")?);
    let path = output.join(name);
    // 当前作者阶段保持不变，等实际主窗口完成渲染并写证据再推进。
    world.spawn(screenshot).observe(move |event: On<ScreenshotCaptured>, mut commands: Commands| {
        let image = event.image.clone();
        let path = path.clone();
        let check = check.clone();
        commands.insert_resource(StartupScreenshot(IoTaskPool::get().spawn(async move {
            let image = image.try_into_dynamic().map_err(|error| error.to_string())?;
            image.save(path).map_err(|error| error.to_string())?;
            check(&image)
        })));
    });
    Ok(())
}

fn visible_text(world: &mut World, label: &str) -> bool {
    world.query::<(Entity, &Text)>().iter(world)
        .any(|(entity, text)| text.as_str() == label && ui_visible(world, entity))
}

const COMPACT: &str = "精简显示";

fn named(world: &mut World, name: &str) -> Option<Entity> {
    world.query::<(Entity, &Name)>().iter(world).find_map(|(entity, item)|
        (item.as_str() == name && ui_visible(world, entity)).then_some(entity))
}

/// 共用工具栏的真实点击流程。只有按下前能跳过操作，释放后仍需完成整次指针输入。
pub(in crate::standalone) fn set_compact(world: &mut World, compact: bool, frame: u8) -> Result<Option<u8>, String> {
    if frame == 0 && world.resource::<crate::SceneEditorSidebarState>().scene_tree.compact == compact { return Ok(None); }
    let Some(button) = named(world, COMPACT) else { return Ok(Some(frame)); };
    click_control(world, button, frame)
}

fn named_button(world: &mut World, label: &str) -> Option<Entity> {
    let mut clipped = None;
    for (entity, text, layout) in world.query::<(Entity, &Text, &ComputedNode)>().iter(world) {
        if text.0 != label || layout.is_empty() { continue; }
        let Some(button) = std::iter::successors(Some(entity), |entity| world.get::<ChildOf>(*entity).map(ChildOf::parent))
            .find(|entity| world.get::<EditorButtonClick>(*entity).is_some()) else { continue; };
        if world.get::<bevy::ui::InteractionDisabled>(button).is_some() { continue; }
        if ui_visible(world, button) { return Some(button); }
        clipped.get_or_insert(button);
    }
    // 长属性滚入可点区域后，下一帧再读取布局并点击。
    super::reveal_property_control(world, clipped?).ok()?;
    None
}

fn row_has_icon(world: &World, row: Entity, path: &str) -> bool {
    row_icon(world, row, path).is_some()
}

fn row_icon(world: &World, row: Entity, path: &str) -> Option<Entity> {
    let children = |entity| world.get::<Children>(entity).into_iter().flat_map(|children| children.iter());
    children(row).chain(children(row).flat_map(children)).find(|&entity| {
        world.get::<ImageNode>(entity).is_some_and(|icon| {
            icon.image.path().is_some_and(|source| source.path() == Path::new(path))
                && world.resource::<Assets<Image>>().get(&icon.image).is_some()
        })
    })
}

fn click_row(world: &mut World, placement: &str, child: bool) -> Option<Entity> {
    let row = scene_row(world, placement, child)?;
    world.entity_mut(row).insert(feathrise_editor_ui::EditorButtonClick::triggered());
    Some(row)
}

fn branch_collapsed(world: &World, branch: &str) -> Result<bool, String> {
    world.resource::<EditorGltfBrowserState>().entries.iter().find_map(|row| match &row.kind {
        EditorGltfBrowserEntryKind::Group { name, collapsed, .. } if name == branch => Some(*collapsed),
        EditorGltfBrowserEntryKind::Placement { placement_id, collapsed, .. } if placement_id == branch => Some(*collapsed),
        _ => None,
    }).ok_or_else(|| "场景树验收缺少已发布的 GLB 或组分支".into())
}

fn folder_row(world: &mut World, name: &str) -> Option<Entity> {
    tree_object_row(world, |target, _, _| matches!(target.key, SceneObjectKey::Group { .. } | SceneObjectKey::PlacementFolder { .. })
        && target.name == name, |entry| matches!(&entry.kind, EditorGltfBrowserEntryKind::Group { name: group, .. } if group == name))
}

fn folder_rows_reparented(world: &World, drop: FolderDrop) -> bool {
    let browser = world.resource::<EditorGltfBrowserState>();
    let depth = usize::from(drop.parent().is_some());
    // 新发布树的实际缩进和成员一起变化，闭合目标在首次放下后应自动展开。
    browser.entries.iter().any(|row| row.depth == depth && matches!(&row.kind,
        EditorGltfBrowserEntryKind::Group { name, count: 2, collapsed: false, .. } if name == RENAMED_FOLDER))
        && ["scene-tree-group-0", "scene-tree-group-1"].into_iter().all(|id| {
            browser.entries.iter().any(|row| row.depth == depth + 1 && matches!(&row.kind,
                EditorGltfBrowserEntryKind::Placement { placement_id, .. } if placement_id == id))
        })
}

fn row_arrow(world: &World, row: Entity) -> Result<Entity, String> {
    tree_branch_arrow(world, row).ok_or_else(|| "场景树验收没有可点击的展开箭头".into())
}

fn row_name(world: &World, row: Entity) -> Option<Entity> {
    world.get::<Children>(row)?.iter().filter_map(|child| world.get::<Children>(child))
        .flat_map(|children| children.iter())
        .find(|&child| world.get::<SceneEditorGltfBrowserRowText>(child).is_some() && ui_visible(world, child))
}

fn drag_tree_rows(world: &mut World, point: Entity, frame: u8) -> Result<Option<u8>, String> {
    let (window, position) = pointer_context(world, point)?;
    move_cursor(world, window, position);
    if frame == 1 {
        if world.get::<feathrise_editor_ui::UiInteraction>(point) != Some(&feathrise_editor_ui::UiInteraction::Hovered) {
            return Ok(Some(frame));
        }
        mouse(world, window, bevy::input::ButtonState::Pressed);
    }
    if frame == 3 {
        let (fill, border) = crate::ui::scene_sidebar::tree_row_colors(false, true, feathrise_editor_ui::UiInteraction::None);
        // 普通悬停也会变色，等实际拖放状态采用该落点后再松开。
        if !world.resource::<PlacementTreeDrag>().highlights(point)
            || !drag_preview_visible(world)
            || world.get::<BackgroundColor>(point).map(|color| color.0) != Some(fill)
            || world.get::<BorderColor>(point) != Some(&border)
        { return Ok(Some(frame)); }
        mouse(world, window, bevy::input::ButtonState::Released);
        return Ok(None);
    }
    Ok(Some(frame + 1))
}

fn key(world: &mut World, key_code: KeyCode, logical_key: Key, text: Option<String>) -> Result<(), String> {
    let window = world.query_filtered::<Entity, With<PrimaryWindow>>().single(world).map_err(|_| "数值输入缺少原编辑窗口")?;
    for state in [ButtonState::Pressed, ButtonState::Released] {
        crate::standalone::validation_fixture::window_event(world, KeyboardInput { window, key_code, logical_key: logical_key.clone(),
            text: text.as_deref().filter(|_| state == ButtonState::Pressed).map(Into::into), state, repeat: false });
    }
    Ok(())
}

/// 属性与手柄在顶栏换绑之后提交。等原按钮同时可用且绑定新修订，再发一次释放。
fn press_scene_history(world: &mut World, action: crate::types::EditorAction, pulse: &mut Option<Entity>) -> bool {
    let Some(button) = crate::standalone::scene_format_validation::action_button(world, action)
        .filter(|&entity| crate::ui::asset_preview::documents::validation::bound_to_scene(world, entity))
    else { return false; };
    world.entity_mut(button).insert(EditorButtonClick::triggered());
    *pulse = Some(button);
    true
}

fn control_pointer(world: &mut World, entity: Entity) -> Result<(Entity, bevy::math::DVec2), String> {
    let (window, mut position) = pointer_context(world, entity)?;
    if world.get::<crate::ui::gltf_browser::PlacementTreeExpander>(entity).is_some()
        && let Some(node) = world.get::<ComputedNode>(entity)
    {
        // 实际点击离左边两像素的位置，覆盖新增的命中区。
        position.x -= f64::from((node.size().x * 0.5 - 2.0 / node.inverse_scale_factor()).max(0.0));
    }
    Ok((window, position))
}

fn click_control(world: &mut World, entity: Entity, frame: u8) -> Result<Option<u8>, String> {
    let (window, position) = control_pointer(world, entity)?;
    let mut pending = Some((position, frame));
    pointer_click(world, &mut pending, window, position, MouseButton::Left);
    Ok(pending.map(|(_, next)| next))
}

#[derive(Resource)]
struct TreeRightPress { position: bevy::math::DVec2, target: Option<(Entity, SceneObjectTarget)> }

fn tree_pointer_at(world: &World, window: Entity, row: Option<Entity>, position: bevy::math::DVec2) -> bool {
    world.get::<Window>(window).and_then(Window::physical_cursor_position).map(Vec2::round) == Some(position.round().as_vec2())
        && row.is_none_or(|entity| world.get::<feathrise_editor_ui::UiInteraction>(entity) == Some(&feathrise_editor_ui::UiInteraction::Hovered)
            && world.get::<bevy::ui::RelativeCursorPosition>(entity).is_some_and(|cursor| cursor.cursor_over()))
}

/// 从可见名称、图标或树空白处发送真实右键；菜单必须冻结鼠标按下时所指的那条行。
fn right_click_tree(world: &mut World, row: Option<Entity>, hit: Entity, frame: u8) -> Result<Option<u8>, String> {
    let (window, mut position) = pointer_context(world, hit)?;
    if row.is_none() {
        position.y += f64::from(world.get::<ComputedNode>(hit).ok_or("场景树尚未布局")?.size().y) * 0.5 - 14.0;
    }
    if frame == 1 {
        if !tree_pointer_at(world, window, row, position) {
            move_cursor(world, window, position);
            return Ok(Some(frame)); // 滚动/展开会复用行；等真实窗口和两种命中都落到当前布局。
        }
        let target = row.map(|entity| world.get::<SceneObjectRow>(entity).and_then(|row| row.0.clone())
            .map(|target| (entity, target)).ok_or("场景树右键按下时缺少目标行身份")).transpose()?;
        world.insert_resource(TreeRightPress { position, target });
    } else if frame > 1 {
        position = world.resource::<TreeRightPress>().position;
    }
    let mut click = Some((position, frame));
    if !right_click(world, &mut click, window, position) { return Ok(click.map(|(_, frame)| frame)); }
    if let Some((entity, expected)) = world.remove_resource::<TreeRightPress>().and_then(|press| press.target) {
        let frozen = world.resource::<crate::ui::scene_context_menu::SceneContextMenuState>().frozen_row();
        if frozen != Some((entity, &expected)) {
            return Err(format!("场景树右键 {position:?} 按下 {entity:?} {:?}，菜单冻结 {:?}",
                expected.key, frozen.map(|(e, v)| (e, &v.key))));
        }
    }
    Ok(None)
}

fn press_rename(world: &mut World, input: Entity, name: &str, frame: u8) -> Result<bool, String> {
    let Some(button) = named_button(world, "确认名称") else { return Ok(false); };
    if frame == 0 { set_test_name(world, input, name)?; }
    click_control(world, button, frame)?;
    Ok(true)
}

fn set_test_name(world: &mut World, input: Entity, name: &str) -> Result<(), String> {
    // 设置实际字段值，名字事务与落盘仍由生产系统执行。
    world.resource_mut::<bevy::input_focus::InputFocus>()
        .set(input, bevy::input_focus::FocusCause::Navigated);
    let mut text = world.get_mut::<bevy::text::EditableText>(input).ok_or("缺少名称输入")?;
    crate::ui::text_input::replace_single_line_value(&mut text, name, 128);
    Ok(())
}

/// 空气墙编辑与场景表面画笔共用实际画布布局和投影。
fn canvas(world: &mut World) -> Result<(Entity, bevy::math::DVec2, Vec2), String> {
    let canvas = world.query_filtered::<Entity, With<crate::components::SceneEditorViewport>>()
        .single(world).map_err(|_| "缺少场景视口")?;
    let (window, center) = pointer_context(world, canvas)?;
    let size = world.get::<ComputedNode>(canvas).ok_or("视口尚未布局")?.size();
    Ok((window, center, size))
}

pub(in crate::standalone) fn viewport_point(world: &mut World, point: Vec3) -> Result<(Entity, bevy::math::DVec2), String> {
    let (window, center, size) = canvas(world)?;
    let view = world.resource::<SceneEditorViewportState>();
    let pose = world.get::<Transform>(view.camera).ok_or("缺少真实视口姿态")?;
    let p = world.get::<Camera>(view.camera).ok_or("缺少真实视口相机")?
        .world_to_viewport(&GlobalTransform::from(*pose), point).map_err(|e| e.to_string())?;
    Ok((window, center + ((p / view.render_size.as_vec2() - Vec2::splat(0.5)) * size).as_dvec2()))
}

fn pointer_context(world: &mut World, entity: Entity) -> Result<(Entity, bevy::math::DVec2), String> {
    let position = world.get::<UiGlobalTransform>(entity).ok_or("树控件尚未布局")?.translation.as_dvec2();
    let window = world.query_filtered::<Entity, With<PrimaryWindow>>().single(world)
        .map_err(|_| "没有场景树验收窗口")?;
    Ok((window, position))
}

fn drag_preview_visible(world: &mut World) -> bool {
    world.query_filtered::<&Node, With<SceneBrowserDragPreview>>().iter(world)
        .any(|node| node.display == Display::Flex)
}

fn camera_pose(world: &World) -> [u32; 4] {
    let viewport = world.resource::<SceneEditorViewportState>();
    let [x, y, z] = viewport.center.to_array();
    [x, y, z, viewport.extent].map(f32::to_bits)
}

fn scene_row(world: &mut World, placement: &str, child: bool) -> Option<Entity> {
    tree_object_row(world, |target, slot, browser| matches_placement_row(target, slot, browser, placement, child), |entry| {
        if child { entry.selection.as_ref().is_some_and(|mesh| mesh.placement_id == placement && matches_native_mesh(mesh)) }
        else { matches!(&entry.kind, EditorGltfBrowserEntryKind::Placement { placement_id, .. } if placement_id == placement) }
    })
}

fn matches_placement_row(target: &SceneObjectTarget, slot: &SceneEditorGltfBrowserRow,
    browser: &EditorGltfBrowserState, placement: &str, child: bool,
) -> bool {
    matches!(&target.key, SceneObjectKey::Placement { id, mesh, .. }
        if id == placement && mesh.is_some() == child && mesh.as_ref().is_none_or(matches_native_mesh)
            && (!child || slot.mounted_row(browser, placement).and_then(|(index, raw)| index.get(raw))
                .is_some_and(|row| row.kind == Kind::Node)))
}

/// 跟随与查找完成后，只观察已经滚入视区的真实行；验收不能替生产定位滚动。
fn visible_scene_row(world: &mut World, placement: &str, child: bool) -> Option<Entity> {
    let mut rows = world.query::<(Entity, &SceneObjectRow, &SceneEditorGltfBrowserRow)>();
    let browser = world.resource::<EditorGltfBrowserState>();
    rows.iter(world).find_map(|(entity, object, slot)|
        (matches_placement_row(object.0.as_ref()?, slot, browser, placement, child) && ui_visible(world, entity))
            .then_some(entity))
}

/// 按唯一正文滚动区露出当前已发布的目标，再点击其真实实体。
fn tree_object_row(world: &mut World,
    matches: impl Fn(&SceneObjectTarget, &SceneEditorGltfBrowserRow, &EditorGltfBrowserState) -> bool,
    seek: impl Fn(&EditorGltfBrowserEntry) -> bool,
) -> Option<Entity> {
    let mut rows = world.query::<(Entity, &SceneObjectRow, &SceneEditorGltfBrowserRow)>();
    let browser = world.resource::<EditorGltfBrowserState>();
    let target = rows.iter(world).find_map(|(entity, object, slot)| {
        slot.bound_entry(browser)?;
        matches(object.0.as_ref()?, slot, browser).then_some(entity)
    });
    let Some(target) = target else {
        let index = browser.entries.iter().position(seek)?;
        let top = crate::ui::gltf_browser::validation_entry_top(world, index)?;
        let mut lists = world.query_filtered::<(&ComputedNode, &mut ScrollPosition), With<SceneEditorGltfBrowserList>>();
        let (view, mut scroll) = lists.single_mut(world).ok()?;
        scroll.y = (top - view.size().y * view.inverse_scale_factor() * 0.5).max(0.);
        return None;
    };
    reveal_tree_entity(world, target)
}

fn reveal_tree_entity(world: &mut World, target: Entity) -> Option<Entity> {
    if ui_visible(world, target) { return Some(target); }
    let y = world.get::<UiGlobalTransform>(target)?.translation.y;
    let mut ancestor = target;
    while let Some(parent) = world.get::<ChildOf>(ancestor) {
        ancestor = parent.parent();
        if world.get::<Node>(ancestor).is_none_or(|node| node.overflow.y != OverflowAxis::Scroll) { continue; }
        let view = world.get::<ComputedNode>(ancestor)?;
        let center = world.get::<UiGlobalTransform>(ancestor)?.translation.y;
        let offset = y - center;
        if offset.abs() > view.size().y * 0.5 {
            let delta = offset * view.inverse_scale_factor();
            world.get_mut::<ScrollPosition>(ancestor)?.y += delta;
            break;
        }
    }
    None
}

/// 沿公共场景树的可见目录核对逐级缩进。Scene0 容器不占一行，根节点紧接摆放。
fn source_hierarchy_visible(world: &mut World) -> Result<bool, String> {
    let Some(model) = scene_row(world, MODEL, false) else { return Ok(false); };
    let Some(node) = scene_row(world, MODEL, true) else { return Ok(false); };
    let mut slots = world.query::<(Entity, &SceneEditorGltfBrowserRow)>();
    let browser = world.resource::<EditorGltfBrowserState>();
    let Some((index, owner)) = world.get::<SceneEditorGltfBrowserRow>(node).and_then(|slot| slot.mounted_row(browser, MODEL))
        else { return Ok(false); };
    if index.parent(owner).and_then(|raw| index.get(raw)).is_none_or(|row| row.kind != Kind::Node || row.name != "CoordinateParent") {
        return Err("源对象节点缺少夹具中的变换父级".into());
    }
    let mesh = (owner + 1..index.subtree_end(owner).unwrap()).find(|&raw| index.parent(raw) == Some(owner)
        && index.get(raw).is_some_and(|row| matches!(row.kind, Kind::Mesh(_)) && row.name == MESH))
        .ok_or("源对象下缺少夹具网格数据行")?;
    let icons = std::iter::successors(Some(mesh), |&raw| index.parent(raw))
        .filter(|&raw| index.tree_depth(raw).is_some()).map(|raw| {
        let (entity, _) = slots.iter(world).find(|(entity, slot)| slot.mounted_row(browser, MODEL)
            .is_some_and(|(_, bound)| bound == raw) && ui_visible(world, *entity))?;
        row_icon(world, entity, index.row_icon(index.get(raw)?, raw != mesh))
    }).chain([row_icon(world, model, GLB_ICON)]);
    let mut child = None;
    for parent in icons {
        let Some(parent) = parent else { return Ok(false); };
        if let Some(child) = child {
            let Some(offset) = tree_icon_offset(world, parent, child) else { return Ok(false); };
            if (offset - crate::ui::scene_sidebar::TREE_INDENT).abs() >= 1.1 {
                return Err(format!("源 GLB 相邻父子行应缩进 14 个逻辑像素，实际为 {offset}"));
            }
        }
        child = Some(parent);
    }
    Ok(true)
}

fn main_scene_row(world: &mut World) -> Option<Entity> {
    let row = world.query_filtered::<(Entity, &SceneObjectRow), With<SceneTreeRootRow>>().iter(world).find_map(|(entity, row)|
        matches!(row.0.as_ref()?.key, SceneObjectKey::MainSceneGlb).then_some(entity))?;
    reveal_tree_entity(world, row)
}

fn file_window_shows_source(world: &mut World) -> Result<bool, String> {
    let paths = feathrise_editor_core::editor_project_paths().ok_or("场景树验收缺少当前资产根")?;
    let path = platform_path(paths.asset_root()).join(ASSET_PATH);
    let files = world.resource::<FileManagerState>();
    let Some(window) = files.windows.iter().find(|window| {
        files.focused == Some(window.id) && !window.minimized && !window.loading
            && window.directory() == path.parent()
            && window.selection.len() == 1 && window.selection.contains(&path)
    }) else { return Ok(false); };
    let window = window.id;
    Ok(world.query::<(Entity, &FileRow)>().iter(world).any(|(entity, row)| {
        row.window == window && row.path.as_deref() == Some(path.as_path()) && ui_visible(world, entity)
            && (!startup_enabled() || row_has_icon(world, entity, GLB_ICON))
    }))
}

fn properties_show_path(world: &mut World) -> Result<bool, String> {
    let mut parents = world.query::<&ChildOf>();
    let path = world.query::<(Entity, &Text, &ComputedNode)>().iter(world).find_map(|(entity, text, node)| {
        (!node.is_empty() && text.lines().any(|line| line == ASSET_PATH || line.strip_prefix("assets/") == Some(ASSET_PATH))
            && parents.query(world).iter_ancestors(entity)
                .any(|ancestor| world.get::<SceneEditorRightPanelScroll>(ancestor).is_some())).then_some(entity)
    });
    let Some(path) = path else { return Ok(false); };
    if !ui_visible(world, path) {
        super::reveal_property_control(world, path)?;
        return Ok(false);
    }
    if let Some(scope) = world.query::<(Entity, &Text)>().iter(world)
        .find_map(|(entity, text)| (text.as_str() == "仅此摆放").then_some(entity))
    {
        super::reveal_property_control(world, scope)?;
    }
    Ok(true)
}
