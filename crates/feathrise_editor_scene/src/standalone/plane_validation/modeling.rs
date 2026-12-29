//! 平面专项可选扩展。真实选面后分离，切换编辑对象标记 B，合并后分别撤销两次。
//! 完成原有 UV、绘制操作后追加修改器，保存前切回基础以同时检查材质和配方。
use super::*;
use crate::authoring::source_glbs::surface::SurfaceSession;
use crate::standalone::validation_fixture::ui_visible;
use feathrise_editor_core::{EditorLocalePreference as Preference, EditorSettings};
use feathrise_editor_ui::localization::EditorLocale;
use crate::authoring::mesh_edit::ModifierAction;
use feathrise_editor_mesh_model::tools::ObjectAction;

pub(super) fn advance(world: &mut World, state: &mut PlaneFixture, record: &ScenePlacementRecord) -> Result<(), String> {
    use MeshEditAction::{Kind, Modifier, Object, Toggle};
    use ModifierAction::*;
    use ObjectAction::*;
    if state.phase == 88 && world.contains_resource::<MarkLayouts>() {
        world.resource_scope(|world, mut layouts: Mut<MarkLayouts>| layouts.advance(world, state))?;
        if state.phase == 89 { world.remove_resource::<MarkLayouts>(); }
        return Ok(());
    }
    let edit = world.resource::<MeshEditState>();
    let draft = world.resource::<EditorAuthoringSession>().draft.as_ref().ok_or("验收场景已关闭")?;
    let records = &draft.placements.placements;
    let count = records.len();
    let available = !edit.releasing_mouse()
        && !world.resource::<crate::resources::SceneEditorNumericScrubMouseGuard>().blocked();
    let ready = available && edit.input_ready();
    let faces = edit.mesh_counts().map(|m| m[2]).unwrap_or_default();
    let modifiers = edit.modifiers().unwrap_or_default();
    let previous = state.modeling.as_ref().and_then(|p| p["placements"].as_u64()).unwrap_or_default() as usize;
    let command = match state.phase {
        84 if ready => Kind(MeshElementKind::Face),
        85 if state.brush.is_some() || ready && edit.kind == MeshElementKind::Face => {
            let point = Vec3::from_array(record.translation) + Vec3::new(-1.8, 0., 0.9);
            let (window, cursor) = super::super::scene_tree::viewport_point(world, point)?;
            if crate::ui::file_manager_validation::pointer_click(world, &mut state.brush, window, cursor, MouseButton::Left) {
                state.phase += 1;
            }
            return Ok(());
        }
        86 if ready && edit.selected_count() == 1 && edit.object_action_available(Separate) => {
            state.modeling = Some(serde_json::json!({"placements":count}));
            Object(Separate)
        }
        87 if ready && faces == 3 && count == previous + 1 => Toggle,
        88 if ready && edit.mesh_counts() == Some([4, 4, 1]) && edit.object_action_available(MarkOperand) => {
            if std::env::var("FEATHRISE_MESH_MARK_VALIDATION").as_deref() == Ok("1") {
                let index = edit.scene_document.as_ref().ok_or("标记 B 缺少编辑文档")?.input.index;
                if count != previous + 1 || index == 0 || records.get(index - 1).is_none_or(|r| r.id != record.id) {
                    return Err("编辑对象不是刚分离的 B".into());
                }
                let id = records.get(index).ok_or("分离的 B 已消失")?.id.clone();
                state.started = std::time::Instant::now();
                return MarkLayouts::begin(world, id);
            }
            Object(MarkOperand)
        }
        89 if ready && edit.object_action_available(ClearOperand) => Toggle,
        90 if ready && faces == 3 && edit.object_action_available(Join) => Object(Join),
        88 | 90 | 110 if available && !edit.active() => {
            let target = if state.phase == 88 { records.iter().position(|r| r.id == record.id)
                .and_then(|i| records.get(i + 1)).ok_or("缺少分离后的摆放")?.clone() } else { record.clone() };
            enter(world, &target);
            return Ok(());
        }
        91 | 92 if ready && ((state.phase == 91 && count == previous && faces == 4)
            || (state.phase == 92 && count == previous + 1 && faces == 3)) => {
            state.pulse = Some(world.spawn((SceneEditorActionButton(EditorAction::Undo), feathrise_editor_ui::EditorButtonClick::triggered())).id());
            state.phase += 1;
            return Ok(());
        }
        93 if ready && count == previous && state.after.as_ref() == Some(record) && edit.mesh_counts() == Some([9, 12, 4]) => {
            state.started = std::time::Instant::now();
            state.precision_before = edit.validation_mesh();
            state.uv_revision = world.resource::<EditorAuthoringSession>().revision;
            state.phase = 94;
            return Ok(());
        }
        110 if ready && !edit.paint_open() && edit.modifier_available(Solidify(10)) => {
            state.started = std::time::Instant::now();
            Modifier(Solidify(10))
        }
        111 if ready && modifiers.solidify_mm == 10 && faces == 16 => Modifier(Bevel(1)),
        112 if ready && modifiers.bevel_mm == 1 && modifiers.bevel_segments == 3 && faces > 16 => Modifier(Segments(1)),
        113 if ready && modifiers.bevel_segments == 4 && faces > 16 => {
            state.modeling.as_mut().ok_or("缺少网格组合证据")?["single_faces"] = faces.into();
            Modifier(Array(1))
        }
        114 if ready && modifiers.array_count == 2 => {
            if state.modeling.as_ref().is_none_or(|proof| proof["single_faces"] != faces / 2) || faces % 2 != 0 {
                return Err("阵列未保留两个完整副本".into());
            }
            Modifier(Axis)
        }
        115 if ready && modifiers.array_axis == 1 => {
            capture(world, "plane-stack.png")?;
            state.phase += 1;
            return Ok(());
        }
        116 => {
            let Some(mut capture) = world.get_resource_mut::<Capture>() else { return Ok(()); };
            let Some(result) = check_ready(&mut capture.0) else { return Ok(()); };
            result?;
            world.remove_resource::<Capture>();
            // 截图回执只消费一次。按钮悬停、按下与松开由下一阶段跨帧驱动。
            state.phase += 1;
            return Ok(());
        }
        117 if ready => Modifier(ToggleBase),
        118 if ready && modifiers.show_base && edit.mesh_counts() == Some([9, 12, 4]) => {
            state.modeling.as_mut().ok_or("缺少修改器证据")?["screenshot"] = "plane-stack.png".into();
            action(world, Toggle);
            state.phase = 31;
            return Ok(());
        }
        _ => return Ok(()),
    };
    if matches!(command, Object(_) | Modifier(_)) {
        // 使用实际可见控件。展开“更多”后保留当前步骤，后续参数必须能在一次展开中连续调节。
        let window = world.query_filtered::<Entity, With<bevy::window::PrimaryWindow>>().single(world).map_err(|e| e.to_string())?;
        if matches!(state.phase, 86 | 88 | 90 | 110)
            && crate::viewport::modes::validation_mesh_button(world, Some(command)).is_none() {
            click_here(world, state, window, None)?;
            return Ok(());
        }
        return mesh_click(world, state, window, Some(command));
    }
    action(world, command);
    state.phase += 1;
    Ok(())
}

// 同一份未保存的分离结果切四种布局。每次都走真实“更多”和按钮松手，
// 前三次清除后再标记，最后保留 B 给原有的合并、撤销及保存流程。

const LAYOUTS: [(Preference, bool, &str, &str); 4] = [
    (Preference::Chinese, false, "plane-mark-zh-wide.png", "plane-marked-zh-wide.png"),
    (Preference::English, false, "plane-mark-en-wide.png", "plane-marked-en-wide.png"),
    (Preference::English, true, "plane-mark-en-narrow.png", "plane-marked-en-narrow.png"),
    (Preference::Chinese, true, "plane-mark-zh-narrow.png", "plane-marked-zh-narrow.png"),
];

#[derive(Clone, Copy, Debug)]
enum Step { Layout, Show, Capture, Click, Confirm }

#[derive(Resource)]
struct MarkLayouts {
    window: Entity,
    size: UVec2,
    narrow: UVec2,
    maximized: bool,
    preference: Preference,
    locale: EditorLocale,
    id: String,
    revision: u64,
    index: usize,
    marked: bool,
    step: Step,
    proofs: Vec<serde_json::Value>,
}

fn native_window(window: Entity) -> Result<(UVec2, bool), String> {
    bevy::winit::WINIT_WINDOWS.with_borrow(|windows| windows.get_window(window).map(|window| {
        let size = window.inner_size();
        (UVec2::new(size.width, size.height), window.is_maximized())
    })).ok_or_else(|| "标记 B 缺少原生主窗口".into())
}

impl MarkLayouts {
    fn begin(world: &mut World, id: String) -> Result<(), String> {
        let (window, view) = world.query_filtered::<(Entity, &Window), With<bevy::window::PrimaryWindow>>()
            .single(world).map_err(|error| error.to_string())?;
        let (size, maximized) = native_window(window)?;
        let narrow = (Vec2::new(1180., 900.) * view.scale_factor()).round().as_uvec2()
            .min(UVec2::new(size.x * 4 / 5, size.y));
        world.insert_resource(Self {
            window, size, narrow, maximized, id,
            preference: world.resource::<EditorSettings>().ui_locale,
            locale: *world.resource::<EditorLocale>(),
            revision: world.resource::<EditorAuthoringSession>().revision,
            index: 0, marked: false, step: Step::Layout, proofs: Vec::new(),
        });
        Ok(())
    }

    fn advance(&mut self, world: &mut World, state: &mut PlaneFixture) -> Result<(), String> {
        use crate::viewport::modes::validation_mesh_button;
        use ObjectAction::{ClearOperand, Join, MarkOperand};
        let view = world.get::<Window>(self.window).ok_or("标记 B 主窗口已关闭")?;
        if !view.focused {
            if state.uv_click.is_some() { return Err("标记 B 点击期间失焦".into()); }
            return Ok(());
        }
        let edit = world.resource::<MeshEditState>();
        let session = world.resource::<EditorAuthoringSession>();
        if session.revision != self.revision || !edit.scene_document.as_ref().is_some_and(|doc|
            doc.input.main_scene() && doc.input.record.id == self.id && doc.input.current(session)) {
            return Err("标记 B 更换了分离对象或修改了原文档".into());
        }
        if !edit.input_ready() || edit.releasing_mouse()
            || world.resource::<crate::resources::SceneEditorNumericScrubMouseGuard>().blocked() { return Ok(()); }
        let marked = edit.object_action_available(ClearOperand);
        if edit.object_action_available(Join) || !edit.object_action_available(MarkOperand) {
            return Err("标记 B 的编辑对象或合并可用性不符".into());
        }
        if matches!(self.step, Step::Confirm) {
            // 松手和采用可能不在同一帧。等业务回执，绝不为等到通过而重发命令。
            if marked == self.marked { return Ok(()); }
            self.marked = marked;
            state.ticks = 0;
            self.step = if marked { Step::Show } else { self.index += 1; Step::Layout };
            return Ok(());
        }
        if marked != self.marked { return Err("未操作时 B 标记发生变化".into()); }
        let (preference, narrow, before, after) = LAYOUTS.get(self.index).copied()
            .unwrap_or((self.preference, false, "", ""));
        let locale = EditorLocale::resolve(preference, self.locale);
        let size = if narrow { self.narrow } else { self.size };
        let maximized = !narrow && self.maximized;
        let (actual, maximized_now) = native_window(self.window)?;
        // 先还原最大化，再改客户区。Bevy 请求的尺寸与系统实际回报可能相差一帧。
        if matches!(self.step, Step::Layout) {
            if maximized != maximized_now {
                world.get_mut::<Window>(self.window).unwrap().set_maximized(maximized);
                return Ok(());
            }
            if actual != size && !maximized {
                world.get_mut::<Window>(self.window).unwrap().resolution.set_physical_resolution(size.x, size.y);
            }
            eprintln!("标记 B 第 {} 组，语言 {preference:?}，窗口 {size:?}", self.index + 1);
            world.resource_mut::<EditorSettings>().ui_locale = preference;
            self.step = Step::Show;
            state.ticks = 0;
            return Ok(());
        }
        if maximized_now != maximized || actual != size || view.physical_size() != size
            || *world.resource::<EditorLocale>() != locale {
            state.ticks = 0;
            return Ok(());
        }
        if state.ticks < 2 { state.ticks += 1; return Ok(()); }
        if self.index == LAYOUTS.len() {
            if !marked || self.proofs.len() != LAYOUTS.len() { return Err("标记 B 截图或最终标记缺失".into()); }
            state.modeling.as_mut().ok_or("缺少建模验收记录")?["mark_layouts"] = serde_json::json!({
                "id":self.id, "revision":self.revision, "layouts":self.proofs, "restored_size":size.to_array(),
                "restored_locale":self.preference.as_str(), "marked":true
            });
            state.started = std::time::Instant::now();
            state.phase = 89;
            return Ok(());
        }
        let command = MeshEditAction::Object(if marked { ClearOperand } else { MarkOperand });
        match self.step {
            Step::Show => {
                let Some(button) = validation_mesh_button(world, Some(command)) else {
                    if validation_mesh_button(world, Some(MeshEditAction::Object(MarkOperand))).is_none() {
                        click_here(world, state, self.window, None)?;
                    }
                    return Ok(());
                };
                let label = locale.editor_label(if marked { "清除 B" } else { "标记为 B" });
                if !shows_text(world, button, label) || !ui_visible(world, button)
                    || hovered_center(world, self.window, button).is_none() {
                    state.ticks = 0;
                    return Ok(());
                }
                if marked {
                    let caption = world.resource::<MeshEditState>().operand_caption(locale).ok_or("已标记的 B 缺少名称")?;
                    let row = world.get::<ChildOf>(button).ok_or("缺少 B 所在的工具行")?.parent();
                    if !shows_text(world, row, &caption) { return Ok(()); }
                    self.proofs.push(serde_json::json!({"locale":preference.as_str(), "size":actual.to_array(),
                        "before":before, "after":after, "caption":caption}));
                }
                capture(world, if marked { after } else { before })?;
                self.step = Step::Capture;
            }
            Step::Capture => {
                let Some(mut task) = world.get_resource_mut::<Capture>() else { return Ok(()); };
                let Some(result) = check_ready(&mut task.0) else { return Ok(()); };
                result?;
                world.remove_resource::<Capture>();
                if marked && self.index + 1 == LAYOUTS.len() {
                    self.index += 1;
                    self.step = Step::Layout;
                } else { self.step = Step::Click; }
            }
            Step::Click => {
                if click_here(world, state, self.window, Some(command))? { self.step = Step::Confirm; }
            }
            Step::Layout | Step::Confirm => unreachable!(),
        }
        Ok(())
    }
}

fn shows_text(world: &World, parent: Entity, expected: &str) -> bool {
    world.get::<Children>(parent).is_some_and(|children| children.iter().any(|child|
        world.get::<Text>(child).is_some_and(|text| text.as_str() == expected) && ui_visible(world, child)))
}

// 复用公共悬停、按下和松手；子步骤完成后仍留在原第 88 步。
fn click_here(world: &mut World, state: &mut PlaneFixture, window: Entity, command: Option<MeshEditAction>) -> Result<bool, String> {
    let phase = state.phase;
    mesh_click(world, state, window, command)?;
    let sent = phase != state.phase;
    state.phase = phase;
    Ok(sent)
}
