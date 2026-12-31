//! 目录筛选与动作选择真窗口验收。仅在通过宿主归属核对的自建工程启用。

pub(crate) mod evidence;
mod author;
mod skin;
mod skin_pick;
mod kinematics;
mod character;
mod root_motion;
mod object_copy;
mod multi_source;

pub(crate) use author::{offset_x_field, project_point};
pub(crate) use skin::{embedded_frame, visible_modeling_positions};

use super::{
    AnimationEditorState, AssetPreviewState, AssetPreviewWorkspace,
    animation::{active_project_clip, project_clip_properties, rig_animation_identity, rig_animation_probe, workflow_validation},
    components::AssetPreviewWorkspaceAction,
    gltf_tree::{self, Slot},
    gltf_tree_validation,
    resources::AssetPreviewNavigation,
    rigging::RigAction,
    rigging_validation::{click_window_entity, fixture_focus, move_cursor, window_event},
    sidebar::{GlbInspectorGroup, GlbInspectorToggle, validation_details_text},
    types::{AssetPreviewAction, AssetPreviewContent, AssetPreviewPhase, AssetPreviewTitleText},
};
use feathrise_editor_core::PresetWorkspaceState;
use crate::{
    asset_catalog::{AssetTypeFilter, EditorAssetCatalog, project_files::EditorProjectFileCatalog},
    components::{SceneEditorActionButton, SceneEditorAssetFolderText, SceneEditorAssetRow, SceneEditorLayoutButton, SceneEditorPane, SceneEditorPaneSplitter, SceneEditorSettingsButton},
    constants::{EDITOR_CONTENT_MIN_WIDTH, EDITOR_INSPECTOR_MIN_WIDTH},
    resources::{SceneEditorLayoutState, SceneEditorSettingsState, SceneEditorState},
    types::{EditorAction, EditorLayoutAction, EditorPane, EditorSettingsAction},
    ui::{
        asset_thumbnails::{ViewModeButton, validation_visible_thumbnail},
        context_help::ContextHelpMounted,
        file_manager::{
            FileAction, FileManagerButton, FileManagerState, FileRow, FixedFileSelection,
            browser::{BrowserAction, BrowserButton, BrowserChoice, BrowserSessions, ClipExpander},
        },
        project_browser::{
            ProjectAnimationClip, ProjectAnimationExpand, ProjectBrowserState, ProjectBrowserView,
            ProjectFileFilter, ProjectFileRow, ProjectTypeFilterButton, ProjectTypeFilterOption,
        },
        sidebars::{EditorNavigatorTab, EditorRightSidebarTab, EditorSidebarTab, SceneEditorSidebarState, SceneEditorSidebarTabButton},
        tooltips::{EditorTooltipTarget, TooltipAction},
    },
    workbench::{WorkbenchHeader, WorkbenchHeaderItem},
};
use bevy::{
    app::AppExit,
    input::{ButtonState, keyboard::{Key, KeyboardInput}, mouse::MouseButtonInput},
    input_focus::InputFocus,
    math::DVec2,
    prelude::*,
    tasks::{IoTaskPool, Task, futures::check_ready},
    text::{EditableText, TextLayoutInfo},
    ui::{InteractionDisabled, UiGlobalTransform},
    window::{Ime, PrimaryWindow},
};
use feathrise_editor_core::{AssetBrowserViewMode, EditorSettings, viewport::ViewportView};
use feathrise_editor_animation_model::assembly::AnimationCreateClipMenu;
use feathrise_editor_documents_model::search::components::{SearchAction, SearchBody, SearchReferenceControls, SearchTextControls};
use feathrise_editor_ui::{UiInteraction, context_help::ContextHelpButton, localization::EditorLocale};
use workflow_validation::{AnimationCommand, KeyIdentity, contact::{self, Case}};
use serde_json::{Map, Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const HERO: &str = "roles/nested/hero.glb";
const STATIC: &str = "roles/nested/static.glb";
const MOTIONS: &str = "motions.glb";
const PROJECT_NAME_QUERY: &str = "Cargo.toml";
const ASSET_NAME_QUERY: &str = "动作";
const TOOLS_HELP: &str = "工程工具";
const TOOLS: &[&str] = &["内容搜索", "缺失检查", "收藏", "最近访问", "刷新", "缩略图"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    OpenDirectory,
    FocusProjectFilter,
    TypeProjectFilter,
    ClearProjectFilter,
    FilterSkeleton,
    OpenAssets,
    OpenRoles,
    OpenNested,
    SkeletonCapture,
    SelectHero,
    OpenHero,
    HeroReady,
    RestoreDirectory,
    FilterAll,
    FocusAssetFilter,
    ComposeAssetFilter,
    CommitAssetFilter,
    ClearAssetFilter,
    UpToRoles,
    UpToAssets,
    Narrow,
    OpenToolsHelp,
    ReadToolsHelp,
    OpenContentSearch,
    OpenMissingCheck,
    CloseMissingCheck,
    CollapseFavorites,
    ExpandRecent,
    CollapseRecent,
    OpenNarrowMenu,
    NarrowCapture,
    CloseNarrowMenu,
    LeaveAssetRoot,
    ShowSceneTree,
    CollapseGlbSkeleton,
    VerifyStandaloneGlbTree,
    CollapseDirectory,
    OpenGlbFileInfo,
    ReadGlbStatistics,
    CloseGlbFileInfo,
    OpenGlbMore,
    CaptureGlbMore,
    ChooseAnimation,
    SelectPickerFile,
    CapturePicker,
    OpenPickerClips,
    PickClipToCancel,
    CancelPicker,
    VerifyPickerCanceled,
    ReopenPicker,
    UsePickerThumbnails,
    OpenPickerThumbnails,
    ClipMenuCapture,
    ChooseSecond,
    CapturePendingClip,
    ConfirmClip,
    ObservePlayback,
    PlaybackCapture,
    EditProjectMotion,
    InsertProjectMotionKey,
    SaveProjectMotion,
    ReadSavedProjectMotion,
    CaptureProjectMotionEdit,
    ReopenDirectory,
    ReopenFiles,
    ReenterAssets,
    FilterOrdinaryAnimation,
    UseThumbnails,
    ThumbnailsEnabled,
    ThumbnailsDisabled,
    SelectOrdinaryMotion,
    VerifyOrdinaryMotion,
    Replace,
    AwaitReplacement,
    ChooseModel,
    ReplacementCapture,
    SelectReplacement,
    ReadReplacementStatistics,
    ReturnProjectRoot,
    VerifyProjectRoot,
    OpenFrameSettings,
    EnableEditorFps,
    CloseFrameSettings,
    VerifyEditorFps,
    GlbAuthor(author::Fixture, author::Stage),
    Cleanup(author::cleanup::Step),
    SkinAuthor(skin::Stage),
    Kinematics(kinematics::Step),
    Character(character::Step),
    ObjectCopy(object_copy::Step),
    MultiSource(multi_source::Step),
    RootMotion(root_motion::Step),
    Complete,
}

#[derive(Resource)]
struct Run {
    work: PathBuf,
    assets: PathBuf,
    original_motion: Vec<u8>,
    author: author::Witness,
    skin: skin::Witness,
    kinematics: kinematics::Witness,
    character_mode: Option<String>,
    rig_controls: bool,
    contact_readback: Option<root_motion::Readback>,
    object_pointer: Option<(DVec2, u8)>,
    object_drag: Option<(Entity, DVec2, DVec2, u8)>,
    object_digest: Option<Task<(u64, String)>>,
    field_step: u8,
    replacement_size: u64,
    stage: Stage,
    started: Instant,
    stage_started: Instant,
    click: Option<(Entity, bool)>,
    first_directory_click: bool,
    replay_cursor: Option<(Entity, Vec2)>,
    cursor_restores: usize,
    initial_tools: Option<([Entity; 6], Entity)>,
    splitter_x: Option<DVec2>,
    tab: Option<(u64, usize)>,
    inspector_view: Option<ViewportView>,
    picker: Option<u64>,
    multi: multi_source::Witness,
    playback: Option<PlaybackWitness>,
    motion_model_frame: Option<(u64, f32)>,
    motion_readback: Option<Task<Result<(Vec<u8>, Value), String>>>,
    saved_motion: Option<Vec<u8>>,
    animation_revision: Option<u64>,
    capture: Option<evidence::CaptureTask>,
    help_ready: Option<(Entity, URect, u8)>,
    replacement: Option<Task<Result<(), String>>>,
    replacement_revision: Option<u64>,
    steps: Map<String, Value>,
    screenshots: Map<String, Value>,
}

impl Run {
    fn contact(&self) -> Option<Case> {
        Case::read(self.character_mode.as_deref()?)
    }
}

struct PlaybackWitness {
    started: Instant,
    first_seconds: f32,
    last_pose: (f32, Quat),
    frames: usize,
    updated_frames: usize,
    hold_frames: usize,
    longest_hold_frames: usize,
    last_change: Instant,
    longest_gap: Duration,
}

pub fn install(app: &mut App, work: PathBuf, assets: PathBuf) -> Result<(), String> {
    let source = assets.join(MOTIONS);
    if source.canonicalize().ok().as_ref() != Some(&source) {
        return Err("动作验收夹具必须位于自有资产根".into());
    }
    let original_motion = fs::read(source).map_err(|error| error.to_string())?;
    let author_source = assets.join(author::PATH);
    if author_source.canonicalize().ok().as_ref() != Some(&author_source) {
        return Err("网格验收夹具必须位于自有资产根".into());
    }
    let quads_source = assets.join(author::QUADS);
    if quads_source.canonicalize().ok().as_ref() != Some(&quads_source) {
        return Err("四边面验收夹具必须位于自有资产根".into());
    }
    let author = author::Witness::new(fs::read(author_source).map_err(|error| error.to_string())?,
        fs::read(quads_source).map_err(|error| error.to_string())?);
    let skin_source = assets.join(skin::PATH);
    if skin_source.canonicalize().ok().as_ref() != Some(&skin_source) {
        return Err("蒙皮网格验收夹具必须位于自有资产根".into());
    }
    let skin = skin::Witness::new(fs::read(skin_source).map_err(|error| error.to_string())?);
    let replacement_size = fs::metadata(assets.join(STATIC)).map_err(|error| error.to_string())?.len();
    let now = Instant::now();
    let character_mode = std::env::var("FEATHRISE_CHARACTER_AUTHOR_VALIDATION").ok();
    let stage = match character_mode.as_deref() {
        Some("copies" | "copies-en") => {
            character::copies::install(app);
            Stage::OpenDirectory
        }
        Some("multi-source") => Stage::MultiSource(multi_source::Step::Start),
        Some("multi-source-reopen") => Stage::MultiSource(multi_source::Step::Reopen),
        Some("object-copy") => Stage::ObjectCopy(object_copy::Step::Begin),
        Some("object-copy-reopen") => Stage::ObjectCopy(object_copy::Step::Reopen),
        _ => Stage::OpenDirectory,
    };
    app.insert_resource(Run {
        work, assets, original_motion, author, skin, replacement_size, stage, started: now, stage_started: now,
        kinematics: Default::default(),
        character_mode, object_pointer: None, object_drag: None, object_digest: None,
        rig_controls: std::env::var("FEATHRISE_RIG_CONTROLS_VALIDATION").as_deref() == Ok("1"),
        contact_readback: None,
        field_step: 0,
        click: None, first_directory_click: false, initial_tools: None,
        replay_cursor: None, cursor_restores: 0,
        splitter_x: None, tab: None, inspector_view: None, picker: None, playback: None,
        motion_model_frame: None, motion_readback: None, saved_motion: None, animation_revision: None,
        multi: Default::default(),
        capture: None, help_ready: None, replacement: None,
        replacement_revision: None, steps: Map::new(), screenshots: Map::new(),
    })
    .add_systems(PreUpdate, hold_replay_cursor.before(bevy::ui::UiSystems::Focus))
    .add_systems(Update, fixture_focus.before(crate::SceneEditorSystemSet::Input))
    .add_systems(Last, drive);
    Ok(())
}

/// 后端可能在 Last 投递按键之后、下一帧命中检测之前重报系统光标。
/// 仅在独占验收窗口恢复上一帧投递的位置，不移动系统鼠标，也不写入 UI 命中或导航状态。
fn hold_replay_cursor(world: &mut World) {
    let Some((window, expected)) = world.resource::<Run>().replay_cursor else { return; };
    let Some(target) = world.get::<Window>(window) else { return; };
    if target.physical_cursor_position() != Some(expected) {
        move_cursor(world, window, expected.as_dvec2());
        world.resource_mut::<Run>().cursor_restores += 1;
    }
}

fn drive(world: &mut World) {
    world.resource_scope(|world, mut run: Mut<Run>| {
        let stage_limit = Duration::from_secs(23);
        let mut total_limit = Duration::from_secs(110);
        // 原流程在关节限制落盘处结束，实测已用约 94 至 109 秒。只有该回执通过后，
        // 追加的控制器、烘焙和二次保存才共用一个额外阶段的预算，单步仍按原时限。
        if run.steps.contains_key("standalone_glb_joint_limit") { total_limit += stage_limit; }
        let result = if run.started.elapsed() > total_limit || run.stage_started.elapsed() > stage_limit {
            Err(format!("等待 {:?} 超时", run.stage))
        } else {
            advance(world, &mut run)
        };
        run.replay_cursor = world.query_filtered::<(Entity, &Window), With<PrimaryWindow>>()
            .single(world).ok().and_then(|(id, window)| window.physical_cursor_position().map(|p| (id, p)));
        let error = match result {
            Ok(Some(Stage::Complete)) => {
                run.stage = Stage::Complete;
                None
            }
            Ok(Some(next)) => {
                run.stage = next;
                run.stage_started = Instant::now();
                return;
            }
            Ok(None) => return,
            Err(message) => Some(message),
        };
        let directory = world.get_resource::<EditorAssetCatalog>().map(|catalog| json!({
            "folder":catalog.current_folder,
            "requested":catalog.requested_revision,
            "applied":catalog.applied_revision,
            "filter":format!("{:?}",catalog.adopted_type_filter),
            "entries":catalog.entries.iter().map(|entry| &entry.asset_path).collect::<Vec<_>>(),
        }));
        let project = world.get_resource::<EditorProjectFileCatalog>().map(|catalog| json!({
            "folder":catalog.current_folder,
            "loading":catalog.is_loading(),
            "filter":format!("{:?}",catalog.adopted_type_filter),
            "entries":catalog.entries.iter().map(|entry| &entry.asset_path).collect::<Vec<_>>(),
        }));
        let navigation = world.get_resource::<SceneEditorSidebarState>()
            .map(|sidebar| format!("{:?}", sidebar.navigator));
        let preview = world.get_resource::<AssetPreviewState>().map(|preview| json!({
            "path":preview.selected_path,
            "model_ready":matches!(preview.content, AssetPreviewContent::Model { phase: AssetPreviewPhase::Ready, .. }),
            "active_hero_tab":active_hero(world),
            "status":preview.status,
        }));
        let title = world.query_filtered::<&Window, With<PrimaryWindow>>().single(world).ok().map(|w| w.title.clone());
        let tree = world.get_resource::<feathrise_editor_animation_model::request::GlbTreeSelection>();
        let report = json!({
            "window_title":title,
            "passed":error.is_none(),"error":error,"stage":format!("{:?}",run.stage),
            "tree_selection":tree.map(|t| json!({"item":format!("{:?}",t.item),"revision":t.revision,"path":t.path,
                "projecting":t.projecting,"visible_count":t.visible_count(),"only_animations":t.only_animations(),
                "ctrl":world.resource::<ButtonInput<KeyCode>>().pressed(KeyCode::ControlLeft),
                "shift":world.resource::<ButtonInput<KeyCode>>().pressed(KeyCode::ShiftLeft)})),
            "pending_click":run.click.map(|(e,pressed)|json!({"entity":format!("{e:?}"),"pressed":pressed,
                "interaction":format!("{:?}",world.get::<UiInteraction>(e)),
                "open_clip_revision":world.get::<feathrise_editor_animation_model::request::OpenTreeClip>(e).map(|b|b.0)})),
            "pid":std::process::id(),"elapsed_seconds":run.started.elapsed().as_secs_f32(),
            "source":"真实 Feathrise 编辑器 + Bevy WindowEvent",
            "os_input_verified":false,
            "steps":run.steps,"screenshots":run.screenshots,
            "last_asset_directory":directory,"last_project_directory":project,
            "navigator":navigation,"preview":preview,
            "animation":world.get_resource::<AnimationEditorState>().map(|state| json!({
                "source":state.source(),"status":state.status,"playing":state.playing,"auto_key":state.auto_key,
                "editing":state.editable(),"busy":state.busy(),"tool":format!("{:?}",state.pose_tool),
                "session":state.current().map(|s| json!({"clip":s.clip,"time":s.position,"cursor":s.cursor,
                    "selected":s.selected_node,"ik":s.ik_enabled,"lock":s.foot_start.as_ref().map(|a| (a.node,a.time))})),
            })),
            "mesh":world.get_resource::<crate::authoring::mesh_edit::MeshEditState>().map(|mesh| json!({
                "active":mesh.active(),"moving":mesh.moving(),"selected":mesh.selected_count(),
                "motion":mesh.validation_motion_status(), "input_ready":mesh.input_ready(),
                "releasing":mesh.releasing_mouse(), "guards_mouse":mesh.guards_other_mouse(),
            })),
            "animation_diagnostic":super::animation::rig_animation_diagnostic(world),
            "model_diagnostic":author::diagnostic(world, &run),
            "cursor_restores":run.cursor_restores,
        });
        let written = evidence::report(&run.work.join("window.json"), &report);
        if let Err(error) = &written { error!("写入工程目录验收报告失败：{error}"); }
        world.write_message(if error.is_none() && written.is_ok() { AppExit::Success } else { AppExit::error() });
    });
}

fn advance(world: &mut World, run: &mut Run) -> Result<Option<Stage>, String> {
    let Some(window) = world.query_filtered::<Entity, With<PrimaryWindow>>().iter(world).next() else {
        return Ok(None);
    };
    let next = match run.stage {
        Stage::OpenDirectory => {
            if !world.get_resource::<SceneEditorState>().is_some_and(|editor| {
                editor.open && editor.pending_scene_transition.is_none()
            }) || !click(world, run, window, |tab: &SceneEditorSidebarTabButton| {
                tab.0 == EditorSidebarTab::Navigator(EditorNavigatorTab::Assets)
            }) {
                return Ok(None);
            }
            Stage::FocusProjectFilter
        }
        Stage::FocusProjectFilter => {
            if !project_paths(world).is_some_and(|paths| paths.contains(&"README.md".into())) {
                return Ok(None);
            }
            if run.initial_tools.is_none() {
                let Some(tools) = file_tools(world) else { return Ok(None); };
                let [.., thumbnail] = tools.0;
                if world.get::<InteractionDisabled>(thumbnail).is_none() {
                    return Err("工程根的缩略图按钮应保持可见并禁用".into());
                }
                run.initial_tools = Some(tools);
            }
            if !click_filename_filter(world, run, window) {
                return Ok(None);
            }
            Stage::TypeProjectFilter
        }
        Stage::TypeProjectFilter => {
            if !filename_filter_has_focus(world) { return Ok(None); }
            key(world, window, KeyCode::KeyC, Key::Character(PROJECT_NAME_QUERY.into()), Some(PROJECT_NAME_QUERY));
            Stage::ClearProjectFilter
        }
        Stage::ClearProjectFilter => {
            if world.resource::<EditorProjectFileCatalog>().filter != PROJECT_NAME_QUERY { return Ok(None); }
            let Some(paths) = project_paths(world) else { return Ok(None); };
            if !paths.contains(&PROJECT_NAME_QUERY.into()) || paths.contains(&"README.md".into()) {
                return Err("工程目录没有采用按文件名筛选的结果".into());
            }
            run.steps.insert("project_filename_filter".into(), json!(paths));
            clear_filename_filter(world, window, PROJECT_NAME_QUERY);
            Stage::FilterSkeleton
        }
        Stage::FilterSkeleton => {
            if !project_paths(world).is_some_and(|paths| {
                paths.contains(&"src".into()) && paths.contains(&"assets".into()) && paths.contains(&"README.md".into())
            })
                && run.click.is_none()
            {
                return Ok(None);
            }
            if !choose_filter(world, run, window, AssetTypeFilter::Skeleton) { return Ok(None); }
            Stage::OpenAssets
        }
        Stage::OpenAssets => {
            let paths = project_paths(world).filter(|paths| paths == &["assets"]);
            if !open_directory(world, run, window, ProjectBrowserView::ProjectFiles, "assets", paths.is_some())? {
                return Ok(None);
            }
            run.steps.insert("skeleton_project_root".into(), json!(paths));
            Stage::OpenRoles
        }
        Stage::OpenRoles => {
            let paths = asset_paths(world, "").filter(|paths| paths == &["roles"]);
            if !open_directory(world, run, window, ProjectBrowserView::Assets, "roles", paths.is_some())? {
                return Ok(None);
            }
            run.steps.insert("skeleton_asset_root".into(), json!(paths));
            Stage::OpenNested
        }
        Stage::OpenNested => {
            let paths = asset_paths(world, "roles").filter(|paths| paths == &["roles/nested"]);
            if !open_directory(world, run, window, ProjectBrowserView::Assets, "roles/nested", paths.is_some())? {
                return Ok(None);
            }
            run.steps.insert("skeleton_roles".into(), json!(paths));
            Stage::SkeletonCapture
        }
        Stage::SkeletonCapture => {
            let Some(paths) = asset_paths(world, "roles/nested").filter(|paths| paths == &[HERO, skin::PATH]) else { return Ok(None); };
            if asset_row(world, HERO).is_none() || !capture(world, run, "skeleton.png")? {
                return Ok(None);
            }
            run.steps.insert("skeleton_nested".into(), json!(paths));
            match run.character_mode.as_deref() {
                Some("actions" | "humanoid" | "socket" | "footlock" | "quality" | "root-in-place"
                    | "rename" | "rename-en" | "copies" | "copies-en" | "reopen") => Stage::SkinAuthor(skin::Stage::Open(false)),
                Some("garment" | "cleanup" | "cleanup-reopen") => Stage::FilterAll,
                _ if run.contact().is_some_and(Case::sword) => Stage::FilterAll,
                _ => Stage::SelectHero,
            }
        }
        Stage::SelectHero | Stage::OpenHero => {
            let row = asset_row(world, HERO);
            if !click_entity(world, run, window, row) { return Ok(None); }
            if run.stage == Stage::SelectHero { Stage::OpenHero } else { Stage::HeroReady }
        }
        Stage::HeroReady => {
            let Some(tab) = active_hero(world) else {
                // 真窗口在编译着色器时首组双击可能超过正常双击窗口。仍从原两次点击重试。
                return Ok((run.stage_started.elapsed() > Duration::from_millis(650)).then_some(Stage::SelectHero));
            };
            if !world.get_resource::<AssetPreviewState>().is_some_and(|preview| {
                matches!(preview.content, AssetPreviewContent::Model { phase: AssetPreviewPhase::Ready, .. })
            }) { return Ok(None); }
            if run.character_mode.as_deref() == Some("root-motion") || run.contact().is_some() {
                return Ok(Some(Stage::RootMotion(root_motion::Step::Select)));
            }
            if [GlbInspectorToggle::More, GlbInspectorToggle::FileInfo].into_iter()
                .any(|target| visible(world, |control: &GlbInspectorToggle| *control == target).is_none())
                || visible(world, |action: &RigAction| *action == RigAction::ChooseProjectMotion).is_none()
            {
                return Ok(None);
            }
            if workflow_validation::original_button_state(world, AnimationCommand::ToggleEditing).is_some()
                || visible(world, |group: &GlbInspectorGroup| matches!(group, GlbInspectorGroup::FileInfo | GlbInspectorGroup::More)).is_some()
                || visible(world, |_: &AssetPreviewTitleText| true).is_some()
            {
                return Err("打开 GLB 时，编辑入口、重复标题、文件详情和更多菜单应收起".into());
            }
            run.steps.insert("hero_edit_hidden_before_choice".into(), json!(true));
            run.tab = Some(tab);
            Stage::RestoreDirectory
        }
        Stage::RestoreDirectory => {
            // 原模型标签打开后显示自己的场景树。通过原工程页签返回目录，保留中央角色。
            if !world.resource::<SceneEditorSidebarState>().assets_browser_visible()
                && !click(world, run, window, |tab: &SceneEditorSidebarTabButton| {
                    tab.0 == EditorSidebarTab::Navigator(EditorNavigatorTab::Assets)
                })
            {
                return Ok(None);
            }
            if run.contact().is_some() { Stage::SelectHero } else { Stage::FilterAll }
        }
        Stage::FilterAll => {
            if !choose_filter(world, run, window, AssetTypeFilter::All) { return Ok(None); }
            if run.character_mode.as_deref() == Some("garment") || run.contact().is_some_and(Case::sword) {
                Stage::Character(character::Step::OpenClothing(false))
            } else if matches!(run.character_mode.as_deref(), Some("cleanup" | "cleanup-reopen")) {
                Stage::GlbAuthor(author::Fixture::Static, author::Stage::OpenFile { reopened:false, second:false })
            } else { Stage::FocusAssetFilter }
        }
        Stage::FocusAssetFilter => {
            if !asset_paths(world, "roles/nested").is_some_and(|paths| paths == [HERO, STATIC, author::PATH, skin::PATH])
                || !click_filename_filter(world, run, window)
            {
                return Ok(None);
            }
            Stage::ComposeAssetFilter
        }
        Stage::ComposeAssetFilter => {
            if !filename_filter_has_focus(world) || !world.get::<Window>(window).is_some_and(|window| window.ime_enabled) {
                return Ok(None);
            }
            window_event(world, Ime::Preedit { window, value: "dongzuo".into(), cursor: Some((7, 7)) });
            Stage::CommitAssetFilter
        }
        Stage::CommitAssetFilter => {
            let Some(input) = world.resource::<InputFocus>().get().and_then(|entity| world.get::<EditableText>(entity)) else {
                return Ok(None);
            };
            if !input.is_composing() { return Ok(None); }
            if !world.resource::<EditorAssetCatalog>().filename_filter.is_empty() {
                return Err("未确认的输入法候选触发了目录筛选".into());
            }
            window_event(world, Ime::Commit { window, value: ASSET_NAME_QUERY.into() });
            Stage::ClearAssetFilter
        }
        Stage::ClearAssetFilter => {
            if world.resource::<EditorAssetCatalog>().filename_filter != ASSET_NAME_QUERY { return Ok(None); }
            let Some(paths) = asset_paths(world, "roles/nested") else { return Ok(None); };
            if !paths.is_empty() { return Err("资产目录没有采用中文文件名筛选".into()); }
            run.steps.insert("asset_filename_ime_filter".into(), json!(ASSET_NAME_QUERY));
            clear_filename_filter(world, window, ASSET_NAME_QUERY);
            Stage::UpToRoles
        }
        Stage::UpToRoles => {
            let Some(paths) = asset_paths(world, "roles/nested").filter(|paths| paths == &[HERO, STATIC, author::PATH, skin::PATH]) else {
                return Ok(None);
            };
            if !click(world, run, window, |button: &SceneEditorActionButton| button.0 == EditorAction::AssetFolderUp) {
                return Ok(None);
            }
            run.steps.insert("all_nested".into(), json!(paths));
            Stage::UpToAssets
        }
        Stage::UpToAssets => {
            let Some(paths) = asset_paths(world, "roles").filter(|paths| paths.contains(&"roles/empty".into())) else {
                return Ok(None);
            };
            if !click(world, run, window, |button: &SceneEditorActionButton| button.0 == EditorAction::AssetFolderUp) {
                return Ok(None);
            }
            run.steps.insert("all_roles".into(), json!(paths));
            Stage::Narrow
        }
        Stage::Narrow => {
            let Some(paths) = asset_paths(world, "").filter(|paths| {
                [MOTIONS, "roles", "empty", "swatch.png", "beep.wav", "sample.avi"]
                    .iter().all(|path| paths.iter().any(|entry| entry == path))
            }) else { return Ok(None); };
            if !narrow(world, run, window, EditorPane::Content) { return Ok(None); }
            run.steps.insert("all_asset_root".into(), json!(paths));
            Stage::OpenToolsHelp
        }
        Stage::OpenToolsHelp => {
            if !click(world, run, window, |button: &ContextHelpButton| button.0 == TOOLS_HELP) {
                return Ok(None);
            }
            Stage::ReadToolsHelp
        }
        Stage::ReadToolsHelp => {
            let Some((copy, region, glyphs)) = ready_help(world, run) else { return Ok(None); };
            if !TOOLS.iter().all(|&tool| copy.contains(tool)) {
                return Err(format!("工程工具帮助未列出整行操作：{copy}"));
            }
            run.steps.insert("asset_tools_help".into(), json!(copy));
            run.steps.insert("asset_tools_help_glyphs".into(), json!(glyphs));
            if !capture_region(world, run, "asset-tools-help.png", Some(evidence::Region::Help(region)))? { return Ok(None); }
            key(world, window, KeyCode::Escape, Key::Escape, None);
            Stage::OpenContentSearch
        }
        Stage::OpenContentSearch => {
            if mounted_help(world).is_some() { return Ok(None); }
            let Some(tools) = file_tools(world) else { return Ok(None); };
            if Some(tools) != run.initial_tools {
                return Err("工程根与资产目录未共用同一组工具按钮".into());
            }
            let [.., thumbnail] = tools.0;
            if world.get::<InteractionDisabled>(thumbnail).is_some() {
                return Err("资产目录的缩略图按钮应恢复可用".into());
            }
            let Some(layout) = asset_tools_layout(world, tools)? else { return Ok(None); };
            if !click(world, run, window, |action: &SearchAction| *action == SearchAction::Toggle) {
                return Ok(None);
            }
            run.steps.insert("asset_tools_one_row".into(), layout);
            run.steps.insert("project_and_assets_share_toolbar".into(), json!(true));
            run.steps.insert("thumbnail_enabled_only_in_assets".into(), json!(true));
            Stage::OpenMissingCheck
        }
        Stage::OpenMissingCheck => {
            if visible(world, |_: &SearchTextControls| true).is_none()
                || !click(world, run, window, |action: &SearchAction| *action == SearchAction::MissingAssets)
            {
                return Ok(None);
            }
            Stage::CloseMissingCheck
        }
        Stage::CloseMissingCheck => {
            if visible(world, |_: &SearchReferenceControls| true).is_none()
                || !click(world, run, window, |action: &SearchAction| *action == SearchAction::MissingAssets)
            {
                return Ok(None);
            }
            Stage::CollapseFavorites
        }
        Stage::CollapseFavorites => {
            if visible(world, |_: &SearchBody| true).is_some()
                || !click(world, run, window, |target: &EditorTooltipTarget| target.0 == TooltipAction::AssetFavorites)
            {
                return Ok(None);
            }
            Stage::ExpandRecent
        }
        Stage::ExpandRecent => {
            let locale = *world.resource::<EditorLocale>();
            if visible(world, |text: &Text| text.0 == locale.editor_label("检查路径")).is_some()
                || !click(world, run, window, |target: &EditorTooltipTarget| target.0 == TooltipAction::AssetRecent)
            {
                return Ok(None);
            }
            Stage::CollapseRecent
        }
        Stage::CollapseRecent => {
            let locale = *world.resource::<EditorLocale>();
            if visible(world, |text: &Text| text.0 == locale.editor_label("清空")).is_none()
                || !click(world, run, window, |target: &EditorTooltipTarget| target.0 == TooltipAction::AssetRecent)
            {
                return Ok(None);
            }
            run.steps.insert("compact_sections_clicked".into(), json!(true));
            Stage::OpenNarrowMenu
        }
        Stage::OpenNarrowMenu => {
            let locale = *world.resource::<EditorLocale>();
            if visible(world, |text: &Text| text.0 == locale.editor_label("清空")).is_some() {
                return Ok(None);
            }
            if !click(world, run, window, |_: &ProjectTypeFilterButton| true) { return Ok(None); }
            Stage::NarrowCapture
        }
        Stage::NarrowCapture => {
            let Some(layout) = narrow_menu(world, window) else { return Ok(None); };
            if !capture(world, run, "narrow-menu.png")? { return Ok(None); }
            run.steps.insert("narrow_menu".into(), layout);
            Stage::CloseNarrowMenu
        }
        Stage::CloseNarrowMenu => {
            if !click(world, run, window, |option: &ProjectTypeFilterOption| option.0 == AssetTypeFilter::All) {
                return Ok(None);
            }
            Stage::LeaveAssetRoot
        }
        Stage::LeaveAssetRoot => {
            if !click(world, run, window, |button: &SceneEditorActionButton| button.0 == EditorAction::AssetFolderUp) {
                return Ok(None);
            }
            Stage::ShowSceneTree
        }
        Stage::ShowSceneTree => {
            if project_paths(world).is_none() || !click(world, run, window, |tab: &SceneEditorSidebarTabButton| {
                tab.0 == EditorSidebarTab::Navigator(EditorNavigatorTab::SceneTree)
            }) {
                return Ok(None);
            }
            Stage::CollapseGlbSkeleton
        }
        Stage::CollapseGlbSkeleton => {
            let Some((path, rows)) = gltf_tree_validation(world) else { return Ok(None); };
            if path != HERO || !rows.iter().any(|row| row.ends_with("mixamorig:Hips")) {
                return Err(format!("独立 GLB 场景树未显示 Scene0 的角色根：{rows:?}"));
            }
            let Some(binding) = gltf_tree::validation_node_row(world, 0)
                .and_then(|entity| world.get::<Slot>(entity)?.bound)
                .map(|(revision, raw, ..)| (revision, raw))
            else { return Ok(None); };
            // 收起真实骨骼分支。如果另一个场景被错误展示，其空节点会出现在同一屏。
            if !click(world, run, window, |branch: &crate::ui::gltf_browser::PlacementTreeExpander| branch.asset_binding() == Some(binding)) {
                return Ok(None);
            }
            Stage::VerifyStandaloneGlbTree
        }
        Stage::VerifyStandaloneGlbTree => {
            let Some((path, rows)) = gltf_tree_validation(world) else { return Ok(None); };
            if rows.iter().any(|row| row.ends_with("mixamorig:Spine")) {
                return Ok(None);
            }
            if path != HERO
                || !rows.first().is_some_and(|row| row.ends_with("mixamorig:Hips"))
                || !rows.iter().any(|row| row == "HeroMesh")
                || rows.iter().any(|row| row.starts_with("场景 ") || row.starts_with("Scene ") || row == "OnlyHeroScene1")
            {
                return Err(format!("独立 GLB 场景树没有直接展示 Scene0 的角色节点：{rows:?}"));
            }
            run.steps.insert("standalone_glb_scene_zero_tree".into(), json!({"path":path,"visible_rows":rows}));
            Stage::CollapseDirectory
        }
        Stage::CollapseDirectory => {
            if !world.resource::<SceneEditorSidebarState>().scene_tree_visible()
                || !click(world, run, window, |button: &SceneEditorLayoutButton| button.0 == EditorLayoutAction::Content)
            {
                return Ok(None);
            }
            Stage::OpenGlbFileInfo
        }
        Stage::OpenGlbFileInfo => {
            if world.resource::<SceneEditorLayoutState>().content_shown() || !hero_properties_visible(world, run)
                || world.resource::<AssetPreviewState>().model_bounds.is_none()
                || !click(world, run, window, |toggle: &GlbInspectorToggle| *toggle == GlbInspectorToggle::FileInfo)
            {
                return Ok(None);
            }
            run.inspector_view = Some(world.resource::<AssetPreviewNavigation>().view);
            Stage::ReadGlbStatistics
        }
        Stage::ReadGlbStatistics => {
            glb_inspector_keeps_view(world, run)?;
            if visible(world, |group: &GlbInspectorGroup| *group == GlbInspectorGroup::FileInfo).is_none()
                || !capture_statistics(world, run, window, HERO, "hero-statistics.png")? {
                return Ok(None);
            }
            Stage::CloseGlbFileInfo
        }
        Stage::CloseGlbFileInfo => {
            glb_inspector_keeps_view(world, run)?;
            // 末行截图可能已经滚走标题，先用同一栏的滚轮回到顶部再点击折叠。
            if let Some(group) = visible(world, |group: &GlbInspectorGroup| *group == GlbInspectorGroup::FileInfo)
                && let Some(panel) = inspector_scroll(world, group)
                && let Some(layout) = world.get::<ComputedNode>(panel)
                && layout.scroll_position.y > 0.5
            {
                let distance = layout.scroll_position.y + 1.0;
                scroll_inspector(world, window, panel, distance);
                return Ok(None);
            }
            if visible(world, |group: &GlbInspectorGroup| *group == GlbInspectorGroup::FileInfo).is_none()
                || !click(world, run, window, |toggle: &GlbInspectorToggle| *toggle == GlbInspectorToggle::FileInfo)
            {
                return Ok(None);
            }
            Stage::OpenGlbMore
        }
        Stage::OpenGlbMore => {
            glb_inspector_keeps_view(world, run)?;
            if visible(world, |group: &GlbInspectorGroup| *group == GlbInspectorGroup::FileInfo).is_some()
                || !click(world, run, window, |toggle: &GlbInspectorToggle| *toggle == GlbInspectorToggle::More)
            {
                return Ok(None);
            }
            run.steps.insert("glb_file_information_toggled".into(), json!(true));
            Stage::CaptureGlbMore
        }
        Stage::CaptureGlbMore => {
            glb_inspector_keeps_view(world, run)?;
            if visible(world, |group: &GlbInspectorGroup| *group == GlbInspectorGroup::More).is_none()
                || visible(world, |_: &AnimationCreateClipMenu| true).is_none()
                || visible(world, |action: &AssetPreviewWorkspaceAction| *action == AssetPreviewWorkspaceAction::RestoreSidebar).is_none()
                || visible(world, |action: &AssetPreviewAction| *action == AssetPreviewAction::CopyPrimaryReference).is_none()
            {
                return Ok(None);
            }
            if !run.screenshots.contains_key("glb-inspector-more.png") && !capture(world, run, "glb-inspector-more.png")? {
                return Ok(None);
            }
            if !click(world, run, window, |toggle: &GlbInspectorToggle| *toggle == GlbInspectorToggle::More) {
                return Ok(None);
            }
            Stage::ChooseAnimation
        }
        Stage::ChooseAnimation => {
            // 用标题栏和场景树的正常操作收起左栏，从右侧模型属性实际点击入口。
            glb_inspector_keeps_view(world, run)?;
            if world.resource::<SceneEditorLayoutState>().content_shown()
                || visible(world, |group: &GlbInspectorGroup| *group == GlbInspectorGroup::More).is_some()
                || !click(world, run, window, |action: &RigAction| *action == RigAction::ChooseProjectMotion)
            {
                return Ok(None);
            }
            run.steps.insert("glb_more_keeps_view".into(), json!(true));
            Stage::SelectPickerFile
        }
        Stage::SelectPickerFile => {
            let Some(id) = picker_directory(world, run)? else { return Ok(None); };
            run.picker = Some(id);
            let row = picker_row(world, id, MOTIONS);
            if !click_entity(world, run, window, row) { return Ok(None); }
            Stage::CapturePicker
        }
        Stage::CapturePicker => {
            picker_keeps_model(world, run)?;
            let Some(id) = picker_directory(world, run)? else { return Ok(None); };
            let Some(state) = world.resource::<FileManagerState>().windows.iter().find(|candidate| candidate.id == id) else { return Ok(None); };
            if !state.selection.first().is_some_and(|path| path.ends_with(MOTIONS))
                || !capture(world, run, "animation-picker.png")?
            {
                return Ok(None);
            }
            run.steps.insert("right_sidebar_animation_picker".into(), json!({
                "opened_from_hidden_scene_tree":true,"asset_type":"Animation","model_tab":run.tab,
                "window":id,"selected":MOTIONS,"keeps_model_properties":true,
            }));
            Stage::OpenPickerClips
        }
        Stage::OpenPickerClips | Stage::OpenPickerThumbnails => {
            picker_keeps_model(world, run)?;
            let Some(id) = picker_directory(world, run)? else { return Ok(None); };
            if run.stage == Stage::OpenPickerThumbnails
                && world.resource::<BrowserSessions>().validation_view(id) != Some(AssetBrowserViewMode::Thumbnails)
            {
                return Ok(None);
            }
            let expander = picker_row(world, id, MOTIONS)
                .and_then(|row| visible(world, |expand: &ClipExpander| expand.row == row));
            if !click_entity(world, run, window, expander) { return Ok(None); }
            if run.stage == Stage::OpenPickerClips { Stage::PickClipToCancel } else { Stage::ClipMenuCapture }
        }
        Stage::PickClipToCancel => {
            picker_keeps_model(world, run)?;
            if !click_picker_clip(world, run, window, 0) { return Ok(None); }
            Stage::CancelPicker
        }
        Stage::CancelPicker => {
            picker_keeps_model(world, run)?;
            // 确认入口出现，证明选中了候选片段；用原取消按钮关闭，后台不能收到此意图。
            let id = run.picker;
            if visible(world, |button: &FileManagerButton| button.window == id && button.action == FileAction::ChooseClip).is_none()
                || !click(world, run, window, |button: &FileManagerButton| button.window == id && button.action == FileAction::CancelPicker)
            {
                return Ok(None);
            }
            Stage::VerifyPickerCanceled
        }
        Stage::VerifyPickerCanceled => {
            picker_keeps_model(world, run)?;
            if picker_window_id(world).is_some() { return Ok(None); }
            run.steps.insert("animation_picker_cancel_keeps_model".into(), json!(true));
            Stage::ReopenPicker
        }
        Stage::ReopenPicker => {
            picker_keeps_model(world, run)?;
            if !click(world, run, window, |action: &RigAction| *action == RigAction::ChooseProjectMotion) {
                return Ok(None);
            }
            Stage::UsePickerThumbnails
        }
        Stage::UsePickerThumbnails => {
            picker_keeps_model(world, run)?;
            let Some(id) = picker_directory(world, run)? else { return Ok(None); };
            if Some(id) != run.picker {
                let state = world.resource::<FileManagerState>();
                if state.windows.iter().find(|candidate| candidate.id == id).is_some_and(|candidate| !candidate.selection.is_empty()) {
                    return Err("重开动画选择窗沿用了已取消的文件选择".into());
                }
                run.picker = Some(id);
                run.steps.insert("animation_picker_reopened_clean".into(), json!(true));
            }
            if world.resource::<BrowserSessions>().validation_view(id) == Some(AssetBrowserViewMode::Thumbnails) {
                return Ok(Some(Stage::OpenPickerThumbnails));
            }
            if !click(world, run, window, |button: &BrowserButton| button.window == id && button.action == BrowserAction::View) {
                return Ok(None);
            }
            Stage::OpenPickerThumbnails
        }
        Stage::ClipMenuCapture => {
            picker_keeps_model(world, run)?;
            if [0, 1].into_iter().any(|index| picker_clip(world, run.picker, index).is_none())
                || !capture(world, run, "clip-menu.png")?
            {
                return Ok(None);
            }
            run.steps.insert("clip_arrow_keeps_model_properties".into(), json!(true));
            Stage::ChooseSecond
        }
        Stage::ChooseSecond => {
            picker_keeps_model(world, run)?;
            if !click_picker_clip(world, run, window, 1) { return Ok(None); }
            Stage::CapturePendingClip
        }
        Stage::CapturePendingClip => {
            picker_keeps_model(world, run)?;
            let id = run.picker;
            if visible(world, |button: &FileManagerButton| button.window == id && button.action == FileAction::ChooseClip).is_none()
                || !capture(world, run, "animation-picker-confirm.png")?
            {
                return Ok(None);
            }
            Stage::ConfirmClip
        }
        Stage::ConfirmClip => {
            picker_keeps_model(world, run)?;
            let id = run.picker;
            if !click(world, run, window, |button: &FileManagerButton| button.window == id && button.action == FileAction::ChooseClip) {
                return Ok(None);
            }
            run.steps.insert("animation_picker_confirms_clip_explicitly".into(), json!(true));
            Stage::ObservePlayback
        }
        Stage::ObservePlayback => {
            if picker_window_id(world).is_some() { return Ok(None); }
            let Some(proof) = observe_motion(world, run)? else { return Ok(None); };
            run.steps.insert("second_clip".into(), proof);
            Stage::PlaybackCapture
        }
        Stage::PlaybackCapture => {
            if !capture(world, run, "second-clip.png")? { return Ok(None); }
            if run.character_mode.as_deref() == Some("retarget") { Stage::Complete } else { Stage::EditProjectMotion }
        }
        Stage::EditProjectMotion => {
            let Some((_, 1, _, true)) = active_project_clip(world) else { return Ok(None); };
            if world.resource::<AnimationEditorState>().editable() {
                return Err("选择工程动作后，播放阶段已经进入动画编辑".into());
            }
            let Some(pose) = rig_animation_probe(world) else { return Ok(None); };
            let Some(model) = world.resource::<AssetPreviewState>().model.as_ref() else { return Ok(None); };
            let model_generation = model.generation;
            if !click_animation(world, run, window, AnimationCommand::ToggleEditing) { return Ok(None); }
            // 松开原按钮之前冻结已发布姿态，验证编辑态没有跳回首帧或替换当前模型。
            run.motion_model_frame = Some((model_generation, pose.time));
            Stage::InsertProjectMotionKey
        }
        Stage::InsertProjectMotionKey => {
            let time = project_motion_edit_frame(world, run)?;
            if !world.resource::<AnimationEditorState>().editable() { return Ok(None); }
            let Some(pose) = rig_animation_probe(world) else { return Ok(None); };
            let Some((_, 1, position, false)) = active_project_clip(world) else { return Ok(None); };
            if position != time || pose.time != time {
                return Err(format!("同标签编辑未停在播放中已经显示的帧：{time} / {position} / {}", pose.time));
            }
            let Some(before) = workflow_validation::animation_probe(world, &run.assets.join(MOTIONS), Some(PROJECT_MOTION_KEY))?
                else { return Ok(None); };
            if before.dirty || !before.channel_selected || time <= 0.0 || time >= before.key.time {
                return Err("工程动作插帧前缺少原片段通道或可插入的中间帧".into());
            }
            if !click_animation(world, run, window, AnimationCommand::InsertKey) { return Ok(None); }
            Stage::SaveProjectMotion
        }
        Stage::SaveProjectMotion => {
            let time = project_motion_edit_frame(world, run)?;
            let Some(key) = workflow_validation::animation_probe(world, &run.assets.join(MOTIONS), Some(PROJECT_MOTION_KEY))?
                else { return Ok(None); };
            if key.cursor == 0 { return Ok(None); }
            if key.cursor != 1 || !key.dirty || key.key.time != time || key.actual_clip != PROJECT_MOTION_KEY.clip {
                return Err("相同标签中的插帧未落到选中的工程动作片段与当前帧".into());
            }
            if !click(world, run, window, |button: &SceneEditorActionButton| button.0 == EditorAction::Save) {
                return Ok(None);
            }
            Stage::ReadSavedProjectMotion
        }
        Stage::ReadSavedProjectMotion => {
            let time = project_motion_edit_frame(world, run)?;
            if run.motion_readback.is_none() {
                let Some(key) = workflow_validation::animation_probe(world, &run.assets.join(MOTIONS), Some(PROJECT_MOTION_KEY))?
                    else { return Ok(None); };
                match &key.save_receipt {
                    Some(Ok(())) if !key.dirty && key.key.time == time => {}
                    Some(Err(error)) => return Err(format!("原动画保存失败：{error}")),
                    _ => return Ok(None),
                }
                let (work, assets, original) = (run.work.clone(), run.assets.clone(), run.original_motion.clone());
                run.motion_readback = Some(IoTaskPool::get().spawn(async move {
                    evidence::saved_clip_file(&work, &assets, &original, key)
                }));
            }
            let Some(result) = run.motion_readback.as_mut().and_then(check_ready) else { return Ok(None); };
            let (bytes, mut proof) = result?;
            proof["model"] = json!(HERO);
            proof["same_model_tab"] = json!(run.tab);
            proof["model_generation"] = json!(run.motion_model_frame.map(|(generation, _)| generation));
            proof["edited_at_published_seconds"] = json!(time);
            run.steps.insert("project_motion_edited_in_place".into(), proof);
            run.saved_motion = Some(bytes);
            Stage::CaptureProjectMotionEdit
        }
        Stage::CaptureProjectMotionEdit => {
            project_motion_edit_frame(world, run)?;
            if !world.resource::<AnimationEditorState>().editable() || rig_animation_probe(world).is_none() {
                return Ok(None);
            }
            if !capture(world, run, "project-motion-edit.png")? { return Ok(None); }
            Stage::ReopenDirectory
        }
        Stage::ReopenDirectory => {
            // 正常浏览仍使用原文件页签和目录选择。选择器不能替代此入口或预先切换左栏。
            if !click(world, run, window, |button: &SceneEditorLayoutButton| button.0 == EditorLayoutAction::Content) {
                return Ok(None);
            }
            Stage::ReopenFiles
        }
        Stage::ReopenFiles => {
            if !world.resource::<SceneEditorLayoutState>().content_shown()
                || !click(world, run, window, |tab: &SceneEditorSidebarTabButton| {
                    tab.0 == EditorSidebarTab::Navigator(EditorNavigatorTab::Assets)
                })
            {
                return Ok(None);
            }
            Stage::ReenterAssets
        }
        Stage::ReenterAssets => {
            let ready = project_paths(world).is_some();
            if !open_directory(world, run, window, ProjectBrowserView::ProjectFiles, "assets", ready)? {
                return Ok(None);
            }
            Stage::FilterOrdinaryAnimation
        }
        Stage::FilterOrdinaryAnimation => {
            if asset_paths(world, "").is_none() || !choose_filter(world, run, window, AssetTypeFilter::Animation) {
                return Ok(None);
            }
            Stage::UseThumbnails
        }
        Stage::UseThumbnails => {
            let Some(paths) = asset_paths(world, "").filter(|paths| paths == &["roles", MOTIONS]) else { return Ok(None); };
            if !world.resource::<SceneEditorSidebarState>().assets_browser_visible()
                || !world.resource::<SceneEditorLayoutState>().content_shown()
                || world.resource::<EditorAssetCatalog>().adopted_type_filter != AssetTypeFilter::Animation
                || !hero_properties_visible(world, run)
            {
                return Err("手动打开左侧动画目录时跳离了原角色属性".into());
            }
            let Some(expander) = animation_expander(world) else { return Ok(None); };
            if world.get::<Node>(expander).is_none_or(|node| node.position_type != PositionType::Relative)
                || !click(world, run, window, |_: &ViewModeButton| true)
            {
                return Ok(None);
            }
            let revision = world.resource::<EditorAssetCatalog>().applied_revision;
            run.animation_revision = Some(revision);
            run.steps.insert("animation_list".into(), json!({"entries":paths,"revision":revision}));
            Stage::ThumbnailsEnabled
        }
        Stage::ThumbnailsEnabled => {
            if world.resource::<EditorSettings>().asset_browser_view_mode != AssetBrowserViewMode::Thumbnails {
                return Ok(None);
            }
            if !run.screenshots.contains_key("compact-browser.png") && !capture(world, run, "compact-browser.png")? {
                return Ok(None);
            }
            if !click(world, run, window, |_: &ViewModeButton| true) { return Ok(None); }
            Stage::ThumbnailsDisabled
        }
        Stage::ThumbnailsDisabled => {
            if world.resource::<EditorSettings>().asset_browser_view_mode != AssetBrowserViewMode::List {
                return Ok(None);
            }
            let revision = world.resource::<EditorAssetCatalog>().applied_revision;
            if Some(revision) != run.animation_revision {
                return Err("同一缩略图按钮恢复列表时改变了已采用的目录".into());
            }
            if !click(world, run, window, |_: &ViewModeButton| true) { return Ok(None); }
            run.steps.insert("thumbnails_toggled_off".into(), json!(true));
            Stage::SelectOrdinaryMotion
        }
        Stage::SelectOrdinaryMotion => {
            let Some(paths) = asset_paths(world, "").filter(|paths| paths == &["roles", MOTIONS]) else { return Ok(None); };
            let Some(expander) = animation_expander(world) else { return Ok(None); };
            if world.resource::<EditorSettings>().asset_browser_view_mode != AssetBrowserViewMode::Thumbnails
                || world.get::<Node>(expander).is_none_or(|node| node.position_type != PositionType::Absolute)
            {
                return Ok(None);
            }
            let revision = world.resource::<EditorAssetCatalog>().applied_revision;
            if Some(revision) != run.animation_revision {
                return Err("列表与缩略图切换改变了已采用的动画筛选结果".into());
            }
            let row = asset_row(world, MOTIONS);
            if !click_entity(world, run, window, row) { return Ok(None); }
            run.steps.insert("animation_thumbnails".into(), json!({"entries":paths,"revision":revision}));
            Stage::VerifyOrdinaryMotion
        }
        Stage::VerifyOrdinaryMotion => {
            let Some(text) = validation_details_text(world) else { return Ok(None); };
            if world.resource::<SceneEditorState>().selected_asset.as_deref() != Some(MOTIONS)
                || world.resource::<SceneEditorSidebarState>().right != EditorRightSidebarTab::Assets
                || active_hero(world) != run.tab
                || !text.contains("网格 0") || !text.contains("动画 2")
            {
                return Ok(None);
            }
            if visible(world, |clip: &ProjectAnimationClip| clip.clip_index.is_some()).is_some() {
                return Err("普通文件卡点击时打开了片段菜单".into());
            }
            run.steps.insert("ordinary_motion_properties".into(), json!({
                "path":MOTIONS,"model_tab":run.tab,"asset_type":"Animation","statistics":text,
            }));
            Stage::Replace
        }
        Stage::Replace => {
            if run.replacement.is_none() {
                run.replacement_revision = Some(world.resource::<EditorAssetCatalog>().applied_revision);
                let original = run.saved_motion.take().ok_or("缺少本轮已验证的动画保存字节")?;
                let (work, assets) = (run.work.clone(), run.assets.clone());
                run.replacement = Some(IoTaskPool::get().spawn(async move {
                    evidence::replace_clip_file(&work, &assets, &original)
                }));
            }
            let Some(result) = run.replacement.as_mut().and_then(check_ready) else { return Ok(None); };
            result?;
            Stage::AwaitReplacement
        }
        Stage::AwaitReplacement => {
            let catalog = world.resource::<EditorAssetCatalog>();
            let before = run.replacement_revision.unwrap_or(0);
            if catalog.applied_revision <= before || !asset_paths(world, "").is_some_and(|paths| paths == ["roles"]) {
                return Ok(None);
            }
            run.steps.insert("replacement".into(), json!({
                "previous_revision":before,"applied_revision":catalog.applied_revision,"entries":["roles"],"manual_refresh":false,
            }));
            Stage::ChooseModel
        }
        Stage::ChooseModel => {
            if !choose_filter(world, run, window, AssetTypeFilter::Model) { return Ok(None); }
            Stage::ReplacementCapture
        }
        Stage::ReplacementCapture => {
            let Some(paths) = asset_paths(world, "").filter(|paths| paths == &["roles", MOTIONS]) else {
                return Ok(None);
            };
            let Some(row) = asset_row(world, MOTIONS) else { return Ok(None); };
            let Some((size, texture)) = validation_visible_thumbnail(world, row, MOTIONS) else { return Ok(None); };
            if size != run.replacement_size || size == run.original_motion.len() as u64 {
                return Err("缩略图就绪后仍指向替换前的源文件".into());
            }
            if !capture(world, run, "replaced.png")? { return Ok(None); }
            run.steps.insert("reclassified_model".into(), json!(paths));
            run.steps.insert("replacement_thumbnail".into(), json!({
                "asset":MOTIONS,"source_bytes":size,"texture_size":texture.to_array(),
            }));
            Stage::SelectReplacement
        }
        Stage::SelectReplacement => {
            // 重新分类可能移除旧选区。只在需要时从当前文件行重新选取，中央仍应是原角色。
            if world.resource::<SceneEditorState>().selected_asset.as_deref() != Some(MOTIONS)
                || world.resource::<SceneEditorSidebarState>().right != EditorRightSidebarTab::Assets
                || run.click.is_some()
            {
                let row = asset_row(world, MOTIONS);
                if !click_entity(world, run, window, row) { return Ok(None); }
            }
            Stage::ReadReplacementStatistics
        }
        Stage::ReadReplacementStatistics => {
            if !capture_statistics(world, run, window, MOTIONS, "shared-statistics.png")? { return Ok(None); }
            Stage::ReturnProjectRoot
        }
        Stage::ReturnProjectRoot => {
            if !click(world, run, window, |button: &SceneEditorActionButton| button.0 == EditorAction::AssetFolderUp) {
                return Ok(None);
            }
            Stage::VerifyProjectRoot
        }
        Stage::VerifyProjectRoot => {
            if project_paths(world).is_none() || visible(world, |text: &Text| text.0 == "..").is_some() {
                return Ok(None);
            }
            let Some((_, true)) = directory_parent(world) else { return Ok(None); };
            run.steps.insert("asset_parent_returns_project_root".into(), json!(true));
            run.steps.insert("project_root_parent_visible_and_disabled".into(), json!(true));
            if cfg!(windows) { Stage::OpenFrameSettings } else { Stage::GlbAuthor(author::Fixture::Static, author::Stage::Assets) }
        }
        Stage::OpenFrameSettings => {
            // 作者进程的独占偏好初次启动，先核对实际标题栏隐藏，再通过原标题栏按钮打开设置。
            let hidden = world.query::<(&Name, &Node)>().iter(world)
                .find_map(|(name, node)| (name.as_str() == "编辑器帧率").then_some(node.display == Display::None));
            let Some(hidden) = hidden else { return Ok(None); };
            if !hidden || world.resource::<EditorSettings>().show_editor_fps {
                return Err("新验收工程默认显示了编辑器帧率".into());
            }
            if !click(world, run, window, |button: &SceneEditorSettingsButton| button.0 == EditorSettingsAction::Open) {
                return Ok(None);
            }
            Stage::EnableEditorFps
        }
        Stage::EnableEditorFps => {
            if !world.resource::<SceneEditorSettingsState>().open
                || !click(world, run, window, |button: &SceneEditorSettingsButton| button.0 == EditorSettingsAction::ToggleEditorFpsDisplay)
            {
                return Ok(None);
            }
            Stage::CloseFrameSettings
        }
        Stage::CloseFrameSettings => {
            if !world.resource::<EditorSettings>().show_editor_fps { return Ok(None); }
            key(world, window, KeyCode::Escape, Key::Escape, None);
            Stage::VerifyEditorFps
        }
        Stage::VerifyEditorFps => {
            if world.resource::<SceneEditorSettingsState>().open { return Ok(None); }
            let Some(proof) = editor_fps_layout(world)? else { return Ok(None); };
            if !capture(world, run, "title-fps.png")? { return Ok(None); }
            run.steps.insert("editor_title_fps".into(), proof);
            Stage::GlbAuthor(author::Fixture::Static, author::Stage::Assets)
        }
        Stage::Cleanup(step) => return author::cleanup::advance(world, run, window, step),
        Stage::GlbAuthor(fixture, stage) => {
            let Some(next) = author::advance(world, run, window, fixture, stage)? else { return Ok(None); };
            // 首窗借用原新建立方体、普通保存及关标签再打开流程。新进程只读，打开后直接复查。
            if matches!((run.character_mode.as_deref(), next),
                (Some("cleanup"), author::Stage::SelectPrimitive) | (Some("cleanup-reopen"), author::Stage::ZoomViewport))
            {
                return Ok(Some(Stage::Cleanup(author::cleanup::Step::Select)));
            }
            match (next, fixture) {
                (author::Stage::Complete, author::Fixture::Static) => Stage::SkinAuthor(skin::Stage::Assets),
                (author::Stage::Complete, author::Fixture::Skinned) => Stage::Kinematics(kinematics::Step::Clip),
                _ => Stage::GlbAuthor(fixture, next),
            }
        }
        Stage::SkinAuthor(stage) => {
            let Some(next) = skin::advance(world, run, window, stage)? else { return Ok(None); };
            if next == skin::Stage::Clip {
                match run.character_mode.as_deref() {
                    Some("reopen") if run.rig_controls =>
                        return Ok(Some(Stage::Kinematics(kinematics::Step::Clip))),
                    Some("reopen") => return Ok(Some(Stage::Character(character::Step::Reopen))),
                    Some("humanoid") => return Ok(Some(Stage::Character(character::Step::OpenDefinition))),
                    Some("garment") => return Ok(Some(Stage::Character(character::Step::OpenWeights))),
                    Some("socket") => return Ok(Some(Stage::Character(character::Step::Equipment(character::equipment::Step::Hand)))),
                    Some("rename" | "rename-en" | "copies" | "copies-en") =>
                        return Ok(Some(Stage::Character(character::Step::OpenSettings))),
                    _ => {}
                }
            }
            if next == skin::Stage::OpenClip && (run.contact().is_some()
                || matches!(run.character_mode.as_deref(), Some("root-motion" | "root-in-place"))) {
                return Ok(Some(Stage::RootMotion(root_motion::Step::Begin)));
            }
            if next == skin::Stage::Select && matches!(run.character_mode.as_deref(), Some("actions" | "footlock" | "quality" | "reopen")) {
                return Ok(Some(Stage::Character(character::Step::Edit)));
            }
            // 重开的蒙皮模型已包含作者编辑和带动画的默认形态，复用上一轮的实际形态键操作。
            if next == skin::Stage::Complete {
                Stage::GlbAuthor(author::Fixture::Skinned, author::Stage::SelectPrimitive)
            } else { Stage::SkinAuthor(next) }
        }
        Stage::Kinematics(step) => {
            let Some(next) = kinematics::advance(world, run, window, step)? else { return Ok(None); };
            if next == kinematics::Step::Complete { Stage::Complete } else { Stage::Kinematics(next) }
        }
        Stage::Character(step) => return character::advance(world, run, window, step),
        Stage::MultiSource(step) => return multi_source::advance(world, run, window, step),
        Stage::ObjectCopy(step) => return object_copy::advance(world, run, window, step),
        Stage::RootMotion(step) => return root_motion::advance(world, run, window, step),
        Stage::Complete => return Ok(None),
    };
    Ok(Some(next))
}

fn project_paths(world: &World) -> Option<Vec<String>> {
    let browser = world.get_resource::<ProjectBrowserState>()?;
    let catalog = world.get_resource::<EditorProjectFileCatalog>()?;
    (browser.view == ProjectBrowserView::ProjectFiles && catalog.current_folder.is_empty()
        && !catalog.is_loading() && catalog.feedback.as_ref().is_some_and(|feedback| feedback.result.is_ok()))
        .then(|| catalog.entries.iter().map(|entry| entry.asset_path.clone()).collect())
}

fn asset_paths(world: &World, folder: &str) -> Option<Vec<String>> {
    let browser = world.get_resource::<ProjectBrowserState>()?;
    let catalog = world.get_resource::<EditorAssetCatalog>()?;
    (browser.assets_visible() && catalog.current_folder == folder && catalog.applied_revision == catalog.requested_revision
        && catalog.feedback.as_ref().is_some_and(|feedback| feedback.result.is_ok()))
        .then(|| catalog.entries.iter().map(|entry| entry.asset_path.clone()).collect())
}

pub(crate) fn project_row(world: &mut World, path: &str) -> Option<Entity> {
    let index = world.resource::<EditorProjectFileCatalog>().entries.iter().position(|entry| entry.asset_path == path)?;
    visible(world, |row: &ProjectFileRow| row.entry_index == Some(index))
}

pub(crate) fn asset_row(world: &mut World, path: &str) -> Option<Entity> {
    let index = world.resource::<EditorAssetCatalog>().entries.iter().position(|entry| entry.asset_path == path)?;
    visible(world, |row: &SceneEditorAssetRow| row.entry_index == Some(index))
}

fn animation_expander(world: &mut World) -> Option<Entity> {
    let index = world.resource::<EditorAssetCatalog>().entries.iter().position(|entry| entry.asset_path == MOTIONS)?;
    visible(world, |expand: &ProjectAnimationExpand| expand.0.is_some_and(|binding| binding.index == Some(index)))
}

fn picker_window_id(world: &World) -> Option<u64> {
    world.get_resource::<FileManagerState>()?.windows.iter()
        .find(|window| window.is_animation_picker()).map(|window| window.id)
}

fn picker_directory(world: &World, run: &Run) -> Result<Option<u64>, String> {
    let Some(state) = world.get_resource::<FileManagerState>() else { return Ok(None); };
    let mut windows = state.windows.iter().filter(|window| window.is_animation_picker());
    let Some(picker) = windows.next() else { return Ok(None); };
    if windows.next().is_some() || picker.minimized {
        return Err("选择动画应只弹出一个当前可操作的文件窗口".into());
    }
    if let Some(error) = &picker.error { return Err(format!("动画选择窗目录读取失败：{error}")); }
    if picker.loading { return Ok(None); }
    let directory = picker.directory().ok_or("动画选择窗应位于实际资产目录")?;
    let platform_path = crate::ui::external_files::platform_path;
    if platform_path(directory) != platform_path(&run.assets) {
        return Err(format!("左侧位于工程根时，动画选择窗应从资产根开始，实际为 {}", directory.display()));
    }
    let entries: Vec<_> = picker.entries.iter().filter(|entry| !entry.directory)
        .map(|entry| entry.name.as_str()).collect();
    if entries != [MOTIONS] {
        return Err(format!("动画选择窗没有筛出实际动作文件：{entries:?}"));
    }
    Ok(Some(picker.id))
}

fn picker_keeps_model(world: &World, run: &Run) -> Result<(), String> {
    let layout = world.resource::<SceneEditorLayoutState>();
    if layout.content_shown() || !world.resource::<SceneEditorSidebarState>().scene_tree_visible()
        || world.resource::<ProjectBrowserState>().view != ProjectBrowserView::ProjectFiles
    {
        return Err("动画选择窗改变了原固定栏的显隐、场景树页签或文件目录".into());
    }
    if !layout.inspector_shown() || !hero_properties_visible(world, run) {
        return Err("选择动画候选时跳离了右侧原模型属性或中央标签".into());
    }
    if rig_animation_identity(world).is_some() || active_project_clip(world).is_some() {
        return Err("尚未按下选择确认时，候选片段已被应用到当前模型".into());
    }
    Ok(())
}

fn picker_row(world: &mut World, id: u64, filename: &str) -> Option<Entity> {
    visible(world, |row: &FileRow| row.window == id
        && row.path.as_ref().is_some_and(|path| path.ends_with(filename)))
}

fn picker_clip(world: &mut World, id: Option<u64>, index: usize) -> Option<Entity> {
    let id = id?;
    visible(world, |clip: &BrowserChoice| clip.window == id && clip.clip == Some(index))
}

fn click_picker_clip(world: &mut World, run: &mut Run, window: Entity, index: usize) -> bool {
    let target = picker_clip(world, run.picker, index);
    click_entity(world, run, window, target)
}

fn active_hero(world: &World) -> Option<(u64, usize)> {
    let media = world.get_resource::<AssetPreviewWorkspace>()?;
    let workspace = world.get_resource::<PresetWorkspaceState>()?;
    let tab = media.expanded.as_ref()?;
    (media.active(workspace.active_tab) && tab.path == HERO).then(|| (tab.id, media.tabs().count()))
}

// 第一帧和末帧来自夹具，光标中间插入的键必须成为第二个片段的第二个键。
const PROJECT_MOTION_KEY: KeyIdentity = KeyIdentity { clip: 1, channel: 0, key: 1 };

fn project_motion_edit_frame(world: &World, run: &Run) -> Result<f32, String> {
    let (generation, time) = run.motion_model_frame.ok_or("缺少进入编辑前的已发布模型帧")?;
    if !hero_properties_visible(world, run)
        || world.resource::<AssetPreviewState>().model.as_ref().is_none_or(|model| model.generation != generation)
        || rig_animation_identity(world).is_none_or(|(tab, host, model, source, index)| {
            Some(tab) != run.tab.map(|(id, _)| id) || host != HERO || model != HERO || source != MOTIONS || index != 1
        })
    {
        return Err("编辑动画改变了原模型、中央标签、右侧属性或已选工程片段".into());
    }
    Ok(time)
}

fn click_animation(world: &mut World, run: &mut Run, window: Entity, command: AnimationCommand) -> bool {
    let button = run.click.map(|(entity, _)| entity).or_else(|| workflow_validation::original_button(world, command));
    click_entity(world, run, window, button)
}

fn hero_properties_visible(world: &World, run: &Run) -> bool {
    active_hero(world) == run.tab
        && world.resource::<SceneEditorState>().selected_asset.as_deref() == Some(HERO)
        && world.resource::<SceneEditorSidebarState>().right == EditorRightSidebarTab::Assets
}

fn glb_inspector_keeps_view(world: &World, run: &Run) -> Result<(), String> {
    let view = run.inspector_view.ok_or("缺少展开属性前的 GLB 取景快照")?;
    let current = world.resource::<AssetPreviewNavigation>().view;
    // 用显式相机参数验证视角保留，画布的像素尺寸由其他布局系统维护。
    if !hero_properties_visible(world, run) || current != (ViewportView { render_size: current.render_size, ..view }) {
        return Err("展开或收起 GLB 属性改变了原模型标签、选择或取景".into());
    }
    Ok(())
}

fn observe_motion(world: &mut World, run: &mut Run) -> Result<Option<Value>, String> {
    if !hero_properties_visible(world, run) {
        return Err("选择片段时跳离了原角色属性或标签".into());
    }
    let Some((path, index, _, true)) = active_project_clip(world) else { return Ok(None); };
    if path != run.assets.join(MOTIONS) || index != 1 {
        return Err("目录第二个片段没有在原角色标签中播放".into());
    }
    let Some((tab, host, model, motion, index)) = rig_animation_identity(world) else { return Ok(None); };
    if Some(tab) != run.tab.map(|(id, _)| id) || host != HERO || model != HERO || motion != MOTIONS || index != 1 {
        return Err("工程动作预览请求采用了错误的源、目标或片段".into());
    }
    let Some(pose) = rig_animation_probe(world) else {
        return if run.playback.is_some() { Err("播放期间丢失了可见角色姿态".into()) } else { Ok(None) };
    };
    if pose.model_path != HERO || pose.clip_index != 1 || pose.clip_name != "抬臂" {
        return Err("已显示角色发布的片段不是第二段抬臂".into());
    }
    let Some((_, rotation)) = pose.joints.iter().find(|(name, _)| name == "mixamorig:LeftArm") else {
        return Err("实际蒙皮模型缺少用于比对的左臂关节".into());
    };
    let now = Instant::now();
    let Some(playback) = run.playback.as_mut() else {
        run.playback = Some(PlaybackWitness {
            started: now, first_seconds: pose.time, last_pose: (pose.time, *rotation),
            frames: 0, updated_frames: 0, hold_frames: 0, longest_hold_frames: 0,
            last_change: now, longest_gap: Duration::ZERO,
        });
        return Ok(None);
    };
    // 每帧观察真正可见容器。时间轴可以继续走，只有发布秒数和实际左臂旋转一起变化才算新姿态。
    playback.frames += 1;
    playback.longest_gap = playback.longest_gap.max(now.duration_since(playback.last_change));
    let (previous_time, previous_rotation) = playback.last_pose;
    if (pose.time - previous_time).abs() > 1e-5
        && !rotation.abs_diff_eq(previous_rotation, 1e-5)
        && !rotation.abs_diff_eq(-previous_rotation, 1e-5)
    {
        playback.updated_frames += 1;
        playback.hold_frames = 0;
        playback.last_change = now;
    } else {
        playback.hold_frames += 1;
        playback.longest_hold_frames = playback.longest_hold_frames.max(playback.hold_frames);
    }
    playback.last_pose = (pose.time, *rotation);
    let elapsed = now.duration_since(playback.started);
    if elapsed < Duration::from_millis(800) { return Ok(None); }
    // 允许偶发后台调度延迟，同时捕获稳定的隔帧发布或更稀疏的停顿。
    if playback.frames < 12 || playback.updated_frames * 4 < playback.frames * 3 {
        return Err(format!("窗口连续播放 {:.0} 毫秒，仅 {}/{} 帧更新可见左臂，最长连续停留 {} 帧",
            elapsed.as_secs_f32() * 1000.0, playback.updated_frames, playback.frames, playback.longest_hold_frames));
    }
    let Some(properties) = project_clip_properties(world) else { return Ok(None); };
    let (label, parameters) = (&properties.label, &properties.parameters);
    if !label.contains("2/2") || !label.contains("抬臂") || !parameters.contains("30 fps")
        || !parameters.contains("1×") || !parameters.contains("循环")
    {
        return Err(format!("右侧属性缺少当前动作与参数：{label} / {parameters}"));
    }
    if properties.title_lines != 1 || (properties.title_width - properties.section_width).abs() > 1.0 {
        return Err(format!(
            "属性动作短标题应使用整栏宽度并保持一行，实际 {} 行，标题宽度 {:.1} / {:.1} 像素",
            properties.title_lines, properties.title_width, properties.section_width,
        ));
    }
    Ok(Some(json!({
        "model_tab_id":tab,"host":HERO,"source":MOTIONS,"clip_index":1,"clip_name":pose.clip_name,
        "first_sample_seconds":playback.first_seconds,"second_sample_seconds":pose.time,"left_arm_rotation_changed":true,
        "cadence":{
            "observed_ms":elapsed.as_secs_f32()*1000.0,"window_frames":playback.frames,
            "updated_pose_frames":playback.updated_frames,"longest_pose_hold_frames":playback.longest_hold_frames,
            "longest_pose_gap_ms":playback.longest_gap.as_secs_f32()*1000.0,
        },
        "bound_joints":pose.joints.len(),"visible_model_root":format!("{:?}",pose.root),
        "property_label":label,"property_parameters":parameters,
        "property_title_lines":properties.title_lines,
        "property_title_width_px":properties.title_width,"property_section_width_px":properties.section_width,
    })))
}

fn mounted_help(world: &mut World) -> Option<Entity> {
    visible(world, |_: &ContextHelpMounted| true)
}

fn ready_help(world: &mut World, run: &mut Run) -> Option<(String, URect, usize)> {
    let body = mounted_help(world)?;
    let glyphs = world.get::<TextLayoutInfo>(body)?.glyphs.len();
    let scroll = world.get::<ChildOf>(body)?.parent();
    let rect = |entity| {
        let size = world.get::<ComputedNode>(entity)?.size();
        let center = world.get::<UiGlobalTransform>(entity)?.translation;
        Some(Rect::from_center_size(center, size))
    };
    let (body_rect, scroll_rect) = (rect(body)?, rect(scroll)?);
    let min = (body_rect.min.max(scroll_rect.min) + Vec2::splat(2.0)).ceil().max(Vec2::ZERO);
    let max = (body_rect.max.min(scroll_rect.max) - Vec2::splat(2.0)).floor();
    if glyphs == 0 || min.cmpge(max).any() {
        run.help_ready = None;
        return None;
    }
    let region = URect::from_corners(min.as_uvec2(), max.as_uvec2());
    let stable = run.help_ready.filter(|&(entity, bounds, _)| entity == body && bounds == region)
        .map_or(1, |(_, _, frames)| (frames + 1).min(3));
    run.help_ready = Some((body, region, stable));
    // 等待重挂正文、字形与滚动裁剪连续稳定，GPU 回读仍需确认正文实际画出来。
    if stable < 3 { return None; }
    Some((world.get::<Text>(body)?.0.clone(), region, glyphs))
}

fn editor_fps_layout(world: &mut World) -> Result<Option<Value>, String> {
    let Some(fps) = visible(world, |name: &Name| name.as_str() == "编辑器帧率") else { return Ok(None); };
    let Some(text) = world.get::<Text>(fps).map(|text| text.0.clone()) else { return Ok(None); };
    let Some(value) = text.strip_suffix(" FPS").and_then(|value| value.parse::<f64>().ok())
        .filter(|value| value.is_finite() && *value > 0.0) else { return Ok(None); };
    let Some(more) = visible(world, |name: &Name| name.as_str() == "更多操作") else { return Ok(None); };
    let Some(drag) = visible(world, |item: &WorkbenchHeaderItem| *item == WorkbenchHeaderItem::Spacer) else { return Ok(None); };
    let parent = |entity| world.get::<ChildOf>(entity).map(ChildOf::parent);
    let header = parent(fps).filter(|header| world.get::<WorkbenchHeader>(*header).is_some())
        .ok_or("编辑器帧率读数没有进入原工作台顶栏")?;
    if parent(more) != Some(header) || parent(drag) != Some(header) {
        return Err("帧率、更多操作与拖动区不在同一标题栏".into());
    }
    let rect = |entity| {
        let size = world.get::<ComputedNode>(entity)?.size();
        let center = world.get::<UiGlobalTransform>(entity)?.translation;
        Some(Rect::from_center_size(center, size))
    };
    let (Some(fps_rect), Some(more_rect), Some(drag_rect), Some(header_rect)) =
        (rect(fps), rect(more), rect(drag), rect(header)) else { return Ok(None); };
    // 使用布局后的物理边界，防止标签误入拖动区或覆盖更多操作命中框。
    if more_rect.max.x > fps_rect.min.x + 1.0 || fps_rect.max.x > drag_rect.min.x + 1.0
        || fps_rect.min.y < header_rect.min.y - 1.0 || fps_rect.max.y > header_rect.max.y + 1.0
    {
        return Err(format!("标题栏帧率布局越界：{more_rect:?} / {fps_rect:?} / {drag_rect:?}"));
    }
    Ok(Some(json!({
        "hidden_by_default":true,"label":text,"fps":value,
        "more_right_px":more_rect.max.x,"fps_rect_px":[fps_rect.min.to_array(),fps_rect.max.to_array()],
        "drag_left_px":drag_rect.min.x,
    })))
}

fn visible<T: Component>(world: &mut World, matches: impl Fn(&T) -> bool) -> Option<Entity> {
    laid_out(world, matches, false)
}

fn laid_out<T: Component>(world: &mut World, matches: impl Fn(&T) -> bool, include_disabled: bool) -> Option<Entity> {
    world.query::<(Entity, &T, &Node, &ComputedNode, Option<&InteractionDisabled>, Option<&InheritedVisibility>)>()
        .iter(world).find_map(|(entity, marker, node, layout, disabled, visible)| {
            (matches(marker) && node.display != Display::None && layout.size().min_element() > 1.0
                && (include_disabled || disabled.is_none()) && visible.is_none_or(|value| value.get())).then_some(entity)
        })
}

fn click<T: Component>(world: &mut World, run: &mut Run, window: Entity, matches: impl Fn(&T) -> bool) -> bool {
    let entity = run.click.map(|(entity, _)| entity).or_else(|| visible(world, matches));
    click_entity(world, run, window, entity)
}

fn click_entity(world: &mut World, run: &mut Run, window: Entity, entity: Option<Entity>) -> bool {
    let target = run.click.map(|(entity, _)| entity).or(entity);
    click_window_entity(world, &mut run.click, window, target)
}

fn open_directory(
    world: &mut World, run: &mut Run, window: Entity, view: ProjectBrowserView, path: &str, ready: bool,
) -> Result<bool, String> {
    if run.first_directory_click {
        // 第一次真实释放已由业务系统处理，此时必须仍在原目录，且物理目录行已选中。
        if !ready { return Err(format!("固定栏单击目录 {path} 后离开了原目录")); }
        let name = Path::new(path).file_name().ok_or("验收目录缺少文件名")?;
        let fixed = world.resource::<FixedFileSelection>();
        let selected = fixed.directory.join(name);
        if fixed.selected.len() != 1 || !fixed.selected.contains(&selected) {
            return Err(format!("固定栏单击没有选中目录 {path}"));
        }
        let step = match view {
            ProjectBrowserView::ProjectFiles => "single_click_selects_project_directory",
            ProjectBrowserView::Assets => "single_click_selects_asset_directory",
        };
        run.steps.entry(step).or_insert_with(|| json!({"directory":fixed.directory,"selected":selected}));
    } else if !ready { return Ok(false); }
    let row = match view {
        ProjectBrowserView::ProjectFiles => project_row(world, path),
        ProjectBrowserView::Assets => asset_row(world, path),
    };
    if !click_entity(world, run, window, row) { return Ok(false); }
    run.first_directory_click = !run.first_directory_click;
    Ok(!run.first_directory_click)
}

fn file_tools(world: &mut World) -> Option<([Entity; 6], Entity)> {
    let mut buttons = [Entity::PLACEHOLDER; 6];
    for (entity, action) in buttons.iter_mut().zip([
        TooltipAction::AssetSearch, TooltipAction::AssetMissingCheck,
        TooltipAction::AssetFavorites, TooltipAction::AssetRecent,
        TooltipAction::Editor(EditorAction::RefreshAssets), TooltipAction::AssetThumbnails,
    ]) {
        *entity = laid_out(world, |target: &EditorTooltipTarget| target.0 == action, true)?;
    }
    let help = visible(world, |button: &ContextHelpButton| button.0 == TOOLS_HELP)?;
    Some((buttons, help))
}

fn directory_parent(world: &mut World) -> Option<(Entity, bool)> {
    world.query::<(Entity, &SceneEditorActionButton, &Node, &ComputedNode, &InheritedVisibility, Has<InteractionDisabled>)>()
        .iter(world).find_map(|(entity, action, node, layout, visibility, disabled)| {
            (action.0 == EditorAction::AssetFolderUp && node.display != Display::None && visibility.get()
                && layout.size().min_element() > 1.0).then_some((entity, disabled))
        })
}

fn asset_tools_layout(world: &mut World, (buttons, help): ([Entity; 6], Entity)) -> Result<Option<Value>, String> {
    let mut positions = Vec::new();
    let mut row_bottom = f32::NEG_INFINITY;
    for entity in buttons {
        let center = world.get::<UiGlobalTransform>(entity).unwrap().translation;
        row_bottom = row_bottom.max(center.y + world.get::<ComputedNode>(entity).unwrap().size().y / 2.0);
        positions.push(center.to_array());
    }
    if !positions.windows(2).all(|pair| pair[0][0] < pair[1][0] && (pair[0][1] - pair[1][1]).abs() <= 1.0) {
        return Err("六个资产工具没有在窄栏依序排在同一行".into());
    }
    let help_x = world.get::<UiGlobalTransform>(help).unwrap().translation.x;
    if positions.last().is_some_and(|last| help_x <= last[0]) {
        return Err("窄栏工程工具问号没有放在整行工具右侧".into());
    }
    let Some(path) = visible(world, |_: &SceneEditorAssetFolderText| true) else { return Ok(None); };
    let path_center = world.get::<UiGlobalTransform>(path).unwrap().translation;
    let path_top = path_center.y - world.get::<ComputedNode>(path).unwrap().size().y / 2.0;
    if path_top + 1.0 < row_bottom {
        return Err("资产路径没有位于工具栏下方".into());
    }
    let Some((parent, false)) = directory_parent(world) else { return Ok(None); };
    let parent_center = world.get::<UiGlobalTransform>(parent).unwrap().translation;
    if parent_center.x >= path_center.x || (parent_center.y - path_center.y).abs() > 1.0 {
        return Err("资产路径与上级按钮没有排在同一行".into());
    }
    Ok(Some(json!(positions)))
}

fn click_filename_filter(world: &mut World, run: &mut Run, window: Entity) -> bool {
    let Some(input) = visible(world, |_: &ProjectFileFilter| true) else { return false; };
    let position = world.get::<UiGlobalTransform>(input).unwrap().translation.as_dvec2();
    move_cursor(world, window, position);
    // 文件名框使用原生文本焦点，驱动真实指针事件并在后续帧读取焦点。
    match run.click {
        None => run.click = Some((input, false)),
        Some((_, false)) => {
            mouse(world, window, ButtonState::Pressed);
            run.click = Some((input, true));
        }
        Some((_, true)) => {
            mouse(world, window, ButtonState::Released);
            run.click = None;
            return true;
        }
    }
    false
}

fn filename_filter_has_focus(world: &World) -> bool {
    world.resource::<InputFocus>().get().is_some_and(|entity| world.get::<ProjectFileFilter>(entity).is_some())
}

fn key(world: &mut World, window: Entity, key_code: KeyCode, logical_key: Key, text: Option<&str>) {
    for state in [ButtonState::Pressed, ButtonState::Released] {
        window_event(world, KeyboardInput {
            key_code, logical_key: logical_key.clone(), state, window, repeat: false,
            text: text.filter(|_| state == ButtonState::Pressed).map(Into::into),
        });
    }
}

fn clear_filename_filter(world: &mut World, window: Entity, query: &str) {
    for _ in query.chars() {
        key(world, window, KeyCode::Backspace, Key::Backspace, None);
    }
}

fn mouse(world: &mut World, window: Entity, state: ButtonState) {
    window_event(world, MouseButtonInput { window, button: MouseButton::Left, state });
}

fn choose_filter(world: &mut World, run: &mut Run, window: Entity, target: AssetTypeFilter) -> bool {
    let option = visible(world, |option: &ProjectTypeFilterOption| option.0 == target);
    let opening = run.click.is_some_and(|(entity, _)| world.get::<ProjectTypeFilterButton>(entity).is_some());
    if opening || option.is_none() {
        click(world, run, window, |_: &ProjectTypeFilterButton| true);
        false
    } else {
        click_entity(world, run, window, option)
    }
}

fn narrow(world: &mut World, run: &mut Run, window: Entity, pane: EditorPane) -> bool {
    let layout = world.resource::<SceneEditorLayoutState>();
    let (width, minimum, direction) = if pane == EditorPane::Inspector {
        (layout.inspector_width, EDITOR_INSPECTOR_MIN_WIDTH, 1.)
    } else {
        (layout.content_width, EDITOR_CONTENT_MIN_WIDTH, -1.)
    };
    if let Some(origin) = run.splitter_x {
        move_cursor(world, window, origin);
        if width > minimum + 1.0 { return false; }
        mouse(world, window, ButtonState::Released);
        run.splitter_x = None;
        return true;
    }
    if width <= minimum + 1.0 { return true; }
    let Some(entity) = visible(world, |splitter: &SceneEditorPaneSplitter| splitter.0 == pane) else {
        return false;
    };
    let center = world.get::<UiGlobalTransform>(entity).unwrap().affine().translation.as_dvec2();
    move_cursor(world, window, center);
    if world.get::<UiInteraction>(entity) == Some(&UiInteraction::Hovered) {
        mouse(world, window, ButtonState::Pressed);
        // 左右两栏共用生产分隔条，移动量按真实缩放和待收起的宽度计算。
        let scale = world.get::<Window>(window).unwrap().scale_factor() * world.resource::<UiScale>().0;
        run.splitter_x = Some(center + DVec2::X * f64::from(direction * (width - minimum) * scale));
    }
    false
}

fn narrow_menu(world: &mut World, window: Entity) -> Option<Value> {
    let pane = visible(world, |pane: &SceneEditorPane| pane.0 == EditorPane::Content)?;
    let width = world.get::<ComputedNode>(pane)?.size().x;
    let window = world.get::<Window>(window)?;
    let scale = window.scale_factor() * world.resource::<UiScale>().0;
    let bounds = Vec2::new(window.physical_width() as f32, window.physical_height() as f32);
    if width / scale > EDITOR_CONTENT_MIN_WIDTH + 2.0 { return None; }
    let options = world.query::<(&ProjectTypeFilterOption, &ComputedNode, &UiGlobalTransform, &Node)>()
        .iter(world)
        .filter(|(_, size, _, node)| size.size().min_element() > 1.0 && node.display != Display::None)
        .map(|(option, size, transform, _)| (option.0, Rect::from_center_size(transform.affine().translation, size.size())))
        .collect::<Vec<_>>();
    if options.len() != 9 || options.iter().any(|(_, rect)| {
        rect.min.cmplt(Vec2::ZERO).any() || rect.max.cmpgt(bounds + Vec2::ONE).any()
    }) { return None; }
    Some(json!({
        "sidebar_logical_width":width / scale, "window_physical_size":bounds.to_array(),
        "options":options.iter().map(|(filter, rect)| json!({
            "filter":format!("{filter:?}"),"min":rect.min.to_array(),"max":rect.max.to_array()
        })).collect::<Vec<_>>(),
    }))
}

fn inspector_scroll(world: &mut World, label: Entity) -> Option<Entity> {
    world.query::<&ChildOf>().query(world).iter_ancestors(label)
        .find(|&e| world.get::<crate::components::SceneEditorRightPanelScroll>(e).is_some())
}

fn scroll_inspector(world: &mut World, window: Entity, panel: Entity, y: f32) {
    use bevy::input::{mouse::{MouseScrollUnit, MouseWheel}, touch::TouchPhase};
    if !world.get::<bevy::ui::RelativeCursorPosition>(panel).is_some_and(|cursor| cursor.cursor_over()) {
        let center = world.get::<UiGlobalTransform>(panel).unwrap().translation.as_dvec2();
        move_cursor(world, window, center);
        return;
    }
    let y = y * world.get::<ComputedNode>(panel).unwrap().inverse_scale_factor();
    window_event(world, MouseWheel { window, unit: MouseScrollUnit::Pixel, x: 0., y, phase: TouchPhase::Moved });
}

/// 统计末行与动画操作区共用真实滚动和裁剪范围，滚轮改变后下一帧重新量取。
fn reveal_inspector_region(world: &mut World, window: Entity, panel: Entity, label: Entity, area: Rect) -> Option<Rect> {
    let panel_rect = crate::ui::list_layout::physical_rect(world.get::<ComputedNode>(panel)?,
        world.get::<UiGlobalTransform>(panel)?);
    let view = feathrise_editor_ui::clipped_ui_bounds(world.get::<bevy::ui::CalculatedClip>(label)?, panel_rect)?;
    let delta = crate::ui::list_layout::visible_delta(view, area);
    if delta == 0.0 { return Some(view); }
    scroll_inspector(world, window, panel, -delta - delta.signum() * 4.);
    None
}

fn capture_statistics(world: &mut World, run: &mut Run, window: Entity, path: &str, name: &str) -> Result<bool, String> {
    if active_hero(world) != run.tab || world.resource::<SceneEditorState>().selected_asset.as_deref() != Some(path)
        || world.resource::<SceneEditorSidebarState>().right != EditorRightSidebarTab::Assets {
        return Ok(false);
    }
    let Some(text) = validation_details_text(world) else { return Ok(false); };
    if !text.contains("磁盘版本") { return Ok(false); }
    let Some(label) = visible(world, |label: &Text| label.0 == text) else { return Ok(false); };
    let Some(panel) = inspector_scroll(world, label) else { return Ok(false); };
    // 与 UI 字形绘制使用同一内容原点。按实际换行取末四行的物理边界，避免只检查 Text 外壳。
    let Some(last) = world.get::<TextLayoutInfo>(label).and_then(|layout| layout.glyphs.last()).map(|g| g.line_index)
        else { return Ok(false); };
    if last as usize + 1 < text.lines().count() { return Ok(false); }
    let Some(tail) = crate::ui::list_layout::glyph_bounds_from(world, label, last.saturating_sub(3))
        else { return Ok(false); };
    let Some(view) = reveal_inspector_region(world, window, panel, label, tail) else { return Ok(false); };
    let Some(clip) = world.get::<bevy::ui::CalculatedClip>(label) else { return Ok(false); };
    if !clip.contains_point(tail.min) || !clip.contains_point(tail.max) {
        return Err(format!("文件统计末行横向越界 {tail:?} / {view:?}"));
    }
    // 上三行只参与布局核对。像素证据单独取末行，避免前几行的亮字掩盖末行漏绘。
    let Some(line) = crate::ui::list_layout::glyph_bounds_from(world, label, last)
        else { return Ok(false); };
    let region = URect::from_corners(line.min.ceil().as_uvec2(), line.max.floor().as_uvec2());
    if !capture_region(world, run, name, Some(evidence::Region::Statistics(region)))? { return Ok(false); }
    run.steps.insert(name.into(), json!({"path":path, "text":text, "model_tab":run.tab,
        "last_line_px":[region.min.to_array(), region.max.to_array()],
        "tail_px":[tail.min.to_array(), tail.max.to_array()], "clip_px":[view.min.to_array(), view.max.to_array()]}));
    Ok(true)
}

/// 目录与实体可能先于首帧材质就绪。沿用公共截图回读，在实际画布出现夹具材质后才接受证据。
fn capture_canvas(world: &mut World, run: &mut Run, name: &str, region: fn(URect) -> evidence::Region) -> Result<bool, String> {
    let Some([min, max]) = visible(world, |_: &super::types::AssetPreviewCanvas| true)
        .and_then(|canvas| author::panel_pixels(world, canvas)) else { return Ok(false); };
    let rect = URect::from_corners(Vec2::from(min).as_uvec2(), Vec2::from(max).as_uvec2());
    capture_region(world, run, name, Some(region(rect)))
}

fn capture(world: &mut World, run: &mut Run, filename: &str) -> Result<bool, String> {
    capture_region(world, run, filename, None)
}

fn capture_region(world: &mut World, run: &mut Run, filename: &str, region: Option<evidence::Region>) -> Result<bool, String> {
    if let Some(proof) = evidence::capture(world, &mut run.capture, &run.work.join(filename), region)? {
        run.screenshots.insert(filename.into(), proof);
        return Ok(true);
    }
    Ok(false)
}
