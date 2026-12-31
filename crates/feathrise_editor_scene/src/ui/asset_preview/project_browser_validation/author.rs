//! 独立 GLB 的网格与形态键真实编辑、保存回执和模型重载证据。

use super::{ProjectBrowserView, Run, asset_paths, asset_row, capture, click, click_entity, evidence::sha256, gltf_tree, gltf_tree_validation, key, move_cursor, open_directory, project_paths, visible, window_event};
use super::super::{AssetPreviewNavigation, morph_author::{Action as MorphAction, Axis as MorphAxis},
    types::{AssetPreviewCamera, AssetPreviewCanvas, AssetPreviewNavigationButton, AssetPreviewZoomText}};
use feathrise_editor_core::PresetWorkspaceState;
use crate::{
    authoring::mesh_edit::{MeshEditAction, MeshEditState, MeshElementKind},
    components::SceneEditorActionButton,
    standalone::validation_fixture::{canvas_sampled_cursor, key_state},
    types::EditorAction,
    ui::{
        file_manager_validation::{pointer_click, right_click},
        gltf_browser::content::Kind,
        scene_context_menu::{SceneMenuAction, scene_menu_panels_for_validation, visible_action_for_validation},
        sidebars::{EditorNavigatorTab, EditorSidebarTab, SceneConfigAction, SceneEditorSidebarState, SceneEditorSidebarTabButton, SceneTreeOption},
    },
    viewport::{components::ViewportHost, modes::validation_mesh_button},
};
use bevy::{
    gltf::gltf,
    input::{ButtonState, keyboard::Key, mouse::{MouseScrollUnit, MouseWheel}, touch::TouchPhase},
    math::DVec2,
    mesh::morph::MorphWeights,
    prelude::*,
    tasks::{IoTaskPool, Task, futures::check_ready},
    ui::{InteractionDisabled, RelativeCursorPosition, UiGlobalTransform},
};
use feathrise_editor_core::view_projection::ViewProjection;
use feathrise_editor_ui::{ActiveNumericInput, NumericInputValue, UiInteraction, components::NumericInputEditState};
use serde_json::{Value, json};
use std::{collections::HashSet, fs, path::Path, time::Duration};

#[path = "surface.rs"]
mod surface;
#[path = "mesh_tools.rs"]
mod mesh_tools;
#[path = "quads.rs"]
mod quads;
#[path = "cleanup.rs"]
pub(super) mod cleanup;

pub(super) const PATH: &str = "roles/nested/z-author.glb";
pub(super) const QUADS: &str = "roles/z-quads.glb";
const CUBE: &str = "立方体";
const ORIGINAL_NODE: &str = "StaticMesh";
const MORPH_X: f32 = 0.25;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Fixture { Static, Skinned }

impl Fixture {
    fn path(self) -> &'static str {
        match self { Self::Static => PATH, Self::Skinned => super::skin::PATH }
    }

    fn node(self) -> usize {
        match self { Self::Static => 0, Self::Skinned => super::skin::NODE }
    }

    pub(super) fn weights(self) -> &'static [f32] {
        match self { Self::Static => &[0.0], Self::Skinned => &[0.5, 0.0] }
    }

    fn previous_hash(self, run: &Run) -> Result<&str, String> {
        let key = match self {
            Self::Static => "standalone_glb_cuboid_saved",
            Self::Skinned => "standalone_glb_skin_mesh_saved",
        };
        run.steps.get(key).and_then(|step| step["disk"]["source_after_sha256"].as_str())
            .ok_or_else(|| "缺少形态键编辑前的 GLB 摘要".into())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Edit { Cuboid, Morph, Mesh }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Stage {
    Assets,
    Roles,
    Nested,
    Quads(quads::Step),
    OpenFile { reopened: bool, second: bool },
    View { reopened: bool },
    ZoomViewport,
    FrameViewport,
    VerifyViewportFrame,
    RightClickRoot,
    OpenNewMenu,
    VerifyNewMenu,
    CreateCube,
    Draft(Edit),
    ReleaseSave(Edit),
    Saved(Edit),
    CloseFile,
    VerifyClosed,
    SelectPrimitive,
    StartMorph,
    FaceMode,
    PickFace,
    EditOffset,
    TypeOffset(Entity),
    ConfirmOffset(Entity),
    ApplyMorph(Entity),
    MorphClose,
    MorphClosed,
    MorphOpen { second: bool },
    ReloadedMorph,
    MeshSelectNode,
    MeshEnter,
    MeshWait,
    MeshVertex,
    MeshEdge,
    MeshFace,
    MeshMove,
    MeshPreview,
    MeshRestore,
    MeshRestart,
    MeshMoveAgain,
    MeshConfirm,
    MeshCommitted,
    MeshReleaseUndo,
    MeshUndone,
    MeshReleaseRedo,
    MeshRedone,
    MeshTopologyMore { second: bool },
    MeshTopologyStart { second: bool },
    MeshTopologyPreview { second: bool },
    MeshTopologyRestore,
    MeshTopologyCommitted,
    MeshTopologyReleaseUndo,
    MeshTopologyUndone,
    MeshTopologyReleaseRedo,
    MeshTopologyRedone,
    MeshTools(mesh_tools::Step),
    Surface(surface::Step),
    MeshClose,
    MeshClosed,
    MeshOpen { second: bool },
    MeshReopened,
    Complete,
}

pub(super) struct Witness {
    original: Vec<u8>,
    original_quads: Vec<u8>,
    pointer: Option<(DVec2, u8)>,
    tab: Option<u64>,
    viewport_distances: [f32; 2],
    mesh_view: feathrise_editor_core::viewport::ViewportView,
    rows: Vec<String>,
    readback: Option<Task<Result<Value, String>>>,
    disk: Option<Value>,
    morph_generation: u64,
    morph_node: Option<Entity>,
    morph_cursor: DVec2,
    mesh_cursor: usize,
    modifier_release: Option<(Entity, quads::Step)>,
    mesh_counts: [usize; 3],
    mesh_before: Vec<[f32; 3]>,
    mesh_after: Vec<[f32; 3]>,
    mesh_topology: Vec<[f32; 3]>,
    uv_before: Vec<[f32; 2]>,
    uv_after: Vec<[f32; 2]>,
    paint_before: Vec<u8>,
}

impl Witness {
    pub(super) fn new(original: Vec<u8>, original_quads: Vec<u8>) -> Self {
        Self { original, original_quads, pointer: None, tab: None, viewport_distances: [0.0; 2], mesh_view: default(),
            rows: Vec::new(), readback: None, disk: None,
            morph_generation: 0, morph_node: None, morph_cursor: DVec2::ZERO, mesh_cursor: 0, modifier_release: None, mesh_counts: [0; 3],
            mesh_before: Vec::new(), mesh_after: Vec::new(), mesh_topology: Vec::new(),
            uv_before: Vec::new(), uv_after: Vec::new(), paint_before: Vec::new() }
    }
}

/// 关闭当前模型后，工作台可能回到另一个模型的场景树。重开文件前统一切回资产目录。
fn show_assets(world: &mut World, run: &mut Run, window: Entity) -> bool {
    world.resource::<SceneEditorSidebarState>().assets_browser_visible()
        || click(world, run, window, |button: &SceneEditorSidebarTabButton|
            button.0 == EditorSidebarTab::Navigator(EditorNavigatorTab::Assets))
}

/// 精简显示是跨文件偏好。材质分组和图元行都要先通过真实工具栏切到完整树，等释放生效再查行。
pub(super) fn tree_compact(world: &mut World, run: &mut Run, window: Entity, compact: bool) -> bool {
    if world.resource::<SceneEditorSidebarState>().scene_tree.compact == compact { return true; }
    click(world, run, window, |action: &SceneConfigAction|
        matches!(action, SceneConfigAction::ToggleTree(SceneTreeOption::Compact)));
    false
}

pub(super) fn advance(
    world: &mut World, run: &mut Run, window: Entity, fixture: Fixture, stage: Stage,
) -> Result<Option<Stage>, String> {
    let (prefix, screenshot_file) = match fixture {
        Fixture::Static => ("standalone_glb", "standalone-glb-morph-face.png"),
        Fixture::Skinned => ("standalone_glb_skin", "standalone-glb-skin-morph-face.png"),
    };
    let next = match stage {
        Stage::Assets => {
            let ready = project_paths(world).is_some();
            if !open_directory(world, run, window, ProjectBrowserView::ProjectFiles, "assets", ready)? {
                return Ok(None);
            }
            Stage::Roles
        }
        Stage::Roles | Stage::Nested => {
            let (folder, path, next) = if stage == Stage::Roles {
                ("", "roles", Stage::Quads(quads::Step::Open(false)))
            } else {
                ("roles", "roles/nested", Stage::OpenFile { reopened: false, second: false })
            };
            let ready = asset_paths(world, folder).is_some();
            if !open_directory(world, run, window, ProjectBrowserView::Assets, path, ready)? { return Ok(None); }
            next
        }
        Stage::Quads(step) => return quads::advance(world, run, window, step),
        Stage::OpenFile { reopened: false, second: true } => {
            if active_file(world, fixture.path()).is_some() { return Err("固定栏单击文件后提前打开了中央标签".into()); }
            key(world, window, KeyCode::Enter, Key::Enter, None);
            Stage::View { reopened: false }
        }
        Stage::OpenFile { reopened, second } => {
            let row = asset_row(world, PATH);
            if !click_entity(world, run, window, row) { return Ok(None); }
            if second { Stage::View { reopened } } else { Stage::OpenFile { reopened, second: true } }
        }
        Stage::View { reopened } => {
            let Some(tab) = active_file(world, fixture.path()) else {
                // 重开阶段使用双击，着色器冷启动的慢帧可能跨过阈值。
                return Ok((run.stage_started.elapsed() > Duration::from_millis(650))
                    .then_some(Stage::OpenFile { reopened, second: false }));
            };
            if !matches!(world.resource::<super::AssetPreviewState>().content,
                super::AssetPreviewContent::Model { phase: super::AssetPreviewPhase::Ready, .. })
            {
                return Ok(None);
            }
            if !world.resource::<SceneEditorSidebarState>().scene_tree_visible() {
                click(world, run, window, |button: &SceneEditorSidebarTabButton| {
                    button.0 == EditorSidebarTab::Navigator(EditorNavigatorTab::SceneTree)
                });
                return Ok(None);
            }
            if reopened {
                let Some(rows) = cube_rows(world) else { return Ok(None); };
                let source = run.assets.join(PATH);
                let state = world.resource::<super::AnimationEditorState>();
                if Some(tab) == run.author.tab {
                    return Err("关闭后重开沿用了已关闭的独立 GLB 标签".into());
                }
                if state.busy() || !state.sessions.get(&source).is_some_and(|session| !session.dirty()) {
                    return Ok(None);
                }
                if !capture(world, run, "standalone-glb-cuboid.png")? { return Ok(None); }
                let disk = run.author.disk.take().ok_or("缺少独立 GLB 真实落盘证据")?;
                run.steps.insert("standalone_glb_cuboid_saved".into(), json!({
                    "path":PATH,"draft_rows":run.author.rows,"reopened_rows":rows,
                    "original_tab":run.author.tab,"reopened_tab":tab,
                    "source_untouched_before_save":true,"save_receipt":{"Ok":null},"disk":disk,
                }));
                Stage::SelectPrimitive
            } else {
                run.author.tab = Some(tab);
                run.steps.insert("fixed_asset_enter_opens_selected_file".into(), json!({"path":PATH,"tab":tab}));
                Stage::ZoomViewport
            }
        }
        Stage::ZoomViewport => {
            if frame_button(world).is_none() { return Ok(None); }
            if world.query_filtered::<(&Node, &ComputedNode, Option<&InheritedVisibility>),
                Or<(With<AssetPreviewNavigationButton>, With<AssetPreviewZoomText>)>>()
                .iter(world).any(|(node, layout, visibility)| node.display != Display::None
                    && !layout.is_empty() && visibility.is_none_or(|value| value.get()))
            {
                return Err("中央 GLB 视口仍显示小预览的缩放、重置或倍率控件".into());
            }
            let Some(distance) = camera_distance(world) else { return Ok(None); };
            // 标签可先显示 Scene0，再恢复视角和正式草稿。等相机、文档和布局属于同一帧，
            // 避免滚轮作用在上一份视角，或被本帧的首次自动取景覆盖。
            let preview = world.resource::<super::AssetPreviewState>();
            let navigation = world.resource::<AssetPreviewNavigation>();
            let editor = world.resource::<super::AnimationEditorState>();
            if !navigation.framed || world.resource::<super::AssetPreviewWorkspace>().restore_view
                || !preview.render_visible || editor.busy()
                || editor.sessions.get(&run.assets.join(fixture.path()))
                    .is_none_or(|s| preview.modeling_base_document(&s.document).is_none())
                || (distance - navigation.view.extent).abs() > navigation.view.extent * 1e-4
            { return Ok(None); }
            let Ok(center) = world.query_filtered::<&UiGlobalTransform, With<AssetPreviewCanvas>>()
                .single(world).map(|layout| layout.translation.round()) else { return Ok(None); };
            if !cursor_ready(world, window, center.as_dvec2()) { return Ok(None); }
            if !zoom_viewport(world, window, 1.0) { return Ok(None); }
            run.author.viewport_distances[0] = distance;
            Stage::FrameViewport
        }
        Stage::FrameViewport => {
            let Some(distance) = camera_distance(world) else { return Ok(None); };
            if distance >= run.author.viewport_distances[0] { return Ok(None); }
            run.author.viewport_distances[1] = distance;
            let button = frame_button(world);
            if !click_entity(world, run, window, button) { return Ok(None); }
            Stage::VerifyViewportFrame
        }
        Stage::VerifyViewportFrame => {
            let Some(distance) = camera_distance(world) else { return Ok(None); };
            let Some(bounds) = world.resource::<super::AssetPreviewState>().model_bounds else { return Ok(None); };
            let center = (bounds.minimum + bounds.maximum) * 0.5;
            let view = world.resource::<AssetPreviewNavigation>().view;
            let mut fitted = view;
            fitted.frame(center, (bounds.maximum - bounds.minimum).abs() * 0.5, view.render_size);
            let [before, zoomed] = run.author.viewport_distances;
            // 按当前画布和模型完整边界校验取景，初次自动取景的画布可能尚未完成布局。
            if view.center != center || distance <= zoomed || (distance - fitted.extent).abs() > fitted.extent * 1e-4 {
                return Ok(None);
            }
            run.steps.insert("standalone_glb_viewport_zoom".into(), json!({
                "zoom_out":false,"zoom_in":false,"zoom_percent":false,"reset_visible":false,"frame_scene":true,
                "camera_distance_before":before,"camera_distance_after_scroll":zoomed,
                "camera_distance_after_frame":distance,"expected_framed_distance":fitted.extent,
            }));
            Stage::RightClickRoot
        }
        Stage::RightClickRoot => {
            let source = run.assets.join(PATH);
            let animation = world.resource::<super::AnimationEditorState>();
            if animation.busy() || animation.author_path() != Some(source.as_path())
                || animation.current().is_none()
            { return Ok(None); }
            let Some((path, rows)) = gltf_tree_validation(world) else { return Ok(None); };
            if path != PATH || !rows.iter().any(|row| row == ORIGINAL_NODE) { return Ok(None); }
            if rows.iter().any(|row| row == CUBE) { return Err("网格验收夹具已经含有立方体".into()); }
            let Some(root) = gltf_tree::validation_root(world) else { return Ok(None); };
            if !tree_menu(world, run, window, root)? { return Ok(None); }
            Stage::OpenNewMenu
        }
        Stage::OpenNewMenu => {
            let Some((main, side)) = scene_menu_panels_for_validation(world) else { return Ok(None); };
            let Some(button) = visible_action_for_validation(world, SceneMenuAction::NewGlbContent) else { return Ok(None); };
            let main_rect = panel_pixels(world, main).ok_or("原右键菜单缺少窗口尺寸")?;
            let cursor = world.get::<Window>(window).and_then(Window::physical_cursor_position).map(|point| point.to_array());
            let side_rect = side.and_then(|entity| panel_pixels(world, entity));
            run.steps.insert("standalone_glb_new_menu_opened".into(), json!({
                "main_rect_px":main_rect,"creation_rect_px":side_rect,"cursor_px":cursor,
            }));
            if side.is_some() { return Err("右键释放到菜单外后，「新建」子菜单已经打开".into()); }
            let position = world.get::<UiGlobalTransform>(button).ok_or("「新建」按钮缺少窗口坐标")?.translation.as_dvec2();
            move_cursor(world, window, position);
            Stage::VerifyNewMenu
        }
        Stage::VerifyNewMenu => {
            let Some((main, Some(side))) = scene_menu_panels_for_validation(world) else { return Ok(None); };
            let main_rect = panel_pixels(world, main).ok_or("悬停后原右键菜单缺少窗口尺寸")?;
            let side_rect = panel_pixels(world, side).ok_or("「新建」子菜单缺少窗口尺寸")?;
            let actions = [SceneMenuAction::NewSourceGlbAnimation, SceneMenuAction::NewGlbCuboid, SceneMenuAction::NewGlbPlane, SceneMenuAction::NewHumanoid, SceneMenuAction::NewMotions];
            let visible = actions.into_iter().filter(|&action| visible_action_for_validation(world, action).is_some())
                .map(|action| format!("{action:?}")).collect::<Vec<_>>();
            run.steps.insert("standalone_glb_new_submenu_hovered".into(), json!({
                "main_rect_px":main_rect,"creation_rect_px":side_rect,"visible_actions":visible,
            }));
            if visible.len() != actions.len() { return Ok(None); }
            Stage::CreateCube
        }
        Stage::CreateCube => {
            let control = visible_action_for_validation(world, SceneMenuAction::NewGlbCuboid);
            if !click_entity(world, run, window, control) { return Ok(None); }
            Stage::Draft(Edit::Cuboid)
        }
        Stage::Draft(edit) => {
            let source = run.assets.join(fixture.path());
            let animation = world.resource::<super::AnimationEditorState>();
            let Some(session) = animation.sessions.get(&source).filter(|session| !animation.busy()
                && session.dirty() && session.document.has_structure_draft()) else { return Ok(None); };
            if edit == Edit::Morph && session.document.morph_weights(fixture.node()) != Some(fixture.weights()) { return Ok(None); }
            if edit == Edit::Cuboid {
                let Some(rows) = cube_rows(world) else { return Ok(None); };
                run.author.rows = rows;
            }
            if run.author.readback.is_none() {
                // 静态与蒙皮文件各自以前一次保存回执为基线。
                let before = match edit {
                    Edit::Cuboid => sha256(&run.author.original),
                    Edit::Morph => fixture.previous_hash(run)?.to_owned(),
                    Edit::Mesh => morph_hash(run)?.to_owned(),
                };
                run.author.readback = Some(IoTaskPool::get().spawn(async move {
                    let disk = fs::read(source).map_err(|error| error.to_string())?;
                    if sha256(&disk) != before { return Err(format!("{edit:?} 草稿在 Ctrl+S 前改写了原 GLB")); }
                    Ok(Value::Null)
                }));
            }
            let Some(result) = run.author.readback.as_mut().and_then(check_ready) else { return Ok(None); };
            result?;
            run.author.readback = None;
            key_state(world, window, KeyCode::ControlLeft, Key::Control, ButtonState::Pressed);
            key_state(world, window, KeyCode::KeyS, Key::Character("s".into()), ButtonState::Pressed);
            Stage::ReleaseSave(edit)
        }
        Stage::ReleaseSave(edit) => {
            key_state(world, window, KeyCode::KeyS, Key::Character("s".into()), ButtonState::Released);
            key_state(world, window, KeyCode::ControlLeft, Key::Control, ButtonState::Released);
            Stage::Saved(edit)
        }
        Stage::Saved(edit) => {
            let source = run.assets.join(fixture.path());
            let animation = world.resource::<super::AnimationEditorState>();
            let Some((_, receipt)) = animation.project_save_receipt.as_ref().filter(|(path, _)| *path == source)
            else { return Ok(None); };
            receipt.as_ref().map_err(Clone::clone)?;
            if animation.busy() || animation.sessions.get(&source).is_none_or(|session| session.dirty()) {
                return Ok(None);
            }
            if run.author.readback.is_none() && run.author.disk.is_none() {
                let cleanup = run.character_mode.as_deref() == Some("cleanup");
                if cleanup {
                    run.steps.insert("cleanup_ordinary_save".into(), json!(receipt));
                }
                let sample = cleanup.then(|| run.work.join("ordinary.glb"));
                let (original, skin_positions) = match fixture {
                    Fixture::Static => (run.author.original.clone(), None),
                    Fixture::Skinned => (run.skin.original.clone(), Some(run.skin.after.clone())),
                };
                run.author.readback = Some(IoTaskPool::get().spawn(async move {
                    let disk = fs::read(source).map_err(|error| error.to_string())?;
                    if let Some(path) = sample { super::evidence::write_new(&path, &disk)?; }
                    match edit {
                        Edit::Cuboid => verify_geometry(&original, &disk),
                        Edit::Morph => verify_morph(&original, &disk, fixture, skin_positions.as_deref()),
                        Edit::Mesh => verify_mesh(&original, &disk),
                    }
                }));
            }
            if let Some(task) = run.author.readback.as_mut() {
                let Some(result) = check_ready(task) else { return Ok(None); };
                run.author.disk = Some(result?);
                run.author.readback = None;
            }
            match edit {
                Edit::Cuboid => {
                    if cube_rows(world).is_none() { return Ok(None); }
                    Stage::CloseFile
                }
                Edit::Morph => {
                    run.author.tab = active_file(world, fixture.path());
                    Stage::MorphClose
                }
                Edit::Mesh => {
                    let disk = run.author.disk.take().ok_or("缺少网格编辑实际落盘证据")?;
                    run.steps.insert("standalone_glb_mesh_saved".into(), json!({
                        "path":PATH,"selection_counts":run.author.mesh_counts,
                        "source_untouched_before_save":true,"save_receipt":{"Ok":null},"disk":disk,
                    }));
                    run.author.tab = active_file(world, fixture.path());
                    Stage::MeshClose
                }
            }
        }
        Stage::CloseFile => {
            let tab = run.author.tab.ok_or("缺少独立 GLB 初次打开的标签身份")?;
            if !click(world, run, window, |action: &super::AssetPreviewWorkspaceAction| {
                *action == super::AssetPreviewWorkspaceAction::CloseTab(tab)
            }) { return Ok(None); }
            Stage::VerifyClosed
        }
        Stage::VerifyClosed => {
            if world.resource::<super::AssetPreviewWorkspace>().tabs().any(|entry| Some(entry.id) == run.author.tab) {
                return Ok(None);
            }
            if !show_assets(world, run, window) { return Ok(None); }
            Stage::OpenFile { reopened: true, second: false }
        }
        Stage::SelectPrimitive => {
            if !world.resource::<SceneEditorSidebarState>().scene_tree_visible() {
                click(world, run, window, |button: &SceneEditorSidebarTabButton| {
                    button.0 == EditorSidebarTab::Navigator(EditorNavigatorTab::SceneTree)
                });
                return Ok(None);
            }
            if !tree_compact(world, run, window, false) { return Ok(None); }
            let row = fixture_primitive(world, &run.assets.join(fixture.path()), fixture.node());
            if fixture == Fixture::Skinned && row.is_none() {
                super::skin::collapse_skeleton(world, run, window);
                return Ok(None);
            }
            if !click_entity(world, run, window, row) { return Ok(None); }
            Stage::StartMorph
        }
        Stage::StartMorph => {
            if !click(world, run, window, |action: &MorphAction| matches!(action, MorphAction::Start)) { return Ok(None); }
            Stage::FaceMode
        }
        Stage::FaceMode => {
            if !world.resource::<MeshEditState>().input_ready() { return Ok(None); }
            let button = validation_mesh_button(world, Some(MeshEditAction::Kind(MeshElementKind::Face)));
            if !click_entity(world, run, window, button) { return Ok(None); }
            Stage::PickFace
        }
        Stage::PickFace => {
            if world.resource::<MeshEditState>().kind != MeshElementKind::Face { return Ok(None); }
            let Some((generation, cursor)) = triangle_cursor(world, fixture, run) else { return Ok(None); };
            let cursor = run.author.pointer.map_or(cursor, |(position, _)| position);
            if matches!(run.author.pointer, Some((_, 2))) {
                let canvas = world.query_filtered::<(&RelativeCursorPosition, &UiInteraction), With<AssetPreviewCanvas>>()
                    .single(world).ok();
                run.steps.insert(format!("{prefix}_face_pick"), json!({
                    "cursor_px":cursor.to_array(),"generation":generation,
                    "canvas_cursor_over":canvas.map(|(cursor, _)| cursor.cursor_over),
                    "canvas_normalized":canvas.and_then(|(cursor, _)| cursor.normalized.map(|point| point.to_array())),
                    "canvas_interaction":canvas.map(|(_, interaction)| format!("{interaction:?}")),
                    "face_selected":world.resource::<MeshEditState>().selected_only(MeshElementKind::Face, 0),
                }));
            }
            if !pointer_click(world, &mut run.author.pointer, window, cursor, MouseButton::Left) { return Ok(None); }
            run.author.morph_generation = generation;
            run.author.morph_node = fixture_model(world, fixture).map(|(_, entity)| entity);
            run.author.morph_cursor = cursor;
            Stage::EditOffset
        }
        Stage::EditOffset => {
            if !world.resource::<MeshEditState>().selected_only(MeshElementKind::Face, 0) {
                if !capture(world, run, "standalone-glb-morph-face-missed.png")? { return Ok(None); }
                return Err("真实视口点击后没有选中夹具三角面".into());
            }
            let Some(field) = offset_x_field(world) else { return Ok(None); };
            if !click_entity(world, run, window, Some(field)) { return Ok(None); }
            Stage::TypeOffset(field)
        }
        Stage::TypeOffset(field) => {
            if world.resource::<ActiveNumericInput>().entity != Some(field) { return Ok(None); }
            let text = MORPH_X.to_string();
            key(world, window, KeyCode::Digit0, Key::Character(text.as_str().into()), Some(&text));
            Stage::ConfirmOffset(field)
        }
        Stage::ConfirmOffset(field) => {
            let Some(input) = world.get::<NumericInputEditState>(field) else { return Ok(None); };
            run.steps.insert(format!("{prefix}_face_morph_input"), json!({
                "field":format!("{field:?}"),"buffer":input.buffer,"editing":input.editing,"expected":MORPH_X,
            }));
            // 校验真实精确输入是否覆盖原零值，再发送 Enter，避免把未接受的缓冲当作业务偏移。
            if !input.editing || input.buffer.parse::<f32>().ok() != Some(MORPH_X) { return Ok(None); }
            key(world, window, KeyCode::Enter, Key::Enter, None);
            Stage::ApplyMorph(field)
        }
        Stage::ApplyMorph(field) => {
            let apply = visible(world, |action: &MorphAction| matches!(action, MorphAction::Apply));
            let step = format!("{prefix}_face_morph_apply");
            if run.click.is_none() {
                let offset = world.get::<NumericInputValue>(field).and_then(|value| value.0.as_f32());
                let active_input = world.resource::<ActiveNumericInput>().entity;
                let face_selected = world.resource::<MeshEditState>().selected_only(MeshElementKind::Face, 0);
                let button = morph_apply_button(world);
                let mut screenshot = run.screenshots.contains_key(screenshot_file);
                let evidence = json!({
                    "button":button,"apply_clickable":apply.is_some(),"face_selected":face_selected,
                    "offset_x":offset,"offset_confirmed":offset == Some(MORPH_X),
                    "active_numeric_input":active_input.map(|entity| format!("{entity:?}")),
                    "screenshot_pending":run.capture.is_some(),"screenshot_received":screenshot,
                });
                run.steps.insert(step.clone(), evidence);
                if !screenshot && active_input != Some(field) {
                    // 点击前移动光标也占一帧，已取得的截图回执要保留到真实鼠标点击完成。
                    screenshot = capture(world, run, screenshot_file)?;
                    if let Some(proof) = run.steps.get_mut(&step) {
                        proof["screenshot_pending"] = json!(run.capture.is_some());
                        proof["screenshot_received"] = json!(screenshot);
                    }
                }
                if offset != Some(MORPH_X) || apply.is_none() || !face_selected || !screenshot {
                    return Ok(None);
                }
            }
            let clicked = click_entity(world, run, window, apply);
            if let Some(proof) = run.steps.get_mut(&step) {
                proof["button"] = json!(morph_apply_button(world));
                proof["click_pending"] = json!(run.click.map(|(entity, pressed)| json!({
                    "entity":format!("{entity:?}"),"pressed":pressed,
                })));
                proof["click_completed"] = json!(clicked);
            }
            if !clicked { return Ok(None); }
            Stage::Draft(Edit::Morph)
        }
        Stage::MorphClose => {
            let tab = run.author.tab.ok_or("缺少形态键保存后的标签身份")?;
            if !click(world, run, window, |action: &super::AssetPreviewWorkspaceAction| {
                *action == super::AssetPreviewWorkspaceAction::CloseTab(tab)
            }) { return Ok(None); }
            Stage::MorphClosed
        }
        Stage::MorphClosed => {
            if world.resource::<super::AssetPreviewWorkspace>().tabs().any(|entry| Some(entry.id) == run.author.tab) {
                return Ok(None);
            }
            if !show_assets(world, run, window) { return Ok(None); }
            Stage::MorphOpen { second: false }
        }
        Stage::MorphOpen { second } => {
            let row = asset_row(world, fixture.path());
            if !click_entity(world, run, window, row) { return Ok(None); }
            if second { Stage::ReloadedMorph } else { Stage::MorphOpen { second: true } }
        }
        Stage::ReloadedMorph => {
            let Some(tab) = active_file(world, fixture.path()).filter(|tab| Some(*tab) != run.author.tab) else {
                // 窗口慢帧可能跨过双击间隔，继续通过真实文件行重试。
                return Ok((run.stage_started.elapsed() > Duration::from_millis(650))
                    .then_some(Stage::MorphOpen { second: false }));
            };
            let Some((generation, entity)) = fixture_model(world, fixture) else { return Ok(None); };
            if Some(entity) == run.author.morph_node { return Err("重开后仍引用关闭前的形态键模型节点".into()); }
            let Some(weights) = world.get::<MorphWeights>(entity) else { return Ok(None); };
            if weights.weights() != fixture.weights() { return Err("刚添加的形态键改变了模型的默认权重".into()); }
            let weights = weights.weights().to_vec();
            if !world.resource::<SceneEditorSidebarState>().scene_tree_visible() {
                click(world, run, window, |button: &SceneEditorSidebarTabButton| {
                    button.0 == EditorSidebarTab::Navigator(EditorNavigatorTab::SceneTree)
                });
                return Ok(None);
            }
            if fixture == Fixture::Skinned && !super::skin::reopened_morph(world, run, window)? {
                return Ok(None);
            }
            let disk = run.author.disk.take().ok_or("缺少实际形态键落盘证据")?;
            let before = fixture.previous_hash(run)?.to_owned();
            run.steps.insert(format!("{prefix}_face_morph_saved"), json!({
                "path":fixture.path(),"source_before_sha256":before,"source_untouched_before_save":true,
                "save_receipt":{"Ok":null},"face_click_px":run.author.morph_cursor.to_array(),
                "original_tab":run.author.tab,"reopened_tab":tab,
                "model_generation":[run.author.morph_generation,generation],"reloaded_weights":weights,"disk":disk,
            }));
            match fixture { Fixture::Static => Stage::MeshSelectNode, Fixture::Skinned => Stage::Complete }
        }
        Stage::MeshSelectNode => {
            let node = gltf_tree::validation_node_row(world, 0);
            if !click_entity(world, run, window, node) { return Ok(None); }
            Stage::MeshEnter
        }
        Stage::MeshEnter => {
            let selected = world.resource::<feathrise_editor_animation_model::request::GlbTreeSelection>();
            if !selected.item.is_some_and(|item| {
                item.kind == feathrise_editor_animation_model::data::ContentKind::Node && item.id == 0
            }) { return Ok(None); }
            let Some((_, cursor)) = triangle_cursor(world, fixture, run) else { return Ok(None); };
            if !cursor_ready(world, window, cursor) { return Ok(None); }
            let source = run.assets.join(PATH);
            let animation = world.resource::<super::AnimationEditorState>();
            let Some(session) = animation.sessions.get(&source).filter(|_| !animation.busy()) else { return Ok(None); };
            run.author.mesh_cursor = session.cursor;
            run.author.morph_cursor = cursor;
            key(world, window, KeyCode::Tab, Key::Tab, None);
            Stage::MeshWait
        }
        Stage::MeshWait => {
            let state = world.resource::<MeshEditState>();
            if !state.input_ready() { return Ok(None); }
            key(world, window, KeyCode::KeyA, Key::Character("a".into()), None);
            Stage::MeshVertex
        }
        Stage::MeshVertex => {
            let state = world.resource::<MeshEditState>();
            if state.kind != MeshElementKind::Vertex || state.selected_count() == 0 { return Ok(None); }
            run.author.mesh_counts[0] = state.selected_count();
            key(world, window, KeyCode::Digit2, Key::Character("2".into()), None);
            Stage::MeshEdge
        }
        Stage::MeshEdge => {
            let state = world.resource::<MeshEditState>();
            if state.kind != MeshElementKind::Edge || state.selected_count() == 0 { return Ok(None); }
            run.author.mesh_counts[1] = state.selected_count();
            key(world, window, KeyCode::Digit3, Key::Character("3".into()), None);
            Stage::MeshFace
        }
        Stage::MeshFace => {
            let state = world.resource::<MeshEditState>();
            if state.kind != MeshElementKind::Face || state.selected_count() == 0 { return Ok(None); }
            run.author.mesh_counts[2] = state.selected_count();
            // 截图独占写入；取景或指针换帧时只等命中，不覆盖已经取得的证据。
            let name = "standalone-glb-mesh-elements.png";
            if !run.screenshots.contains_key(name) && !capture(world, run, name)? { return Ok(None); }
            let Some(positions) = reopened_positions(world) else { return Ok(None); };
            run.author.mesh_before = positions;
            if !cursor_ready(world, window, run.author.morph_cursor) { return Ok(None); }
            key(world, window, KeyCode::KeyG, Key::Character("g".into()), None);
            Stage::MeshMove
        }
        Stage::MeshMove => {
            if !world.resource::<MeshEditState>().validation_move_anchored() { return Ok(None); }
            if !cursor_ready(world, window, run.author.morph_cursor + DVec2::new(35.0, 15.0)) { return Ok(None); }
            Stage::MeshPreview
        }
        Stage::MeshPreview => {
            if !world.resource::<MeshEditState>().moving() { return Err("GLB 网格预览在取消前意外退出".into()); }
            // 必须读取正在显示的真实 Mesh，而不是覆盖层的控制点或尚未采用的后台候选。
            if reopened_positions(world).is_none_or(|positions| positions == run.author.mesh_before) {
                return Ok(None);
            }
            if !capture(world, run, "standalone-glb-mesh-drag.png")? { return Ok(None); }
            key(world, window, KeyCode::Escape, Key::Escape, None);
            Stage::MeshRestore
        }
        Stage::MeshRestore => {
            let moving = world.resource::<MeshEditState>().moving();
            let positions = reopened_positions(world);
            let animation = world.resource::<super::AnimationEditorState>();
            let session = animation.sessions.get(&run.assets.join(PATH));
            let preview = world.resource::<super::AssetPreviewState>();
            let ready = session.is_some_and(|session| modeling_document_ready(world, session));
            // 验收失败时保留每个恢复条件的状态，区分真实画面、历史和版本凭据。
            run.steps.insert("standalone_glb_mesh_cancel_diagnostic".into(), json!({
                "moving": moving, "visible_mesh_present": positions.is_some(),
                "visible_mesh_restored": positions.as_ref() == Some(&run.author.mesh_before),
                "history_cursor": session.map(|session| session.cursor), "expected_cursor": run.author.mesh_cursor,
                "animation_busy": animation.busy(), "modeling_document_ready": ready,
                "modeling_surface_active": preview.modeling_surface_active,
                "gesture_present": world.resource::<super::super::surface_projection::SurfaceProjection>().showing_gesture(),
                "status": preview.status,
            }));
            if moving || positions.as_ref() != Some(&run.author.mesh_before) || animation.busy()
                || session.is_none_or(|session| session.cursor != run.author.mesh_cursor) || !ready { return Ok(None); }
            run.steps.insert("standalone_glb_mesh_live_preview".into(), json!({
                "visible_mesh_changed":true,"escape_restored_mesh":true,"escape_kept_history":true,
            }));
            move_cursor(world, window, run.author.morph_cursor);
            Stage::MeshRestart
        }
        Stage::MeshRestart => {
            if !cursor_ready(world, window, run.author.morph_cursor) { return Ok(None); }
            key(world, window, KeyCode::KeyG, Key::Character("g".into()), None);
            Stage::MeshMoveAgain
        }
        Stage::MeshMoveAgain => {
            if !world.resource::<MeshEditState>().validation_move_anchored() { return Ok(None); }
            if !cursor_ready(world, window, run.author.morph_cursor + DVec2::new(35.0, 15.0)) { return Ok(None); }
            Stage::MeshConfirm
        }
        Stage::MeshConfirm => {
            if !world.resource::<MeshEditState>().moving() { return Err("GLB 网格移动在确认前意外退出".into()); }
            if reopened_positions(world).is_none_or(|positions| positions == run.author.mesh_before) { return Ok(None); }
            key(world, window, KeyCode::Enter, Key::Enter, None);
            Stage::MeshCommitted
        }
        Stage::MeshCommitted => {
            let animation = world.resource::<super::AnimationEditorState>();
            let Some(session) = animation.sessions.get(&run.assets.join(PATH)) else { return Ok(None); };
            if animation.busy() || session.cursor != run.author.mesh_cursor + 1
                || !modeling_document_ready(world, session) {
                return Ok(None);
            }
            let Some(positions) = reopened_positions(world) else { return Ok(None); };
            if positions == run.author.mesh_before { return Ok(None); }
            run.author.mesh_after = positions;
            if !world.resource::<MeshEditState>().active() { return Err("确认后公共网格工作台意外退出".into()); }
            key_state(world, window, KeyCode::ControlLeft, Key::Control, ButtonState::Pressed);
            key_state(world, window, KeyCode::KeyZ, Key::Character("z".into()), ButtonState::Pressed);
            Stage::MeshReleaseUndo
        }
        Stage::MeshReleaseUndo => {
            key_state(world, window, KeyCode::KeyZ, Key::Character("z".into()), ButtonState::Released);
            key_state(world, window, KeyCode::ControlLeft, Key::Control, ButtonState::Released);
            Stage::MeshUndone
        }
        Stage::MeshUndone => {
            let animation = world.resource::<super::AnimationEditorState>();
            let Some(session) = animation.sessions.get(&run.assets.join(PATH)) else { return Ok(None); };
            let ready = modeling_document_ready(world, session);
            let restored = reopened_positions(world).as_ref() == Some(&run.author.mesh_before);
            run.steps.insert("standalone_glb_mesh_undo_diagnostic".into(), json!({
                "history_cursor": session.cursor, "expected_cursor": run.author.mesh_cursor,
                "animation_busy": animation.busy(), "modeling_document_ready": ready,
                "visible_mesh_restored": restored,
            }));
            if animation.busy() || session.cursor != run.author.mesh_cursor || !ready || !restored {
                return Ok(None);
            }
            key_state(world, window, KeyCode::ControlLeft, Key::Control, ButtonState::Pressed);
            key_state(world, window, KeyCode::KeyY, Key::Character("y".into()), ButtonState::Pressed);
            Stage::MeshReleaseRedo
        }
        Stage::MeshReleaseRedo => {
            key_state(world, window, KeyCode::KeyY, Key::Character("y".into()), ButtonState::Released);
            key_state(world, window, KeyCode::ControlLeft, Key::Control, ButtonState::Released);
            Stage::MeshRedone
        }
        Stage::MeshRedone => {
            let animation = world.resource::<super::AnimationEditorState>();
            let Some(session) = animation.sessions.get(&run.assets.join(PATH)) else { return Ok(None); };
            if animation.busy() || session.cursor != run.author.mesh_cursor + 1
                || !modeling_document_ready(world, session)
            { return Ok(None); }
            if reopened_positions(world).is_none_or(|positions| positions != run.author.mesh_after) { return Ok(None); }
            let state = world.resource::<MeshEditState>();
            if !state.active() { return Err("重做后公共网格工作台意外退出".into()); }
            // 真实选面和工具栏入口进入细分，不能直接注入拓扑结果冒充用户操作。
            key(world, window, KeyCode::KeyA, Key::Character("a".into()), None);
            Stage::MeshTopologyMore { second: false }
        }
        Stage::MeshTopologyMore { second } => {
            if !world.resource::<MeshEditState>().active() { return Err("细分前公共网格工作台意外退出".into()); }
            if world.resource::<MeshEditState>().selected_count() == 0 { return Ok(None); }
            let button = validation_mesh_button(world, None);
            if !click_entity(world, run, window, button) { return Ok(None); }
            Stage::MeshTopologyStart { second }
        }
        Stage::MeshTopologyStart { second } => {
            let button = validation_mesh_button(world, Some(MeshEditAction::Subdivide));
            if !click_entity(world, run, window, button) { return Ok(None); }
            Stage::MeshTopologyPreview { second }
        }
        Stage::MeshTopologyPreview { second } => {
            if !world.resource::<MeshEditState>().moving() { return Ok(None); }
            let Some(positions) = reopened_positions(world) else { return Ok(None); };
            if positions.len() <= run.author.mesh_after.len() { return Ok(None); }
            let animation = world.resource::<super::AnimationEditorState>();
            let Some(session) = animation.sessions.get(&run.assets.join(PATH)) else { return Ok(None); };
            if session.cursor != run.author.mesh_cursor + 1 { return Err("细分预览提前写入了历史".into()); }
            if !second && !capture(world, run, "standalone-glb-mesh-subdivision.png")? { return Ok(None); }
            move_cursor(world, window, run.author.morph_cursor);
            if second {
                run.author.mesh_topology = positions;
                key(world, window, KeyCode::Enter, Key::Enter, None);
                Stage::MeshTopologyCommitted
            } else {
                key(world, window, KeyCode::Escape, Key::Escape, None);
                Stage::MeshTopologyRestore
            }
        }
        Stage::MeshTopologyRestore => {
            let animation = world.resource::<super::AnimationEditorState>();
            let Some(session) = animation.sessions.get(&run.assets.join(PATH)) else { return Ok(None); };
            if animation.busy() || session.cursor != run.author.mesh_cursor + 1
                || world.resource::<MeshEditState>().moving()
                || !modeling_document_ready(world, session)
                || reopened_positions(world).is_none_or(|positions| positions != run.author.mesh_after)
            { return Ok(None); }
            Stage::MeshTopologyMore { second: true }
        }
        Stage::MeshTopologyCommitted => {
            let positions = reopened_positions(world);
            let animation = world.resource::<super::AnimationEditorState>();
            let Some(session) = animation.sessions.get(&run.assets.join(PATH)) else { return Ok(None); };
            let preview = world.resource::<super::AssetPreviewState>();
            let ready = modeling_document_ready(world, session);
            // 记录确认后的真实显示和历史，超时不能把事务失败误报成界面加载缓慢。
            run.steps.insert("standalone_glb_topology_commit_diagnostic".into(), json!({
                "history_cursor": session.cursor, "expected_cursor": run.author.mesh_cursor + 2,
                "animation_busy": animation.busy(), "modeling_document_ready": ready,
                "visible_vertices": positions.as_ref().map(Vec::len),
                "expected_vertices": run.author.mesh_topology.len(),
                "visible_mesh_matches": positions.as_ref() == Some(&run.author.mesh_topology),
                "status": preview.status,
            }));
            if animation.busy() || session.cursor != run.author.mesh_cursor + 2
                || !ready || positions.as_ref() != Some(&run.author.mesh_topology)
            { return Ok(None); }
            if !world.resource::<MeshEditState>().active() { return Err("确认细分后公共网格工作台意外退出".into()); }
            key_state(world, window, KeyCode::ControlLeft, Key::Control, ButtonState::Pressed);
            key_state(world, window, KeyCode::KeyZ, Key::Character("z".into()), ButtonState::Pressed);
            Stage::MeshTopologyReleaseUndo
        }
        Stage::MeshTopologyReleaseUndo => {
            key_state(world, window, KeyCode::KeyZ, Key::Character("z".into()), ButtonState::Released);
            key_state(world, window, KeyCode::ControlLeft, Key::Control, ButtonState::Released);
            Stage::MeshTopologyUndone
        }
        Stage::MeshTopologyUndone => {
            let animation = world.resource::<super::AnimationEditorState>();
            let Some(session) = animation.sessions.get(&run.assets.join(PATH)) else { return Ok(None); };
            if animation.busy() || session.cursor != run.author.mesh_cursor + 1
                || !modeling_document_ready(world, session)
                || reopened_positions(world).is_none_or(|positions| positions != run.author.mesh_after)
            { return Ok(None); }
            key_state(world, window, KeyCode::ControlLeft, Key::Control, ButtonState::Pressed);
            key_state(world, window, KeyCode::KeyY, Key::Character("y".into()), ButtonState::Pressed);
            Stage::MeshTopologyReleaseRedo
        }
        Stage::MeshTopologyReleaseRedo => {
            key_state(world, window, KeyCode::KeyY, Key::Character("y".into()), ButtonState::Released);
            key_state(world, window, KeyCode::ControlLeft, Key::Control, ButtonState::Released);
            Stage::MeshTopologyRedone
        }
        Stage::MeshTopologyRedone => {
            let animation = world.resource::<super::AnimationEditorState>();
            let Some(session) = animation.sessions.get(&run.assets.join(PATH)) else { return Ok(None); };
            if animation.busy() || session.cursor != run.author.mesh_cursor + 2
                || !modeling_document_ready(world, session)
                || reopened_positions(world).is_none_or(|positions| positions != run.author.mesh_topology)
            { return Ok(None); }
            run.steps.insert("standalone_glb_mesh_subdivision".into(), json!({
                "visible_vertices_before":run.author.mesh_after.len(),
                "visible_vertices_after":run.author.mesh_topology.len(),
                "escape_restored_mesh":true,"escape_kept_history":true,"undo_redo_restored":true,
            }));
            Stage::MeshTools(mesh_tools::Step::Open)
        }
        Stage::MeshTools(step) => return mesh_tools::advance(world, run, window, step),
        Stage::Surface(step) => return surface::advance(world, run, window, step),
        Stage::MeshClose => {
            let tab = run.author.tab.ok_or("缺少建模后标签身份")?;
            let mesh = world.resource::<MeshEditState>();
            let sample = json!({
                "phase":"before_release", "click_pressed":run.click.map(|(_, pressed)| pressed),
                "mesh_moving":mesh.moving(), "mesh_releasing":mesh.releasing_mouse(),
                "motion":mesh.validation_motion_status(),
                "mouse_guard_blocked":world.resource::<crate::resources::SceneEditorNumericScrubMouseGuard>().blocked(),
                "status":world.resource::<crate::resources::SceneEditorState>().status,
            });
            let samples = run.steps.entry("standalone_glb_mesh_close_diagnostic").or_insert_with(|| json!([]));
            if let Some(samples) = samples.as_array_mut().filter(|samples| samples.len() < 16)
                && samples.last() != Some(&sample) { samples.push(sample); }
            if !click(world, run, window, |action: &super::AssetPreviewWorkspaceAction| {
                *action == super::AssetPreviewWorkspaceAction::CloseTab(tab)
            }) { return Ok(None); }
            Stage::MeshClosed
        }
        Stage::MeshClosed => {
            if world.resource::<super::AssetPreviewWorkspace>().tabs().any(|entry| Some(entry.id) == run.author.tab) {
                // 保留释放后的实际按钮与输入门状态，区分点击被消费和标签关闭后又被重建。
                let button = super::visible(world, |action: &super::AssetPreviewWorkspaceAction| {
                    *action == super::AssetPreviewWorkspaceAction::CloseTab(run.author.tab.unwrap())
                });
                let mesh = world.resource::<MeshEditState>();
                let editor = world.resource::<crate::resources::SceneEditorState>();
                let sample = json!({
                    "phase":"after_release",
                    "tab": run.author.tab,
                    "expanded": world.resource::<super::AssetPreviewWorkspace>().expanded.as_ref().map(|entry| entry.id),
                    "button": button.map(|entity| format!("{entity:?}")),
                    "interaction": button.and_then(|entity| world.get::<feathrise_editor_ui::UiInteraction>(entity))
                        .map(|interaction| format!("{interaction:?}")),
                    "clicked": button.and_then(|entity| world.get::<feathrise_editor_ui::EditorButtonClick>(entity))
                        .is_some_and(|click| click.is_clicked()),
                    "mouse_guard_blocked": world.resource::<crate::resources::SceneEditorNumericScrubMouseGuard>().blocked(),
                    "text_guard_blocked": world.get_resource::<crate::resources::EditorTextInputGuard>()
                        .is_some_and(|guard| guard.block_shortcuts),
                    "mesh_moving": mesh.moving(), "mesh_releasing": mesh.releasing_mouse(),
                    "motion": mesh.validation_motion_status(),
                    "status": editor.status,
                });
                let samples = run.steps.entry("standalone_glb_mesh_close_diagnostic").or_insert_with(|| json!([]));
                if let Some(samples) = samples.as_array_mut().filter(|samples| samples.len() < 16)
                    && samples.last() != Some(&sample) { samples.push(sample); }
                if run.stage_started.elapsed() > Duration::from_secs(1)
                    && !run.screenshots.contains_key("standalone-glb-mesh-close-wait.png")
                { capture(world, run, "standalone-glb-mesh-close-wait.png")?; }
                return Ok(None);
            }
            if !show_assets(world, run, window) { return Ok(None); }
            Stage::MeshOpen { second: false }
        }
        Stage::MeshOpen { second } => {
            let row = asset_row(world, PATH);
            if !click_entity(world, run, window, row) { return Ok(None); }
            if second { Stage::MeshReopened } else { Stage::MeshOpen { second: true } }
        }
        Stage::MeshReopened => {
            if active_file(world, fixture.path()).is_none_or(|tab| Some(tab) == run.author.tab) {
                // 着色器慢帧可能跨过系统双击间隔，和首次重开一样从真实鼠标点击重试。
                return Ok((run.stage_started.elapsed() > Duration::from_millis(650))
                    .then_some(Stage::MeshOpen { second: false }));
            }
            let Some(positions) = reopened_positions(world) else { return Ok(None); };
            let expected: Vec<[f32; 3]> = serde_json::from_value(run.steps["standalone_glb_mesh_saved"]["disk"]["positions"].clone())
                .map_err(|error| error.to_string())?;
            if positions != expected { return Err("重开后的实际模型顶点与保存的 GLB 不一致".into()); }
            if !capture(world, run, "standalone-glb-mesh-reopened.png")? { return Ok(None); }
            run.steps.get_mut("standalone_glb_mesh_saved").unwrap()["reopened_geometry_matches_disk"] = json!(true);
            Stage::Complete
        }
        Stage::Complete => return Ok(None),
    };
    Ok(Some(next))
}

/// 树根与骨骼使用同一右键菜单。按下冻结目标后再移出菜单，避免布局碰到光标直接触发子菜单。
pub(super) fn tree_menu(world: &mut World, run: &mut Run, window: Entity, row: Entity) -> Result<bool, String> {
    let position = world.get::<UiGlobalTransform>(row).ok_or("独立 GLB 树行缺少窗口坐标")?.translation.as_dvec2();
    if let Some((cursor, 2)) = run.author.pointer.as_mut() {
        let window = world.get::<Window>(window).ok_or("独立 GLB 菜单缺少所属窗口")?;
        *cursor = DVec2::new(f64::from(window.physical_width()) * 0.5, f64::from(window.physical_height().saturating_sub(1)));
    }
    Ok(right_click(world, &mut run.author.pointer, window, position))
}

pub(super) fn active_file(world: &World, path: &str) -> Option<u64> {
    let media = world.resource::<super::AssetPreviewWorkspace>();
    let workspace = world.resource::<PresetWorkspaceState>();
    let tab = media.expanded.as_ref()?;
    (media.active(workspace.active_tab) && tab.path == path).then_some(tab.id)
}

/// 历史先换文档，旧工作网格在重读开始前仍可响应。画面、网格和命令必须属于同一份文档。
pub(super) fn modeling_document_ready(world: &World,
    session: &feathrise_editor_animation_model::resources::Session) -> bool {
    let mesh = world.resource::<MeshEditState>();
    mesh.input_ready() && !mesh.releasing_mouse() && mesh.owns_file_document(session)
        && !world.resource::<super::super::surface_projection::SurfaceProjection>().showing_gesture()
        && world.resource::<super::AssetPreviewState>().modeling_base_document(&session.document).is_some()
}

pub(super) fn panel_pixels(world: &World, entity: Entity) -> Option<[[f32; 2]; 2]> {
    let center = world.get::<UiGlobalTransform>(entity)?.translation;
    let half = world.get::<ComputedNode>(entity)?.size() * 0.5;
    Some([(center - half).to_array(), (center + half).to_array()])
}

fn cube_rows(world: &mut World) -> Option<Vec<String>> {
    let (path, rows) = gltf_tree_validation(world)?;
    (path == PATH && rows.iter().any(|row| row == CUBE) && rows.iter().any(|row| row == ORIGINAL_NODE)).then_some(rows)
}

fn morph_hash(run: &Run) -> Result<&str, String> {
    run.steps.get("standalone_glb_face_morph_saved")
        .and_then(|step| step["disk"]["source_after_sha256"].as_str())
        .ok_or_else(|| "缺少网格建模前的形态键保存摘要".into())
}

/// 键盘启动移动时，窗口和画布都要先采到起点，否则首个落点会被当作拖动起点。
pub(super) fn cursor_ready(world: &mut World, window: Entity, cursor: DVec2) -> bool {
    if canvas_sampled_cursor::<AssetPreviewCanvas>(world, window, cursor) { return true; }
    move_cursor(world, window, cursor.round());
    false
}

/// 移到原画布后发送窗口滚轮事件，建模取景与骨架手柄验收共用同一导航入口。
pub(super) fn zoom_viewport(world: &mut World, window: Entity, y: f32) -> bool {
    let Ok((layout, cursor, interaction)) = world.query_filtered::<
        (&UiGlobalTransform, &RelativeCursorPosition, &UiInteraction), With<AssetPreviewCanvas>>()
        .single(world) else { return false; };
    if !cursor.cursor_over() || *interaction == UiInteraction::None {
        let center = layout.translation.as_dvec2();
        move_cursor(world, window, center);
        return false;
    }
    window_event(world, MouseWheel {
        window, unit: MouseScrollUnit::Line, x: 0.0, y, phase: TouchPhase::Moved,
    });
    true
}

pub(super) fn frame_button(world: &mut World) -> Option<Entity> {
    world.query::<(Entity, &SceneEditorActionButton, &ViewportHost, &ComputedNode, Has<InteractionDisabled>)>()
        .iter(world).find_map(|(entity, action, host, layout, disabled)| {
            (*host == ViewportHost::Asset && action.0 == EditorAction::FrameScene && !layout.is_empty() && !disabled)
                .then_some(entity)
        })
}

/// 出错时同时记录文件、工作网格、视口三方的真实状态，便于区分加载、交接和交互问题。
pub(super) fn diagnostic(world: &World, run: &Run) -> Value {
    let view = world.resource::<AssetPreviewNavigation>();
    let preview = world.resource::<super::AssetPreviewState>();
    let edit = world.resource::<MeshEditState>();
    let session = world.resource::<super::AnimationEditorState>().current();
    json!({
        "camera_distance":camera_distance(world), "measured_distances":run.author.viewport_distances,
        "extent":view.view.extent, "framed":view.framed, "orthographic":view.view.orthographic,
        "restoring":world.resource::<super::AssetPreviewWorkspace>().restore_view,
        "visible":preview.render_visible, "history_start":run.author.mesh_cursor,
        "mesh_cursor":run.author.morph_cursor.to_array(), "nav_captured":view.mouse_captured,
        "buttons":format!("{:?}", world.resource::<ButtonInput<MouseButton>>()),
        "displayed":session.is_some_and(|s| preview.modeling_base_document(&s.document).is_some()),
        "edit_matches":session.is_some_and(|s| edit.owns_file_document(s)),
        "projecting_gesture":world.resource::<super::super::surface_projection::SurfaceProjection>().showing_gesture(),
        "counts":edit.mesh_counts(), "evaluated":edit.evaluated(),
    })
}

fn camera_distance(world: &World) -> Option<f32> {
    let camera = world.resource::<super::AssetPreviewState>().camera?;
    let center = world.resource::<AssetPreviewNavigation>().view.center;
    let distance = world.get::<GlobalTransform>(camera)?.translation().distance(center);
    (distance.is_finite() && distance > 0.0).then_some(distance)
}

fn fixture_primitive(world: &mut World, source: &Path, node: usize) -> Option<Entity> {
    let index = gltf_tree::validation_file_index(world, source)?;
    let mesh = index.scene_mesh_row(node)?;
    let primitive = mesh + 1;
    if index.get(primitive)?.kind != (Kind::Primitive { mesh: 0 }) || index.parent(primitive) != Some(mesh) {
        return None;
    }
    world.query::<(Entity, &gltf_tree::Slot, &Node, &ComputedNode)>().iter(world)
        .find_map(|(entity, slot, node, bounds)| {
            (node.display == Display::Flex && !bounds.is_empty()
                && slot.bound.is_some_and(|(_, raw, ..)| raw == primitive)).then_some(entity)
        })
}

pub(super) fn fixture_model(world: &World, fixture: Fixture) -> Option<(u64, Entity)> {
    let preview = world.resource::<super::AssetPreviewState>();
    if !preview.render_visible || preview.selected_path.as_deref() != Some(fixture.path())
        || !matches!(preview.content, super::AssetPreviewContent::Model { phase: super::AssetPreviewPhase::Ready, .. })
    { return None; }
    let model = preview.model.as_ref()?;
    Some((model.generation, model.scene_nodes.get(&fixture.node())?.entity))
}

fn visible_mesh(world: &World) -> Option<Entity> {
    let (_, node) = fixture_model(world, Fixture::Static)?;
    let mut pending = vec![node];
    // 可见图元可能位于临时双缓冲父节点下；隐藏的基准网格不能冒充当前画面。
    while let Some(entity) = pending.pop() {
        if !world.get::<InheritedVisibility>(entity).is_some_and(|visible| visible.get()) { continue; }
        if world.get::<Mesh3d>(entity).is_some() { return Some(entity); }
        if let Some(children) = world.get::<Children>(entity) { pending.extend(children.iter()); }
    }
    None
}

fn reopened_positions(world: &World) -> Option<Vec<[f32; 3]>> {
    let handle = world.get::<Mesh3d>(visible_mesh(world)?)?;
    let meshes = world.resource::<Assets<Mesh>>();
    match meshes.get(&handle.0)?.attribute(Mesh::ATTRIBUTE_POSITION)? {
        bevy::mesh::VertexAttributeValues::Float32x3(positions) => Some(positions.clone()),
        _ => None,
    }
}

pub(super) fn triangle_cursor(world: &mut World, fixture: Fixture, run: &Run) -> Option<(u64, DVec2)> {
    let (generation, entity) = fixture_model(world, fixture)?;
    let local = if fixture == Fixture::Skinned && !run.skin.after.is_empty() {
        // 蒙皮模型已移动过一个顶点。用保存的基础三角面及夹具原始形态偏移求静置面心。
        let [a, b, c] = run.skin.after.get(..3)? else { return None; };
        (Vec3::from(*a) + Vec3::from(*b) + Vec3::from(*c)) / 3.0 + Vec3::X * (0.1 * 0.5)
    } else {
        // 初始模型的第一张三角面内，远离外边、对角线和新增立方体。
        Vec3::new(0.138, 1.118, 0.0)
    };
    let point = world.get::<GlobalTransform>(entity)?.transform_point(local);
    Some((generation, project_point(world, point)?))
}

pub(crate) fn project_point(world: &mut World, point: Vec3) -> Option<DVec2> {
    let (node, layout) = world.query_filtered::<(&ComputedNode, &UiGlobalTransform), With<AssetPreviewCanvas>>()
        .single(world).ok()?;
    let (size, scale, center) = (node.size(), node.inverse_scale_factor(), layout.translation);
    let (projection, pose) = world.query_filtered::<(&Projection, &GlobalTransform), With<AssetPreviewCamera>>()
        .single(world).ok()?;
    let normalized = ViewProjection::from_projection(projection, pose, size, scale)?.project(point)?;
    (normalized.abs().max_element() < 0.48).then_some((center + normalized * size).as_dvec2())
}

pub(crate) fn offset_x_field(world: &mut World) -> Option<Entity> {
    world.query_filtered::<(Entity, &Children, &ComputedNode), With<MorphAxis>>().iter(world)
        .find_map(|(entity, children, bounds)| {
            (!bounds.is_empty() && children.iter().any(|child| world.get::<Text>(child).is_some_and(|text| text.as_str() == "X")))
                .then_some(entity)
        })
}

fn morph_apply_button(world: &mut World) -> Option<Value> {
    world.query::<(Entity, &MorphAction, &Node, &ComputedNode, Option<&InheritedVisibility>, Has<InteractionDisabled>, Option<&UiInteraction>)>()
        .iter(world).find_map(|(entity, action, node, size, inherited, disabled, interaction)| {
            matches!(action, MorphAction::Apply).then(|| json!({
                "entity":format!("{entity:?}"),"display":format!("{:?}", node.display),"size_px":size.size().to_array(),
                "inherited_visible":inherited.map(|visibility| visibility.get()),"disabled":disabled,
                "interaction":interaction.map(|state| format!("{state:?}")),
            }))
        })
}

fn verify_morph(original: &[u8], disk: &[u8], fixture: Fixture, skin_positions: Option<&[[f32; 3]]>) -> Result<Value, String> {
    let (name, geometry) = match fixture {
        Fixture::Static => (ORIGINAL_NODE, verify_geometry(original, disk)?),
        Fixture::Skinned => ("HeroMesh", super::skin::verify_skin(original, disk,
            skin_positions.ok_or("缺少已保存的蒙皮顶点")?, fixture.weights())?),
    };
    let saved = gltf::Gltf::from_slice(disk).map_err(|error| error.to_string())?;
    let blob = saved.blob.as_deref().ok_or("形态键 GLB 缺少二进制数据块")?;
    let mesh = saved.nodes().nth(fixture.node()).filter(|node| node.name() == Some(name))
        .and_then(|node| node.mesh()).ok_or("形态键 GLB 缺少原网格")?;
    let primitive = mesh.primitives().next().ok_or("形态键 GLB 缺少原图元")?;
    let reader = primitive.reader(|_| Some(blob));
    let mut targets = reader.read_morph_targets();
    let count = fixture.weights().len();
    let deltas: Vec<_> = targets.nth(count - 1).and_then(|(position, _, _)| position)
        .ok_or("实际保存文件没有标准形态键 POSITION")?.collect();
    let delta = [MORPH_X, 0.0, 0.0];
    if targets.next().is_some() || mesh.weights() != Some(fixture.weights()) || deltas.len() != 12
        || deltas[..3] != [delta; 3] || deltas[3..].iter().any(|offset| *offset != [0.0; 3])
    { return Err(format!("形态键未仅移动拾取的第一张三角面：{deltas:?}")); }
    let mut result = json!({"source_after_sha256":geometry["source_after_sha256"],"node":name,
        "targets":count,"offset":delta,"changed_vertices":[0,1,2],"unchanged_vertices":deltas.len() - 3});
    if fixture == Fixture::Skinned { result["skin"] = geometry; }
    Ok(result)
}

fn verify_mesh(original: &[u8], disk: &[u8]) -> Result<Value, String> {
    let baseline = gltf::Gltf::from_slice(original).map_err(|error| error.to_string())?;
    let saved = gltf::Gltf::from_slice(disk).map_err(|error| error.to_string())?;
    let old_blob = baseline.blob.as_deref().ok_or("夹具缺少原始数据")?;
    let new_blob = saved.blob.as_deref().ok_or("保存文件缺少二进制数据")?;
    let original_node = baseline.nodes().next().ok_or("夹具缺少节点")?;
    let node = saved.nodes().find(|node| node.name() == Some(ORIGINAL_NODE)).ok_or("保存后缺少原节点")?;
    let source = original_node.mesh().ok_or("夹具缺少网格")?;
    let mesh = node.mesh().ok_or("保存后缺少网格")?;
    let before = source.primitives().next().ok_or("夹具缺少图元")?;
    let after = mesh.primitives().next().ok_or("保存后缺少图元")?;
    let before = before.reader(|_| Some(old_blob));
    let after_reader = after.reader(|_| Some(new_blob));
    let old: Vec<_> = before.read_positions().ok_or("夹具缺少坐标")?.collect();
    let positions: Vec<_> = after_reader.read_positions().ok_or("保存后缺少坐标")?.collect();
    if old.is_empty() || positions.len() <= old.len() { return Err("细分后的实际顶点没有增加".into()); }
    let delta = Vec3::from(positions[0]) - Vec3::from(old[0]);
    if delta.length() < 0.0001 || old.iter().zip(&positions).any(|(a, b)| {
        (Vec3::from(*b) - Vec3::from(*a) - delta).length() > 0.0001
    }) { return Err("全选面的实际保存位置没有一致移动".into()); }
    let normals = before.read_normals().zip(after_reader.read_normals()).is_some_and(|(a, b)| {
        let a: Vec<_> = a.collect();
        let b: Vec<_> = b.collect();
        a.len() == old.len() && b.len() == positions.len()
            && a.into_iter().zip(b).all(|(a, b)| (Vec3::from(a) - Vec3::from(b)).length() < 0.0001)
    });
    let tangents = before.read_tangents().zip(after_reader.read_tangents()).is_some_and(|(a, b)| {
        let a: Vec<_> = a.collect();
        let b: Vec<_> = b.collect();
        a.len() == old.len() && b.len() == positions.len()
            && a.into_iter().zip(b).all(|(a, b)| (Vec4::from(a) - Vec4::from(b)).length() < 0.0001)
    });
    let attributes = normals && tangents
        && before.read_tex_coords(0).zip(after_reader.read_tex_coords(0)).is_some_and(|(a, b)| {
            let (a, b): (Vec<_>, Vec<_>) = (a.into_f32().collect(), b.into_f32().collect());
            b.len() == positions.len() && b.starts_with(&a) && b.iter().flatten().all(|value| value.is_finite())
        })
        && before.read_colors(0).zip(after_reader.read_colors(0)).is_some_and(|(a, b)| {
            let (a, b): (Vec<_>, Vec<_>) = (a.into_rgba_f32().collect(), b.into_rgba_f32().collect());
            // 原 U8 颜色可能转成浮点：gltf 读取器用 f32 倒数相乘，写回用高精度除法，允许一次浮点舍入差。
            b.len() == positions.len() && a.iter().zip(&b).all(|(old, new)| {
                (Vec4::from(*old) - Vec4::from(*new)).abs().max_element() <= f32::EPSILON
            }) && b.iter().flatten().all(|value| value.is_finite())
        })
        && after_reader.read_indices().is_some_and(|indices| {
            let indices: Vec<_> = indices.into_u32().collect();
            indices.len() > old.len() && indices.iter().all(|&index| (index as usize) < positions.len())
        })
        && after.material().double_sided() && after.material().index() == Some(0);
    let mut targets = after_reader.read_morph_targets();
    let morph: Vec<_> = targets.next().and_then(|(position, _, _)| position)
        .ok_or("建模后缺少既有形态键")?.collect();
    if !attributes || node.transform().matrix() != original_node.transform().matrix()
        || mesh.weights() != Some(&[0.0]) || targets.next().is_some()
        || morph.len() != positions.len() || morph[..3] != [[MORPH_X, 0.0, 0.0]; 3]
        || morph[3..old.len()].iter().any(|offset| *offset != [0.0; 3])
        || morph[old.len()..].iter().any(|offset| !offset[0].is_finite()
            || !(0.0..=MORPH_X).contains(&offset[0]) || offset[1..] != [0.0, 0.0])
        || !saved.nodes().any(|node| node.name() == Some(CUBE))
    { return Err("网格建模未保留原生属性、形态键或其他节点".into()); }
    // 本夹具的每个新增顶点都是原三角边的中点；从落盘三角反查其两端，连同 UV、颜色和形态偏移一起核验。
    let indices: Vec<_> = after_reader.read_indices().ok_or("细分后缺少索引")?.into_u32().collect();
    let uv: Vec<_> = after_reader.read_tex_coords(0).ok_or("细分后缺少 UV")?.into_f32().collect();
    let colors: Vec<_> = after_reader.read_colors(0).ok_or("细分后缺少颜色")?.into_rgba_f32().collect();
    for vertex in old.len()..positions.len() {
        let neighbors: HashSet<_> = indices.chunks_exact(3).filter(|face| face.contains(&(vertex as u32)))
            .flat_map(|face| face.iter().copied()).filter(|index| (*index as usize) < old.len()).collect();
        if neighbors.len() != 2 { return Err("细分顶点没有连接原三角边的两个端点".into()); }
        let mut ends = neighbors.into_iter().map(|index| index as usize);
        let (a, b) = (ends.next().unwrap(), ends.next().unwrap());
        if (Vec3::from(positions[vertex]) - (Vec3::from(positions[a]) + Vec3::from(positions[b])) * 0.5).length() > 1e-6
            || (Vec2::from(uv[vertex]) - (Vec2::from(uv[a]) + Vec2::from(uv[b])) * 0.5).length() > 1e-6
            || (Vec4::from(colors[vertex]) - (Vec4::from(colors[a]) + Vec4::from(colors[b])) * 0.5).length() > 1e-6
            || (Vec3::from(morph[vertex]) - (Vec3::from(morph[a]) + Vec3::from(morph[b])) * 0.5).length() > 1e-6
        { return Err("细分顶点的位置、UV、颜色或形态偏移与原边插值不一致".into()); }
    }
    Ok(json!({"source_after_sha256":sha256(disk),"positions":positions,
        "delta":delta.to_array(),"preserved":["NORMAL","TANGENT","TEXCOORD_0","COLOR_0","material","morph"]}))
}

fn verify_geometry(original: &[u8], disk: &[u8]) -> Result<Value, String> {
    let baseline = gltf::Gltf::from_slice(original).map_err(|error| error.to_string())?;
    let saved = gltf::Gltf::from_slice(disk).map_err(|error| error.to_string())?;
    let baseline_blob = baseline.blob.as_deref().ok_or("原 GLB 丢失二进制数据块")?;
    let saved_blob = saved.blob.as_deref().ok_or("已保存 GLB 丢失二进制数据块")?;
    let scene = saved.scenes().next().ok_or("保存后缺少 Scene0")?;
    let baseline_node = baseline.scenes().next().and_then(|scene| scene.nodes().next()).ok_or("夹具缺少原网格节点")?;
    let origin = scene.nodes().find(|node| node.name() == Some(ORIGINAL_NODE)).ok_or("保存后缺少原网格节点")?;
    let cube = scene.nodes().find(|node| node.name() == Some(CUBE)).ok_or("立方体没有进入 Scene0 根节点")?;
    let baseline_mesh = baseline_node.mesh().ok_or("夹具缺少原网格")?;
    let origin_mesh = origin.mesh().ok_or("保存后原节点缺少网格")?;
    let baseline_primitive = baseline_mesh.primitives().next().ok_or("夹具缺少原图元")?;
    let origin_primitive = origin_mesh.primitives().next().ok_or("保存后缺少原图元")?;
    let baseline_positions = baseline_primitive.reader(|_| Some(baseline_blob)).read_positions().ok_or("夹具缺少原坐标")?;
    let origin_positions = origin_primitive.reader(|_| Some(saved_blob)).read_positions().ok_or("保存后原图元缺少坐标")?;
    let before = baseline_primitive.reader(|_| Some(baseline_blob));
    let after = origin_primitive.reader(|_| Some(saved_blob));
    // 位置之外的原生属性和材质也必须逐项检查，不能仅凭文件成功加载判定无损。
    let attributes_preserved = before.read_normals().zip(after.read_normals()).is_some_and(|(a, b)| a.eq(b))
        && before.read_tangents().zip(after.read_tangents()).is_some_and(|(a, b)| a.eq(b))
        && before.read_tex_coords(0).zip(after.read_tex_coords(0)).is_some_and(|(a, b)| a.into_f32().eq(b.into_f32()))
        && before.read_colors(0).zip(after.read_colors(0)).is_some_and(|(a, b)| a.into_rgba_f32().eq(b.into_rgba_f32()))
        && baseline_primitive.material().index() == origin_primitive.material().index()
        && baseline_primitive.material().double_sided() == origin_primitive.material().double_sided();
    if original == disk || scene.nodes().count() != 2 || baseline_node.index() != origin.index()
        || baseline_node.transform().matrix() != origin.transform().matrix()
        || !baseline_positions.eq(origin_positions) || !attributes_preserved
    {
        return Err("保存立方体时改变了原节点、变换或原网格".into());
    }
    let mesh = cube.mesh().filter(|mesh| mesh.name() == Some(CUBE)).ok_or("保存后立方体没有同名标准网格")?;
    let primitive = mesh.primitives().next().ok_or("保存后立方体没有图元")?;
    let reader = primitive.reader(|_| Some(saved_blob));
    let positions: Vec<_> = reader.read_positions().ok_or("保存后立方体没有 POSITION")?.collect();
    let corners: HashSet<_> = positions.iter().map(|point| point.map(f32::to_bits)).collect();
    let count = reader.read_indices().map_or(positions.len(), |indices| indices.into_u32().count());
    if mesh.primitives().count() != 1 || primitive.mode() != gltf::mesh::Mode::Triangles || corners.len() != 8 || count != 36 {
        return Err("保存后立方体没有八个角和十二个三角面".into());
    }
    Ok(json!({
        "source_before_sha256":sha256(original),
        "source_after_sha256":sha256(disk),
        "node":CUBE,"original_node":ORIGINAL_NODE,"original_geometry_preserved":true,
        "original_attributes_preserved":["NORMAL","TANGENT","TEXCOORD_0","COLOR_0","material"],
        "scene_index":scene.index(),"corners":corners.len(),"triangles":count / 3,
    }))
}
