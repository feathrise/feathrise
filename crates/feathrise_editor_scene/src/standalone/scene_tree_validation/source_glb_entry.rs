//! 在独占场景中经真实树菜单验证源 GLB 打开、场景保存门及模型标签重开。

use super::{
    chosen_glb, click_control, native_mesh, open_scene_tree, source_mesh_entry, ui_visible,
    pointer_click, request_screenshot, right_click_tree, row_name, scene_row,
};
use crate::standalone::validation_fixture::window_event;
use crate::{
    authoring::EditorAuthoringSession,
    resources::SceneEditorState,
    ui::{
        asset_preview::{AnimationEditorState, AssetPreviewState, AssetPreviewWorkspace, gltf_tree, rigging_validation},
        scene_context_menu::{SceneMenuAction, visible_action_for_validation},
        vegetation_preset_editor::VegetationPresetEditorState,
    },
};
use bevy::{
    input::{ButtonState, mouse::{MouseButtonInput, MouseMotion, MouseScrollUnit, MouseWheel}, touch::TouchPhase},
    math::DVec2, prelude::*,
};
use feathrise_editor_animation_model::{
    media::{AssetPreviewContent, AssetPreviewNavigation, AssetPreviewPhase},
    request::{GlbContentDropTarget, GlbTreeSelection},
};
use feathrise_editor_core::{PresetWorkspaceTab, viewport::{EditorView, ShadingMode, ViewportView}};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug)]
enum Phase {
    DirtyMenu(u8), DirtyAction(u8), DirtyBlocked, AwaitSave,
    SavedMenu(bool, u8), SavedAction(bool, u8), Model(bool, u8),
    Solid(u8), Select, Navigate(u8, ViewportView), Side(u8), Scroll(u8, f32), Zoom, Zoomed(f32), Capture, SceneTab(u8), ModelTab(u8),
    Screenshot(bool), FileRoot(u8), More(bool, u8), Close(bool, u8), Closed(bool), Complete,
}

#[derive(Resource)]
struct Run {
    phase: Phase,
    id: String,
    path: String,
    startup: Value,
    before_save: u64,
    first_tab: Option<u64>,
    current_tab: Option<u64>,
    model: Option<(Entity, u64)>,
    click: Option<(DVec2, u8)>,
    free: Option<(ViewportView, Mat4)>,
    side: Option<(ViewportView, Mat4)>,
}

pub(super) fn begin(world: &mut World, startup: Value) -> Result<(), String> {
    let record = chosen_glb::record(world).ok_or("源 GLB 入口验收缺少刚添加的夹具引用")?;
    let (id, path) = (record.id.clone(), record.asset_path.clone());
    let session = world.resource::<EditorAuthoringSession>();
    if !world.resource::<SceneEditorState>().dirty || session.saving {
        return Err("源 GLB 入口验收必须先由真实场景操作生成待保存修改".into());
    }
    let before_save = session.successful_save_sequence;
    world.insert_resource(Run { phase: Phase::DirtyMenu(0), id, path, startup,
        before_save, first_tab: None, current_tab: None, model: None, click: None, free: None, side: None });
    Ok(())
}

/// 首次点击发生在真实新增摆放之后，不能伪造脏标记或直接派发菜单动作。
pub(super) fn advance_dirty(world: &mut World) -> Result<Option<Value>, String> {
    world.resource_scope(|world, mut run: Mut<Run>| {
        run.phase = match run.phase {
            Phase::DirtyMenu(frame) => match open_menu(world, &run.id, frame)? {
                Some(frame) => Phase::DirtyMenu(frame), None => Phase::DirtyAction(0),
            },
            Phase::DirtyAction(3) => Phase::DirtyBlocked,
            Phase::DirtyAction(frame) => match choose_action(world, frame)? {
                Some(frame) => Phase::DirtyAction(frame), None => Phase::DirtyBlocked,
            },
            Phase::DirtyBlocked => {
                if world.resource::<AssetPreviewWorkspace>().active(
                    world.resource::<VegetationPresetEditorState>().active_tab)
                {
                    return Err("场景未保存时不应切入独立 GLB 工作台".into());
                }
                let editor = world.resource::<SceneEditorState>();
                if !editor.dirty || !editor.status.contains("请先保存场景") { return Ok(None); }
                run.phase = Phase::AwaitSave;
                let mut proof = run.startup.clone();
                proof["source_glb_entry"] = json!({"dirty_blocked": true});
                return Ok(Some(json!({"startup": proof})));
            }
            _ => return Err("源 GLB 脏场景验收阶段错误".into()),
        };
        Ok(None)
    })
}

/// 由父夹具点击原保存按钮并确认成功回执后，才允许继续相同来源的入口验证。
pub(super) fn advance_saved(world: &mut World) -> Result<Option<Value>, String> {
    world.resource_scope(|world, mut run: Mut<Run>| {
        run.phase = match run.phase {
            Phase::AwaitSave => {
                let editor = world.resource::<SceneEditorState>();
                let session = world.resource::<EditorAuthoringSession>();
                if editor.dirty || editor.save_requested || session.saving
                    || session.successful_save_sequence == run.before_save
                { return Ok(None); }
                Phase::SavedMenu(false, 0)
            }
            Phase::SavedMenu(reopen, frame) => match open_menu(world, &run.id, frame)? {
                Some(frame) => Phase::SavedMenu(reopen, frame), None => Phase::SavedAction(reopen, 0),
            },
            Phase::SavedAction(reopen, 3) => Phase::Model(reopen, 0),
            Phase::SavedAction(reopen, frame) => match choose_action(world, frame)? {
                Some(frame) => Phase::SavedAction(reopen, frame), None => Phase::Model(reopen, 0),
            },
            Phase::Model(reopen, stable) => {
                let media = world.resource::<AssetPreviewWorkspace>();
                let tab = media.expanded.as_ref().filter(|tab| media.central_active && tab.path == run.path)
                    .map(|tab| tab.id);
                let preview = world.resource::<AssetPreviewState>();
                let selected_tab = preview.selected_tab;
                let ready = tab.is_some() && preview.selected_path.as_deref() == Some(run.path.as_str())
                    && preview.render_visible && matches!(preview.content,
                        AssetPreviewContent::Model { phase: AssetPreviewPhase::Ready, .. });
                let returning = !reopen && run.free.is_some();
                if returning && tab.is_some() {
                    verify_model(preview, run.model)?;
                }
                if !ready || media.restore_view {
                    if returning && stable > 0 { return Err("源 GLB 已重新显示又退出了可见状态".into()); }
                    return Ok(None);
                }
                let tab = tab.unwrap();
                if returning && let Some((before, pose)) = run.side.or(run.free) {
                    // 首个可见帧即检查导航，变换传播后连续检查实际相机，防止末帧恢复掩盖中途跳变。
                    let after = world.resource::<AssetPreviewNavigation>().view;
                    if run.first_tab != Some(tab) || selected_tab != Some(tab)
                        || before != after || stable > 0 && !pose.abs_diff_eq(model_view(world)?.1, 1e-5)
                    { return Err(format!("切回源 GLB 第 {stable} 帧视角改变，切出前 {before:?}，返回后 {after:?}")); }
                }
                if reopen && run.first_tab == Some(tab) {
                    return Err("关闭后重开应创建新的 GLB 标签身份".into());
                }
                if stable < 8 { Phase::Model(reopen, stable + 1) } else {
                    if returning && !matches!(crate::ui::scene_source_glb::source_position_field_for_validation(world), Some((_, "源 GLB"))) {
                        return Err("切回 GLB 后丢失了选中节点的变换属性".into());
                    }
                    let animation = world.resource::<AnimationEditorState>();
                    if animation.timeline_shown() || animation.editing_animation() || animation.directory_pick.is_some()
                        || feathrise_editor_animation::timeline_dock_probe(world).is_some()
                    {
                        return Err("普通 GLB 建模入口不应自动进入动画或显示时间轴".into());
                    }
                    let screenshot = if reopen {
                        "scene-tree-source-glb-reopen.png"
                    } else if run.side.is_some() {
                        "scene-tree-source-glb-side-return.png"
                    } else if run.free.is_some() {
                        "scene-tree-source-glb-free-return.png"
                    } else {
                        run.first_tab = Some(tab);
                        "scene-tree-source-glb-open.png"
                    };
                    run.current_tab = Some(tab);
                    request_screenshot(world, screenshot)?;
                    Phase::Screenshot(reopen)
                }
            }
            Phase::Screenshot(reopen) => {
                if !native_mesh::screenshot_done(world)? { return Ok(None); }
                if !reopen && super::source_roundtrip() && run.free.is_none() { Phase::Solid(0) }
                else if !reopen && super::source_roundtrip() && run.side.is_none() { Phase::Side(0) }
                else if !reopen && run.side.is_some() { Phase::FileRoot(0) }
                else { Phase::More(reopen, 0) }
            }
            Phase::Solid(3) => Phase::Select,
            Phase::Solid(frame) => {
                let Some(button) = crate::viewport::shading::validation_asset_mode_button(world, 1) else { return Ok(None); };
                click_control(world, button, frame)?.map_or(Phase::Select, Phase::Solid)
            }
            Phase::Select => {
                if world.resource::<AssetPreviewNavigation>().view.shading.mode != ShadingMode::Solid {
                    return Err("点击实体后 GLB 视图未切换着色".into());
                }
                let Some((window, center)) = source_mesh_entry::model_canvas(world, source_mesh_entry::Entry::File)?
                    else { return Ok(None); };
                if !pointer_click(world, &mut run.click, window, center, MouseButton::Left) { return Ok(None); }
                Phase::Navigate(0, model_view(world)?.0)
            }
            Phase::Navigate(frame, before) => {
                let Some((window, _)) = source_mesh_entry::model_canvas(world, source_mesh_entry::Entry::File)?
                    else { return Ok(None); };
                if world.resource::<GlbTreeSelection>().properties.is_none() { return Ok(None); }
                // 右键松开仍有一帧鼠标捕获，等正式导航归还输入再发下一次独立手势。
                if frame % 3 == 0 && world.resource::<AssetPreviewNavigation>().dragging() { return Ok(None); }
                if frame == 6 {
                    let view = model_view(world)?.0;
                    if view.orthographic || view.yaw == before.yaw || view.pitch == before.pitch || view.center == before.center {
                        return Err(format!("选中模型后自由透视旋转或平移未生效，{before:?} → {view:?}"));
                    }
                    Phase::Scroll(0, view.extent)
                } else {
                    let button = if frame < 3 { MouseButton::Right } else { MouseButton::Middle };
                    match frame % 3 {
                        0 => window_event(world, MouseButtonInput { window, button, state: ButtonState::Pressed }),
                        1 => { world.write_message(MouseMotion { delta: Vec2::new(38., -16.) }); }
                        _ => window_event(world, MouseButtonInput { window, button, state: ButtonState::Released }),
                    }
                    Phase::Navigate(frame + 1, before)
                }
            }
            // 从场景树打开的标签保持打开。实际点击侧视、滚轮缩放，再点场景和原文件标签。
            Phase::Side(3) => Phase::Zoom,
            Phase::Side(frame) => {
                let Some(button) = source_mesh_entry::editor_button(world, crate::types::EditorAction::ViewSide)
                    else { return Ok(None); };
                click_control(world, button, frame)?.map_or(Phase::Zoom, Phase::Side)
            }
            // 连续滚过原模型上限，再沿相反方向滚回。逐段检查，排除只响应第一段的情况。
            Phase::Scroll(step, start) => {
                let expected = start * (f32::from(step.min(8 - step)) * 1.1).exp();
                let extent = model_view(world)?.0.extent;
                if (extent / expected - 1.).abs() > 0.001 {
                    return Err(format!("连续滚轮第 {step} 段错误，距离 {extent}，预期 {expected}"));
                }
                if step == 8 { Phase::Zoom } else {
                    let Some((window, _)) = source_mesh_entry::model_canvas(world, source_mesh_entry::Entry::File)?
                        else { return Ok(None); };
                    scroll(world, window, if step < 4 { -10. } else { 10. });
                    Phase::Scroll(step + 1, start)
                }
            }
            Phase::Zoom => {
                let view = world.resource::<AssetPreviewNavigation>().view;
                if run.free.is_some() && view.direction(0.0) != EditorView::Side { return Ok(None); }
                let Some((window, _)) = source_mesh_entry::model_canvas(world, source_mesh_entry::Entry::File)?
                    else { return Ok(None); };
                scroll(world, window, if run.free.is_none() { -7.0 } else { 2.0 });
                eprintln!("源 GLB 缩放前 {:?}", view);
                Phase::Zoomed(view.extent)
            }
            Phase::Zoomed(original) => {
                let (view, _) = model_view(world)?;
                if view.extent == original { return Ok(None); }
                request_screenshot(world, if run.free.is_none() { "scene-tree-source-glb-free.png" } else { "scene-tree-source-glb-side.png" })?;
                Phase::Capture
            }
            Phase::Capture => {
                if !native_mesh::screenshot_done(world)? { return Ok(None); }
                let (view, pose) = model_view(world)?;
                if run.free.is_none() {
                    if view.direction(0.0) != EditorView::Perspective { return Err("源 GLB 缩放后丢失自由视角".into()); }
                    run.free = Some((view, pose));
                } else {
                    if view.direction(0.0) != EditorView::Side { return Err("源 GLB 缩放后丢失侧视".into()); }
                    run.side = Some((view, pose));
                }
                eprintln!("源 GLB 切换到场景前 {:?}", view);
                run.model = world.resource::<AssetPreviewState>().modeling_base().map(|(model, root)| (root, model.generation));
                Phase::SceneTab(0)
            }
            Phase::SceneTab(3) => Phase::ModelTab(0),
            Phase::SceneTab(frame) => {
                let Some(tab) = source_mesh_entry::scene_tab(world) else { return Ok(None); };
                click_control(world, tab, frame)?.map_or(Phase::ModelTab(0), Phase::SceneTab)
            }
            Phase::ModelTab(3) => Phase::Model(false, 0),
            Phase::ModelTab(frame) => {
                if world.resource::<VegetationPresetEditorState>().active_tab != PresetWorkspaceTab::Scene
                    || world.resource::<AssetPreviewWorkspace>().central_active
                    || !world.get::<Camera>(world.resource::<crate::resources::SceneEditorViewportState>().camera)
                        .is_some_and(|camera| camera.is_active)
                { return Ok(None); }
                let scene = world.resource::<crate::resources::SceneEditorViewportState>().camera;
                if world.resource::<SceneEditorState>().shading.mode != ShadingMode::Rendered
                    || !world.get::<feathrise_scene::author_view::ShadingView>(scene).is_some_and(|view| view.options.x == 3.)
                { return Err("GLB 的实体模式串到了场景相机".into()); }
                let preview = world.resource::<AssetPreviewState>();
                verify_model(preview, run.model)?;
                if preview.model_document_visible() || preview.camera.and_then(|id| world.get::<Camera>(id)).is_some_and(|c| c.is_active) {
                    return Err("场景切回后仍在渲染后台 GLB".into());
                }
                let Some(tab) = world.query::<(Entity, &GlbContentDropTarget)>().iter(world).find_map(|(entity, target)|
                    (target.0 == run.path && ui_visible(world, entity)).then_some(entity)) else { return Ok(None); };
                click_control(world, tab, frame)?.map_or(Phase::Model(false, 0), Phase::ModelTab)
            }
            // 验证节点选区后先点击文件根。「返回侧栏」仅位于文件属性的更多菜单中。
            Phase::FileRoot(3) => Phase::More(false, 0),
            Phase::FileRoot(frame) => {
                let Some(root) = gltf_tree::validation_root(world).filter(|&id| ui_visible(world, id)) else { return Ok(None); };
                click_control(world, root, frame)?.map_or(Phase::More(false, 0), Phase::FileRoot)
            }
            Phase::More(reopen, 3) => Phase::Close(reopen, 0),
            Phase::More(reopen, frame) => {
                let Some(button) = rigging_validation::viewport_more_button(world) else { return Ok(None); };
                match click_control(world, button, frame)? {
                    Some(frame) => Phase::More(reopen, frame), None => Phase::Close(reopen, 0),
                }
            }
            Phase::Close(reopen, 3) => Phase::Closed(reopen),
            Phase::Close(reopen, frame) => {
                let Some(button) = rigging_validation::viewport_restore_button(world) else { return Ok(None); };
                match click_control(world, button, frame)? {
                    Some(frame) => Phase::Close(reopen, frame), None => Phase::Closed(reopen),
                }
            }
            Phase::Closed(reopen) => {
                let media = world.resource::<AssetPreviewWorkspace>();
                if media.tabs().any(|tab| Some(tab.id) == run.current_tab)
                    || world.resource::<VegetationPresetEditorState>().active_tab != PresetWorkspaceTab::Scene
                { return Ok(None); }
                if reopen { Phase::Complete } else { Phase::SavedMenu(true, 0) }
            }
            Phase::Complete => {
                let mut proof = run.startup.clone();
                proof["source_glb_entry"] = json!({
                    "dirty_blocked": true, "saved_sequence_before": run.before_save,
                    "saved_sequence_after": world.resource::<EditorAuthoringSession>().successful_save_sequence,
                    "opened_without_timeline": true, "closed_and_reopened": true,
                    "open_screenshot": "scene-tree-source-glb-open.png",
                    "reopen_screenshot": "scene-tree-source-glb-reopen.png"
                });
                for (key, snapshot) in [("free", run.free), ("side", run.side)] {
                    let Some((view, _)) = snapshot else { continue; };
                    proof["source_glb_entry"][format!("{key}_view_restored")] = json!({
                        "tab":run.first_tab, "retained_model":true, "yaw":view.yaw, "pitch":view.pitch, "extent":view.extent,
                        "center":view.center.to_array(), "orthographic":view.orthographic,
                        "model_shading":view.shading.mode.label(), "scene_shading":"渲染",
                        "before":format!("scene-tree-source-glb-{key}.png"), "after":format!("scene-tree-source-glb-{key}-return.png"),
                    });
                }
                return Ok(Some(json!({"startup": proof})));
            }
            _ => return Err("源 GLB 保存后入口验收阶段错误".into()),
        };
        Ok(None)
    })
}

/// 场景没有打开另一份资产。整个往返过程都应保留就绪根，不能用中途闪空后重建的末帧通过验收。
fn verify_model(preview: &AssetPreviewState, expected: Option<(Entity, u64)>) -> Result<(), String> {
    let actual = preview.modeling_base().map(|(model, root)| (root, model.generation));
    if expected.is_none() || expected != actual
        || !matches!(preview.content, AssetPreviewContent::Model { phase: AssetPreviewPhase::Ready, .. })
    {
        return Err(format!("往返场景时 GLB 未保持就绪，{expected:?} → {actual:?}，标签 {:?}，状态 {}", preview.selected_tab, preview.status));
    }
    Ok(())
}

pub(super) fn scroll(world: &mut World, window: Entity, y: f32) {
    window_event(world, MouseWheel {
        window, unit: MouseScrollUnit::Line, x: 0.0, y, phase: TouchPhase::Moved,
    });
}

fn model_view(world: &World) -> Result<(ViewportView, Mat4), String> {
    let camera = world.resource::<AssetPreviewState>().camera
        .filter(|id| world.get::<Camera>(*id).is_some_and(|camera| camera.is_active)).ok_or("源 GLB 相机未激活")?;
    if !world.get::<feathrise_scene::author_view::ShadingView>(camera).is_some_and(|view| view.options.x == 1.) {
        return Err("GLB 相机没有保持实体着色".into());
    }
    let pose = world.get::<GlobalTransform>(camera).ok_or("缺少源 GLB 相机变换")?.to_matrix();
    Ok((world.resource::<AssetPreviewNavigation>().view, pose))
}

pub(in crate::standalone) fn open_menu(world: &mut World, id: &str, frame: u8) -> Result<Option<u8>, String> {
    if !open_scene_tree(world)? { return Ok(Some(frame)); }
    let Some(row) = scene_row(world, id, false) else { return Ok(Some(frame)); };
    let Some(name) = row_name(world, row) else { return Ok(Some(frame)); };
    right_click_tree(world, Some(row), name, frame)
}

pub(in crate::standalone) fn choose_action(world: &mut World, frame: u8) -> Result<Option<u8>, String> {
    let Some(button) = visible_action_for_validation(world, SceneMenuAction::EditSourceGlb)
        else { return Ok(Some(frame)); };
    click_control(world, button, frame)
}
