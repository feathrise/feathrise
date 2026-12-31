//! 自建场景中的民居联合整平和三宝箱多选。从正式树行、手柄和属性按钮进入，最后交还原保存流程。

use super::{
    ASSET_PATH, MODEL, air_wall, key, move_cursor, named, open_scene_tree, pointer_click, pointer_context,
    request_screenshot, row_name, scene_row, source_mesh_entry, ui_visible, viewport_point,
};
use crate::{
    authoring::{BuildingPlacementChange, EditorAuthoringSession, EditorCommand, PlacementTerrainSampler, buildings},
    resources::{SceneCursorHit, SceneEditorState},
    standalone::validation_fixture::{focus_validation_document, key_state, reveal_property_control},
    types::EditorAction,
    ui::{
        asset_preview::{AnimationEditorState, AssetPreviewState, AssetPreviewWorkspace, DocumentState,
            OpenAssetPreview, documents::validation::bound_to_scene},
        building_presets::BuildingPlacementControls,
        gltf_browser::EditorGltfBrowserState,
        history_view::HistoryToggle,
        placement_transform::{PlacementTransformAction as Action, PlacementTransformInputState,
            SceneEditorPlacementTransformActionButton},
        sidebars::SceneEditorSidebarState,
    },
    viewport::{
        modes::{ViewportMode, ViewportModeState},
        multi_select::PlacementSelectionSet,
        placement_move::{MoveAxis, PlacementMoveState},
    },
};
use bevy::{input::{ButtonState, keyboard::Key}, math::DVec2, prelude::*, ui::InteractionDisabled, window::PrimaryWindow};
use feathrise_editor_core::{PresetWorkspaceState, PresetWorkspaceTab};
use feathrise_editor_ui::UiInteraction;
use feathrise_scene::ScenePlacementInstance;
use feathrise_scene_content::{MeshLodMode, ScenePlacementRecord};
use serde_json::{Value, json};

#[path = "history_layout.rs"]
mod layout;

// 最后选择第二只可写宝箱，第三只保留在同一选集中，检验锁定数与实际写入对象是否一致。
const CHESTS: [&str; 3] = ["chest-0", "chest-2", "chest-1"];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Hint { Undo, MenuUndo, Redo }

#[derive(Clone, Copy, Debug, PartialEq)]
enum LanguagePass { Original, Alternate, Restored }

#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    Focus, SelectHouse, MoveMode, Drag(bool, u8), Released(bool), Relocate, Ground, Moved,
    Tip(Hint, LanguagePass), CapturedTip(Hint, LanguagePass), More, OpenHistory, ShowHistory, OpenAsset, Asset, AssetCaptured, Return, Back,
    Narrow, Menu, Restore, Inspect(u64, u64), Inspected(u64, u64),
    Replay(bool, bool), Applied(bool, bool), CloseHistory, Pick(usize), Picked(usize),
    ShowChests, SetLod, Edited, Done,
}

#[derive(Resource)]
struct Probe {
    step: Step,
    batch_only: bool,
    window: Entity,
    click: Option<(DVec2, u8)>,
    drag: Option<(Entity, DVec2, DVec2)>,
    original: Vec<ScenePlacementRecord>,
    moved: Vec<ScenePlacementRecord>,
    edited: Vec<ScenePlacementRecord>,
    layouts: layout::Layouts,
    proof: Value,
}

fn draft(world: &World) -> &[ScenePlacementRecord] {
    // 外层保存夹具逐帧核对 M1-SAMPLE 的身份，退出和换场景会在调用本模块前失败。
    &world.resource::<EditorAuthoringSession>().draft.as_ref().unwrap().placements.placements
}

fn stacks(world: &World) -> [usize; 2] {
    let session = world.resource::<EditorAuthoringSession>();
    [session.undo.len(), session.redo.len()]
}

/// 同时比较作者值、实际场景实例和当前代承托面。不能拿指令的 after 冒充视口已经采用。
fn displayed(world: &mut World, expected: &[ScenePlacementRecord], height: f32) -> bool {
    let mut roots = world.query::<(&ScenePlacementInstance, &Transform)>();
    let session = world.resource::<EditorAuthoringSession>();
    let Some(scene) = session.draft.as_ref() else { return false; };
    if expected.len() != 4 || scene.placements.placements != expected
        || PlacementTerrainSampler::from_sources(scene, None, session.terrain_revision)
            .and_then(|source| source.sample(8., 0.)).ok() != Some(height) { return false; }
    expected.iter().all(|record| roots.iter(world).any(|(root, pose)| {
        root.is_active() && root.matches_record(&scene.scene_id, record)
            && root.editor_components() == &record.editor.components
            && pose.translation.abs_diff_eq(Vec3::from_array(record.translation), 0.001)
    }))
}

pub(super) fn reopened(world: &mut World) -> Option<Value> {
    let records = draft(world).to_vec();
    if !displayed(world, &records, 1.) { return None; }
    let [undo, redo] = stacks(world);
    let saved = world.resource::<EditorAuthoringSession>().undo.saved_start();
    Some(json!({"height":1.0,"instances":records.len(),"undo":undo,"redo":redo,"saved_start":saved}))
}

/// T7 只做一笔真实多选编辑，保留未保存状态交给三份文档的退出核验。
pub(in crate::standalone::validation_fixture) fn begin(world: &mut World, batch_only: bool) -> Result<(), String> {
    let window = world.query_filtered::<Entity, With<PrimaryWindow>>().single(world).map_err(|e| e.to_string())?;
    let original = draft(world).to_vec();
    if stacks(world) != [0, 0] || original.len() != 4 || original[0].id != MODEL
        || original[0].building_preset_id.as_deref() != Some("sample-building")
        || original[0].translation != [0.; 3] || original.iter().any(|r| r.asset_path != ASSET_PATH)
        || ![10, 50, 90].into_iter().enumerate().all(|(i, coins)| {
            let r = &original[i + 1];
            r.id == format!("chest-{i}") && r.editor.locked == (i == 2)
                && r.editor.components.get("validation.chest") == Some(&json!({"coins":coins}))
        }) || original[1].mesh_lod.unwrap_or_default().display == original[2].mesh_lod.unwrap_or_default().display {
        return Err("历史夹具初值不是一间民居、两个不同值宝箱和一个锁定宝箱".into());
    }
    world.insert_resource(Probe {
        step: Step::Focus, batch_only, window, click: None, drag: None, original, moved: vec![], edited: vec![],
        layouts: layout::Layouts::new(world, window)?,
        proof: json!({"stacks":[stacks(world)],"layouts":{}}),
    });
    Ok(())
}

pub(in crate::standalone::validation_fixture) fn advance(world: &mut World) -> Result<Option<Value>, String> {
    world.resource_scope(|world, mut probe: Mut<Probe>| {
        let step = probe.step;
        probe.advance(world)?;
        if probe.step != step {
            eprintln!("历史与多选 {:?} → {:?}，栈 {:?}，{}", step, probe.step, stacks(world), world.resource::<SceneEditorState>().status);
        }
        Ok((probe.step == Step::Done).then(|| probe.proof.take()))
    })
}

pub(in crate::standalone) fn diagnostic(world: &mut World) -> String {
    let Some(probe) = world.get_resource::<Probe>() else { return "；历史驱动未开始".into(); };
    let step = probe.step;
    let size = world.get::<Window>(probe.window).map(Window::physical_size);
    let mut roots = world.query::<(&ScenePlacementInstance, &Transform)>();
    let session = world.resource::<EditorAuthoringSession>();
    let display = session.draft.as_ref().map(|scene| {
        let height = PlacementTerrainSampler::from_sources(scene, None, session.terrain_revision)
            .and_then(|source| source.sample(8., 0.));
        let states = scene.placements.placements.iter().map(|record| {
            let pose = roots.iter(world).find(|(root, _)| root.is_active() && root.id() == record.id)
                .map(|(root, pose)| (root.matches_record(&scene.scene_id, record), pose.translation));
            (record.id.clone(), record.translation, pose)
        }).collect::<Vec<_>>();
        (height, states)
    });
    let labels = world.query::<(Entity, &Text)>().iter(world).filter_map(|(entity, text)|
        (ui_visible(world, entity) && !text.is_empty() && (text.contains("民居") || text.contains("可写")
            || text.contains("Editable") || text.contains("多个值") || text.contains("Mixed"))).then_some(text.as_str()))
        .take(12).collect::<Vec<_>>().join(" / ");
    format!("；历史步骤 {step:?}，客户区 {size:?}，栈 {:?}，显示 {display:?}，已选 {}，可见 {labels}，历史 {}，吸附 {}，地表 {}",
        stacks(world), world.resource::<PlacementSelectionSet>().members.len(), layout::history_text(world),
        world.resource::<PlacementTransformInputState>().relocation_armed(),
        crate::authoring::terrain_ground::cursor_validation_snapshot(world))
}

fn property(world: &mut World, action: Action) -> Option<Entity> {
    let mut clipped = None;
    for (e, button, node) in world.query_filtered::<(Entity, &SceneEditorPlacementTransformActionButton, &ComputedNode),
        Without<InteractionDisabled>>().iter(world) {
        if button.0 != action || node.is_empty() { continue; }
        if ui_visible(world, e) { return Some(e); }
        clipped = Some(e);
    }
    reveal_property_control(world, clipped?).ok()?;
    None
}

fn original_action(world: &mut World, action: EditorAction) -> Option<Entity> {
    source_mesh_entry::editor_button(world, action).filter(|button| bound_to_scene(world, *button))
}

impl Probe {
    /// 捕获首帧的物理位置。按钮在松手后可马上消失，清理帧不重新寻找别的可点动作。
    fn click(&mut self, world: &mut World, target: Option<Entity>) -> Result<bool, String> {
        let point = if let Some((point, _)) = self.click { point }
            else if let Some(target) = target { pointer_context(world, target)?.1 }
            else { return Ok(false); };
        Ok(pointer_click(world, &mut self.click, self.window, point, MouseButton::Left))
    }

    fn record(&mut self, world: &World) {
        self.proof["stacks"].as_array_mut().unwrap().push(json!(stacks(world)));
    }

    fn advance(&mut self, world: &mut World) -> Result<(), String> {
        use LanguagePass::*;
        use Step::*;
        let session = world.resource::<EditorAuthoringSession>();
        self.step = match self.step {
            Focus => {
                if !focus_validation_document(world)? || !open_scene_tree(world)? { return Ok(()); }
                if !displayed(world, &self.original, 0.) || !buildings::placement_ready(world)? { return Ok(()); }
                let session = world.resource::<EditorAuthoringSession>();
                if world.resource::<SceneEditorState>().dirty || session.has_scene_data_changes()
                    || !session.undo.saved_start() || stacks(world) != [0,0] {
                    return Err(format!("夹具首开未获得干净保存点，待补登记 {}，修订 {}",
                        session.current_draft_is_unedited_load_migration(), session.revision));
                }
                self.proof["baseline_sequence"] = json!(session.successful_save_sequence);
                if self.batch_only { Pick(0) } else { SelectHouse }
            }
            SelectHouse => {
                let target = scene_row(world, MODEL, false).and_then(|row| row_name(world, row));
                if !self.click(world, target)? { return Ok(()); }
                MoveMode
            }
            MoveMode => {
                if world.resource::<EditorGltfBrowserState>().selected_placement_id.as_deref() != Some(MODEL) { return Ok(()); }
                if self.click.is_none() && world.resource::<ViewportModeState>().mode == ViewportMode::Move { Drag(false, 0) }
                else {
                    let button = air_wall::mode_button(world, ViewportMode::Move);
                    if !self.click(world, button)? { return Ok(()); }
                    Drag(false, 0)
                }
            }
            Drag(reject, frame) => {
                if frame == 0 {
                    if world.resource::<ViewportModeState>().mode != ViewportMode::Move { return Ok(()); }
                    self.drag = air_wall::axis_drag(world, Vec3::ZERO, MoveAxis::X, 2.);
                }
                let Some(pointer) = self.drag else { return Ok(()); };
                if frame == 1 && !super::tree_pointer_at(world, pointer.0, None, pointer.1) {
                    air_wall::drag(world, pointer, 0);
                    return Ok(());
                }
                if reject && frame == 2 {
                    if !world.resource::<SceneEditorState>().status.contains("联合整平需要真实地形表层") {
                        return Err("已开启整平却没有明确拒绝缺少真实地面命中的手柄".into());
                    }
                    air_wall::drag(world, pointer, 3);
                    Released(true)
                } else if frame < 3 {
                    air_wall::drag(world, pointer, frame);
                    Drag(reject, frame + 1)
                } else {
                    if draft(world) != self.original || stacks(world) != [0,0] || world.resource::<SceneEditorState>().dirty {
                        return Err("手柄预览期间提前修改了草稿、历史或脏位".into());
                    }
                    let Some((_, _, _, _, source, pose)) = world.resource::<PlacementMoveState>().embedded_single() else {
                        return Err(format!("未保持民居手柄捕获：{}", world.resource::<SceneEditorState>().status));
                    };
                    if source != &self.original[0] || !world.resource::<ButtonInput<MouseButton>>().pressed(MouseButton::Left) {
                        return Err("手柄目标变化或左键提前释放".into());
                    }
                    // 系统光标和视口归一化坐标可能跨帧更新。只重复移动，仍须见到本次实际预览才能取消。
                    if !super::tree_pointer_at(world, pointer.0, None, pointer.2)
                        || !(pose.transform_point3(Vec3::ZERO).x > 0.5) {
                        air_wall::drag(world, pointer, 2);
                        return Ok(());
                    }
                    key(world, KeyCode::Escape, Key::Escape, None)?;
                    air_wall::drag(world, pointer, 3);
                    Released(false)
                }
            }
            Released(rejected) => {
                if world.resource::<PlacementMoveState>().owns_mouse() { return Ok(()); }
                if stacks(world) != [0,0] || world.resource::<SceneEditorState>().dirty || draft(world) != self.original {
                    return Err(format!("取消或无效拖动改变了历史、脏位或原稿：栈 {:?}，脏 {}，记录一致 {}",
                        stacks(world), world.resource::<SceneEditorState>().dirty, draft(world) == self.original));
                }
                if !displayed(world, &self.original, 0.) { return Ok(()); }
                if rejected {
                    self.proof["rejected_drag"] = json!(true);
                    Relocate
                } else {
                    self.proof["cancelled_drag"] = json!(true);
                    // 仅设置与单栋工具相同的输入选项，后续必须从吸附地面走原命中和后台校验。
                    world.resource_mut::<BuildingPlacementControls>().level_terrain = true;
                    Drag(true, 0)
                }
            }
            Relocate => {
                if !buildings::placement_ready(world)? { return Ok(()); }
                let button = property(world, Action::Relocate);
                if !self.click(world, button)? { return Ok(()); }
                Ground
            }
            Ground => {
                let (_, point) = viewport_point(world, Vec3::new(8., 0., 0.))?;
                if self.click.is_none() {
                    if !world.resource::<PlacementTransformInputState>().relocation_armed() { return Ok(()); }
                    move_cursor(world, self.window, point);
                    if !world.resource::<SceneCursorHit>().cursor_world.is_some_and(|hit|
                        hit.xz().distance(Vec2::new(8., 0.)) < 0.45) { return Ok(()); }
                }
                if !pointer_click(world, &mut self.click, self.window, point, MouseButton::Left) { return Ok(()); }
                Moved
            }
            Moved => {
                if session.undo.is_empty() {
                    let status = &world.resource::<SceneEditorState>().status;
                    if status.contains("没有命中") || status.contains("查询失败") || status.contains("尚未就绪，请稍后重新单击") {
                        let reason = format!("民居地表点击未采用：{status}");
                        return Err(reason + &diagnostic(world));
                    }
                    return Ok(());
                }
                let Some(EditorCommand::BuildingSparseTerrainChanged(change)) = session.undo.last().map(EditorCommand::unscoped)
                    else { return Err("民居移动未生成联合整平历史".into()); };
                let BuildingPlacementChange::Changed { before, after, .. } = &change.placement
                    else { return Err("移动民居意外生成新增记录".into()); };
                if before != &self.original[0] || after.translation != [8., 1., 0.] || stacks(world) != [1,0]
                    || !change.heights.iter().any(|h| (h.x, h.z, h.before, h.after) == (20, 16, 0, 1f32.to_bits())) {
                    return Err("整平未形成一笔民居和真实落点高度的联合历史".into());
                }
                self.moved = self.original.clone();
                self.moved[0] = after.clone();
                self.proof["moved"] = json!(after);
                self.proof["heights"] = json!(change.heights.iter().map(|h| (h.x,h.z,h.before,h.after)).collect::<Vec<_>>());
                if !displayed(world, &self.moved, 1.) { return Ok(()); }
                self.record(world);
                Tip(Hint::Undo, Original)
            }
            Tip(hint, pass) => {
                let (action, name) = match hint {
                    Hint::Undo => (EditorAction::Undo, "undo"),
                    Hint::MenuUndo => (EditorAction::Undo, "menu-undo"),
                    Hint::Redo => (EditorAction::Redo, "redo"),
                };
                if hint == Hint::MenuUndo && pass != Original && layout::menu_undo(world)
                    .is_none_or(|entity| self.proof["tips"][name]["button"] != entity.to_bits()) {
                    return Err("切换提示语言时更多菜单关闭或撤销按钮被替换".into());
                }
                if !self.layouts.tip_language(world, pass == Alternate) { return Ok(()); }
                let Some(button) = original_action(world, action) else { return Ok(()); };
                let (_, point) = pointer_context(world, button)?;
                move_cursor(world, self.window, point);
                if world.get::<UiInteraction>(button) != Some(&UiInteraction::Hovered) { return Ok(()); }
                let Some((text, detail)) = layout::tip(world, button, hint) else { return Ok(()); };
                if pass == Restored {
                    // 必须等原偏好、提示和原控件一起恢复，不能拿刚才的外语截图代替恢复后的点击资格。
                    if self.proof[name] != text || self.proof["tips"][name] != detail {
                        return Err(format!("恢复原语言后 {name} 的实际提示或目标发生变化"));
                    }
                    match hint {
                        Hint::Undo => More,
                        Hint::MenuUndo => Replay(false, false),
                        Hint::Redo => Replay(false, true),
                    }
                } else {
                    let key = if pass == Alternate { format!("{name}-alt") } else { name.to_owned() };
                    self.proof[&key] = json!(text);
                    self.proof["tips"][&key] = detail;
                    request_screenshot(world, &format!("history-{key}.png"))?;
                    CapturedTip(hint, if pass == Original { Alternate } else { Restored })
                }
            }
            CapturedTip(hint, next) => {
                if !air_wall::captured(world)? { return Ok(()); }
                Tip(hint, next)
            }
            More | Menu => {
                let Some(button) = named(world, "更多操作") else { return Ok(()); };
                if self.click.is_none() {
                    // 顶栏菜单由操作系统前台窗口控制。只请求本夹具窗口激活，不写焦点标志或菜单状态。
                    bevy::winit::WINIT_WINDOWS.with_borrow(|windows| {
                        if let Some(view) = windows.get_window(self.window) && !view.has_focus() { view.focus_window(); }
                    });
                }
                if self.click.is_some_and(|(_, frame)| frame == 1)
                    && world.get::<UiInteraction>(button) != Some(&UiInteraction::Hovered) {
                    let (_, point) = pointer_context(world, button)?;
                    self.click = Some((point, 1));
                    move_cursor(world, self.window, point);
                    return Ok(());
                }
                if !self.click(world, Some(button))? { return Ok(()); }
                if !world.get::<feathrise_editor_ui::EditorButtonClick>(button).is_some_and(|click| click.is_clicked()) {
                    return Err(format!("更多操作未收到释放点击，交互状态 {:?}", world.get::<UiInteraction>(button)));
                }
                if self.step == More { OpenHistory } else { Tip(Hint::MenuUndo, Original) }
            }
            OpenHistory => {
                let toggle = world.query_filtered::<Entity, With<HistoryToggle>>().iter(world).find(|&e| ui_visible(world, e));
                if !self.click(world, toggle)? { return Ok(()); }
                ShowHistory
            }
            ShowHistory | ShowChests => {
                let history = self.step == ShowHistory;
                if !self.layouts.advance(world, self.window, history, &mut self.proof["layouts"])? { return Ok(()); }
                if history { OpenAsset } else { SetLod }
            }
            OpenAsset => {
                world.resource_mut::<SceneEditorState>().selected_asset = Some(ASSET_PATH.into());
                world.resource_mut::<SceneEditorSidebarState>().reveal_asset_properties();
                world.write_message(OpenAssetPreview { path: ASSET_PATH.into() });
                Asset
            }
            Asset => {
                let path = world.resource::<DocumentState>().asset_root().join(ASSET_PATH);
                let asset = world.resource::<AssetPreviewState>();
                let model = world.resource::<AnimationEditorState>().sessions.get(&path);
                if !world.resource::<AssetPreviewWorkspace>().central_active
                    || !model.is_some_and(|s| asset.displayed_model_document(&s.document).is_some()) { return Ok(()); }
                let text = layout::history_text(world);
                if !text.contains("probe.glb") || !text.contains("0/0") { return Ok(()); }
                if text.contains("民居") || source_mesh_entry::editor_button(world, EditorAction::Undo).is_some()
                    || stacks(world) != [1, 0] { return Err("独立 GLB 显示或启用了场景的撤销".into()); }
                self.proof["asset_isolated"] = json!(true);
                request_screenshot(world, "history-asset.png")?;
                AssetCaptured
            }
            AssetCaptured => {
                if !air_wall::captured(world)? { return Ok(()); }
                Return
            }
            Return => {
                let tab = source_mesh_entry::scene_tab(world);
                if !self.click(world, tab)? { return Ok(()); }
                Back
            }
            Back => {
                if world.resource::<PresetWorkspaceState>().active_tab != PresetWorkspaceTab::Scene
                    || !layout::history_text(world).contains("民居") || !open_scene_tree(world)?
                    || !displayed(world, &self.moved, 1.) { return Ok(()); }
                Narrow
            }
            Narrow => {
                let Some(width) = self.layouts.resize(world, self.window, true)? else { return Ok(()); };
                if source_mesh_entry::editor_button(world, EditorAction::Undo).is_some() {
                    return Err("窄窗撤销未收进更多菜单".into());
                }
                self.proof["menu_width"] = json!(width);
                Menu
            }
            Replay(batch, redo) => {
                let button = original_action(world, if redo { EditorAction::Redo } else { EditorAction::Undo });
                if !batch && !redo && self.click.is_none_or(|(_, frame)| frame <= 1)
                    && button.is_none_or(|e| Some(e) != layout::menu_undo(world)
                        || self.proof["tips"]["menu-undo"]["button"] != e.to_bits()
                        || world.get::<UiInteraction>(e) != Some(&UiInteraction::Hovered)) {
                    return Err("菜单撤销按下前失去了原悬停按钮".into());
                }
                if !self.click(world, button)? { return Ok(()); }
                Applied(batch, redo)
            }
            Applied(batch, redo) => {
                let index = batch as usize + redo as usize;
                let records = [&self.original, &self.moved, &self.edited][index];
                if stacks(world) != [index, usize::from(!redo)]
                    || !displayed(world, records, if index == 0 { 0. } else { 1. }) { return Ok(()); }
                if !batch && !redo {
                    let text = layout::history_text(world);
                    if !text.contains("0/1") || !(text.contains("保存点 0") || text.contains("Saved 0")) { return Ok(()); }
                    if !world.resource::<EditorAuthoringSession>().undo.saved_start() {
                        return Err("原历史已丢失保存锚点，不能仅按游标 0 推断返回保存点".into());
                    }
                    self.proof["returned_to_saved"] = json!(true);
                    self.proof["saved_caption"] = json!(text);
                }
                self.record(world);
                match (batch, redo) {
                    (false, false) => Restore,
                    (false, true) => CloseHistory,
                    (true, false) => Replay(true, true),
                    (true, true) => Done,
                }
            }
            Restore => {
                if self.layouts.resize(world, self.window, false)?.is_none() { return Ok(()); }
                let session = world.resource::<EditorAuthoringSession>();
                Inspect(session.revision, session.successful_save_sequence)
            }
            Inspect(revision, saved) | Inspected(revision, saved) => {
                let editor = world.resource::<SceneEditorState>();
                if editor.undo_requested || editor.redo_requested || editor.save_requested || session.saving
                    || session.successful_save_sequence != saved || session.revision != revision
                    || stacks(world) != [0, 1] || draft(world) != self.original
                    || !layout::history_text(world).contains("0/1") {
                    return Err("只读历史行点击触发了撤销、重做、保存或草稿变化".into());
                }
                if matches!(self.step, Inspect(..)) {
                    // 在游标 0 点击未来的第 1 笔，松手后再多观察一帧，避免漏过延迟消费的请求。
                    if !layout::inspect_entry(world, self.window, &mut self.click, &mut self.proof["read_only_hit"])? {
                        return Ok(());
                    }
                    Inspected(revision, saved)
                } else {
                    self.proof["read_only"] = json!(true);
                    // 浮窗悬停期间顶栏被禁用。先离开实点的历史行，再找已恢复资格的原重做按钮。
                    layout::leave_panel(world, self.window)?;
                    Tip(Hint::Redo, Original)
                }
            }
            CloseHistory => {
                if !layout::history_text(world).contains("1/1") { return Ok(()); }
                key(world, KeyCode::Escape, Key::Escape, None)?;
                Pick(0)
            }
            Pick(index) => {
                if !layout::history_text(world).is_empty() { return Ok(()); }
                let target = scene_row(world, CHESTS[index], false).and_then(|row| row_name(world, row));
                if index != 0 && target.is_some() && self.click.is_none() {
                    key_state(world, self.window, KeyCode::ControlLeft, Key::Control, ButtonState::Pressed);
                }
                if !self.click(world, target)? { return Ok(()); }
                if index != 0 { key_state(world, self.window, KeyCode::ControlLeft, Key::Control, ButtonState::Released); }
                Picked(index)
            }
            Picked(index) => {
                let selection = world.resource::<PlacementSelectionSet>();
                if !selection.ready_for(session) || selection.members.len() != index + 1
                    || !CHESTS[..=index].iter().all(|id| selection.contains(id)) { return Ok(()); }
                if index + 1 < CHESTS.len() { Pick(index + 1) }
                else if self.batch_only { SetLod }
                else { ShowChests }
            }
            SetLod => {
                let button = property(world, Action::DisplayLodOriginal);
                if !self.click(world, button)? { return Ok(()); }
                self.edited = if self.batch_only { self.original.clone() } else { self.moved.clone() };
                for record in &mut self.edited[1..=2] {
                    record.mesh_lod.get_or_insert_default().display = MeshLodMode::Disabled;
                }
                Edited
            }
            Edited => {
                let (undo, height) = if self.batch_only { (1, 0.) } else { (2, 1.) };
                if stacks(world) != [undo, 0] || !displayed(world, &self.edited, height) { return Ok(()); }
                self.record(world);
                if self.batch_only { Done } else { Replay(true, false) }
            }
            Done => Done,
        };
        Ok(())
    }
}
