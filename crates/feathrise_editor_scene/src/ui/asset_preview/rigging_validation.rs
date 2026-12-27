//! 人形绑骨真窗口验收。只在显式 validation 及本轮自有工程启用，走原按钮、后台和发布流程。

mod character_motion;
mod collections;
mod structure;
mod humanoid;
use crate::authoring::mesh_edit::character_validation;
use feathrise_editor_project_browser_model::file_operations::{
    FileOperation, FileOperationRequest, FileOperationService, NewFileKind,
};

use feathrise_editor_core::PresetWorkspaceState;
use crate::{
    asset_catalog::{EditorAssetCatalog, request_asset_reveal},
    components::{SceneEditorActionButton, SceneEditorAssetRow, SceneEditorOrientationAxisEndpoint},
    resources::SceneEditorState,
    types::EditorAction,
    ui::{
        asset_preview::{
            OpenAssetPreview, PickProjectAnimationClip,
            AssetPreviewNavigation,
            AssetPreviewState,
            AssetPreviewWorkspace,
            DocumentState,
            animation::{
                properties_panel_visible, rig_animation_diagnostic, rig_animation_identity,
                rig_animation_probe, timeline_dock_probe,
                workflow_validation::{animation_document_probe, animation_probe, timeline_ruler},
            },
            components::AssetPreviewWorkspaceAction,
            gltf_tree,
            gltf_tree_validation,
            rigging::{ManualAction, RigAction, RigLandmarkCaption, RigLandmarkDot, RiggingState},
            sidebar::{GlbInspectorGroup, GlbInspectorToggle, validation_details_text},
            types::{AssetPreviewCanvas, AssetPreviewModelViewport},
        },
        file_manager::{
            FileAction, FileManagerButton, FileManagerState, FileRow,
            browser::{BrowserChoice, ClipExpander},
        },
        sidebars::{
            EditorNavigatorTab, EditorRightSidebarTab, EditorSidebarTab, SceneEditorSidebarState,
            SceneEditorSidebarTabButton,
        },
    },
    viewport::{components::{ViewportCamera, ViewportHost}, snapping::{SnapAction, SnapButton}},
};
use bevy::{
    app::AppExit,
    camera::{primitives::Aabb, visibility::{RenderLayers, VisibleEntities}},
    ecs::query::QueryFilter,
    input::{ButtonState, mouse::MouseButtonInput},
    math::DVec2,
    pbr::AtmosphereSettings,
    prelude::*,
    render::view::screenshot::{Screenshot, ScreenshotCaptured},
    tasks::{IoTaskPool, Task, futures::check_ready},
    ui::{InteractionDisabled, UiGlobalTransform},
    window::{CursorMoved, PrimaryWindow, WindowEvent},
};
use feathrise_editor_animation::RigAnimationProbe;
use feathrise_scene::author_view::{GridView, ShadingView};
use feathrise_editor_ui::UiInteraction;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{Mutex, mpsc},
    time::{Duration, Instant},
};

const SOURCE: &str = "人形.glb";
const OUTPUT: &str = "人形_已绑骨.glb";
const IDLE: &str = "01-待机.glb";
const WALK: &str = "02-行走.glb";
const FIXTURE_ENV: &str = "FEATHRISE_RIG_VALIDATION_DIR";
const OWNER: &[u8] = b"feathrise-rigging-validation-v1";
const LEFT_WRIST: usize = 5;
const RIGHT_WRIST: usize = 12;

#[derive(Clone, Copy, Debug)]
enum Phase {
    CreateBlank,
    WaitBlank(u64),
    Generate(humanoid::Step),
    Model,
    CharacterImage,
    CheckHumanoid,
    OpenManual,
    Collections(collections::Step),
    Structure(structure::Step),
    SaveJoint,
    ConfirmJoint,
    FinishCharacter,
    Open,
    Selected,
    NavigateScene,
    GltfSkyView,
    HidePictureGrid,
    GltfTreeImage,
    RestorePictureGrid,
    ToggleGrid,
    RestoreGrid,
    VerifyGridCycle,
    SelectWire,
    RestoreShading,
    OpenShadingMenu,
    CloseShadingMenu,
    OpenGlbMore,
    ReturnToMapTree,
    MapTreeRestored,
    Launch,
    Inspect,
    SwitchBackend,
    InspectBlender,
    RejectReference,
    ChooseReference,
    ReferenceSelected,
    Attributes,
    RestoreRigging,
    SideAxis,
    FrontAxis,
    FrontView,
    AimMarker,
    PressMarker,
    DragMarker,
    ReleaseMarker,
    VerifyMarker,
    MarkersImage,
    ResetMarks,
    VerifyReset,
    ToggleMirror,
    IndependentMarkers,
    Bind,
    Published,
    BrowseOtherFile,
    VerifyOtherFile,
    MotionSceneTree,
    SelectModelRoot,
    OpenMotionPicker,
    PickIdle,
    Preview,
    ConfirmMotion,
    Motion,
    PlayingBrowseOtherFile,
    PlayingSelectOtherFile,
    PlayingInspectOtherFile,
    PlayingRestoreModel,
    PlayingModelRestored,
    OpenSecondPicker,
    SwitchMotion,
    AimDivider,
    PressDivider,
    DragDivider,
    ReleaseDivider,
    VerifyDivider,
    FastAwayDivider,
    FastBatchDivider,
    FastVerifyDivider,
    FastSettledDivider,
    ExpandedTimelineImage,
    MotionImage,
    SeekPlayingRuler,
    VerifyPlayingRuler,
    StandaloneProject,
    StandaloneSelect,
    StandaloneOpen,
    StandaloneClip,
    StandaloneTimeline,
    Verify,
}

#[derive(Clone, Copy)]
struct DragWitness {
    cursor: DVec2,
    destination: DVec2,
    left_before: Vec3,
    right_before: Vec3,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TabWitness {
    active: u64,
    next: u64,
    count: usize,
}

struct DividerWitness {
    entity: Entity,
    destination: DVec2,
    before: Vec2,
    at_release: Option<Vec2>,
    enlarged: Option<Vec2>,
    after: Option<Vec2>,
    fast_before: Option<Vec2>,
    fast_after: Option<Vec2>,
    fast_height: Option<f32>,
}

#[derive(Resource)]
struct Run {
    root: PathBuf,
    assets: PathBuf,
    reopen: bool,
    backend: &'static str,
    started: Instant,
    phase_started: Instant,
    phase: Phase,
    // 外部参考专项冻结三份输入。空工程专项的源模型由本轮作者操作创建。
    source_hashes: Option<[String; 3]>,
    generate: bool,
    motions: bool,
    outfit: bool,
    collections: bool,
    collection_input: Option<std::sync::Arc<[u8]>>,
    pointer: Option<(DVec2, u8)>,
    previous_output: Option<String>,
    click: Option<(Entity, bool)>,
    drag: Option<DragWitness>,
    dragged_marker: bool,
    mirrored_marker: bool,
    independent_marker: bool,
    front_view: bool,
    restored_rigging_tab: bool,
    reopened_motion_picker: bool,
    property_switch_verified: bool,
    gltf_tree_verified: bool,
    grid_initial: Option<bool>,
    capture: Option<Mutex<mpsc::Receiver<Result<(bool, String), String>>>>,
    capture_note: Option<String>,
    capture_last_saved: Option<Instant>,
    waiting_snapshot: bool,
    sample: Option<RigAnimationProbe>,
    tabs: Option<TabWitness>,
    second_motion: bool,
    first_motion: Option<Value>,
    playing_other_file_verified: bool,
    divider: Option<DividerWitness>,
    ruler_seek: Option<(f32, Option<Instant>)>,
    standalone_open_requested: bool,
    motion: Option<Value>,
    verify: Option<Task<Result<Value, String>>>,
    launch_snapshot: bool,
}

pub fn install(app: &mut App, project: &Path, assets: &Path) -> Result<(), String> {
    let Some(root) = std::env::var_os(FIXTURE_ENV).map(PathBuf::from) else {
        return Ok(());
    };
    if !root.is_absolute() {
        return Err("绑骨验收必须使用本轮自有绝对目录".into());
    }
    let root = root.canonicalize().map_err(|error| error.to_string())?;
    let project = project.canonicalize().map_err(|error| error.to_string())?;
    let assets = assets.canonicalize().map_err(|error| error.to_string())?;
    let isolated_preferences = std::env::var_os("FEATHRISE_PREFERENCES_FILE").map(PathBuf::from);
    let isolated_plugins = std::env::var_os("FEATHRISE_VALIDATION_GLOBAL_PLUGINS")
        .and_then(|path| PathBuf::from(path).canonicalize().ok());
    let mode = std::env::var("FEATHRISE_CHARACTER_VALIDATION");
    let outfit = mode.as_deref() == Ok("outfit");
    let collections = mode.as_deref() == Ok("collections");
    let motions = outfit || collections || mode.as_deref() == Ok("motion");
    let generate = motions || mode.as_deref() == Ok("humanoid");
    let character = generate || mode.as_deref() == Ok("1");
    let (prefs, plugins) = if character {
        ("isolated-preferences.json", "isolated-global-plugins")
    } else { ("preferences.json", "plugins") };
    if project != root.join("project")
        || assets != project.join("assets")
        || fs::read(root.join(".rigging-owner")).ok().as_deref() != Some(OWNER)
        || !isolated_preferences.is_some_and(|path| {
            path.file_name()
                .is_some_and(|name| name == prefs)
                && path
                    .parent()
                    .and_then(|parent| parent.canonicalize().ok())
                    .as_ref()
                    == Some(&root)
        })
        || isolated_plugins.as_ref() != Some(&root.join(plugins))
        || fs::read(root.join(plugins).join(".feathrise-plugin-fixture-owner"))
            .ok()
            .as_deref()
            != Some(b"feathrise-single-binary-validation-v1")
    {
        return Err("绑骨验收的工程、作者偏好或全局插件缺少本轮隔离归属".into());
    }
    if std::env::var_os("FEATHRISE_RIG_VALIDATION_WEIGHTS").is_some() {
        return super::weights::install_validation(app, root, assets);
    }
    let reopen = std::env::var_os("FEATHRISE_RIG_VALIDATION_REOPEN").is_some();
    let report = if reopen {
        "reopen.json"
    } else {
        "exercise.json"
    };
    if root.join(report).exists() {
        return Err("绑骨验收报告已存在，请使用新目录".into());
    }
    let (previous_output, backend) = if reopen {
        let bytes = fs::read(root.join("exercise.json")).map_err(|error| error.to_string())?;
        let exercise: Value = serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
        let expected = exercise["model_sha256"]
            .as_str()
            .ok_or("缺少上一轮已生成模型摘要")?;
        // 可选的 Blender 往返必须同时匹配首次正式保存与本次落盘的摘要。
        let exchange;
        let expected = if outfit && root.join("blender.json").is_file() {
            exchange = serde_json::from_slice::<Value>(&fs::read(root.join("blender.json")).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
            if exchange["passed"] != true || exchange["input_sha256"] != expected {
                return Err("Blender 往返没有使用本轮制作的原始角色".into());
            }
            exchange["output_sha256"].as_str().ok_or("Blender 回执没有导出模型摘要")?
        } else { expected };
        if exercise["passed"] != true || hash(&assets, OUTPUT)? != expected {
            return Err("重开前落盘模型与上次验收不同".into());
        }
        let backend = match exercise["binding_backend"].as_str() {
            Some("native") => "native",
            Some("blender") | None => "blender",
            _ => return Err("上次绑骨验收报告的后端无效".into()),
        };
        (Some(expected.to_owned()), backend)
    } else {
        if fs::symlink_metadata(assets.join(OUTPUT)).is_ok() {
            return Err("绑骨夹具已经存在结果，请使用新工程".into());
        }
        let backend = match std::env::var("FEATHRISE_RIG_VALIDATION_BACKEND").as_deref() {
            Ok("blender") => "blender",
            Ok("native") | Err(std::env::VarError::NotPresent) => "native",
            _ => return Err("绑骨验收后端须为 native 或 blender".into()),
        };
        (None, backend)
    };
    app.insert_resource(Run {
        generate, motions, outfit, collections, collection_input: None, pointer: None,
        source_hashes: if character { None } else { Some(hashes(&assets)?) },
        root,
        assets,
        reopen,
        backend,
        previous_output,
        started: Instant::now(),
        phase_started: Instant::now(),
        phase: if character && !reopen { Phase::CreateBlank } else { Phase::Open },
        click: None,
        capture: None,
        capture_note: None,
        capture_last_saved: None,
        waiting_snapshot: false,
        drag: None,
        dragged_marker: false,
        mirrored_marker: false,
        independent_marker: false,
        front_view: false,
        restored_rigging_tab: false,
        reopened_motion_picker: false,
        property_switch_verified: false,
        gltf_tree_verified: false,
        grid_initial: None,
        sample: None,
        tabs: None,
        second_motion: false,
        first_motion: None,
        playing_other_file_verified: false,
        divider: None,
        ruler_seek: None,
        standalone_open_requested: false,
        motion: None,
        verify: None,
        launch_snapshot: false,
    })
    .add_systems(PreUpdate, hold_drag_cursor.before(bevy::ui::UiSystems::Focus))
    .add_systems(Update, fixture_focus.before(crate::SceneEditorSystemSet::Input))
    .add_systems(Last, drive);
    Ok(())
}

fn hold_drag_cursor(world: &mut World) {
    let destination = world.get_resource::<Run>().and_then(|run| match run.phase {
        Phase::ReleaseMarker | Phase::VerifyMarker => run.drag.map(|drag| drag.destination),
        Phase::ReleaseDivider | Phase::VerifyDivider => run.divider.as_ref().map(|drag| drag.destination),
        _ => None,
    });
    let Some(destination) = destination else { return; };
    let Some(window) = world.query_filtered::<Entity, With<PrimaryWindow>>().iter(world).next() else {
        return;
    };
    // 真窗口可能在帧间重报系统光标。焦点计算前固定拖动坐标，释放帧也保留同一目标。
    move_cursor(world, window, destination);
}

pub(super) fn fixture_focus(mut window: Query<&mut Window, With<PrimaryWindow>>) {
    // 独占夹具的内部鼠标输入使用原焦点门。验证不抢占操作系统的实际前台。
    if let Ok(mut window) = window.single_mut() && !window.focused {
        window.focused = true;
    }
}

fn drive(world: &mut World) {
    world.resource_scope(|world, mut run: Mut<Run>| {
        let short_phase = matches!(
            run.phase,
            Phase::CreateBlank | Phase::WaitBlank(_) | Phase::Generate(_) | Phase::CharacterImage | Phase::CheckHumanoid
                | Phase::OpenManual | Phase::Structure(_) | Phase::Collections(_) | Phase::SaveJoint | Phase::ConfirmJoint
                | Phase::NavigateScene | Phase::GltfSkyView | Phase::HidePictureGrid | Phase::GltfTreeImage
                | Phase::RestorePictureGrid | Phase::ToggleGrid | Phase::RestoreGrid | Phase::VerifyGridCycle
                | Phase::SelectWire | Phase::RestoreShading | Phase::OpenShadingMenu | Phase::CloseShadingMenu
                | Phase::OpenGlbMore | Phase::ReturnToMapTree | Phase::MapTreeRestored
                | Phase::Launch | Phase::Inspect | Phase::SwitchBackend | Phase::InspectBlender
                | Phase::RejectReference | Phase::ChooseReference | Phase::ReferenceSelected
                | Phase::Attributes | Phase::RestoreRigging | Phase::SideAxis | Phase::FrontAxis | Phase::FrontView
                | Phase::PressMarker | Phase::DragMarker | Phase::ReleaseMarker | Phase::VerifyMarker
                | Phase::ResetMarks | Phase::VerifyReset | Phase::ToggleMirror | Phase::IndependentMarkers
                | Phase::MarkersImage
                | Phase::BrowseOtherFile | Phase::VerifyOtherFile | Phase::MotionSceneTree | Phase::SelectModelRoot
                | Phase::OpenMotionPicker | Phase::PickIdle | Phase::Preview | Phase::ConfirmMotion | Phase::Motion
                | Phase::PlayingBrowseOtherFile | Phase::PlayingSelectOtherFile
                | Phase::PlayingInspectOtherFile | Phase::PlayingRestoreModel | Phase::PlayingModelRestored
                | Phase::OpenSecondPicker | Phase::SwitchMotion
                | Phase::AimDivider | Phase::PressDivider | Phase::DragDivider
                | Phase::ReleaseDivider | Phase::VerifyDivider
                | Phase::FastAwayDivider | Phase::FastBatchDivider | Phase::FastVerifyDivider | Phase::FastSettledDivider
                | Phase::ExpandedTimelineImage | Phase::MotionImage
                | Phase::SeekPlayingRuler | Phase::VerifyPlayingRuler | Phase::StandaloneProject
                | Phase::StandaloneSelect | Phase::StandaloneOpen | Phase::StandaloneClip | Phase::StandaloneTimeline
        );
        let result = if run.started.elapsed() > Duration::from_secs(250)
            || short_phase && run.phase_started.elapsed() > Duration::from_secs(40)
        {
            Err(format!(
                "等待 {:?} 阶段超过限定时间。{}",
                run.phase, rig_animation_diagnostic(world).unwrap_or_default()
            ))
        } else {
            advance(world, &mut run)
        };
        match result {
            Ok(Some(proof)) => {
                let name = if run.reopen {
                    "reopen.json"
                } else {
                    "exercise.json"
                };
                match report(&run.root.join(name), &proof) {
                    Ok(()) => {
                        world.write_message(AppExit::Success);
                    }
                    Err(error) => {
                        error!("写绑骨验收报告失败：{error}");
                        world.write_message(AppExit::error());
                    }
                }
            }
            Ok(None) => {}
            Err(error) => {
                let name = if run.reopen {
                    "reopen-failure.json"
                } else {
                    "exercise-failure.json"
                };
                let detail = diagnostics(world, &run);
                let _ = report(&run.root.join(name), &json!({
                    "phase": format!("{:?}", run.phase), "error": error, "detail": detail,
                }));
                error!("绑骨验收 {:?}：{error}", run.phase);
                world.write_message(AppExit::error());
            }
        }
    });
}

fn advance(world: &mut World, run: &mut Run) -> Result<Option<Value>, String> {
    let Some(window) = world
        .query_filtered::<Entity, With<PrimaryWindow>>()
        .iter(world)
        .next()
    else {
        return Ok(None);
    };
    let input = if run.reopen { OUTPUT } else { SOURCE };
    let action = if run.second_motion { WALK } else { IDLE };
    if !run.standalone_open_requested
        && let Some(before) = run.tabs && active_model_tab(world, OUTPUT) != Some(before)
    {
        return Err("预览动作期间，活动模型标签、标签数量或分配序号发生变化".into());
    }
    if let Some(state) = world.get_resource::<RiggingState>() {
        if let Some(error) = state.validation_status().error {
            return Err(error.to_owned());
        }
    }
    let phase = run.phase;
    let character = run.source_hashes.is_none();
    let next = match phase {
        Phase::CreateBlank => {
            if !world.get_resource::<SceneEditorState>().is_some_and(|state| state.open) { return Ok(None); }
            // 编辑器打开与文件服务接管工程可跨帧，零票据尚不能提交文件任务。
            let context = world.resource::<FileManagerState>().service_context();
            if context == 0 { return Ok(None); }
            let operation = FileOperation::CreateFile {
                parent: run.assets.clone(), name: SOURCE.into(), kind: NewFileKind::Glb,
            };
            let id = world.resource::<FileOperationService>().enqueue(FileOperationRequest {
                context,
                allowed_roots: vec![run.assets.clone()], operation, references: None,
            })?;
            Phase::WaitBlank(id)
        }
        Phase::WaitBlank(id) => {
            let Some(receipt) = world.resource::<FileOperationService>().snapshot()
                .and_then(|s| s.completed.into_iter().find(|r| r.id == id)) else { return Ok(None); };
            if let Some(error) = &receipt.error { return Err(error.clone()); }
            let path = run.assets.join(SOURCE);
            if receipt.cancelled || receipt.completed.len() != 1 || receipt.completed[0].destination.as_ref() != Some(&path) {
                return Err("文件服务没有在空工程中创建目标 GLB".into());
            }
            if run.generate {
                Phase::Open
            } else {
                let mesh_ops = *world.resource::<feathrise_editor_mesh_model::MeshOperations>();
                run.verify = Some(IoTaskPool::get().spawn(async move {
                    character_validation::author(&path, &mesh_ops)?;
                    Ok(Value::Null)
                }));
                Phase::Model
            }
        }
        Phase::Model => {
            let Some(result) = check_ready(run.verify.as_mut().ok_or("缺少建模任务")?) else { return Ok(None); };
            result?;
            run.verify = None;
            Phase::Open
        }
        Phase::Open => {
            let Some(editor) = world.get_resource::<SceneEditorState>() else {
                return Ok(None);
            };
            if !editor.open || editor.pending_scene_transition.is_some() {
                return Ok(None);
            }
            // 用正式引用定位事务选择源文件，等待资产目录采用后再走原双击打开命令。
            world.resource_scope(|world, mut catalog: Mut<EditorAssetCatalog>| {
                world.resource_scope(|world, mut editor: Mut<SceneEditorState>| {
                    request_asset_reveal(
                        &mut catalog,
                        &mut editor,
                        &mut world.resource_mut::<SceneEditorSidebarState>(),
                        input,
                    )
                })
            })?;
            Phase::Selected
        }
        Phase::Selected
            if world.resource::<SceneEditorState>().selected_asset.as_deref() == Some(input) =>
        {
            world.write_message(OpenAssetPreview { path: input.into() });
            if run.reopen && !character { Phase::BrowseOtherFile } else { Phase::NavigateScene }
        }
        Phase::NavigateScene if click_matching(world, run, window, |tab: &SceneEditorSidebarTabButton| {
            tab.0 == EditorSidebarTab::Navigator(EditorNavigatorTab::SceneTree)
        }) => if run.motions && run.tabs.is_some() {
            Phase::SelectModelRoot
        } else if run.generate && !run.reopen { Phase::Generate(humanoid::Step::Root) } else { Phase::GltfSkyView },
        Phase::Generate(step) => {
            let Some(next) = humanoid::advance(world, run, window, step)? else { return Ok(None); };
            next
        }
        // 公共默认视角俯看地面；通过真实公共前视按钮把地平线转入画面，继续检查大气的实际像素。
        Phase::GltfSkyView if click_asset_matching(world, run, window, |button: &SceneEditorActionButton| {
            button.0 == EditorAction::ViewFront
        }) => Phase::HidePictureGrid,
        Phase::HidePictureGrid => {
            let Some((preference, attached)) = grid_state(world) else { return Ok(None) };
            if run.grid_initial.is_none() {
                if preference != attached { return Ok(None); }
                run.grid_initial = Some(preference);
            }
            if preference {
                click_asset_matching(world, run, window, |button: &SnapButton| button.0 == SnapAction::Grid);
                return Ok(None);
            }
            if attached { return Ok(None); }
            if run.collection_input.is_some() { Phase::SelectModelRoot }
            else if character { Phase::CharacterImage } else { Phase::GltfTreeImage }
        }
        Phase::CharacterImage => {
            if !gltf_tree_validation(world).is_some_and(|(path, _)| path == input)
                || active_model_tab(world, input).is_none() { return Ok(None); }
            let region = motion_region(world);
            if region.is_none() && run.capture.is_none() { return Ok(None); }
            let name = if run.reopen { "character-reopen.png" } else { "character.png" };
            if !capture(world, run, name, region)? { return Ok(None); }
            if run.reopen && run.motions {
                run.tabs = active_model_tab(world, OUTPUT);
                if run.collections { Phase::SelectModelRoot } else { Phase::Generate(humanoid::Step::Clip(0)) }
            } else if run.reopen { Phase::FinishCharacter } else { Phase::Launch }
        }
        Phase::GltfTreeImage => {
            let Some((path, rows)) = gltf_tree_validation(world) else { return Ok(None) };
            let Some(camera) = world.resource::<AssetPreviewState>().validation_camera() else { return Ok(None) };
            let preview = world.resource::<AssetPreviewState>();
            let yaw = world.resource::<RiggingState>().front_yaw(world.resource::<DocumentState>().asset_root(), preview);
            let expected = Quat::from_rotation_y(yaw) * Vec3::Z;
            if !matches!(world.get::<Projection>(camera), Some(Projection::Perspective(_)))
                || !world.get::<Transform>(camera).is_some_and(|transform| (transform.rotation * Vec3::Z).dot(expected) > 0.9999)
            {
                return Ok(None); // 等公共相机实际应用按钮，不以验收代码直接设置视角。
            }
            if !gltf_tree::validation_header(world).is_some_and(|(_, docked)| docked)
                || world.get::<AtmosphereSettings>(camera).is_none()
                || grid_state(world) != Some((false, false))
            {
                return Ok(None);
            }
            if path != SOURCE || rows.iter().any(|row| row.starts_with("场景 0") || row.starts_with("Scene 0"))
                || !rows.iter().any(|row| row.starts_with("网格 0") || row.starts_with("Mesh 0"))
                || !world.query_filtered::<&Node, With<crate::ui::gltf_browser::SceneTreePanel>>()
                    .iter(world).any(|node| node.display == Display::Flex)
            {
                return Err("左侧场景树应直接展示当前 GLB 的节点和网格".into());
            }
            let region = motion_region(world);
            if run.capture.is_none() && region.is_none() {
                return Ok(None);
            }
            if !capture(world, run, "gltf-tree.png", region)? {
                return Ok(None);
            }
            Phase::ToggleGrid
        }
        Phase::RestorePictureGrid => {
            let Some(initial) = run.grid_initial else { return Ok(None) };
            let Some((preference, attached)) = grid_state(world) else { return Ok(None) };
            if preference != initial {
                click_asset_matching(world, run, window, |button: &SnapButton| button.0 == SnapAction::Grid);
                return Ok(None);
            }
            if attached != initial { return Ok(None); }
            Phase::SelectWire
        }
        Phase::ToggleGrid => {
            if grid_state(world) != Some((false, false))
                || !click_asset_matching(world, run, window, |button: &SnapButton| button.0 == SnapAction::Grid)
            {
                return Ok(None);
            }
            Phase::RestoreGrid
        }
        Phase::RestoreGrid => {
            if grid_state(world) != Some((true, true))
                || !click_asset_matching(world, run, window, |button: &SnapButton| button.0 == SnapAction::Grid)
            {
                return Ok(None);
            }
            Phase::VerifyGridCycle
        }
        Phase::VerifyGridCycle if grid_state(world) == Some((false, false)) => Phase::RestorePictureGrid,
        Phase::SelectWire => {
            let Some(initial) = run.grid_initial else { return Ok(None) };
            let button = crate::viewport::shading::validation_asset_mode_button(world, 0);
            if grid_state(world) != Some((initial, initial)) || !click_entity(world, run, window, button) {
                return Ok(None);
            }
            Phase::RestoreShading
        }
        Phase::RestoreShading => {
            let Some(camera) = world.resource::<AssetPreviewState>().validation_camera() else { return Ok(None) };
            let button = crate::viewport::shading::validation_asset_mode_button(world, 3);
            if !world.get::<ShadingView>(camera).is_some_and(|view| view.options.x == 0.0)
                || !click_entity(world, run, window, button)
            {
                return Ok(None);
            }
            Phase::OpenShadingMenu
        }
        Phase::OpenShadingMenu => {
            let button = crate::viewport::shading::validation_asset_menu_button(world);
            if !click_entity(world, run, window, button) {
                return Ok(None);
            }
            Phase::CloseShadingMenu
        }
        Phase::CloseShadingMenu => {
            use crate::viewport::shading::ShadingMenuState;
            if !world.resource::<ShadingMenuState>().open_for(crate::viewport::components::ViewportHost::Asset) {
                return Ok(None);
            }
            let button = crate::viewport::shading::validation_asset_menu_button(world);
            if !click_entity(world, run, window, button) {
                return Ok(None);
            }
            Phase::OpenGlbMore
        }
        Phase::OpenGlbMore => {
            let button = run.click.map(|(entity, _)| entity).or_else(|| viewport_more_button(world));
            if !click_entity(world, run, window, button) { return Ok(None); }
            Phase::ReturnToMapTree
        }
        Phase::ReturnToMapTree => {
            let button = run.click.map(|(entity, _)| entity).or_else(|| viewport_restore_button(world));
            if !click_entity(world, run, window, button) { return Ok(None); }
            Phase::MapTreeRestored
        }
        Phase::MapTreeRestored => {
            if gltf_tree_validation(world).is_some()
                || !gltf_tree::validation_header(world).is_some_and(|(_, docked)| !docked)
                || !world.query_filtered::<&Node, With<crate::ui::gltf_browser::SceneTreePanel>>()
                .iter(world).any(|node| node.display == Display::Flex)
            {
                return Ok(None);
            }
            run.gltf_tree_verified = true;
            world.write_message(OpenAssetPreview { path: SOURCE.into() });
            Phase::Launch
        }
        Phase::BrowseOtherFile if gltf_tree_validation(world).is_some()
            && click_matching(world, run, window, |tab: &SceneEditorSidebarTabButton| {
                tab.0 == EditorSidebarTab::Navigator(EditorNavigatorTab::Assets)
            }) => Phase::VerifyOtherFile,
        Phase::VerifyOtherFile if click_asset_row(world, run, window, IDLE) => Phase::MotionSceneTree,
        Phase::MotionSceneTree => {
            if world.resource::<SceneEditorState>().selected_asset.as_deref() != Some(IDLE)
                || world.resource::<SceneEditorSidebarState>().right != EditorRightSidebarTab::Assets
                || !file_counts_visible(world, 0, 1)
            {
                return Ok(None);
            }
            if world.resource::<AssetPreviewState>().selected_path.as_deref() != Some(OUTPUT)
                || properties_panel_visible(world)
            {
                return Err("选择工程里的其他文件改变了中央 GLB 或串入动作面板".into());
            }
            if !click_matching(world, run, window, |tab: &SceneEditorSidebarTabButton| {
                tab.0 == EditorSidebarTab::Navigator(EditorNavigatorTab::SceneTree)
            }) {
                return Ok(None);
            }
            Phase::SelectModelRoot
        }
        Phase::SelectModelRoot => {
            if run.motions {
                let preview = world.resource::<AssetPreviewState>();
                if !preview.model.as_ref().is_some_and(|m| m.scene_ready)
                    || !gltf_tree::validation_tree_settled(world, &run.assets.join(OUTPUT)) {
                    capture_waiting(world, run, "motion-root-wait.png");
                    return Ok(None);
                }
            }
            let button = gltf_tree::validation_root(world);
            if !click_entity(world, run, window, button) {
                return Ok(None);
            }
            if run.collections && (run.reopen || run.collection_input.is_some()) { Phase::OpenManual }
            else if run.motions { Phase::Generate(humanoid::Step::Root) } else { Phase::OpenMotionPicker }
        }
        Phase::OpenMotionPicker => {
            if world.resource::<SceneEditorState>().selected_asset.as_deref() != Some(OUTPUT)
                || world.resource::<SceneEditorSidebarState>().right != EditorRightSidebarTab::Assets
                || (run.reopen && !glb_file_info_collapsed(world))
                || !click(world, run, window, RigAction::ChooseProjectMotion)
            {
                return Ok(None);
            }
            if run.reopen {
                run.property_switch_verified = true;
                run.reopened_motion_picker = true;
            }
            Phase::PickIdle
        }
        Phase::Launch => {
            if !run.reopen && !world.resource::<SceneEditorSidebarState>().scene_tree_visible() {
                return Ok(None);
            }
            if click(world, run, window, RigAction::Launch) {
                if character { Phase::CheckHumanoid } else { Phase::Inspect }
            } else {
                if !run.launch_snapshot && run.phase_started.elapsed() > Duration::from_secs(5) {
                    run.launch_snapshot = true;
                    let path = run.root.join("launch.png");
                    world.spawn(Screenshot::primary_window()).observe(bevy::render::view::screenshot::save_to_disk(path));
                    eprintln!("绑骨入口等待详情 {}", diagnostics(world, run));
                }
                return Ok(None);
            }
        }
        Phase::CheckHumanoid => {
            let status = world.resource::<RiggingState>().validation_status();
            if !status.open || status.busy || status.source != Some(SOURCE) || status.landmarks != 17 {
                return Ok(None);
            }
            if !status.native || status.reference.is_some() || status.animation.is_some() {
                return Err("空工程没有采用独立的内置人形骨架".into());
            }
            let region = marker_model_region(world);
            if region.is_none() && run.capture.is_none() { return Ok(None); }
            if !capture(world, run, "character-bones.png", region)? { return Ok(None); }
            Phase::Bind
        }
        Phase::Inspect | Phase::InspectBlender => {
            let status = world.resource::<RiggingState>().validation_status();
            if !status.open || status.busy || status.source != Some(SOURCE) {
                return Ok(None);
            }
            if matches!(phase, Phase::Inspect) && !status.native {
                return Err("编辑器未默认使用原生绑骨".into());
            } else if matches!(phase, Phase::Inspect) && run.backend == "blender" {
                Phase::SwitchBackend
            } else if matches!(phase, Phase::InspectBlender) && status.native {
                return Ok(None);
            } else if status.landmarks == 17 {
                if !world.resource::<SceneEditorSidebarState>().assets_browser_visible()
                    || status.animation.is_some()
                {
                    return Err("启动绑骨应打开左侧工程页并等待显式选择参考".into());
                }
                Phase::RejectReference
            } else {
                return Ok(None);
            }
        }
        Phase::SwitchBackend if click(world, run, window, RigAction::SwitchBackend) => {
            Phase::InspectBlender
        }
        Phase::RejectReference if click_asset_row(world, run, window, SOURCE) => Phase::ChooseReference,
        Phase::ChooseReference => {
            let status = world.resource::<RiggingState>().validation_status();
            if status.reference != Some(SOURCE) {
                return Ok(None);
            }
            if status.animation.is_some() {
                return Err("未蒙皮的原模型被误选为参考骨架".into());
            }
            if !click_asset_row(world, run, window, IDLE) {
                return Ok(None);
            }
            Phase::ReferenceSelected
        }
        Phase::ReferenceSelected => {
            let status = world.resource::<RiggingState>().validation_status();
            if status.reference != Some(IDLE) {
                return Ok(None);
            }
            if status.animation != Some(IDLE) || status.landmarks != 17
                || world.resource::<SceneEditorState>().selected_asset.as_deref() != Some(SOURCE)
                || world.resource::<AssetPreviewState>().selected_path.as_deref() != Some(SOURCE)
            {
                return Err("左侧参考选择未独立于中央模型和属性目标".into());
            }
            Phase::Attributes
        }
        Phase::Attributes if click_right_tab(world, run, window, EditorRightSidebarTab::Scene) => {
            Phase::RestoreRigging
        }
        Phase::RestoreRigging => {
            let sidebar = world.resource::<SceneEditorSidebarState>();
            if !sidebar.tab_active(EditorSidebarTab::Right(EditorRightSidebarTab::Scene))
                || !sidebar.rigging_available
                || !click_right_tab(world, run, window, EditorRightSidebarTab::Tools)
            {
                return Ok(None);
            }
            Phase::SideAxis
        }
        Phase::SideAxis => {
            if world.resource::<SceneEditorSidebarState>().right != EditorRightSidebarTab::Rigging {
                return Ok(None);
            }
            let status = world.resource::<RiggingState>().validation_status();
            if !status.open || status.reference != Some(IDLE) || status.landmarks != 17 {
                return Err("从属性返回绑骨页后丢失了当前参考或关节点".into());
            }
            // 已是前视时正 Z 端点中心被投影切换按钮覆盖；先真实切到侧面，再从外圈点正 Z。
            if !click_asset_matching(
                world, run, window, |axis: &SceneEditorOrientationAxisEndpoint| axis.world_axis == Vec3::X && axis.positive,
            ) {
                return Ok(None);
            }
            Phase::FrontAxis
        }
        Phase::FrontAxis => {
            let preview = world.resource::<AssetPreviewState>();
            let Some(camera) = preview.validation_camera() else { return Ok(None) };
            let yaw = world.resource::<RiggingState>().front_yaw(world.resource::<DocumentState>().asset_root(), preview);
            let expected = Quat::from_rotation_y(yaw) * Vec3::X;
            if !matches!(world.get::<Projection>(camera), Some(Projection::Orthographic(_)))
                || !world.get::<Transform>(camera).is_some_and(|transform| (transform.rotation * Vec3::Z).dot(expected) > 0.9999)
            {
                return Ok(None); // 等侧视真实生效，确保下一次命中的是可见的正 Z 端点。
            }
            if !click_asset_matching(
                world, run, window, |axis: &SceneEditorOrientationAxisEndpoint| axis.world_axis == Vec3::Z && axis.positive,
            ) {
                return Ok(None);
            }
            run.restored_rigging_tab = true;
            Phase::FrontView
        }
        Phase::FrontView => {
            let preview = world.resource::<AssetPreviewState>();
            let Some(camera) = preview.validation_camera() else { return Ok(None); };
            let yaw = world.resource::<RiggingState>().front_yaw(
                world.resource::<DocumentState>().asset_root(), preview,
            );
            let transform = world.get::<Transform>(camera).ok_or("资产预览相机没有位姿")?;
            let expected = Quat::from_rotation_y(yaw) * Vec3::Z;
            if !matches!(world.get::<Projection>(camera), Some(Projection::Orthographic(_)))
                || (transform.rotation * Vec3::Z).dot(expected) < 0.9999
            {
                capture_waiting(world, run, "front-view-wait.png");
                return Ok(None); // 点击回执与相机同步可能相差一帧；超时仍会报告未对准。
            }
            run.front_view = true;
            Phase::AimMarker
        }
        Phase::AimMarker => {
            let dot = world
                .query::<(&RigLandmarkDot, &UiGlobalTransform, &ComputedNode)>()
                .iter(world)
                .find_map(|(dot, transform, node)| {
                    (dot.0 == LEFT_WRIST && node.size().min_element() > 1.0)
                        .then_some(transform.affine().translation.as_dvec2())
                });
            let Some(dot) = dot else { return Ok(None) };
            let state = world.resource::<RiggingState>();
            let mirror_expected = !run.mirrored_marker;
            if state.validation_mirror_enabled() != mirror_expected {
                return Err("关节点镜像开关与本次拖动阶段不符".into());
            }
            let scale = f64::from(world.get::<Window>(window).unwrap().scale_factor());
            let delta = if run.mirrored_marker { DVec2::new(-5.0, 3.0) } else { DVec2::new(6.0, -4.0) };
            run.drag = Some(DragWitness {
                cursor: dot,
                destination: dot + delta * scale,
                left_before: read_marker(state, LEFT_WRIST)?,
                right_before: read_marker(state, RIGHT_WRIST)?,
            });
            if run.mirrored_marker {
                // 关闭镜像后的独立校正走快速拖动，前一笔镜像校正保留逐帧输入。
                drag_window_in_one_batch(world, window, dot, dot + delta * scale);
                Phase::VerifyMarker
            } else {
                move_cursor(world, window, dot);
                Phase::PressMarker
            }
        }
        Phase::PressMarker => {
            let drag = run.drag.ok_or("缺少关节点拖动起点")?;
            move_cursor(world, window, drag.cursor);
            let hover = world
                .query_filtered::<&UiInteraction, With<AssetPreviewCanvas>>()
                .iter(world)
                .any(|interaction| *interaction == UiInteraction::Hovered);
            if !hover {
                return Ok(None);
            }
            window_event(
                world,
                MouseButtonInput {
                    window,
                    button: MouseButton::Left,
                    state: ButtonState::Pressed,
                },
            );
            Phase::DragMarker
        }
        Phase::DragMarker => {
            if !world.resource::<RiggingState>().owns_mouse() {
                return Ok(None);
            }
            let drag = run.drag.ok_or("缺少关节点拖动起点")?;
            move_cursor(world, window, drag.destination);
            Phase::ReleaseMarker
        }
        Phase::ReleaseMarker => {
            let drag = run.drag.ok_or("缺少关节点拖动起点")?;
            let state = world.resource::<RiggingState>();
            if read_marker(state, LEFT_WRIST)?.distance(drag.left_before) < 1e-5 {
                return Ok(None);
            }
            window_event(
                world,
                MouseButtonInput {
                    window,
                    button: MouseButton::Left,
                    state: ButtonState::Released,
                },
            );
            Phase::VerifyMarker
        }
        Phase::VerifyMarker => {
            let state = world.resource::<RiggingState>();
            if state.owns_mouse() {
                return Ok(None);
            }
            let drag = run.drag.take().ok_or("缺少关节点拖动起点")?;
            let left = read_marker(state, LEFT_WRIST)?;
            if left.distance(drag.left_before) < 1e-5 {
                return Err("松开鼠标后，拖动的左腕没有保留最终位置".into());
            }
            let right = read_marker(state, RIGHT_WRIST)?;
            let next = if run.mirrored_marker {
                if right != drag.right_before {
                    return Err("关闭镜像后，拖动左腕仍改动了右腕".into());
                }
                run.independent_marker = true;
                Phase::Bind
            } else {
                // 本轮只拖腕。以仍为原值的双肩重建人物中面，独立核对实际右腕坐标。
                let left_shoulder = read_marker(state, 3)?;
                let right_shoulder = read_marker(state, 10)?;
                let midpoint = left_shoulder.midpoint(right_shoulder);
                let lateral = (left_shoulder - right_shoulder).with_y(0.0)
                    .try_normalize().ok_or("双肩不能建立镜像中面")?;
                let expected = left - 2.0 * (left - midpoint).dot(lateral) * lateral;
                if right.distance(expected) > 1e-4 || right.distance(drag.right_before) < 1e-5 {
                    return Err(format!("拖动左腕后右腕镜像不符：实际 {right:?}，预期 {expected:?}"));
                }
                run.mirrored_marker = true;
                Phase::MarkersImage
            };
            run.dragged_marker = true;
            next
        }
        Phase::MarkersImage => {
            // 检查颈与骨盆之间的躯干部位，排除圆点自身让空画布误通过。
            let region = if run.capture.is_none() {
                let Some(region) = marker_model_region(world) else { return Ok(None) };
                Some(region)
            } else {
                None
            };
            if !capture(world, run, "landmarks.png", region)? {
                return Ok(None);
            }
            let locale = *world.resource::<feathrise_editor_ui::localization::EditorLocale>();
            let expected = locale.text("rig.point.left_wrist");
            if !world.query_filtered::<(&Text, &ComputedNode), With<RigLandmarkCaption>>().iter(world)
                .any(|(text, node)| !node.is_empty() && text.as_str() == expected)
            {
                return Err("校正左腕后，画布缺少当前关节点的名称".into());
            }
            Phase::ResetMarks
        }
        Phase::ResetMarks if click(world, run, window, RigAction::ResetMarks) => Phase::VerifyReset,
        Phase::VerifyReset => {
            // 经实际按钮恢复已拖动的双腕，逐点核对全部建议值，随后仍用同一参考继续独立校正。
            let state = world.resource::<RiggingState>();
            if !state.validation_reset() { return Ok(None); }
            if state.validation_status().animation != Some(IDLE) {
                return Err("恢复关节点不应切换已选参考骨架".into());
            }
            if world.query_filtered::<&ComputedNode, With<RigLandmarkCaption>>().iter(world)
                .any(|node| !node.is_empty()) { return Ok(None); }
            Phase::ToggleMirror
        }
        Phase::ToggleMirror if click(world, run, window, RigAction::ToggleMirror) => Phase::IndependentMarkers,
        Phase::IndependentMarkers if !world.resource::<RiggingState>().validation_mirror_enabled() => Phase::AimMarker,
        Phase::Bind if click(world, run, window, RigAction::Bind) => Phase::Published,
        Phase::Published
            if world.resource::<RiggingState>().validation_status().output == Some(OUTPUT) =>
        {
            if !world.resource::<AssetPreviewWorkspace>().parked.iter().any(|tab| tab.path == SOURCE) {
                return Err("生成结果没有保留未绑骨的原模型标签".into());
            }
            run.tabs = Some(active_model_tab(world, OUTPUT).ok_or("生成结果没有在中央打开")?);
            if run.motions { Phase::NavigateScene } else if run.generate { Phase::FinishCharacter } else if character { Phase::OpenManual } else { Phase::OpenMotionPicker }
        }
        Phase::OpenManual => {
            let animation = world.resource::<super::AnimationEditorState>();
            let path = world.resource::<DocumentState>().asset_root().join(OUTPUT);
            let Some(model) = animation.sessions.get(&path) else { return Ok(None); };
            if animation.busy() || model.document.skin_preview_topology().len() != 65 { return Ok(None); }
            if !click(world, run, window, RigAction::Manual(ManualAction::Open)) { return Ok(None); }
            if run.collections { Phase::Collections(collections::Step::Open) }
            else { Phase::Structure(structure::Step::Extrude) }
        }
        Phase::Collections(step) => {
            let Some(next) = collections::advance(world, run, window, step)? else { return Ok(None); };
            next
        }
        Phase::Structure(step) => {
            let Some(next) = structure::advance(world, run, window, step)? else { return Ok(None); };
            next
        }
        Phase::SaveJoint => {
            let animation = world.resource::<super::AnimationEditorState>();
            let path = world.resource::<DocumentState>().asset_root().join(OUTPUT);
            let Some(model) = animation.sessions.get(&path) else { return Ok(None); };
            let joints = if run.collections { 65 } else { 66 };
            if animation.busy() || !model.dirty() || model.document.skin_preview_topology().len() != joints {
                if run.phase_started.elapsed() > Duration::from_secs(3) {
                    capture_waiting(world, run, "manual-edit-wait.png");
                }
                return Ok(None);
            }
            if !click_matching(world, run, window, |button: &SceneEditorActionButton| button.0 == EditorAction::Save) {
                return Ok(None);
            }
            Phase::ConfirmJoint
        }
        Phase::ConfirmJoint => {
            let animation = world.resource::<super::AnimationEditorState>();
            let path = world.resource::<DocumentState>().asset_root().join(OUTPUT);
            if animation.busy() || animation.sessions.get(&path).is_none_or(|model| model.dirty())
                || !animation.project_save_receipt.as_ref().is_some_and(|(source, result)| source == &path && result.is_ok()) {
                return Ok(None);
            }
            let name = if run.collections { "collections-saved.png" } else { "manual-joint.png" };
            if !capture(world, run, name, None)? { return Ok(None); }
            Phase::FinishCharacter
        }
        Phase::FinishCharacter => {
            if let Some(task) = &mut run.verify {
                return check_ready(task).transpose();
            }
            let assets = run.assets.clone();
            let reopen = run.reopen;
            let window = world.get::<Window>(window).ok_or("缺少编辑器窗口")?.title.clone();
            if run.generate {
                let expected = if run.motions {
                    let state = world.resource::<super::AnimationEditorState>();
                    Some(state.sessions.get(&assets.join(OUTPUT)).ok_or("缺少动作作者会话")?.document.clone())
                } else { None };
                let playback = run.motion.take();
                let outfit = run.outfit;
                let collections = run.collections;
                let before = run.collection_input.take();
                let root = run.root.clone();
                let mesh_ops = *world.resource::<feathrise_editor_mesh_model::MeshOperations>();
                let operations = *world.resource::<feathrise_editor_glb_model::weights::WeightOperations>();
                run.verify = Some(IoTaskPool::get().spawn(async move {
                    let path = assets.join(OUTPUT);
                    let adjustment = if outfit && !reopen {
                        // 先核对面板保存的原骨架和曲线，再用同一文件走网格编辑与跨图元调权。
                        humanoid::verify(&assets, expected.clone())?;
                        let clothed = character_validation::outfit::author(&path, &mesh_ops)?;
                        Some(character_motion::adjust_and_save(&path, clothed, operations).await?)
                    } else { None };
                    let mut proof = humanoid::verify(&assets, expected.clone())?;
                    proof["pid"] = json!(std::process::id());
                    proof["window"] = json!(window);
                    if collections {
                        // 留存集合编辑前已正式保存的角色，供窗口外独立核验蒙皮、节点与全部动作数据。
                        if let Some(bytes) = before {
                            fs::write(root.join("collections-before.glb"), bytes).map_err(|e| e.to_string())?;
                        }
                        proof["collections"] = collections::evidence(expected.as_deref().ok_or("缺少集合作者会话")?)?;
                    }
                    if outfit { proof["outfit"] = character_validation::outfit::verify(&path)?; }
                    if let Some(adjustment) = adjustment { proof["adjustment"] = adjustment; }
                    if let Some(playback) = playback { proof["playback"] = playback; }
                    Ok(proof)
                }));
                return Ok(None);
            }
            let operations = *world.resource::<feathrise_editor_glb_model::weights::WeightOperations>();
            run.verify = Some(IoTaskPool::get().spawn(async move {
                let motion = if reopen { Value::Null } else {
                    character_motion::author(&assets, OUTPUT, operations).await?
                };
                let model = character_validation::verify(&assets.join(OUTPUT), true)?;
                let manual = character_motion::manual_joint(&assets.join(OUTPUT))?;
                Ok(json!({"passed":true,"binding_backend":"native","character":OUTPUT,"pid":std::process::id(),
                    "window":window,"model_sha256":hash(&assets, OUTPUT)?,"model":model,"motion":motion,"manual_joint":manual}))
            }));
            return Ok(None);
        }
        Phase::PickIdle => {
            let button = run.click.map(|(entity, _)| entity)
                .or_else(|| animation_picker_button(world, &run.assets, IDLE, AnimationPickerStep::OpenFile));
            if !click_entity(world, run, window, button) {
                capture_waiting(world, run, "picker-wait.png");
                return Ok(None);
            }
            Phase::Preview
        }
        Phase::Preview => {
            let button = run.click.map(|(entity, _)| entity)
                .or_else(|| animation_picker_button(world, &run.assets, action, AnimationPickerStep::SelectClip(0)));
            if !click_entity(world, run, window, button) {
                return Ok(None);
            }
            Phase::ConfirmMotion
        }
        Phase::ConfirmMotion => {
            if world.resource::<SceneEditorState>().selected_asset.as_deref() != Some(OUTPUT)
                || world.resource::<SceneEditorSidebarState>().right != EditorRightSidebarTab::Assets
            {
                return Err("动画选择窗口在确认前改变了模型属性".into());
            }
            let Some(tabs) = active_model_tab(world, OUTPUT) else { return Ok(None) };
            let button = run.click.map(|(entity, _)| entity)
                .or_else(|| animation_picker_button(world, &run.assets, action, AnimationPickerStep::Confirm));
            if !click_entity(world, run, window, button) {
                return Ok(None);
            }
            // 在物理松手事件被原按钮系统处理前取证。下一帧起每帧复核，包含后台过渡期。
            run.tabs.get_or_insert(tabs);
            Phase::Motion
        }
        Phase::Motion => {
            if !properties_panel_visible(world) || timeline_dock_probe(world).is_none() {
                return Ok(None);
            }
            let Some(evidence) = observe_motion(world, run, action)? else {
                return Ok(None);
            };
            if run.reopen && !run.second_motion {
                run.first_motion = Some(evidence);
                Phase::PlayingBrowseOtherFile
            } else {
                run.motion = Some(evidence);
                Phase::AimDivider
            }
        }
        Phase::PlayingBrowseOtherFile if click_matching(world, run, window, |tab: &SceneEditorSidebarTabButton| {
            tab.0 == EditorSidebarTab::Navigator(EditorNavigatorTab::Assets)
        }) => Phase::PlayingSelectOtherFile,
        Phase::PlayingSelectOtherFile if click_asset_row(world, run, window, WALK) => Phase::PlayingInspectOtherFile,
        Phase::PlayingInspectOtherFile => {
            if world.resource::<SceneEditorState>().selected_asset.as_deref() != Some(WALK)
                || world.resource::<SceneEditorSidebarState>().right != EditorRightSidebarTab::Assets
                || properties_panel_visible(world)
                || !file_counts_visible(world, 0, 1)
                || timeline_dock_probe(world).is_none()
            {
                return Ok(None);
            }
            if !run.playing_other_file_verified {
                // 两份姿态都在另一文件属性可见后采集，避免把点击前已播放的帧当成持续播放。
                let Some(evidence) = observe_motion(world, run, IDLE)? else { return Ok(None) };
                run.first_motion.as_mut().ok_or("缺少重开后的待机证据")?["while_other_file_visible"] = evidence;
                run.playing_other_file_verified = true;
            }
            if !click_matching(world, run, window, |tab: &SceneEditorSidebarTabButton| {
                tab.0 == EditorSidebarTab::Navigator(EditorNavigatorTab::SceneTree)
            }) {
                return Ok(None);
            }
            Phase::PlayingRestoreModel
        }
        Phase::PlayingRestoreModel => {
            let button = gltf_tree::validation_root(world);
            if !click_entity(world, run, window, button) {
                return Ok(None);
            }
            Phase::PlayingModelRestored
        }
        Phase::PlayingModelRestored => {
            if world.resource::<SceneEditorState>().selected_asset.as_deref() != Some(OUTPUT)
                || !properties_panel_visible(world) || !glb_file_info_collapsed(world)
                || timeline_dock_probe(world).is_none() || rig_animation_probe(world).is_none()
            {
                return Ok(None);
            }
            let region = motion_region(world);
            if (run.capture.is_none() && region.is_none()) || !capture(world, run, "reopen-idle.png", region)? {
                return Ok(None);
            }
            Phase::OpenSecondPicker
        }
        Phase::OpenSecondPicker if click(world, run, window, RigAction::ChooseProjectMotion) => Phase::SwitchMotion,
        Phase::SwitchMotion => {
            let button = run.click.map(|(entity, _)| entity)
                .or_else(|| animation_picker_button(world, &run.assets, WALK, AnimationPickerStep::OpenFile));
            if !click_entity(world, run, window, button) {
                return Ok(None);
            }
            run.second_motion = true;
            Phase::Preview
        }
        Phase::AimDivider => {
            let Some(dock) = timeline_dock_probe(world) else { return Ok(None) };
            verify_divider_order(dock.splitter_center.y, dock.canvas_bottom, dock.timeline_top)?;
            let cursor = dock.splitter_center.as_dvec2();
            let witness = run.divider.get_or_insert_with(|| DividerWitness {
                entity: dock.splitter,
                destination: cursor,
                before: Vec2::new(dock.canvas_height, dock.timeline_height),
                at_release: None,
                enlarged: None,
                after: None,
                fast_before: None,
                fast_after: None,
                fast_height: None,
            });
            if witness.entity != dock.splitter || dock.dragging {
                return Err("开始拖动前，时间轴分隔条的身份或鼠标捕获异常".into());
            }
            let scale = f64::from(world.get::<Window>(window).unwrap().scale_factor());
            let delta = if witness.enlarged.is_some() { 40.0 } else { -64.0 };
            witness.destination = cursor + DVec2::Y * delta * scale;
            witness.at_release = None;
            move_cursor(world, window, cursor);
            Phase::PressDivider
        }
        Phase::PressDivider => {
            window_event(world, MouseButtonInput {
                window, button: MouseButton::Left, state: ButtonState::Pressed,
            });
            Phase::DragDivider
        }
        Phase::DragDivider => {
            let Some(dock) = timeline_dock_probe(world).filter(|dock| dock.dragging) else { return Ok(None) };
            let witness = run.divider.as_ref().ok_or("缺少分隔条拖动起点")?;
            if witness.entity != dock.splitter { return Err("拖动中分隔条换代".into()); }
            move_cursor(world, window, witness.destination);
            Phase::ReleaseDivider
        }
        Phase::ReleaseDivider => {
            let Some(dock) = timeline_dock_probe(world).filter(|dock| dock.dragging) else { return Ok(None) };
            let witness = run.divider.as_mut().ok_or("缺少分隔条拖动起点")?;
            let sizes = Vec2::new(dock.canvas_height, dock.timeline_height);
            let direction = if witness.enlarged.is_some() { -1.0 } else { 1.0 };
            let delta = direction * (sizes - witness.enlarged.unwrap_or(witness.before));
            if delta.x > -12.0 || delta.y < 12.0 { return Ok(None); }
            witness.at_release = Some(sizes);
            window_event(world, MouseButtonInput {
                window, button: MouseButton::Left, state: ButtonState::Released,
            });
            Phase::VerifyDivider
        }
        Phase::VerifyDivider => {
            let Some(dock) = timeline_dock_probe(world).filter(|dock| !dock.dragging) else { return Ok(None) };
            verify_divider_order(dock.splitter_center.y, dock.canvas_bottom, dock.timeline_top)?;
            let witness = run.divider.as_mut().ok_or("缺少分隔条拖动记录")?;
            let sizes = Vec2::new(dock.canvas_height, dock.timeline_height);
            if !sizes.abs_diff_eq(witness.at_release.ok_or("未观察到拖动后的布局")?, 2.0) {
                return Err("松开鼠标后，画布和时间轴未保留调整后的高度".into());
            }
            if witness.enlarged.is_none() {
                witness.enlarged = Some(sizes);
                Phase::ExpandedTimelineImage
            } else {
                witness.after = Some(sizes);
                Phase::FastAwayDivider
            }
        }
        Phase::FastAwayDivider => {
            let Some(dock) = timeline_dock_probe(world) else { return Ok(None) };
            let witness = run.divider.as_mut().ok_or("缺少分隔条拖动记录")?;
            if witness.entity != dock.splitter || dock.dragging {
                return Err("快速拖动前分隔条身份或鼠标捕获异常".into());
            }
            let scale = f64::from(world.get::<Window>(window).unwrap().scale_factor());
            witness.destination = dock.splitter_center.as_dvec2() - DVec2::Y * 40.0 * scale;
            move_cursor(world, window, witness.destination);
            Phase::FastBatchDivider
        }
        Phase::FastBatchDivider => {
            let Some(dock) = timeline_dock_probe(world) else { return Ok(None) };
            let witness = run.divider.as_mut().ok_or("缺少分隔条拖动记录")?;
            if witness.entity != dock.splitter { return Err("快速拖动前分隔条换代".into()); }
            let target = world.get::<Window>(window).unwrap();
            let scale = f64::from(target.scale_factor());
            let away = target.physical_cursor_position().is_some_and(|cursor| cursor.distance(witness.destination.as_vec2()) < 2.0);
            if !away || world.get::<UiInteraction>(dock.splitter) != Some(&UiInteraction::None) {
                move_cursor(world, window, witness.destination);
                return Ok(None);
            }
            if world.get::<feathrise_editor_ui::animation_timeline::DockSplitter>(dock.splitter).is_none() {
                return Err("GLB 时间轴未使用共享分隔条".into());
            }
            witness.fast_before = Some(Vec2::new(dock.canvas_height, dock.timeline_height));
            let start = dock.splitter_center.as_dvec2();
            drag_window_in_one_batch(world, window, start, start - DVec2::Y * 30.0 * scale);
            Phase::FastVerifyDivider
        }
        Phase::FastVerifyDivider => {
            let Some(dock) = timeline_dock_probe(world).filter(|dock| !dock.dragging) else { return Ok(None) };
            let witness = run.divider.as_mut().ok_or("缺少快速拖动记录")?;
            let sizes = Vec2::new(dock.canvas_height, dock.timeline_height);
            let delta = sizes - witness.fast_before.ok_or("缺少快速拖动前布局")?;
            if delta.x > -12.0 || delta.y < 12.0 { return Ok(None); }
            let scale = world.get::<Window>(window).unwrap().scale_factor();
            if witness.entity != dock.splitter || (delta.x + delta.y).abs() > 4.0 * scale {
                return Err("GLB 快速拖动没有同步调整画布与时间轴".into());
            }
            verify_divider_order(dock.splitter_center.y, dock.canvas_bottom, dock.timeline_top)?;
            witness.fast_after = Some(sizes);
            witness.fast_height = Some(world.resource::<feathrise_editor_core::animation_timeline::DockLayout>().preferred_height);
            Phase::FastSettledDivider
        }
        Phase::FastSettledDivider => {
            let Some(dock) = timeline_dock_probe(world) else { return Ok(None) };
            let witness = run.divider.as_ref().ok_or("缺少快速拖动记录")?;
            let sizes = Vec2::new(dock.canvas_height, dock.timeline_height);
            let layout = world.resource::<feathrise_editor_core::animation_timeline::DockLayout>();
            if dock.dragging || (layout.preferred_height - witness.fast_height.ok_or("缺少快速拖动高度")?).abs() > 1e-4
                || !sizes.abs_diff_eq(witness.fast_after.ok_or("缺少快速拖动后布局")?, 2.0)
            { return Err("GLB 快速拖动松开后未保留高度或仍有捕获".into()); }
            Phase::MotionImage
        }
        Phase::ExpandedTimelineImage => {
            let filename = if run.reopen { "walk-timeline-expanded.png" } else { "idle-timeline-expanded.png" };
            let region = motion_region(world);
            if (run.capture.is_none() && region.is_none()) || !capture(world, run, filename, region)? {
                return Ok(None);
            }
            Phase::AimDivider
        }
        Phase::MotionImage => {
            let filename = if run.reopen { "walk.png" } else { "idle.png" };
            let region = if run.capture.is_none() {
                if rig_animation_probe(world).is_none() || !properties_panel_visible(world)
                    || timeline_dock_probe(world).is_none()
                    || world.resource::<SceneEditorState>().selected_asset.as_deref() != Some(OUTPUT)
                {
                    return Ok(None);
                }
                let Some(region) = motion_region(world) else { return Ok(None) };
                Some(region)
            } else {
                None
            };
            if !capture(world, run, filename, region)? {
                return Ok(None);
            }
            if run.reopen { Phase::SeekPlayingRuler } else { Phase::Verify }
        }
        Phase::SeekPlayingRuler => {
            let Some((ruler, expected)) = timeline_ruler(world) else { return Ok(None) };
            if !click_entity(world, run, window, Some(ruler)) { return Ok(None); }
            run.ruler_seek = Some((expected, None));
            Phase::VerifyPlayingRuler
        }
        Phase::VerifyPlayingRuler => {
            let tab = run.tabs.ok_or("缺少帧尺所在模型标签")?;
            if rig_animation_identity(world) != Some((tab.active, OUTPUT, OUTPUT, WALK, 0)) {
                return Err("帧尺定位改变了当前模型标签或工程动作源".into());
            }
            let Some(probe) = rig_animation_probe(world) else { return Ok(None) };
            let (expected, since) = run.ruler_seek.as_mut().ok_or("缺少帧尺目标时刻")?;
            if (probe.time - *expected).abs() > 1e-3 {
                *since = None;
                return Ok(None);
            }
            // 连续观察发布姿态，排除自动播放时恰好经过帧尺中点。
            if since.get_or_insert_with(Instant::now).elapsed() < Duration::from_millis(150) {
                return Ok(None);
            }
            run.motion.as_mut().ok_or("缺少行走预览记录")?["ruler_seek"] = json!({
                "expected_seconds": *expected, "published_seconds": probe.time,
                "paused_at_target": true,
            });
            Phase::StandaloneProject
        }
        Phase::StandaloneProject if click_matching(world, run, window, |tab: &SceneEditorSidebarTabButton| {
            tab.0 == EditorSidebarTab::Navigator(EditorNavigatorTab::Assets)
        }) => Phase::StandaloneSelect,
        Phase::StandaloneSelect if click_asset_row(world, run, window, WALK) => Phase::StandaloneOpen,
        Phase::StandaloneOpen if world.resource::<SceneEditorState>().selected_asset.as_deref() == Some(WALK) => {
            // 同标签播放证据已经收齐。显式进入原动作文件的作者模式，复用正式打开入口。
            world.write_message(OpenAssetPreview { path: WALK.into() });
            run.standalone_open_requested = true;
            Phase::StandaloneClip
        }
        Phase::StandaloneClip => {
            let source = world.resource::<DocumentState>().asset_root().join(WALK);
            if active_model_tab(world, WALK).is_none() || animation_document_probe(world, &source, None)?.is_none() {
                return Ok(None);
            }
            // 独立打开默认收起时间轴。通过普通文件栏的选片请求显式打开第一个片段。
            if !world.resource::<SceneEditorSidebarState>().assets_browser_visible() {
                click_matching(world, run, window, |tab: &SceneEditorSidebarTabButton| {
                    tab.0 == EditorSidebarTab::Navigator(EditorNavigatorTab::Assets)
                });
                return Ok(None);
            }
            if !world.get::<Window>(window).is_some_and(|window| window.focused) { return Ok(None); }
            world.write_message(PickProjectAnimationClip { asset_path: WALK.into(), clip_index: 0, target: None });
            Phase::StandaloneTimeline
        }
        Phase::StandaloneTimeline => {
            let Some(tab) = active_model_tab(world, WALK) else { return Ok(None) };
            let Some(dock) = timeline_dock_probe(world) else { return Ok(None) };
            let source = world.resource::<DocumentState>().asset_root().join(WALK);
            let Some(probe) = animation_probe(world, &source, None)? else { return Ok(None) };
            if rig_animation_identity(world).is_some() || probe.dirty || probe.actual_clip != 0
                || probe.key.value.len() != 3 || run.tabs.is_some_and(|before| before.active == tab.active)
            {
                return Err("独立动作没有进入自己的干净作者会话和可编辑平移通道".into());
            }
            verify_divider_order(dock.splitter_center.y, dock.canvas_bottom, dock.timeline_top)?;
            run.motion.as_mut().ok_or("缺少行走预览记录")?["standalone_author_timeline"] = json!({
                "source": WALK, "tab_id": tab.active, "clip_index": probe.actual_clip,
                "editable_translation_channel": probe.key_identity.channel,
                "canvas_height": dock.canvas_height, "timeline_height": dock.timeline_height,
            });
            Phase::Verify
        }
        Phase::Verify => {
            if let Some(task) = &mut run.verify {
                return match check_ready(task) {
                    Some(result) => result.map(Some),
                    None => Ok(None),
                };
            }
            let assets = run.assets.clone();
            let source_hashes = run.source_hashes.clone().ok_or("外部动作验收缺少来源")?;
            let previous_output = run.previous_output.clone();
            let backend = run.backend;
            let mut motion = run.motion.take().ok_or("缺少实际动画证据")?;
            motion["landmark_drag_verified"] = json!(run.dragged_marker);
            motion["mirrored_landmark_verified"] = json!(run.mirrored_marker);
            motion["marker_caption_and_reset_verified"] = json!(run.independent_marker);
            motion["independent_landmark_verified"] = json!(run.independent_marker);
            motion["front_view_verified"] = json!(run.front_view);
            motion["front_mesh_pixels_verified"] = json!(!run.reopen);
            motion["rigging_tab_restored"] = json!(run.restored_rigging_tab);
            motion["reopened_project_motion_picker"] = json!(run.reopened_motion_picker);
            motion["other_file_and_glb_properties_verified"] = json!(run.property_switch_verified);
            motion["playing_view_survives_inspecting_another_file"] = json!(run.playing_other_file_verified);
            motion["first_motion_after_reopen"] = json!(run.first_motion.take());
            let tabs = run.tabs.ok_or("缺少播放前的中央模型标签身份")?;
            motion["model_tab_id"] = json!(tabs.active);
            motion["media_tab_count"] = json!(tabs.count);
            motion["same_model_tab_verified"] = json!(true);
            let dock = run.divider.as_ref().ok_or("缺少中央时间轴验收记录")?;
            motion["timeline_under_canvas_verified"] = json!(true);
            motion["timeline_resize_pixels"] = json!({
                "before": dock.before.to_array(),
                "dragged_up": dock.enlarged.ok_or("缺少向上拖动证据")?.to_array(),
                "dragged_down": dock.after.ok_or("缺少向下拖动证据")?.to_array(),
                "fast_drag": { "prehover": false,
                    "before": dock.fast_before.ok_or("缺少快速拖动前尺寸")?.to_array(),
                    "after": dock.fast_after.ok_or("缺少快速拖动后尺寸")?.to_array(),
                    "released": true, "retained_next_frame": true },
            });
            motion["gltf_tree_and_map_restore_verified"] = json!(run.gltf_tree_verified);
            motion["preview_grid_and_shading_controls_verified"] = json!(!run.reopen);
            motion["left_reference_selection_verified"] = json!(!run.reopen);
            motion["viewport_visible_pixels_verified"] = json!(true);
            run.verify = Some(IoTaskPool::get().spawn(async move {
                verify_disk(&assets, &source_hashes, previous_output.as_deref(), backend, motion)
            }));
            return Ok(None);
        }
        _ => return Ok(None),
    };
    eprintln!("人形绑骨验收 {:?} -> {next:?}（{} ms）", run.phase, run.phase_started.elapsed().as_millis());
    run.phase = next;
    run.phase_started = Instant::now();
    run.waiting_snapshot = false;
    Ok(None)
}

/// 等待超出常规数帧时留存真实窗口，供阶段超时报错定位。
fn capture_waiting(world: &mut World, run: &mut Run, name: &str) {
    if !run.waiting_snapshot && run.phase_started.elapsed() > Duration::from_secs(5) {
        run.waiting_snapshot = true;
        world.spawn(Screenshot::primary_window()).observe(
            bevy::render::view::screenshot::save_to_disk(run.root.join(name)),
        );
    }
}

/// 取同一资产相机的配置和实际网格附件，避免只验按钮偏好而漏掉渲染同步。
fn grid_state(world: &World) -> Option<(bool, bool)> {
    let preference = world.get_resource::<feathrise_editor_core::EditorSettings>()?.editor_snapping.show_grid;
    let camera = world.get_resource::<AssetPreviewState>()?.validation_camera()?;
    Some((preference, world.get::<GridView>(camera).is_some()))
}

fn diagnostics(world: &mut World, run: &Run) -> Value {
    let rigging = world.get_resource::<RiggingState>().map(|state| {
        let status = state.validation_status();
        json!({"open": status.open, "busy": status.busy, "source": status.source,
            "reference": status.reference, "landmarks": status.landmarks, "native": status.native,
            "manual": state.manual.as_ref().map(|tool| json!({
                "slot":tool.slot, "selection":tool.selected_nodes(), "collection":tool.collection,
                "panel":tool.collections_open, "groups":tool.source.upgrade().map(|doc| json!(doc.bone_collections())),
            })),
            "notice": status.notice, "mirror_enabled": state.validation_mirror_enabled()})
    });
    let preview = world.get_resource::<AssetPreviewState>().map(|preview| json!({
        "path": preview.selected_path, "content": format!("{:?}", preview.content),
        "status": preview.status, "rendering": preview.render_visible,
        "model": preview.model.as_ref().map(|model| json!({
            "generation": model.generation, "scene_ready": model.scene_ready,
            "meshes": model.scene_mesh_count, "target": format!("{:?}", model.target),
        })),
    }));
    let buttons: Vec<_> = world.query::<(Entity, &RigAction, &Node, &ComputedNode, &UiInteraction, Option<&InteractionDisabled>)>()
        .iter(world).filter(|(_, action, _, _, _, _)| matches!(
            action, RigAction::Launch | RigAction::SwitchBackend | RigAction::ToggleMirror | RigAction::ChooseProjectMotion
        ))
        .map(|(entity, action, node, computed, interaction, disabled)| json!({
            "entity": format!("{entity:?}"), "action": format!("{action:?}"), "display": format!("{:?}", node.display),
            "size": computed.size().to_array(), "interaction": format!("{interaction:?}"),
            "disabled": disabled.is_some(),
        })).collect();
    let window = world.query_filtered::<&Window, With<PrimaryWindow>>().iter(world).next()
        .map(|window| json!({"focused": window.focused, "cursor": window.cursor_position().map(|value| value.to_array())}));
    let properties = validation_details_text(world);
    let motion = rig_animation_identity(world).map(|(tab, host, model, source, clip)| json!({
        "tab": tab, "host": host, "model": model, "source": source, "clip": clip,
    }));
    let dock = timeline_dock_probe(world).map(|dock| json!({
        "splitter": format!("{:?}", dock.splitter), "dragging": dock.dragging,
        "canvas_height": dock.canvas_height, "timeline_height": dock.timeline_height,
        "splitter_y": dock.splitter_center.y, "canvas_bottom": dock.canvas_bottom,
        "timeline_top": dock.timeline_top,
    }));
    // 列出截图阶段的每一项真实等待条件，避免超时时把树、相机和渲染误判成同一个故障。
    let tree_rows = gltf_tree_validation(world);
    let tree_header = gltf_tree::validation_header(world);
    let camera = world.get_resource::<AssetPreviewState>().and_then(AssetPreviewState::validation_camera);
    let camera_state = camera.map(|entity| json!({
        "entity": format!("{entity:?}"),
        "host": world.get::<ViewportCamera>(entity).map(|host| format!("{:?}", host.0)),
        "active": world.get::<Camera>(entity).map(|camera| camera.is_active),
        "projection": world.get::<Projection>(entity).map(|projection| format!("{projection:?}")),
        "atmosphere": world.get::<AtmosphereSettings>(entity).is_some(),
        "shading": world.get::<ShadingView>(entity).map(|view| view.options.to_array()),
        "transform": world.get::<Transform>(entity).map(|value| format!("{value:?}")),
        "global_transform": world.get::<GlobalTransform>(entity).map(|value| value.to_matrix().to_cols_array()),
        "layers": world.get::<RenderLayers>(entity).map(|value| format!("{value:?}")),
    }));
    let root = world.get_resource::<AssetPreviewState>().and_then(AssetPreviewState::current_model_root);
    let root_state = root.map(|entity| json!({
        "entity": format!("{entity:?}"),
        "visibility": world.get::<Visibility>(entity).map(|value| format!("{value:?}")),
        "inherited": world.get::<InheritedVisibility>(entity).map(|value| value.get()),
        "layers": world.get::<RenderLayers>(entity).map(|value| format!("{value:?}")),
    }));
    let mesh_entities: Vec<_> = world.query_filtered::<Entity, With<Mesh3d>>().iter(world)
        .filter(|&entity| std::iter::successors(Some(entity), |entity| world.get::<ChildOf>(*entity).map(ChildOf::parent))
            .any(|entity| Some(entity) == root)).collect();
    let meshes: Vec<_> = mesh_entities.into_iter().map(|entity| {
        let material = world.get::<MeshMaterial3d<StandardMaterial>>(entity)
            .and_then(|handle| world.get_resource::<Assets<StandardMaterial>>().and_then(|assets| assets.get(&handle.0)));
        json!({
            "entity": format!("{entity:?}"), "name": world.get::<Name>(entity).map(Name::as_str),
            "visibility": world.get::<Visibility>(entity).map(|value| format!("{value:?}")),
            "inherited": world.get::<InheritedVisibility>(entity).map(|value| value.get()),
            "visible": world.get::<ViewVisibility>(entity).map(|value| value.get()),
            "camera_visible": camera.and_then(|camera| world.get::<VisibleEntities>(camera))
                .map(|visible| visible.entities.values().any(|entries| entries.contains(&entity))),
            "layers": world.get::<RenderLayers>(entity).map(|value| format!("{value:?}")),
            "global_transform": world.get::<GlobalTransform>(entity).map(|value| value.to_matrix().to_cols_array()),
            "aabb": world.get::<Aabb>(entity).map(|value| format!("{value:?}")),
            "material": material.map(|material| json!({
                "base_color": format!("{:?}", material.base_color),
                "alpha_mode": format!("{:?}", material.alpha_mode),
                "double_sided": material.double_sided, "cull_mode": format!("{:?}", material.cull_mode),
            })),
        })
    }).collect();
    let bounds = world.get_resource::<AssetPreviewState>().and_then(|preview| preview.model_bounds)
        .map(|bounds| json!({"min": bounds.minimum.to_array(), "max": bounds.maximum.to_array()}));
    let view = world.get_resource::<AssetPreviewNavigation>().map(|navigation| format!("{:?}", navigation.view));
    let region = motion_region(world).map(|region| format!("{region:?}"));
    let picker = animation_picker_diagnostics(world, &run.assets);
    json!({"preview": preview, "rigging": rigging, "buttons": buttons, "click": format!("{:?}", run.click),
        "window": window, "file_properties": properties, "motion": motion, "timeline": dock,
        "tree_rows": tree_rows, "tree_header": tree_header.map(|(entity, docked)| json!({
            "entity": format!("{entity:?}"), "docked": docked,
        })), "camera": camera_state, "capture_region": region,
        "model_root": root_state, "meshes": meshes, "model_bounds": bounds, "view": view,
        "animation_picker": picker,
        "grid_initial": run.grid_initial, "grid_state": grid_state(world),
        "capture_pending": run.capture.is_some(), "capture_note": run.capture_note,
        "expected_tabs": format!("{:?}", run.tabs)})
}

/// 文件选择器依次依赖开窗、目录快照、真实文件行和片段展开按钮；仅记录夹具资产。
pub(super) fn animation_picker_diagnostics(world: &mut World, assets: &Path) -> Value {
    let asset_root = crate::ui::external_files::platform_path(assets);
    let picker_ids: Vec<_> = world.get_resource::<FileManagerState>().into_iter()
        .flat_map(|files| files.windows.iter().filter(|window| window.is_animation_picker()).map(|window| window.id))
        .collect();
    let file_windows = world.get_resource::<FileManagerState>().map(|files| json!({
        "focused": files.focused, "notice": files.notice, "owns_mouse": files.owns_mouse(),
        "windows": files.windows.iter().filter(|window| window.is_animation_picker()).map(|window| json!({
            "id": window.id, "minimized": window.minimized, "loading": window.loading,
            "path": window.directory().and_then(|path| path.strip_prefix(&asset_root).ok()).map(|path| path.to_string_lossy()),
            "requested": window.requested_directory().and_then(|path| path.strip_prefix(&asset_root).ok()).map(|path| path.to_string_lossy()),
            "error": window.error,
            "first": window.first, "revision": window.revision,
            "entries": window.entries.iter().filter(|entry| entry.path.starts_with(&asset_root))
                .map(|entry| entry.name.as_str()).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
    }));
    let rows: Vec<_> = world.query::<(Entity, &FileRow)>().iter(world)
        .filter(|(_, row)| picker_ids.contains(&row.window) && row.path.as_ref().is_some_and(|path| path.starts_with(&asset_root)))
        .map(|(entity, _)| entity).collect();
    let file_rows: Vec<_> = world.query::<(Entity, &FileRow, &Node, &ComputedNode)>().iter(world)
        .filter(|(entity, _, _, _)| rows.contains(entity))
        .map(|(entity, row, node, computed)| json!({
            "entity": format!("{entity:?}"), "window": row.window,
            "path": row.path.as_ref().and_then(|path| path.strip_prefix(&asset_root).ok()).map(|path| path.to_string_lossy()),
            "display": format!("{:?}", node.display), "size": computed.size().to_array(),
        })).collect();
    let file_expanders: Vec<_> = world.query::<(&ClipExpander, &Node, &ComputedNode)>().iter(world)
        .filter(|(expander, _, _)| rows.contains(&expander.row))
        .map(|(expander, node, computed)| json!({
            "row": format!("{:?}", expander.row), "display": format!("{:?}", node.display),
            "size": computed.size().to_array(),
        })).collect();
    json!({"windows": file_windows, "rows": file_rows, "expanders": file_expanders})
}

fn active_model_tab(world: &World, path: &str) -> Option<TabWitness> {
    let media = world.get_resource::<AssetPreviewWorkspace>()?;
    let workspace = world.get_resource::<PresetWorkspaceState>()?;
    let tab = media.expanded.as_ref()?;
    (media.active(workspace.active_tab) && tab.path == path).then(|| TabWitness {
        active: tab.id,
        next: media.next_tab,
        count: media.tabs().count(),
    })
}

/// 核对外部动作身份和已显示角色关节。等待新动作采用时，允许画布先保留上一完整帧。
/// 绑骨和修权共同核对真实画布里的骨骼运动。双缓冲可切根，换模型、动作或片段须重新取样。
pub(super) fn moving_pose(
    sample: &mut Option<RigAnimationProbe>, probe: RigAnimationProbe,
) -> Option<(RigAnimationProbe, usize)> {
    let Some(first) = sample.as_ref().filter(|first| first.model_path == probe.model_path
        && first.source == probe.source && first.clip_index == probe.clip_index) else {
        *sample = Some(probe);
        return None;
    };
    if (probe.time - first.time).abs() < 0.08 { return None; }
    let changed = probe.joints.iter().zip(&first.joints).filter(|((name, rotation), (before, old))| {
        name == before && rotation.dot(*old).abs() < 0.99999
    }).count();
    if changed == 0 { return None; }
    *sample = None;
    Some((probe, changed))
}

fn observe_motion(world: &World, run: &mut Run, action: &str) -> Result<Option<Value>, String> {
    let Some((tab, active_file, target, source, clip)) = rig_animation_identity(world) else { return Ok(None) };
    if run.tabs.is_none_or(|witness| witness.active != tab) || active_file != OUTPUT || target != OUTPUT {
        return Err("工程动作预览的承载标签或目标模型身份不符".into());
    }
    if source != action || clip != 0 {
        return Ok(None);
    }
    let Some(probe) = rig_animation_probe(world) else { return Ok(None) };
    if probe.model_path != OUTPUT || probe.clip_index != clip {
        return Err("画布发布的角色或动作片段身份不符".into());
    }
    if probe.source.file_name() != Some(std::ffi::OsStr::new(action)) {
        return Ok(None);
    }
    let Some((probe, changed)) = moving_pose(&mut run.sample, probe) else { return Ok(None) };
    Ok(Some(json!({
        "model_tab_id": tab, "host_file": active_file, "target_model": target,
        "animation": action, "clip": probe.clip_name, "clip_index": clip, "time": probe.time,
        "changed_joints": changed, "bound_joints": probe.joints.len(),
        "visible_model_root": format!("{:?}", probe.root),
    })))
}

fn verify_divider_order(splitter: f32, canvas_bottom: f32, timeline_top: f32) -> Result<(), String> {
    if ![splitter, canvas_bottom, timeline_top].into_iter().all(f32::is_finite)
        || canvas_bottom > splitter + 2.0 || timeline_top < splitter - 2.0
    {
        return Err("分隔条应位于画布和中央底部时间轴之间".into());
    }
    Ok(())
}

fn read_marker(state: &RiggingState, index: usize) -> Result<Vec3, String> {
    state.validation_landmark(index).map(Vec3::from_array)
        .ok_or_else(|| format!("缺少验收关节点 {index}"))
}

fn click(world: &mut World, run: &mut Run, window: Entity, action: RigAction) -> bool {
    click_matching(world, run, window, |marker: &RigAction| *marker == action)
}

fn click_asset_row(world: &mut World, run: &mut Run, window: Entity, path: &str) -> bool {
    let Some(index) = world.resource::<EditorAssetCatalog>().entries.iter()
        .position(|entry| entry.asset_path == path) else { return false };
    click_matching(world, run, window, |row: &SceneEditorAssetRow| row.entry_index == Some(index))
}

#[derive(Clone, Copy)]
pub(super) enum AnimationPickerStep {
    OpenFile,
    SelectClip(usize),
    Confirm,
}

/// 绑骨与权重实窗都命中当前选择窗的真实按钮，不借用左栏目录或直接发布动画消息。
pub(super) fn animation_picker_button(
    world: &mut World, assets: &Path, path: &str, step: AnimationPickerStep,
) -> Option<Entity> {
    let path = crate::ui::external_files::platform_path(&assets.join(path));
    let files = world.get_resource::<FileManagerState>()?;
    let picker = files.windows.iter().rev()
        .find(|window| window.is_animation_picker() && !window.minimized && !window.loading)?;
    let id = picker.id;
    match step {
        AnimationPickerStep::OpenFile => {
            let row = visible_button::<FileRow, ()>(world, |row| {
                row.window == id && row.path.as_ref() == Some(&path)
            })?;
            visible_button::<ClipExpander, ()>(world, |expand| expand.row == row)
        }
        AnimationPickerStep::SelectClip(index) => visible_button::<BrowserChoice, ()>(world, |clip| {
            clip.window == id && clip.clip == Some(index)
        }),
        AnimationPickerStep::Confirm => {
            if !picker.selection.contains(&path) {
                return None;
            }
            visible_button::<FileManagerButton, ()>(world, |button| {
                button.window == Some(id) && button.action == FileAction::ChooseClip
            })
        }
    }
}

fn file_counts_visible(world: &mut World, meshes: usize, clips: usize) -> bool {
    validation_details_text(world).is_some_and(|text| {
        text.contains(&format!("网格 {meshes}\n蒙皮 1 · 动画 {clips}"))
            || text.contains(&format!("Meshes {meshes}\nSkins 1 · Animations {clips}"))
    })
}

fn glb_file_info_collapsed(world: &mut World) -> bool {
    visible_button::<GlbInspectorToggle, ()>(world, |toggle| *toggle == GlbInspectorToggle::FileInfo).is_some()
        && visible_button::<GlbInspectorGroup, ()>(world, |group| *group == GlbInspectorGroup::FileInfo).is_none()
}

fn click_right_tab(
    world: &mut World,
    run: &mut Run,
    window: Entity,
    tab: EditorRightSidebarTab,
) -> bool {
    click_matching(world, run, window, |button: &SceneEditorSidebarTabButton| {
        button.0 == EditorSidebarTab::Right(tab)
    })
}

fn click_matching<T: Component>(world: &mut World, run: &mut Run, window: Entity, matches: impl Fn(&T) -> bool) -> bool {
    click_filtered::<T, ()>(world, run, window, matches)
}

fn click_asset_matching<T: Component>(world: &mut World, run: &mut Run, window: Entity, matches: impl Fn(&T) -> bool) -> bool {
    // 共享工具栏和方向球都有两个实例，验收必须命中资产宿主而非隐藏的场景实例。
    let entity = run.click.map(|(entity, _)| entity).or_else(|| world
        .query::<(Entity, &T, &ViewportHost, &Node, &ComputedNode, Option<&InteractionDisabled>, Option<&Visibility>)>()
        .iter(world)
        .find(|(_, marker, host, node, computed, disabled, visibility)| {
            **host == ViewportHost::Asset && matches(marker) && node.display != Display::None
                && *visibility != Some(&Visibility::Hidden)
                && computed.size().min_element() > 1.0 && disabled.is_none()
        })
        .map(|(entity, ..)| entity));
    click_entity(world, run, window, entity)
}

fn click_filtered<T: Component, F: QueryFilter>(
    world: &mut World,
    run: &mut Run,
    window: Entity,
    matches: impl Fn(&T) -> bool,
) -> bool {
    let entity = match run.click {
        Some((entity, _)) => Some(entity),
        None => visible_button::<T, F>(world, matches),
    };
    let Some(entity) = entity else { return false };
    click_entity(world, run, window, Some(entity))
}

/// 共享视口验收通过原按钮切换侧栏与中央，不能直接修改工作区状态。
pub(crate) fn viewport_expand_button(world: &mut World) -> Option<Entity> {
    visible_button::<AssetPreviewWorkspaceAction, ()>(world, |action| {
        *action == AssetPreviewWorkspaceAction::ToggleExpand
    })
}

pub(crate) fn viewport_more_button(world: &mut World) -> Option<Entity> {
    visible_button::<GlbInspectorToggle, ()>(world, |toggle| *toggle == GlbInspectorToggle::More)
}

pub(crate) fn viewport_restore_button(world: &mut World) -> Option<Entity> {
    visible_button::<AssetPreviewWorkspaceAction, ()>(world, |action| *action == AssetPreviewWorkspaceAction::RestoreSidebar)
}

fn visible_button<T: Component, F: QueryFilter>(
    world: &mut World, matches: impl Fn(&T) -> bool,
) -> Option<Entity> {
    world
        .query_filtered::<(
            Entity,
            &T,
            &Node,
            &ComputedNode,
            Option<&InteractionDisabled>,
            Option<&Visibility>,
        ), F>()
        .iter(world)
        .find(|(_, marker, node, computed, disabled, visibility)| {
            matches(marker) && node.display != Display::None
                && *visibility != Some(&Visibility::Hidden)
                && computed.size().min_element() > 1.0 && disabled.is_none()
        })
        .map(|(entity, _, _, _, _, _)| entity)
}

fn click_entity(world: &mut World, run: &mut Run, window: Entity, entity: Option<Entity>) -> bool {
    click_window_entity(world, &mut run.click, window, entity)
}

/// 实窗专项共用逐帧指针输入，只有官方三态确认命中与按下后才发释放。
pub(super) fn click_window_entity(
    world: &mut World,
    click: &mut Option<(Entity, bool)>,
    window: Entity,
    entity: Option<Entity>,
) -> bool {
    // 保存回读可能在悬停和按下之间重建属性行。旧控件消失后收齐按键事件，
    // 下一帧由调用方按原始资源身份重新找控件，绝不把旧点击算给新按钮。
    if let Some((target, pressed)) = *click && !world.entities().contains(target) {
        if pressed {
            window_event(world, MouseButtonInput { window, button: MouseButton::Left, state: ButtonState::Released });
        }
        *click = None;
        return false;
    }
    let Some(entity) = entity else { return false };
    let Some(transform) = world.get::<UiGlobalTransform>(entity) else {
        return false;
    };
    // 奇数宽度的控件中心可能在半像素上。按下前对齐窗口后端实际回报的物理像素，
    // 避免按住时回正半像素触发 Bevy DragStart，用拖动前的滑杆数值覆盖轨道点击。
    let physical = transform.affine().translation.round();
    if world.get::<Window>(window).and_then(Window::physical_cursor_position) != Some(physical)
    {
        // 命中状态属于上一帧；移动到新布局中心后先等 UI picking 更新，不能立刻按旧悬停。
        move_cursor(world, window, physical.as_dvec2());
        return false;
    }
    match *click {
        None => *click = Some((entity, false)),
        Some((_, false)) if world.get::<UiInteraction>(entity) == Some(&UiInteraction::Hovered) => {
            window_event(
                world,
                MouseButtonInput {
                    window,
                    button: MouseButton::Left,
                    state: ButtonState::Pressed,
                },
            );
            *click = Some((entity, true));
        }
        Some((_, true)) if world.get::<UiInteraction>(entity) == Some(&UiInteraction::Pressed) => {
            window_event(
                world,
                MouseButtonInput {
                    window,
                    button: MouseButton::Left,
                    state: ButtonState::Released,
                },
            );
            *click = None;
            return true;
        }
        _ => {}
    }
    false
}

#[test]
fn rebuilt_inspector_cancels_only_the_retired_pointer_target() {
    let mut world = World::new();
    world.init_resource::<Messages<WindowEvent>>();
    world.init_resource::<Messages<MouseButtonInput>>();
    let window = world.spawn_empty().id();
    for pressed in [false, true] {
        let old = world.spawn_empty().id();
        let mut click = Some((old, pressed));
        world.despawn(old);
        let replacement = world.spawn_empty().id();
        assert!(!click_window_entity(&mut world, &mut click, window, Some(replacement)));
        assert_eq!(click, None);
        let events: Vec<_> = world.resource_mut::<Messages<MouseButtonInput>>().drain().collect();
        assert_eq!(events.len(), usize::from(pressed));
        if pressed { assert_eq!(events[0].state, ButtonState::Released); }
    }
}

/// 同帧窗口事件按起点、按下、终点、释放的顺序到达，供两个时间轴宿主共用验收。
pub(crate) fn drag_window_in_one_batch(world: &mut World, window: Entity, start: DVec2, end: DVec2) {
    move_cursor(world, window, start);
    window_event(world, MouseButtonInput { window, button: MouseButton::Left, state: ButtonState::Pressed });
    move_cursor(world, window, end);
    window_event(world, MouseButtonInput { window, button: MouseButton::Left, state: ButtonState::Released });
}

pub(super) fn move_cursor(world: &mut World, window: Entity, physical: DVec2) {
    let mut target = world.get_mut::<Window>(window).unwrap();
    // 内置验收只回放 Bevy 输入；同步 Window 供真实 UI 命中读取，但不请求移动系统鼠标。
    target.bypass_change_detection().set_physical_cursor_position(Some(physical));
    let position = physical.as_vec2() / target.scale_factor();
    window_event(
        world,
        CursorMoved {
            window,
            position,
            delta: None,
        },
    );
}

pub(super) fn window_event(world: &mut World, event: impl Message + Clone + Into<WindowEvent>) {
    let window_event: WindowEvent = event.clone().into();
    world.write_message(window_event);
    world.write_message(event);
}

fn marker_model_region(world: &mut World) -> Option<URect> {
    let mut points = [None; 4];
    for (dot, node, transform) in world.query::<(&RigLandmarkDot, &ComputedNode, &UiGlobalTransform)>().iter(world) {
        let slot = match dot.0 { 1 => 0, 2 => 1, 3 => 2, 10 => 3, _ => continue };
        if node.size().min_element() > 1.0 {
            points[slot] = Some(transform.affine().translation);
        }
    }
    let [Some(neck), Some(hips), Some(left), Some(right)] = points else { return None };
    let center = neck.midpoint(hips);
    let half = Vec2::new((left.x - right.x).abs() * 0.65, (neck.y - hips.y).abs() * 0.16);
    Some(URect::from_corners((center - half).as_uvec2(), (center + half).as_uvec2()))
}

fn motion_region(world: &mut World) -> Option<URect> {
    let (node, transform, _) = world
        .query_filtered::<(&ComputedNode, &UiGlobalTransform, &InheritedVisibility), With<AssetPreviewModelViewport>>()
        .iter(world)
        .filter(|(node, _, visible)| visible.get() && node.size().min_element() > 16.0)
        .max_by(|(a, _, _), (b, _, _)| a.size().element_product().total_cmp(&b.size().element_product()))?;
    let center = transform.affine().translation;
    // 取中央范围，排除边框和左上角编辑按钮，检测真正合成到画布的非背景像素。
    let half = node.size() * Vec2::new(0.24, 0.39);
    Some(URect::from_corners((center - half).as_uvec2(), (center + half).as_uvec2()))
}

fn capture(world: &mut World, run: &mut Run, filename: &str, region: Option<URect>) -> Result<bool, String> {
    if let Some(receiver) = &mut run.capture {
        return match receiver
            .get_mut()
            .map_err(|error| error.to_string())?
            .try_recv()
        {
            Ok(result) => {
                run.capture = None;
                result.map(|(complete, note)| {
                    run.capture_note = Some(note);
                    complete
                })
            }
            Err(mpsc::TryRecvError::Empty) => Ok(false),
            Err(mpsc::TryRecvError::Disconnected) => Err("实际 GPU 截图没有回执".into()),
        };
    }
    let (sender, receiver) = mpsc::sync_channel(1);
    let path = run.root.join(filename);
    let verify_sky = filename == "gltf-tree.png";
    // 最多每两秒保留一次失败画面，便于区分GPU空画布与像素阈值问题。
    let diagnostic_path = (verify_sky && run.capture_last_saved.is_none_or(|time| time.elapsed() >= Duration::from_secs(2)))
        .then(|| run.root.join("gltf-tree-last.png"));
    if diagnostic_path.is_some() { run.capture_last_saved = Some(Instant::now()); }
    let perspective = world.get_resource::<AssetPreviewState>()
        .and_then(AssetPreviewState::validation_camera)
        .and_then(|camera| world.get::<Projection>(camera))
        .is_some_and(|projection| matches!(projection, Projection::Perspective(_)));
    run.capture = Some(Mutex::new(receiver));
    world
        .spawn(Screenshot::primary_window())
        .observe(move |event: On<ScreenshotCaptured>| {
            let (image, path, sender, diagnostic_path) = (event.image.clone(), path.clone(), sender.clone(), diagnostic_path.clone());
            IoTaskPool::get()
                .spawn(async move {
                    let result = image
                        .try_into_dynamic()
                        .map_err(|error| error.to_string())
                        .and_then(|image| {
                            if let Some(region) = region {
                                let pixels = image.to_rgb8();
                                let max = region.max.min(UVec2::new(pixels.width(), pixels.height()));
                                if region.min.cmpge(max).any() {
                                    return Err("GPU 截图缺少有效画布范围".into());
                                }
                                if verify_sky {
                                    // 隔离工程的日光在画布左上方应有实际蓝色大气像素。
                                    let sky_width = (max.x - region.min.x).min(80);
                                    let sky_y = (region.min.y + 8).min(max.y - 1);
                                    let blue = (region.min.x..region.min.x + sky_width)
                                        .filter(|&x| {
                                            let [r, _, b] = pixels.get_pixel(x, sky_y).0;
                                            b.saturating_sub(r) > 12
                                        }).count();
                                    if blue < 32 {
                                        if let Some(path) = &diagnostic_path { let _ = image.save(path); }
                                        return Ok((false, format!("大气蓝色像素不足：{blue}/32，样本宽度 {sky_width}")));
                                    }
                                }
                                // 排除地平线并以同一行两侧为背景；网格已由真实按钮关闭，
                                // 不能把天空、地面色差或参考格线当作人物通过验收。
                                let model_top = if perspective {
                                    (region.min.y + (max.y - region.min.y) / 2 + 8).min(max.y)
                                } else {
                                    region.min.y
                                };
                                let foreground = (model_top..max.y)
                                    .flat_map(|y| {
                                        let left = pixels.get_pixel(region.min.x, y).0;
                                        let right = pixels.get_pixel(max.x - 1, y).0;
                                        let pixels = &pixels;
                                        (region.min.x..max.x).filter(move |&x| pixels.get_pixel(x, y).0.iter()
                                            .zip(left).zip(right)
                                            .any(|((&value, left), right)| value.abs_diff(left) > 16 && value.abs_diff(right) > 16))
                                    })
                                    .take(128)
                                    .count();
                                if foreground < 128 {
                                    // 渲染准备落后于 CPU 姿态时重取新帧，空画布不得通过验收。
                                    if let Some(path) = &diagnostic_path { let _ = image.save(path); }
                                    return Ok((false, format!("模型前景像素不足：{foreground}/128")));
                                }
                            }
                            image.save(path).map(|()| (true, "截图和像素检查通过".into())).map_err(|error| error.to_string())
                        });
                    let _ = sender.send(result);
                })
                .detach();
        });
    Ok(false)
}

fn hash(assets: &Path, name: &str) -> Result<String, String> {
    let path = assets.join(name);
    if path.canonicalize().ok().as_ref() != Some(&path) {
        return Err(format!("绑骨验收资产不是本轮普通文件：{name}"));
    }
    let bytes = fs::read(path).map_err(|error| error.to_string())?;
    Ok(Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

fn hashes(assets: &Path) -> Result<[String; 3], String> {
    Ok([
        hash(assets, SOURCE)?,
        hash(assets, IDLE)?,
        hash(assets, WALK)?,
    ])
}

fn verify_disk(
    assets: &Path,
    original: &[String; 3],
    previous: Option<&str>,
    backend: &str,
    motion: Value,
) -> Result<Value, String> {
    if &hashes(assets)? != original {
        return Err("绑骨流程改动了原模型或原动作文件".into());
    }
    let model_sha256 = hash(assets, OUTPUT)?;
    if previous.is_some_and(|previous| previous != model_sha256) {
        return Err("重开后已生成模型字节被改写".into());
    }
    let glb = gltf::Gltf::open(assets.join(OUTPUT)).map_err(|error| error.to_string())?;
    let joints = glb.skins().next().map_or(0, |skin| skin.joints().count());
    if joints != 65
        || glb.animations().len() != 0
        || !glb
            .nodes()
            .any(|node| node.mesh().is_some() && node.skin().is_some())
    {
        return Err("新 GLB 未保存预期的独立角色和蒙皮".into());
    }
    Ok(json!({
        "passed": true, "os_input_verified": false, "reopened": previous.is_some(),
        "model": OUTPUT, "model_sha256": model_sha256, "source_sha256": original,
        "binding_backend": backend, "joint_count": joints, "embedded_clips": 0, "motion": motion,
    }))
}

fn report(path: &Path, value: &Value) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(value).map_err(|error| error.to_string())?;
    fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(path)
        .and_then(|mut file| file.write_all(&bytes))
        .map_err(|error| error.to_string())
}
