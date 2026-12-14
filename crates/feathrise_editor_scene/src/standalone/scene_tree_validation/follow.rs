//! 独占实窗验收：从真实 3D 拾取反向展开并滚动场景树，再从原查找入口定位同一场景的对象。

use super::{ASSET_PATH, GROUP, MESH, MODEL, StartupScreenshot, branch_collapsed, click_control,
    pointer_context, request_screenshot, scene_row, ui_visible, visible_scene_row};
use crate::{
    authoring::{EditorAuthoringSession, EditorCommand, mesh_edit::{MeshEditAction, MeshEditState}},
    components::SceneEditorViewport,
    resources::{SceneEditorState, SceneEditorViewportState},
    standalone::validation_fixture::{key_state, window_event},
    ui::{
        file_manager_validation::pointer_click,
        gltf_browser::{EditorGltfBrowserState, SceneEditorGltfBrowserList},
        scene_layers::LayerCategoryVisibility,
        scene_sidebar::{TreeRowToggle, TreeToggleControl},
        sidebars::SceneEditorSidebarState,
    },
};
use bevy::{
    input::{ButtonState, keyboard::{Key, KeyboardInput}},
    input_focus::InputFocus,
    math::DVec2,
    prelude::*,
    tasks::futures::check_ready,
    window::PrimaryWindow,
};
use feathrise_scene::ScenePlacementInstance;
use serde_json::{Value, json};

#[path = "asset_follow.rs"]
mod asset_follow;
#[path = "follow_management.rs"]
mod management;

pub(super) const NESTED: &str = "定位子文件夹";
const PARENT: &str = "定位父文件夹";
const FAR: &str = "scene-tree-group-0";
const OTHER: &str = "scene-tree-group-1";
const COMPANION: &str = "scene-tree-group-2";
const TOGGLE: &str = "跟随视口选择";
const COMPACT: &str = "精简显示";
const SEARCH: &str = "查找场景对象";
const DIALOG: &str = "查找场景对象浮窗";
const FIELD: &str = "场景树查找输入";
const RESULT: &str = "场景树查找结果";
const CLOSE: &str = "关闭场景树查找";
const FOLLOW_SCREENSHOT: &str = "scene-tree-follow.png";
const SEARCH_SCREENSHOT: &str = "scene-tree-search.png";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::standalone::validation_fixture) enum Step {
    Frame { pass: u8, attempt: u8 },
    Pick { pass: u8, attempt: u8, frame: u8 },
    VerifyPick { pass: u8, attempt: u8, elapsed: u8, stable: u8 },
    Toggle { enable: bool, frame: u8 },
    FollowScreenshot,
    MeshButton(u8),
    MeshReady,
    MeshScreenshot,
    ObjectMode,
    OpenSearch(u8),
    CloseSearch(u8),
    OpenSearchFromShortcut(u8),
    TypeSearch,
    VerifySearchResult,
    SearchScreenshot,
    ChooseResult(u8),
    LocateResult,
    EyeAction { case: usize, frame: u8 },
    EyeVerify(usize),
    Management(management::Step),
    Asset(asset_follow::Step),
    EnablePreference { compact: bool, frame: u8 },
    VerifyPreferences,
}

// 根隐藏、单项复显、根恢复、右眼键独显、根再次恢复。
const EYE_CASES: [(bool, MouseButton, [bool; 4], bool); 5] = [
    (true, MouseButton::Left, [true; 4], true),
    (false, MouseButton::Left, [false, true, true, true], true),
    (true, MouseButton::Left, [false; 4], false),
    (false, MouseButton::Right, [false, true, true, true], true),
    (true, MouseButton::Left, [false; 4], false),
];

#[derive(Resource, Clone, Copy, Debug, PartialEq, Eq)]
struct AuthoringBaseline {
    structure: u64,
    objects: u64,
    undo: usize,
    redo: usize,
    canvas: [u64; 4],
}

#[derive(Resource)]
struct AssetFollowProof(Value);

impl AuthoringBaseline {
    fn capture(session: &EditorAuthoringSession) -> Self {
        Self { structure: session.placement_structure_revision, objects: session.scene_objects_revision,
            undo: session.undo.len(), redo: session.redo.len(), canvas: [session.surface_revision, session.vegetation_revision,
                session.vegetation_structure_revision, session.water_revision] }
    }

    fn canvas_handoff(self, delta: u64, current: Self) -> bool {
        Self { canvas: self.canvas.map(|part| part.wrapping_add(delta)), ..self } == current
    }
}

pub(super) fn begin(world: &mut World, revision: &mut u64) -> Step {
    let session = world.resource::<EditorAuthoringSession>();
    *revision = session.revision;
    let baseline = AuthoringBaseline::capture(session);
    world.insert_resource(baseline);
    Step::Frame { pass: 0, attempt: 0 }
}

pub(super) fn enabled(world: &World) -> bool {
    world.resource::<SceneEditorSidebarState>().scene_tree.follow_selection
}

pub(super) fn reopened(world: &mut World) -> Option<Value> {
    let session = world.resource::<EditorAuthoringSession>();
    let nested_parent = session.draft.as_ref()?.object_folders.parent(NESTED)?.to_owned();
    if !management::both_grouped(session, PARENT)
        || ![FAR, COMPANION].into_iter().all(|id| mesh_point(world, id).is_some())
    { return None; }
    let settings = world.resource::<SceneEditorSidebarState>().scene_tree;
    Some(json!({"scene_tree_settings": settings, "nested_parent": nested_parent,
        "batch_group": PARENT, "batch_members": [FAR, COMPANION]}))
}

pub(super) fn advance(world: &mut World, step: &mut Step, revision: &mut u64) -> Result<Option<Value>, String> {
    let session = world.resource::<EditorAuthoringSession>();
    let baseline = *world.resource::<AuthoringBaseline>();
    let expects_edit = matches!(step, Step::EyeAction { frame: 2.., .. } | Step::EyeVerify(_))
        || matches!(step, Step::Management(current) if current.expects_edit());
    if session.revision != *revision && !expects_edit {
        let current = AuthoringBaseline::capture(session);
        // 点选可经过原画布停放。只接受四个画布修订一起推进，摆放结构、元数据和历史必须保持原样。
        if !baseline.canvas_handoff(session.revision.wrapping_sub(*revision), current) {
            return Err(format!("场景树操作 {step:?} 意外改动作者状态（修订 {} → {}，{baseline:?} → {current:?}）",
                *revision, session.revision));
        }
        *revision = session.revision;
        world.insert_resource(current);
    }
    *step = match *step {
        Step::Frame { pass, attempt } => {
            let sidebar = world.resource::<SceneEditorSidebarState>();
            if enabled(world) != (pass == 1) || sidebar.scene_tree.compact || sidebar.scene_config_expanded {
                return Err("定位按钮未按预期切换，或点击按钮同时展开了场景配置".into());
            }
            let Some(target) = mesh_point(world, placement(pass)) else { return Ok(None); };
            let mut view = world.resource_mut::<SceneEditorViewportState>();
            // 只布置相机以取得稳定的真实射线，选择、分支和滚动均由原输入系统产生。
            view.center = target;
            (view.extent, view.yaw, view.pitch) = (8.0, 0.22, 0.28);
            Step::Pick { pass, attempt, frame: 0 }
        }
        Step::Pick { pass, attempt, frame } => {
            let Some(point) = pointer_at_framed_mesh(world) else { return Ok(None); };
            let mut pointer = Some((point, frame));
            let window = window(world)?;
            if pointer_click(world, &mut pointer, window, point, MouseButton::Left) {
                Step::VerifyPick { pass, attempt, elapsed: 0, stable: 0 }
            } else { Step::Pick { pass, attempt, frame: pointer.unwrap().1 } }
        }
        Step::VerifyPick { pass, attempt, elapsed, stable } => {
            let placement = placement(pass);
            let browser = world.resource::<EditorGltfBrowserState>();
            if browser.selected_placement_id.as_deref() != Some(placement)
                || !browser.selection.as_ref().is_some_and(|mesh| mesh.valid && mesh.mesh_name == MESH)
            {
                // 框选会取消相机或派生姿态在按压期间换代的点击。让原选择先完成，再重发一次完整输入。
                *step = if elapsed < 12 { Step::VerifyPick { pass, attempt, elapsed: elapsed + 1, stable: 0 } }
                    else if attempt < 2 { Step::Frame { pass, attempt: attempt + 1 } }
                    else {
                        let editor = world.resource::<SceneEditorState>();
                        return Err(format!("实际视口拾取未选中 {placement} 的 {MESH}，当前选中 {:?}，{}",
                            browser.selected_placement_id, editor.status));
                    };
                return Ok(None);
            }
            let visible_mesh = visible_scene_row(world, placement, true).is_some();
            if pass == 1 {
                if !visible_mesh { return Ok(None); }
                if branch_collapsed(world, PARENT)? || branch_collapsed(world, NESTED)?
                    || branch_collapsed(world, FAR)? || scroll_y(world)? <= 0.0
                { return Err("视口拾取未展开所选网格的完整父链并滚动到其可见行".into()); }
                request_screenshot(world, FOLLOW_SCREENSHOT)?;
                Step::FollowScreenshot
            } else {
                let branch = if pass == 0 { MODEL } else { GROUP };
                if visible_mesh || !branch_collapsed(world, branch)? {
                    return Err("开关关闭时，3D 拾取仍展开了所选模型的场景树分支".into());
                }
                if pass == 2 && (visible_scene_row(world, OTHER, false).is_some() || scroll_y(world)? <= 0.0) {
                    return Err("再次关闭后，视口选中其他组的对象仍改动了场景树".into());
                }
                if stable < 8 { Step::VerifyPick { pass, attempt, elapsed: 0, stable: stable + 1 } }
                else if pass == 0 { Step::Toggle { enable: true, frame: 0 } }
                else { Step::OpenSearch(0) }
            }
        }
        Step::Toggle { enable, frame } => {
            let Some(button) = named(world, TOGGLE) else { return Ok(None); };
            click_control(world, button, frame)?.map_or(
                Step::Frame { pass: if enable { 1 } else { 2 }, attempt: 0 },
                |frame| Step::Toggle { enable, frame },
            )
        }
        Step::FollowScreenshot => {
            if !screenshot_ready(world)? { return Ok(None); }
            Step::MeshButton(0)
        }
        Step::MeshButton(frame) => {
            // 保留射线命中的正式选择和重叠候选，不能补点树行替网格编辑修正目标。
            let Some(button) = crate::viewport::modes::validation_mesh_button(world, Some(MeshEditAction::Toggle))
                else { return Ok(None); };
            click_control(world, button, frame)?.map_or(Step::MeshReady, Step::MeshButton)
        }
        Step::MeshReady => {
            let edit = world.resource::<MeshEditState>();
            if !edit.input_ready() {
                let status = &world.resource::<SceneEditorState>().status;
                if status.contains("请先选择支持点边面编辑的对象") { return Err(status.clone()); }
                return Ok(None);
            }
            let entry = edit.native_scene_base().ok_or("视口点选后未进入场景源网格")?;
            if entry.source.path != ASSET_PATH || entry.node != 0
                || !world.get::<ScenePlacementInstance>(entry.root).is_some_and(|instance| instance.id() == FAR)
            { return Err("网格编辑未绑定视口命中的摆放及源节点".into()); }
            request_screenshot(world, "scene-tree-viewport-mesh.png")?;
            Step::MeshScreenshot
        }
        Step::MeshScreenshot => {
            if !screenshot_ready(world)? { return Ok(None); }
            super::key(world, KeyCode::Tab, Key::Tab, None)?;
            Step::ObjectMode
        }
        Step::ObjectMode => {
            if world.resource::<MeshEditState>().active() { return Ok(None); }
            Step::Toggle { enable: false, frame: 0 }
        }
        Step::OpenSearch(frame) => {
            let Some(button) = named(world, SEARCH) else { return Ok(None); };
            click_control(world, button, frame)?.map_or(Step::CloseSearch(0), Step::OpenSearch)
        }
        Step::CloseSearch(frame) => {
            if named(world, DIALOG).is_none() { return Ok(None); }
            let Some(input) = named(world, FIELD) else { return Ok(None); };
            let Some(button) = named(world, CLOSE) else { return Ok(None); };
            if frame == 0 && world.resource::<InputFocus>().get() != Some(input) { return Ok(None); }
            // 松手当帧弹窗就可能退出布局。下一状态再确认关闭，并尝试 Ctrl+F。
            let next = click_control(world, button, frame)?;
            if frame == 2 { Step::OpenSearchFromShortcut(0) }
            else { next.map_or(Step::OpenSearchFromShortcut(0), Step::CloseSearch) }
        }
        Step::OpenSearchFromShortcut(frame) => {
            let window = window(world)?;
            let f = Key::Character("f".into());
            match frame {
                0 => {
                    if named(world, DIALOG).is_some() { return Ok(None); }
                    key_state(world, window, KeyCode::ControlLeft, Key::Control, ButtonState::Pressed);
                }
                1 => key_state(world, window, KeyCode::KeyF, f, ButtonState::Pressed),
                _ => {
                    key_state(world, window, KeyCode::KeyF, f, ButtonState::Released);
                    key_state(world, window, KeyCode::ControlLeft, Key::Control, ButtonState::Released);
                }
            }
            if frame < 2 { Step::OpenSearchFromShortcut(frame + 1) } else { Step::TypeSearch }
        }
        Step::TypeSearch => {
            let Some(input) = named(world, FIELD) else { return Ok(None); };
            if world.resource::<InputFocus>().get() != Some(input) { return Ok(None); }
            let window = window(world)?;
            for (key_code, character) in [(KeyCode::KeyQ, "q"), (KeyCode::KeyX, "x"), (KeyCode::KeyZ, "z")] {
                for state in [ButtonState::Pressed, ButtonState::Released] {
                    window_event(world, KeyboardInput {
                        window, key_code, logical_key: Key::Character(character.into()),
                        text: (state == ButtonState::Pressed).then(|| character.into()), state, repeat: false,
                    });
                }
            }
            Step::VerifySearchResult
        }
        Step::VerifySearchResult => {
            // QXZ 只命名了一个外部摆放，主 scene.glb 中保存引用的占位节点不能再发布第二个结果。
            let mut slots = world.query::<(Entity, &Name, &Children)>();
            let mut visible = slots.iter(world).filter(|(entity, name, _)| name.as_str() == RESULT && ui_visible(world, *entity));
            let Some((_, _, labels)) = visible.next() else { return Ok(None); };
            let path = labels.get(1).and_then(|&label| world.get::<Text>(label));
            if visible.next().is_some() || path.is_none_or(|path| path.0 != ASSET_PATH) {
                return Err("查找 QXZ 应恰好显示实际摆放的 scene/probe.glb 一项".into());
            }
            request_screenshot(world, SEARCH_SCREENSHOT)?;
            Step::SearchScreenshot
        }
        Step::SearchScreenshot => {
            if !screenshot_ready(world)? { return Ok(None); }
            Step::ChooseResult(0)
        }
        Step::ChooseResult(frame) => {
            let Some(result) = named(world, RESULT) else { return Ok(None); };
            let next = click_control(world, result, frame)?;
            if frame == 2 { Step::LocateResult } else { next.map_or(Step::LocateResult, Step::ChooseResult) }
        }
        Step::LocateResult => {
            if named(world, DIALOG).is_some() || visible_scene_row(world, MODEL, false).is_none() { return Ok(None); }
            if enabled(world) { return Err("直接查找误开启了自动跟随".into()); }
            // 定位完成后才把真实树行选择送入下一输入帧。
            if world.resource::<EditorGltfBrowserState>().selected_placement_id.as_deref() != Some(MODEL) { return Ok(None); }
            Step::EyeAction { case: 0, frame: 0 }
        }
        Step::EyeAction { case, frame } => {
            let (root, mouse_button, _, _) = EYE_CASES[case];
            let button = if root { named(world, "主场景显示") }
                else { scene_row(world, MODEL, false).and_then(|row| placement_eye(world, row)) };
            let Some(button) = button else { return Ok(None); };
            let (window, point) = pointer_context(world, button)?;
            let mut pointer = Some((point, frame));
            if pointer_click(world, &mut pointer, window, point, mouse_button) {
                Step::EyeVerify(case)
            } else {
                Step::EyeAction { case, frame: pointer.unwrap().1 }
            }
        }
        Step::EyeVerify(case) => {
            let (_, _, expected, authors_hidden) = EYE_CASES[case];
            if !eyes_applied(world, expected, authors_hidden) { return Ok(None); }
            let session = world.resource::<EditorAuthoringSession>();
            let current = AuthoringBaseline::capture(session);
            if session.revision != revision.wrapping_add(1)
                || current != (AuthoringBaseline { objects: baseline.objects.wrapping_add(1), undo: baseline.undo + 1, redo: 0, ..baseline })
                || !session.undo.last().map(EditorCommand::unscoped).is_some_and(|command| {
                    matches!(command, EditorCommand::SceneObjectsChanged(change) if change.folder.is_none()
                        && !change.changes.is_empty() && change.changes.iter().all(|record| {
                            let mut before = record.before.as_ref().clone();
                            before.hidden = record.after.hidden;
                            record.before.hidden != before.hidden && &before == record.after.as_ref()
                        }))
                })
            { return Err(format!("眼睛操作 {case} 应恰好产生一笔仅包含显隐的摆放历史")); }
            *revision = session.revision;
            world.insert_resource(current);
            if case + 1 == EYE_CASES.len() { Step::Management(management::Step::LocateFolder) }
            else { Step::EyeAction { case: case + 1, frame: 0 } }
        }
        Step::Management(mut current) => {
            if management::advance(world, &mut current, revision)? {
                Step::Asset(asset_follow::Step::Navigator { files: true, frame: 0 })
            } else { Step::Management(current) }
        }
        Step::Asset(mut asset) => {
            if let Some(proof) = asset_follow::advance(world, &mut asset)? {
                world.insert_resource(AssetFollowProof(proof));
                Step::EnablePreference { compact: false, frame: 0 }
            } else {
                Step::Asset(asset)
            }
        }
        Step::EnablePreference { compact, frame } => {
            // 原普通 GLB 流程已经回到场景；用真实按钮开启两项设置，宿主随后独立核对启动配置。
            let Some(button) = named(world, if compact { COMPACT } else { TOGGLE }) else { return Ok(None); };
            // 释放事件先于点击驱动的最后一帧消费，初值只在开始点击时核对。
            if frame == 0 {
                let settings = world.resource::<SceneEditorSidebarState>().scene_tree;
                if settings.follow_selection != compact || settings.compact {
                    return Err(format!("场景树设置切换前状态不符：{settings:?}"));
                }
            }
            click_control(world, button, frame)?.map_or(
                if compact { Step::VerifyPreferences } else { Step::EnablePreference { compact: true, frame: 0 } },
                |frame| Step::EnablePreference { compact, frame },
            )
        }
        Step::VerifyPreferences => {
            let settings = world.resource::<SceneEditorSidebarState>().scene_tree;
            if !settings.follow_selection || !settings.compact {
                return Err(format!("场景树实际按钮未开启两项设置：{settings:?}"));
            }
            let current = AuthoringBaseline::capture(world.resource::<EditorAuthoringSession>());
            if current != *world.resource::<AuthoringBaseline>() {
                return Err("切换场景树设置不应修改场景对象、画布或撤销历史".into());
            }
            let asset = world.remove_resource::<AssetFollowProof>().ok_or("缺少普通 GLB 跟随回执")?.0;
            world.remove_resource::<AuthoringBaseline>();
            return Ok(Some(json!({
                "off_did_not_expand": true, "viewport_mesh": MESH, "placement": FAR, "viewport_mesh_edit": true,
                "parents_expanded_and_scrolled": true, "off_preserved_scroll": true,
                "magnifier_opened": true, "ctrl_f_opened_same_dialog": true, "query": "qxz",
                "search_revealed_placement": MODEL, "follow_screenshot": FOLLOW_SCREENSHOT, "search_screenshot": SEARCH_SCREENSHOT,
                "scene_root_eye": {"hide_all": true, "individual_show": true, "right_eye_isolate": true, "restore_all": true},
                "management": {"expanded_descendants": true, "collapsed_other_branches": true,
                    "ctrl_toggle_and_shift_range": true, "batch_transactions": 5, "undo_and_redo": true,
                    "batch_group": PARENT, "batch_members": [FAR, COMPANION], "screenshot": management::SCREENSHOT},
                "asset": asset, "scene_tree_settings": settings,
            })));
        }
    };
    Ok(None)
}

fn placement(pass: u8) -> &'static str { [MODEL, FAR, OTHER][usize::from(pass)] }

fn window(world: &mut World) -> Result<Entity, String> {
    world.query_filtered::<Entity, With<PrimaryWindow>>().single(world).map_err(|_| "场景树定位验收缺少主窗口".into())
}

fn named(world: &mut World, name: &str) -> Option<Entity> {
    world.query::<(Entity, &Name)>().iter(world).find_map(|(entity, item)|
        (item.as_str() == name && ui_visible(world, entity)).then_some(entity))
}

fn placement_eye(world: &World, row: Entity) -> Option<Entity> {
    world.get::<Children>(row)?.iter().find(|&child|
        world.get::<TreeToggleControl>(child).is_some_and(|control| control.0 == TreeRowToggle::Visibility)
            && world.get::<bevy::ui::InteractionDisabled>(child).is_none() && ui_visible(world, child))
}

fn eyes_applied(world: &mut World, expected: [bool; 4], authors_hidden: bool) -> bool {
    let placements = [MODEL, FAR, OTHER, COMPANION];
    let session = world.resource::<EditorAuthoringSession>();
    let Some(draft) = session.draft.as_ref() else { return false; };
    let eyes = world.resource::<LayerCategoryVisibility>();
    if [false, true].into_iter().any(|vegetation| eyes.hidden(&draft.scene_id, vegetation) != authors_hidden)
        || placements.into_iter().zip(expected).any(|(id, hidden)| !draft.placements.placements.iter()
            .any(|record| record.id == id && record.editor.hidden == hidden))
    {
        return false;
    }
    // 核对已经采用的正式实例与传播后的真实网格可见性，避免用元数据冒充渲染结果。
    for (id, hidden) in placements.into_iter().zip(expected) {
        if !world.query::<&ScenePlacementInstance>().iter(world)
            .any(|instance| instance.id() == id && instance.asset_path() == ASSET_PATH && instance.is_active())
            || mesh_point(world, id).is_some() == hidden
        {
            return false;
        }
    }
    true
}

fn mesh_point(world: &mut World, placement: &str) -> Option<Vec3> {
    let root = world.query::<(Entity, &ScenePlacementInstance)>().iter(world).find_map(|(entity, instance)| {
        (instance.id() == placement && instance.asset_path() == ASSET_PATH && instance.is_active()).then_some(entity)
    })?;
    let mut children = world.query::<&Children>();
    children.query(world).iter_descendants(root).find_map(|entity| {
        world.get::<Mesh3d>(entity)?;
        world.get::<InheritedVisibility>(entity)?.get().then_some(())?;
        // 夹具是 XY 平面；局部点避开两个三角形的共享对角线。
        Some(world.get::<GlobalTransform>(entity)?.transform_point(Vec3::new(0.37, 1.19, 0.0)))
    })
}

fn pointer_at_framed_mesh(world: &mut World) -> Option<DVec2> {
    let viewport = world.resource::<SceneEditorViewportState>();
    let camera = world.get::<Camera>(viewport.camera)?;
    let pose = world.get::<Transform>(viewport.camera)?;
    let (_, expected) = crate::viewport::editor_camera_pose(world.resource::<SceneEditorState>().orthographic, viewport);
    if !camera.is_active || expected.translation.distance_squared(pose.translation) > 0.0001 { return None; }
    let pixel = camera.world_to_viewport(&GlobalTransform::from(*pose), viewport.center).ok()?;
    let size = camera.logical_viewport_size()?;
    world.query_filtered::<(&ComputedNode, &UiGlobalTransform), With<SceneEditorViewport>>().iter(world)
        .find_map(|(node, transform)| {
            (node.size().min_element() > 0.0).then(|| (transform.translation + (pixel / size - 0.5) * node.size()).as_dvec2())
        })
}

fn scroll_y(world: &mut World) -> Result<f32, String> {
    world.query_filtered::<&ScrollPosition, With<SceneEditorGltfBrowserList>>().single(world)
        .map(|position| position.y).map_err(|_| "场景树定位验收缺少唯一滚动区".into())
}

fn screenshot_ready(world: &mut World) -> Result<bool, String> {
    let Some(result) = world.get_resource_mut::<StartupScreenshot>().and_then(|mut capture| check_ready(&mut capture.0)) else { return Ok(false); };
    result?;
    world.remove_resource::<StartupScreenshot>();
    Ok(true)
}
