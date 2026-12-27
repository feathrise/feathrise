//! 角色自身的人形定义和跨文件映射共用选骨、分页和结构历史。前者只编辑当前模型一列。
use super::{view::{button, wrap}, *};
use crate::retarget::Plan;
use bevy::tasks::{AsyncComputeTaskPool, Task, futures::check_ready};
use feathrise_editor_core::retirement::AuthoringRetirement;
use feathrise_editor_ui::localization::EditorLocale;

const ROWS: usize = 5;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Action {
    Toggle, Definition, Row(usize), Prev, Next, Pick(usize), Clear, Back, Auto, Apply,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode { Profile, Definition }

#[derive(Component, Default, Clone, Copy)]
pub(super) struct Pane;
#[derive(Component, Clone, Copy)]
pub(super) struct Caption(Option<usize>);

fn text(index: Option<usize>) -> impl Scene {
    bsn! { ~{Caption(index)} Text("") Pickable::IGNORE TextColor(colors::TEXT_PRIMARY)
        Node { width: percent(100), min_width: px(0) }
        TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(metrics::FONT_CONTROL) } }
}

fn row(i: usize) -> impl Scene {
    bsn! { InteractionButton ~{Button::Map(Action::Row(i))}
        Node { width: percent(100), min_height: px(24), padding: UiRect::horizontal(px(4)),
            align_items: AlignItems::Center, border: UiRect::all(px(1)) }
        BackgroundColor(colors::SLOT_BG) BorderColor::all(colors::COPPER_BORDER_WEAK)
        Children [@text(Some(i))] }
}

pub(super) fn scene() -> impl Scene {
    use Action::*;
    bsn! { Pane Node { display: Display::None, width: percent(100), min_width: px(0),
        flex_shrink: 0., flex_direction: FlexDirection::Column, row_gap: px(2) }
        Children [ @text(None)--
            @row(0)-- @row(1)-- @row(2)-- @row(3)-- @row(4)--
            ~{wrap()} Children [
                @button(Button::Map(Prev), "上一页")-- @button(Button::Map(Next), "下一页")--
                @button(Button::Map(Pick(0)), "指定源骨")-- @button(Button::Map(Pick(1)), "指定目标骨")--
                @button(Button::Map(Clear), "留空")-- @button(Button::Map(Back), "返回")--
                @button(Button::Map(Auto), "重新匹配")-- @button(Button::Map(Apply), "应用方案") ] ] }
}

#[derive(Default)]
pub(super) struct Editor {
    mode: Option<Mode>,
    task: Option<Task<Result<Plan, String>>>,
    plan: Option<Arc<Plan>>,
    row: usize,
    page: usize,
    pick: Option<usize>,
}

impl Editor {
    pub(super) fn open(&self) -> bool { self.mode.is_some() }

    pub(super) fn close(&mut self) {
        // 关闭或换标签时旧任务仍占用工作槽，直到实际完成。
        self.mode = None;
        self.pick = None;
        self.page = 0;
        self.row = 0;
    }

    fn count(&self, plan: &Plan) -> usize {
        self.pick.map_or(plan.rows.len(), |side| plan.choices[side].len())
    }

    pub(super) fn button(&self, action: Action, can_paste: bool, can_define: bool) -> (bool, bool) {
        use Action::*;
        let defining = self.mode == Some(Mode::Definition);
        if action == Toggle { return (can_paste && !defining, self.mode == Some(Mode::Profile)); }
        if action == Definition { return (can_define && self.mode != Some(Mode::Profile), defining); }
        let enabled = if defining { can_define } else { can_paste };
        let Some(plan) = self.plan.as_ref().filter(|_| enabled && self.open() && self.task.is_none())
            else { return (false, false); };
        let offset = self.page * ROWS;
        let count = self.count(plan);
        match action {
            Row(slot) => (offset + slot < count, self.pick.map_or(self.row == offset + slot, |side|
                plan.choices[side].get(offset + slot).copied() == plan.rows[self.row].chosen[side])),
            Prev => (offset > 0, false),
            Next => (offset + ROWS < count, false),
            Clear | Back => (self.pick.is_some(), false),
            Pick(0) if defining => (false, false),
            _ => (self.pick.is_none(), false),
        }
    }
}

pub(super) fn input(action: Action, panel: &mut State, state: &mut AnimationEditorState,
    target: &Arc<AnimationDocument>) -> Result<(), String> {
    use Action::*;
    let edit = &mut panel.mapping;
    if matches!(action, Toggle | Definition) && edit.open() {
        edit.close();
        state.status.clear();
        return Ok(());
    }
    let mode = match action {
        Definition => Mode::Definition,
        Toggle => Mode::Profile,
        _ => {
            if !edit.button(action, true, true).0 { return Ok(()); }
            edit.mode.ok_or("映射面板已关闭")?
        }
    };
    let source = if mode == Mode::Definition { None } else {
        Some(panel.copied.as_ref().filter(|copy| copy.kind() == ContentKind::Animation && copy.root == panel.root)
            .ok_or("请先复制来源文件的动作")?.document.clone())
    };
    if matches!(action, Toggle | Definition | Auto) {
        if edit.task.is_some() { return Err("正在完成上一份映射，请稍候".into()); }
        edit.close();
        edit.mode = Some(mode);
        // 重新匹配失败时仍允许继续修改原草稿。重新打开则不接续已关闭的文档或模式。
        let old = if action == Auto { None } else { edit.plan.take() };
        let target = target.clone();
        edit.task = Some(AsyncComputeTaskPool::get().spawn(async move {
            drop(old);
            match source {
                Some(source) => Plan::prepare(&source, &target, action != Auto),
                None => Plan::definition(&target, action != Auto),
            }
        }));
        state.status = if mode == Mode::Definition { "正在读取当前模型的人形定义" } else { "正在核对来源与目标骨架" }.into();
        return Ok(());
    }
    let plan = edit.plan.as_mut().ok_or("映射加载中")?;
    match action {
        Row(slot) => {
            let position = edit.page * ROWS + slot;
            if let Some(side) = edit.pick.take() {
                let selected = plan.choices[side][position];
                Arc::get_mut(plan).ok_or("方案正在写入")?.assign(edit.row, side, Some(selected));
                edit.page = edit.row / ROWS;
            } else { edit.row = position; }
        }
        Pick(side) => {
            edit.pick = Some(side);
            let current = plan.rows[edit.row].chosen[side];
            edit.page = current.and_then(|i| plan.choices[side].binary_search(&i).ok()).unwrap_or(0) / ROWS;
        }
        Back | Clear => {
            if action == Clear && let Some(side) = edit.pick {
                Arc::get_mut(plan).ok_or("方案正在写入")?.assign(edit.row, side, None);
            }
            edit.pick = None;
            edit.page = edit.row / ROWS;
        }
        Prev | Next => {
            if action == Prev { edit.page -= 1; } else { edit.page += 1; }
            if edit.pick.is_none() { edit.row = edit.page * ROWS; }
        }
        Apply => {
            let plan = plan.clone();
            let frozen = target.clone();
            state.stop_rig_preview();
            state.queue_structure_edit_if_changed(target.source_path(), target, move |draft| {
                if let Some(source) = source {
                    // 应用时只核对骨架。已确认留空的可选轨随方案保存，在每个实际片段上独立检查。
                    plan.mapping()?;
                    draft.set_humanoid_profile(&plan.key, &plan.profile(&source, &frozen))
                } else {
                    draft.set_joint_definition(&plan.choices[1], &plan.joint_definition(&frozen)?)
                }
            })?;
        }
        Toggle | Definition | Auto => {}
    }
    Ok(())
}

pub(super) fn poll(mut panel: ResMut<State>, mut state: ResMut<AnimationEditorState>,
    mut retire: Option<ResMut<AuthoringRetirement>>) {
    if let Some(result) = panel.bypass_change_detection().mapping.task.as_mut().and_then(check_ready) {
        panel.mapping.task = None;
        match result {
            Ok(plan) => {
                if panel.mapping.open() { state.status.clear(); }
                let old = panel.mapping.plan.replace(Arc::new(plan));
                if let Some(retire) = retire.as_deref_mut() { retire.push(old); }
            }
            Err(error) if panel.mapping.open() => {
                if panel.mapping.plan.is_none() { panel.mapping.close(); }
                state.status = error;
            }
            Err(_) => {}
        }
    }
    if !panel.mapping.open() && panel.mapping.plan.is_some() {
        let plan = panel.mapping.plan.take();
        if let Some(retire) = retire.as_deref_mut() { retire.push(plan); }
    }
}

pub(super) fn labels(panel: Res<State>, selection: Res<GlbTreeSelection>, locale: Option<Res<EditorLocale>>,
    mut pane: Query<&mut Node, With<Pane>>, mut captions: Query<(&Caption, &mut Text)>) {
    if !panel.is_changed() && !selection.is_changed() && !locale.as_ref().is_some_and(|l| l.is_changed()) { return; }
    let english = locale.as_deref() == Some(&EditorLocale::English);
    let edit = &panel.mapping;
    let defining = edit.mode == Some(Mode::Definition);
    let visible = edit.open() && edit.plan.is_some() && edit.task.is_none()
        && (defining || view::clip_context(&selection, panel.path.as_deref()));
    for mut node in &mut pane { node.display = if visible { Display::Flex } else { Display::None }; }
    let (Some(plan), Some(target)) = (&edit.plan, &panel.shown) else { return; };
    if !visible { return; }
    let docs = [panel.copied.as_ref().map_or(target, |c| &c.document), target];
    let pages = edit.count(plan).div_ceil(ROWS);
    let page = edit.page + 1;
    for (caption, mut text) in &mut captions {
        let value = match (caption.0, edit.pick) {
            (None, None) if defining && english => format!("{} · Humanoid  {page}/{pages}\nSelect a role, then a target bone. * Required. Clearing an optional role restores name matching. Apply and save the GLB.",
                if plan.saved { "Saved" } else { "Auto match" }),
            (None, None) if defining => format!("{} · 人形定义  {page}/{pages}\n先选部位再指定目标骨。* 为必需项，可选项留空时按骨名匹配。应用后保存 GLB。",
                if plan.saved { "已加载定义" } else { "自动匹配" }),
            (None, None) if english => format!("{} · Motion → Character  {page}/{pages}\nIn-place rotation preserves bone length. Review blank optional targets before applying. Save the GLB to reuse.",
                if plan.saved { "Saved map" } else { "Auto match" }),
            (None, None) => format!("{} · 动作 → 角色  {page}/{pages}\n原地旋转，保留角色骨长。请核对留空的可选目标骨，应用并保存 GLB 后复用。",
                if plan.saved { "已加载方案" } else { "自动匹配" }),
            (None, Some(side)) => {
                let label = if english { ["Pick source", "Pick target"] } else { ["指定源骨", "指定目标骨"] };
                format!("{} · {}  {page}/{pages}", plan.rows[edit.row].role, label[side])
            }
            (Some(slot), Some(side)) => {
                let Some(&i) = plan.choices[side].get(edit.page * ROWS + slot) else { continue };
                format!("{} · {}", i, docs[side].nodes[i].name)
            }
            (Some(slot), None) => {
                let Some(pair) = plan.rows.get(edit.page * ROWS + slot) else { continue };
                let empty = if english { "Unassigned" } else { "未指定" };
                let bone = |side: usize| pair.chosen[side].map_or(empty, |i| docs[side].nodes[i].name.as_str());
                let to = bone(1);
                if defining {
                    let required = feathrise_editor_animation_model::retarget::CORE_JOINTS.contains(&pair.role.as_str());
                    format!("{}{} · {to}", if required { "* " } else { "" }, pair.role)
                } else if bone(0) == to { format!("{} · {to}", pair.role) }
                else { format!("{} · {} → {to}", pair.role, bone(0)) }
            }
        };
        if text.as_str() != value { **text = value; }
    }
}

#[cfg(test)]
mod tests;
