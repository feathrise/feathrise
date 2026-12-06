//! 独立 GLB 的网格与形态键真实编辑、保存回执和模型重载证据。

use super::{ProjectBrowserView, Run, asset_paths, asset_row, capture, click, click_entity, evidence::sha256, gltf_tree, gltf_tree_validation, key, move_cursor, open_directory, project_paths, visible, window_event};
use super::super::{AssetPreviewNavigation, morph_author::{Action as MorphAction, Axis as MorphAxis, Tool as MorphTool},
    types::{AssetPreviewCamera, AssetPreviewCanvas, AssetPreviewNavigationButton, AssetPreviewZoomText}};
use crate::{
    authoring::mesh_edit::MeshElementKind,
    components::SceneEditorActionButton,
    standalone::validation_fixture::key_state,
    types::EditorAction,
    ui::{
        file_manager_validation::{pointer_click, right_click},
        gltf_browser::content::Kind,
        scene_context_menu::{SceneMenuAction, scene_menu_panels_for_validation, visible_action_for_validation},
        sidebars::{EditorNavigatorTab, EditorSidebarTab, SceneEditorSidebarState, SceneEditorSidebarTabButton},
        vegetation_preset_editor::VegetationPresetEditorState,
    },
    viewport::components::ViewportHost,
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

pub(super) const PATH: &str = "roles/nested/z-author.glb";
const CUBE: &str = "立方体";
const ORIGINAL_NODE: &str = "StaticMesh";
const MORPH_X: f32 = 0.25;
const MORPH_SCREENSHOT: &str = "standalone-glb-morph-face.png";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Edit { Cuboid, Morph }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Stage {
    Assets,
    Roles,
    Nested,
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
    ReloadedMorph,
    Complete,
}

pub(super) struct Witness {
    original: Vec<u8>,
    pointer: Option<(DVec2, u8)>,
    tab: Option<u64>,
    viewport_distances: [f32; 2],
    rows: Vec<String>,
    readback: Option<Task<Result<Value, String>>>,
    disk: Option<Value>,
    morph_generation: u64,
    morph_cursor: DVec2,
}

impl Witness {
    pub(super) fn new(original: Vec<u8>) -> Self {
        Self { original, pointer: None, tab: None, viewport_distances: [0.0; 2], rows: Vec::new(), readback: None, disk: None,
            morph_generation: 0, morph_cursor: DVec2::ZERO }
    }
}

pub(super) fn advance(
    world: &mut World, run: &mut Run, window: Entity, stage: Stage,
) -> Result<Option<Stage>, String> {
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
                ("", "roles", Stage::Nested)
            } else {
                ("roles", "roles/nested", Stage::OpenFile { reopened: false, second: false })
            };
            let ready = asset_paths(world, folder).is_some();
            if !open_directory(world, run, window, ProjectBrowserView::Assets, path, ready)? { return Ok(None); }
            next
        }
        Stage::OpenFile { reopened: false, second: true } => {
            if active_file(world).is_some() { return Err("固定栏单击文件后提前打开了中央标签".into()); }
            key(world, window, KeyCode::Enter, Key::Enter, None);
            Stage::View { reopened: false }
        }
        Stage::OpenFile { reopened, second } => {
            let row = asset_row(world, PATH);
            if !click_entity(world, run, window, row) { return Ok(None); }
            if second { Stage::View { reopened } } else { Stage::OpenFile { reopened, second: true } }
        }
        Stage::View { reopened } => {
            let Some(tab) = active_file(world) else {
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
            let Ok((layout, cursor, interaction)) = world.query_filtered::<
                (&UiGlobalTransform, &RelativeCursorPosition, &UiInteraction), With<AssetPreviewCanvas>>()
                .single(world) else { return Ok(None); };
            if !cursor.cursor_over() || *interaction == UiInteraction::None {
                let center = layout.translation.as_dvec2();
                move_cursor(world, window, center);
                return Ok(None);
            }
            let Some(distance) = camera_distance(world) else { return Ok(None); };
            run.author.viewport_distances[0] = distance;
            // 用一档窗口消息触发公共导航，再读实际渲染相机的位置。
            window_event(world, MouseWheel {
                window, unit: MouseScrollUnit::Line, x: 0.0, y: 1.0, phase: TouchPhase::Moved,
            });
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
            let position = world.get::<UiGlobalTransform>(root).ok_or("独立 GLB 根缺少窗口坐标")?.translation.as_dvec2();
            if let Some((cursor, 2)) = run.author.pointer.as_mut() {
                // 右键按下已冻结树根和菜单锚点。释放前移出菜单，避免菜单布局碰到停留光标而直接触发悬停。
                let window = world.get::<Window>(window).ok_or("独立 GLB 菜单缺少所属窗口")?;
                *cursor = DVec2::new(f64::from(window.physical_width()) * 0.5, f64::from(window.physical_height().saturating_sub(1)));
            }
            if !right_click(world, &mut run.author.pointer, window, position) { return Ok(None); }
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
            let actions = [SceneMenuAction::NewSourceGlbAnimation, SceneMenuAction::NewGlbCuboid, SceneMenuAction::NewGlbPlane];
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
            let source = run.assets.join(PATH);
            let animation = world.resource::<super::AnimationEditorState>();
            let Some(session) = animation.sessions.get(&source).filter(|session| !animation.busy()
                && session.dirty() && session.document.has_structure_draft()) else { return Ok(None); };
            if edit == Edit::Morph && session.document.morph_weights(0) != Some(&[0.0]) { return Ok(None); }
            if edit == Edit::Cuboid {
                let Some(rows) = cube_rows(world) else { return Ok(None); };
                run.author.rows = rows;
            }
            if run.author.readback.is_none() {
                // 形态键在立方体重开后开始，写盘前须保留上一笔已保存文件的内容。
                let before = match edit {
                    Edit::Cuboid => sha256(&run.author.original),
                    Edit::Morph => cuboid_hash(run)?.to_owned(),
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
            let source = run.assets.join(PATH);
            let animation = world.resource::<super::AnimationEditorState>();
            let Some((_, receipt)) = animation.project_save_receipt.as_ref().filter(|(path, _)| *path == source)
            else { return Ok(None); };
            receipt.as_ref().map_err(Clone::clone)?;
            if animation.busy() || animation.sessions.get(&source).is_none_or(|session| session.dirty()) {
                return Ok(None);
            }
            if run.author.readback.is_none() && run.author.disk.is_none() {
                let original = run.author.original.clone();
                run.author.readback = Some(IoTaskPool::get().spawn(async move {
                    let disk = fs::read(source).map_err(|error| error.to_string())?;
                    match edit {
                        Edit::Cuboid => verify_geometry(&original, &disk),
                        Edit::Morph => verify_morph(&original, &disk),
                    }
                }));
            }
            if let Some(task) = run.author.readback.as_mut() {
                let Some(result) = check_ready(task) else { return Ok(None); };
                run.author.disk = Some(result?);
                run.author.readback = None;
            }
            if edit == Edit::Cuboid {
                if cube_rows(world).is_none() { return Ok(None); }
                Stage::CloseFile
            } else {
                Stage::ReloadedMorph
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
            if !world.resource::<SceneEditorSidebarState>().assets_browser_visible()
                && !click(world, run, window, |button: &SceneEditorSidebarTabButton| {
                    button.0 == EditorSidebarTab::Navigator(EditorNavigatorTab::Assets)
                })
            { return Ok(None); }
            Stage::OpenFile { reopened: true, second: false }
        }
        Stage::SelectPrimitive => {
            let row = fixture_primitive(world, &run.assets.join(PATH));
            if !click_entity(world, run, window, row) { return Ok(None); }
            Stage::StartMorph
        }
        Stage::StartMorph => {
            if !click(world, run, window, |action: &MorphAction| matches!(action, MorphAction::Start)) { return Ok(None); }
            Stage::FaceMode
        }
        Stage::FaceMode => {
            if !click(world, run, window, |action: &MorphAction| matches!(action, MorphAction::Kind(MeshElementKind::Face))) {
                return Ok(None);
            }
            Stage::PickFace
        }
        Stage::PickFace => {
            let Some((generation, cursor)) = triangle_cursor(world) else { return Ok(None); };
            let cursor = run.author.pointer.map_or(cursor, |(position, _)| position);
            if matches!(run.author.pointer, Some((_, 2))) {
                let canvas = world.query_filtered::<(&RelativeCursorPosition, &UiInteraction), With<AssetPreviewCanvas>>()
                    .single(world).ok();
                run.steps.insert("standalone_glb_face_pick".into(), json!({
                    "cursor_px":cursor.to_array(),"generation":generation,
                    "canvas_cursor_over":canvas.map(|(cursor, _)| cursor.cursor_over),
                    "canvas_normalized":canvas.and_then(|(cursor, _)| cursor.normalized.map(|point| point.to_array())),
                    "canvas_interaction":canvas.map(|(_, interaction)| format!("{interaction:?}")),
                    "face_selected":world.resource::<MorphTool>().validation_hit(),
                }));
            }
            if !pointer_click(world, &mut run.author.pointer, window, cursor, MouseButton::Left) { return Ok(None); }
            run.author.morph_generation = generation;
            run.author.morph_cursor = cursor;
            Stage::EditOffset
        }
        Stage::EditOffset => {
            if !world.resource::<MorphTool>().validation_hit() {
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
            run.steps.insert("standalone_glb_face_morph_input".into(), json!({
                "field":format!("{field:?}"),"buffer":input.buffer,"editing":input.editing,"expected":MORPH_X,
            }));
            // 校验真实精确输入是否覆盖原零值，再发送 Enter，避免把未接受的缓冲当作业务偏移。
            if !input.editing || input.buffer.parse::<f32>().ok() != Some(MORPH_X) { return Ok(None); }
            key(world, window, KeyCode::Enter, Key::Enter, None);
            Stage::ApplyMorph(field)
        }
        Stage::ApplyMorph(field) => {
            let apply = visible(world, |action: &MorphAction| matches!(action, MorphAction::Apply));
            let step = "standalone_glb_face_morph_apply";
            if run.click.is_none() {
                let offset = world.get::<NumericInputValue>(field).and_then(|value| value.0.as_f32());
                let active_input = world.resource::<ActiveNumericInput>().entity;
                let face_selected = world.resource::<MorphTool>().validation_hit();
                let button = morph_apply_button(world);
                let mut screenshot = run.screenshots.contains_key(MORPH_SCREENSHOT);
                let evidence = json!({
                    "button":button,"apply_clickable":apply.is_some(),"face_selected":face_selected,
                    "offset_x":offset,"offset_confirmed":offset == Some(MORPH_X),
                    "active_numeric_input":active_input.map(|entity| format!("{entity:?}")),
                    "screenshot_pending":run.capture.is_some(),"screenshot_received":screenshot,
                });
                run.steps.insert(step.into(), evidence);
                if !screenshot && active_input != Some(field) {
                    // 点击前移动光标也占一帧，已取得的截图回执要保留到真实鼠标点击完成。
                    screenshot = capture(world, run, MORPH_SCREENSHOT)?;
                    if let Some(proof) = run.steps.get_mut(step) {
                        proof["screenshot_pending"] = json!(run.capture.is_some());
                        proof["screenshot_received"] = json!(screenshot);
                    }
                }
                if offset != Some(MORPH_X) || apply.is_none() || !face_selected || !screenshot {
                    return Ok(None);
                }
            }
            let clicked = click_entity(world, run, window, apply);
            if let Some(proof) = run.steps.get_mut(step) {
                proof["button"] = json!(morph_apply_button(world));
                proof["click_pending"] = json!(run.click.map(|(entity, pressed)| json!({
                    "entity":format!("{entity:?}"),"pressed":pressed,
                })));
                proof["click_completed"] = json!(clicked);
            }
            if !clicked { return Ok(None); }
            Stage::Draft(Edit::Morph)
        }
        Stage::ReloadedMorph => {
            if active_file(world).is_none() { return Ok(None); }
            let Some((generation, entity)) = fixture_model(world) else { return Ok(None); };
            if generation == run.author.morph_generation { return Ok(None); }
            let Some(weights) = world.get::<MorphWeights>(entity) else { return Ok(None); };
            if weights.weights() != [0.0] { return Err("刚添加的形态键改变了模型的默认权重".into()); }
            let disk = run.author.disk.take().ok_or("缺少实际形态键落盘证据")?;
            let before = cuboid_hash(run)?.to_owned();
            run.steps.insert("standalone_glb_face_morph_saved".into(), json!({
                "path":PATH,"source_before_sha256":before,"source_untouched_before_save":true,
                "save_receipt":{"Ok":null},"face_click_px":run.author.morph_cursor.to_array(),
                "model_generation":[run.author.morph_generation,generation],"reloaded_weights":weights.weights(),"disk":disk,
            }));
            Stage::Complete
        }
        Stage::Complete => return Ok(None),
    };
    Ok(Some(next))
}

fn active_file(world: &World) -> Option<u64> {
    let media = world.resource::<super::AssetPreviewWorkspace>();
    let workspace = world.resource::<VegetationPresetEditorState>();
    let tab = media.expanded.as_ref()?;
    (media.active(workspace.active_tab) && tab.path == PATH).then_some(tab.id)
}

fn panel_pixels(world: &World, entity: Entity) -> Option<[[f32; 2]; 2]> {
    let center = world.get::<UiGlobalTransform>(entity)?.translation;
    let half = world.get::<ComputedNode>(entity)?.size() * 0.5;
    Some([(center - half).to_array(), (center + half).to_array()])
}

fn cube_rows(world: &mut World) -> Option<Vec<String>> {
    let (path, rows) = gltf_tree_validation(world)?;
    (path == PATH && rows.iter().any(|row| row == CUBE) && rows.iter().any(|row| row == ORIGINAL_NODE)).then_some(rows)
}

fn cuboid_hash(run: &Run) -> Result<&str, String> {
    run.steps.get("standalone_glb_cuboid_saved").and_then(|step| step["disk"]["source_after_sha256"].as_str())
        .ok_or_else(|| "缺少形态键编辑前的 GLB 摘要".into())
}

fn frame_button(world: &mut World) -> Option<Entity> {
    world.query::<(Entity, &SceneEditorActionButton, &ViewportHost, &ComputedNode, Has<InteractionDisabled>)>()
        .iter(world).find_map(|(entity, action, host, layout, disabled)| {
            (*host == ViewportHost::Asset && action.0 == EditorAction::FrameScene && !layout.is_empty() && !disabled)
                .then_some(entity)
        })
}

fn camera_distance(world: &World) -> Option<f32> {
    let camera = world.resource::<super::AssetPreviewState>().camera?;
    let center = world.resource::<AssetPreviewNavigation>().view.center;
    let distance = world.get::<GlobalTransform>(camera)?.translation().distance(center);
    (distance.is_finite() && distance > 0.0).then_some(distance)
}

fn fixture_primitive(world: &mut World, source: &Path) -> Option<Entity> {
    let index = gltf_tree::validation_file_index(world, source)?;
    let mesh = index.scene_mesh_row(0)?;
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

fn fixture_model(world: &World) -> Option<(u64, Entity)> {
    let preview = world.resource::<super::AssetPreviewState>();
    if !preview.render_visible || preview.selected_path.as_deref() != Some(PATH)
        || !matches!(preview.content, super::AssetPreviewContent::Model { phase: super::AssetPreviewPhase::Ready, .. })
    { return None; }
    let model = preview.model.as_ref()?;
    Some((model.generation, model.scene_nodes.get(&0)?.entity))
}

fn triangle_cursor(world: &mut World) -> Option<(u64, DVec2)> {
    let (generation, entity) = fixture_model(world)?;
    // StaticMesh 第一张三角面的内部，远离两条外边和共用对角线，也在新增立方体上方。
    let point = world.get::<GlobalTransform>(entity)?.transform_point(Vec3::new(0.138, 1.118, 0.0));
    let (node, layout) = world.query_filtered::<(&ComputedNode, &UiGlobalTransform), With<AssetPreviewCanvas>>()
        .single(world).ok()?;
    let (size, scale, center) = (node.size(), node.inverse_scale_factor(), layout.translation);
    let (projection, pose) = world.query_filtered::<(&Projection, &GlobalTransform), With<AssetPreviewCamera>>()
        .single(world).ok()?;
    let normalized = ViewProjection::from_projection(projection, pose, size, scale)?.project(point)?;
    (normalized.abs().max_element() < 0.48).then_some((generation, (center + normalized * size).as_dvec2()))
}

fn offset_x_field(world: &mut World) -> Option<Entity> {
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

fn verify_morph(original: &[u8], disk: &[u8]) -> Result<Value, String> {
    let geometry = verify_geometry(original, disk)?;
    let saved = gltf::Gltf::from_slice(disk).map_err(|error| error.to_string())?;
    let blob = saved.blob.as_deref().ok_or("形态键 GLB 缺少二进制数据块")?;
    let mesh = saved.nodes().next().filter(|node| node.name() == Some(ORIGINAL_NODE))
        .and_then(|node| node.mesh()).ok_or("形态键 GLB 缺少原网格")?;
    let primitive = mesh.primitives().next().ok_or("形态键 GLB 缺少原图元")?;
    let reader = primitive.reader(|_| Some(blob));
    let mut targets = reader.read_morph_targets();
    let deltas: Vec<_> = targets.next().and_then(|(position, _, _)| position)
        .ok_or("实际保存文件没有标准形态键 POSITION")?.collect();
    let delta = [MORPH_X, 0.0, 0.0];
    if targets.next().is_some() || mesh.weights() != Some(&[0.0]) || deltas.len() != 12
        || deltas[..3] != [delta; 3] || deltas[3..].iter().any(|offset| *offset != [0.0; 3])
    { return Err(format!("形态键未仅移动拾取的第一张三角面：{deltas:?}")); }
    Ok(json!({"source_after_sha256":geometry["source_after_sha256"],"node":ORIGINAL_NODE,
        "targets":1,"offset":delta,"changed_vertices":[0,1,2],"unchanged_vertices":deltas.len() - 3}))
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
    if original == disk || scene.nodes().count() != 2 || baseline_node.index() != origin.index()
        || baseline_node.transform().matrix() != origin.transform().matrix()
        || !baseline_positions.eq(origin_positions)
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
        "scene_index":scene.index(),"corners":corners.len(),"triangles":count / 3,
    }))
}
