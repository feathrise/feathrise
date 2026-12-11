//! 在角色通道夹具中从非默认骨骼修权，经原窗口按钮回到同一帧继续编辑。

use super::*;
use crate::ui::{asset_preview::weights::{PoseTarget, WeightEditor}, file_manager_validation::pointer_drag};
use feathrise_editor_animation_model::{data::AnimationDocument, media::{AssetPreviewCanvas, AssetPreviewNavigation},
    resources::Edit, view_math::AssetPreviewView};
use feathrise_editor_weights_model::components::Action as WeightAction;
use std::{collections::VecDeque, sync::Arc};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Step { Open, Clear, Point, Assign, Zoom, Zoomed, Finish, Verify, Screenshot, InsertKey, UndoKey, Reopen, Undo, Return, Clean }

pub(super) struct Run {
    step: Step,
    started: Instant,
    node: usize,
    channel: usize,
    history: usize,
    initial_document: Arc<AnimationDocument>,
    clip: usize,
    time: f32,
    tab: u64,
    view: AssetPreviewView,
    zoomed_extent: f32,
    drag: u8,
    target: Option<PoseTarget>,
    point: Option<Vec2>,
    vertex: Option<u32>,
    selected: usize,
    assigned: usize,
    diagnostics: VecDeque<String>,
}

fn click_weight(world: &mut World, fixture: &mut Fixture, action: WeightAction) -> Result<bool, String> {
    let button = world.query_filtered::<(Entity, &WeightAction, &ComputedNode, &InheritedVisibility),
        Without<bevy::ui::InteractionDisabled>>().iter(world).find_map(|(entity, role, layout, visible)| {
            (*role == action && !layout.is_empty() && visible.get()).then_some(entity)
        });
    if fixture.click.is_none() && let Some(button) = button
        && crate::standalone::validation_fixture::ui_visible(world, button)
    {
        // 撤销后骨骼属性会重新排版。实际命中此按钮后才按下，避免点击上一次布局的坐标。
        let point = world.get::<UiGlobalTransform>(button).ok_or("修权按钮尚未布局")?.translation.as_dvec2();
        let window = world.query_filtered::<Entity, With<PrimaryWindow>>().single(world).map_err(|e| e.to_string())?;
        crate::ui::file_manager_validation::move_cursor(world, window, point);
        if world.get::<feathrise_editor_ui::UiInteraction>(button) != Some(&feathrise_editor_ui::UiInteraction::Hovered) {
            return Ok(false);
        }
    }
    click_property_button(world, fixture, &format!("PoseRepair{action:?}"), button)
}

impl Run {
    pub(super) fn start(world: &World, node: usize) -> Result<Self, String> {
        let author = world.resource::<AnimationEditorState>();
        let session = author.current().ok_or("修权入口缺少动画")?;
        let tab = world.resource::<AssetPreviewWorkspace>().expanded.as_ref().ok_or("修权入口缺少角色标签")?;
        let channel = session.channel.ok_or("左上臂缺少可继续编辑的轨道")?;
        if !author.editable() || session.dirty() || session.document.nodes[node].name != "LeftUpperArm"
            || session.selected_node != Some(node) || session.position <= 0.0 || tab.path != TIMELINE_ANIMATION
        { return Err("修权夹具必须从正在编辑的左上臂和非零帧进入".into()); }
        Ok(Self {
            step: Step::Open, started: Instant::now(), node, channel, history: session.cursor,
            initial_document: session.document.clone(),
            clip: session.clip, time: session.position, tab: tab.id,
            view: world.resource::<AssetPreviewNavigation>().view, zoomed_extent: 0.0,
            drag: 0, target: None, point: None, vertex: None, selected: 0, assigned: 0,
            diagnostics: VecDeque::new(),
        })
    }

    /// 文件权重自动并入模型历史；局部权重会话转为干净不代表模型已落盘。
    fn committed(&self, author: &AnimationEditorState) -> bool {
        author.current().is_some_and(|session| session.cursor == self.history + 1 && session.dirty()
            && matches!(session.history.get(self.history), Some(Edit::Structure { before, .. })
                if Arc::ptr_eq(before, &self.initial_document)))
    }

    pub(super) fn advance(&mut self, world: &mut World, fixture: &mut Fixture) -> Result<Option<Value>, String> {
        let weights = world.resource::<WeightEditor>();
        let observed = weights.pose_repair_observation();
        let dirty = weights.dirty();
        // 只在身份变化时留存最近的真实状态；不能用诊断构造通过回执。
        let diagnostic = weights.pose_repair_diagnostic(world, self.time).to_string();
        if self.diagnostics.back() != Some(&diagnostic) {
            if self.diagnostics.len() == 8 { self.diagnostics.pop_front(); }
            println!("角色修权来源变化：{diagnostic}");
            self.diagnostics.push_back(diagnostic);
        }
        let author = world.resource::<AnimationEditorState>();
        let published = world.resource::<PreviewRuntime>().published_weight_time(author);
        let page = world.resource::<SceneEditorSidebarState>().right;
        let view = world.resource::<AssetPreviewNavigation>().view;
        if self.started.elapsed() > Duration::from_secs(25) {
            use feathrise_editor_weights_model::components::Label;
            let labels: Vec<_> = world.query::<(&Label, &Text)>().iter(world)
                .filter(|(label, text)| matches!(label, Label::Notice | Label::EntryNotice | Label::Joint | Label::Selection)
                    && !text.is_empty()).map(|(_, text)| text.0.clone()).collect();
            return Err(format!("角色修权窗口停在 {:?}，侧栏 {page:?}，点击 {:?}，点选阶段 {}，权重 {observed:?}，已改 {dirty}，面板 {labels:?}，姿态 {published:?}，视距 {} → {}；来源变化 {:?}；{}",
                self.step, fixture.click, self.drag, self.view.extent, view.extent, self.diagnostics, bridge::diagnostic(world)));
        }
        let author = world.resource::<AnimationEditorState>();
        let previous = self.step;
        match self.step {
            Step::Open | Step::Reopen => {
                if page == EditorRightSidebarTab::Weights && fixture.click.is_none() {
                    self.step = if self.step == Step::Open { Step::Clear } else { Step::Undo };
                } else if fixture.click.is_some() {
                    click_weight(world, fixture, WeightAction::OpenFromPose)?;
                } else if published == Some(self.time) {
                    let session = author.current().ok_or("撤销插帧后动画丢失")?;
                    if self.step == Step::Open {
                        // 首次进入还没有修权历史；只有插帧回退后的重开才应保留这一笔。
                        if session.cursor != self.history || !Arc::ptr_eq(&session.document, &self.initial_document) {
                            return Err("首次修权前模型文档或历史发生变化".into());
                        }
                    } else if session.cursor != self.history + 1 || session.document.clips[self.clip].channels[self.channel]
                        .keys.iter().any(|key| key.time == self.time) { return Ok(None); }
                    click_weight(world, fixture, WeightAction::OpenFromPose)?;
                }
            }
            Step::Clear => {
                let Some((node, selected, _)) = observed else { return Ok(None) };
                if node != self.node || author.editable() { return Err("修权没有接管所选左上臂和动画写入".into()); }
                // 必须先通过原按钮清空旧选区，才能证明接下来的单点来自本次真实点击。
                if selected == 0 && fixture.click.is_none() { self.step = Step::Point; }
                else { click_weight(world, fixture, WeightAction::Clear)?; }
            }
            Step::Point => {
                if page != EditorRightSidebarTab::Weights || published != Some(self.time) { return Ok(None); }
                if self.target.is_none() {
                    self.target = PoseTarget::start(world, 5, false, 0., None)?;
                    return Ok(None);
                }
                if self.point.is_none() {
                    let Some(point) = self.target.as_mut().expect("已准备点选目标").poll(world)? else { return Ok(None) };
                    self.point = Some(point.cursor);
                    self.vertex = Some(point.vertex);
                }
                let target = self.target.as_ref().expect("已准备点选目标");
                if self.drag < 7 && (!target.current(world) || self.drag >= 2 && !target.gesture_matches(world)) {
                    return Err("修权点选未捕获所计算位置的真实显示姿态".into());
                }
                let Some((layout, transform)) = world.query_filtered::<(&ComputedNode, &UiGlobalTransform),
                    With<AssetPreviewCanvas>>().iter(world).find(|(layout, _)| !layout.is_empty()) else { return Ok(None); };
                let position = transform.translation + self.point.expect("点选位置已准备") * layout.size();
                let window = world.query_filtered::<Entity, With<PrimaryWindow>>().single(world).map_err(|e| e.to_string())?;
                if pointer_drag(world, window, position.as_dvec2(), position.as_dvec2(), &mut self.drag) {
                    self.target = None;
                    self.step = Step::Assign;
                }
            }
            Step::Assign => {
                let Some((node, selected, _)) = observed else { return Ok(None); };
                if !author.weight_rest_active() || selected == 0 { return Ok(None); }
                if node != self.node { return Err("静置修权丢失左上臂".into()); }
                if selected != 1 || world.resource::<WeightEditor>().pose_repair_selected_vertex() != self.vertex {
                    return Err("修权未由本次真实点击选中预期顶点".into());
                }
                self.selected = selected;
                if click_weight(world, fixture, WeightAction::Assign)? { self.step = Step::Zoom; }
            }
            Step::Zoom => {
                if !self.committed(author) || observed.is_none_or(|(node, selected, assigned)|
                    node != self.node || selected != 1 || assigned != 1) { return Ok(None); }
                let Some((center, pointed)) = world.query_filtered::<(&UiGlobalTransform, &ComputedNode, &RelativeCursorPosition),
                    With<AssetPreviewCanvas>>().iter(world).find_map(|(transform, layout, cursor)| {
                        (!layout.is_empty()).then_some((transform.translation, cursor.normalized.is_some_and(|p| p.length() < 0.02)))
                    }) else { return Ok(None); };
                let window = world.query_filtered::<Entity, With<PrimaryWindow>>().single(world).map_err(|e| e.to_string())?;
                crate::ui::file_manager_validation::move_cursor(world, window, center.as_dvec2());
                if pointed {
                    wheel(world, window, 1.0);
                    self.step = Step::Zoomed;
                }
            }
            Step::Zoomed => {
                if view.extent == self.view.extent { return Ok(None); }
                self.zoomed_extent = view.extent;
                self.step = Step::Finish;
            }
            Step::Finish => {
                let Some((node, selected, assigned)) = observed else { return Ok(None); };
                if !self.committed(author) || assigned == 0 { return Ok(None); }
                if node != self.node || selected != self.selected { return Err("赋权改变了所选骨骼或顶点".into()); }
                self.assigned = assigned;
                if click_weight(world, fixture, WeightAction::FinishPose)? { self.step = Step::Verify; }
            }
            Step::Verify | Step::Clean => {
                if page == EditorRightSidebarTab::Weights || !author.editable() || published != Some(self.time) {
                    return Ok(None);
                }
                let session = author.current().ok_or("返回后角色动作丢失")?;
                let tab = world.resource::<AssetPreviewWorkspace>().expanded.as_ref().ok_or("返回后角色标签丢失")?;
                if tab.id != self.tab || tab.path != TIMELINE_ANIMATION || author.playing
                    || session.selected_node != Some(self.node) || session.channel != Some(self.channel)
                    || session.clip != self.clip || session.position != self.time
                { return Err("返回后标签、动作、骨骼、通道或播放头发生变化".into()); }
                // 工具栏查询需要可变访问世界，先读取此帧历史状态以结束动画资源借用。
                let clean = session.cursor == self.history && !session.dirty();
                let committed = self.committed(author);
                if view != self.view || !bridge::pose_toolbar_visible(world)? { return Ok(None); }
                if matches!(self.step, Step::Clean) {
                    if !clean || observed.is_none_or(|(_, _, assigned)| assigned != 0)
                        || !world.resource::<WeightEditor>().pose_repair_drawn(world) { return Ok(None); }
                    return Ok(Some(json!({"node":self.node,"bone":"LeftUpperArm","clip":self.clip,
                        "position":self.time,"published_time":published,"tab":self.tab,"channel":self.channel,
                        "selected_vertices":self.selected,"picked_vertex":self.vertex,"assigned_vertices":self.assigned,"draft_preserved":true,
                        "before_extent":self.view.extent,"zoomed_extent":self.zoomed_extent,"returned_extent":view.extent,
                        "camera_restored":true,
                        "draft_mesh_drawn":true,"editable_on_return":true,"inserted_and_undid_key":true,
                        "screenshot":"animation-pose-weight-return.png"})));
                }
                if !committed || observed != Some((self.node, self.selected, self.assigned)) {
                    return Err("返回动画后未保存的实际权重草稿丢失".into());
                }
                if !world.resource::<WeightEditor>().pose_repair_drawn(world) { return Ok(None); }
                capture_mode(world, "animation-pose-weight-return.png")?;
                self.step = Step::Screenshot;
            }
            Step::Screenshot => {
                if mode_captured(world)? { self.step = Step::InsertKey; }
            }
            Step::InsertKey => {
                if click_animation_button(world, fixture, bridge::AnimationCommand::InsertKey)? { self.step = Step::UndoKey; }
            }
            Step::UndoKey => {
                // 在返回的原轨道、原帧真实插键，再由此时的动画撤销入口回退，保留另一份权重草稿。
                if fixture.click.is_none() {
                    let session = author.current().ok_or("插帧后角色动作丢失")?;
                    if session.cursor != self.history + 2 || !session.document.clips[self.clip].channels[self.channel]
                        .keys.iter().any(|key| key.time == self.time) { return Ok(None); }
                }
                if click_animation_button(world, fixture, bridge::AnimationCommand::Undo)? { self.step = Step::Reopen; }
            }
            Step::Undo => {
                // 验完保留草稿后，用原权重撤销清理本轮修改，让通道树专项仍能正常关闭标签。
                if (fixture.click.is_some() || page == EditorRightSidebarTab::Weights && self.committed(author) && observed.is_some())
                    && click_animation_button(world, fixture, bridge::AnimationCommand::Undo)?
                { self.step = Step::Return; }
            }
            Step::Return => {
                if author.current().is_some_and(|session| session.cursor == self.history && !session.dirty())
                    && observed.is_some_and(|(node, _, assigned)| node == self.node && assigned == 0)
                    && click_weight(world, fixture, WeightAction::FinishPose)? {
                    self.step = Step::Clean;
                }
            }
        }
        if self.step != previous { self.started = Instant::now(); }
        Ok(None)
    }
}
