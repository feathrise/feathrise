//! 场景动画通道树的后台索引与共享视区；作者关键帧仍由场景草稿持有。

use std::sync::Arc;
use bevy::{prelude::*, tasks::{AsyncComputeTaskPool, Task, futures::check_ready}};
use feathrise_editor_core::animation_timeline::{ChannelTree, ChannelTreeRow, TreeState, Viewport};
use crate::authoring::scene_motion::SceneMotionTrack;
use super::{Channel, Context, FPS, Workbench};
use crate::{authoring::EditorAuthoringSession, resources::SceneEditorState};
use crate::ui::{scene_context_menu::{SceneContextMenuState, SceneObjectKey, SceneObjectTarget},
    scene_layers::SceneLayerSelection, sidebars::SceneEditorSidebarState};
use feathrise_editor_ui::EditorButtonClick;
use bevy::ui::InteractionDisabled;

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Binding {
    pub(super) node: usize,
    pub(super) placement: String,
    pub(super) channel: Option<Channel>,
    pub(super) expanded: bool,
}

#[derive(Component, Clone)]
pub(super) struct Row {
    pub(super) slot: usize,
    pub(super) binding: Option<Binding>,
}

impl Row {
    pub(super) fn new(slot: usize) -> Self { Self { slot, binding: None } }
    pub(super) fn bind(&mut self, binding: Option<Binding>) -> bool {
        if self.binding == binding { return false; }
        self.binding = binding;
        true
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Identity {
    scene: feathrise_scene_content::SceneId,
    clip: String,
    structure: u64,
    placements: u64,
    unkeyed: Option<String>,
}

struct Index {
    identity: Identity,
    placements: Vec<String>,
    tree: ChannelTree,
}

impl Index {
    fn build(identity: Identity, tracks: Arc<Vec<Arc<SceneMotionTrack>>>) -> Self {
        // 后台只保留稳定 ID，释放轨道快照后插键无需复制整份轨道指针数组。
        let mut placements: Vec<_> = tracks.iter().map(|track| track.placement_id.clone()).collect();
        placements.extend(identity.unkeyed.iter().cloned());
        let tree = ChannelTree::new((0..placements.len()).flat_map(|node| (0..3).map(move |property| (node, node * 3 + property))));
        Self { identity, placements, tree }
    }

    fn placement(&self, node: usize) -> Option<&str> {
        self.placements.get(node).map(String::as_str)
    }
}

#[derive(Resource)]
pub(super) struct SceneTimeline {
    pub(super) viewport: Viewport,
    state: TreeState,
    wanted: Option<Identity>,
    index: Option<Index>,
    task: Option<Task<Index>>,
    retired: Option<Task<()>>,
    pub(super) pending_channel: Option<(String, Channel, bool)>,
    input_identity: Option<(feathrise_scene_content::SceneId, String)>,
    input_generation: u64,
}

impl Default for SceneTimeline {
    fn default() -> Self {
        Self { viewport: Viewport::new(2.0, FPS as u32), state: TreeState::default(),
            wanted: None, index: None, task: None, retired: None, pending_channel: None,
            input_identity: None, input_generation: 0 }
    }
}

impl SceneTimeline {
    fn current(&self) -> Option<&Index> {
        self.index.as_ref().filter(|index| self.wanted.as_ref() == Some(&index.identity))
    }

    pub(super) fn len(&self) -> usize {
        self.current().map_or(0, |index| self.state.len(0, &index.tree))
    }

    pub(super) fn rows(&self) -> Vec<ChannelTreeRow> {
        self.current().map_or_else(Vec::new, |index| {
            self.state.rows(0, &index.tree, self.viewport.page, self.viewport.page_size)
        })
    }

    pub(super) fn bindings(&self) -> Vec<Binding> {
        self.rows().into_iter().filter_map(|row| {
            let (node, channel, expanded) = match row {
                ChannelTreeRow::Group { node, expanded } => (node, None, expanded),
                ChannelTreeRow::Channel(value) => (value / 3, Some(match value % 3 {
                    0 => Channel::Position, 1 => Channel::Rotation, _ => Channel::Scale,
                }), false),
            };
            Some(Binding { node, placement: self.placement(node)?.to_owned(), channel, expanded })
        }).collect()
    }

    pub(super) fn placement(&self, node: usize) -> Option<&str> { self.current()?.placement(node) }

    pub(super) fn toggle(&mut self, node: usize) {
        if let Some(index) = self.index.as_ref().filter(|index| self.wanted.as_ref() == Some(&index.identity)) {
            self.state.toggle(0, &index.tree, node);
            self.viewport.clamp_page(self.state.len(0, &index.tree));
        }
    }

    pub(super) fn row(&self, slot: usize) -> Option<(usize, Option<Channel>, bool)> {
        match *self.rows().get(slot)? {
            ChannelTreeRow::Group { node, expanded } => Some((node, None, expanded)),
            ChannelTreeRow::Channel(value) => Some((value / 3, Some(match value % 3 {
                0 => Channel::Position, 1 => Channel::Rotation, _ => Channel::Scale,
            }), false)),
        }
    }
}

/// 时间轴对象选择沿用场景树的正式选择入口，换对象后的轨道选择延迟到身份生效。
pub(super) fn select(
    context: Context, editor: Res<SceneEditorState>, session: Res<EditorAuthoringSession>,
    numeric: Res<crate::resources::SceneEditorNumericScrubMouseGuard>, menu: Res<SceneContextMenuState>,
    keyboard: Option<Res<ButtonInput<KeyCode>>>, mut timeline: ResMut<SceneTimeline>,
    mut workbench: ResMut<Workbench>, mut selection: ResMut<SceneLayerSelection>,
    mut sidebar: Option<ResMut<SceneEditorSidebarState>>,
    rows: Query<(&Row, &EditorButtonClick, Has<feathrise_editor_ui::animation_timeline::ChannelDisclosure>), (Changed<EditorButtonClick>, Without<InteractionDisabled>)>,
) {
    if numeric.blocked() || menu.owns_mouse() || selection.0.is_some() || !context.can_edit(&editor, &session) { return; }
    let Some((binding, disclosure)) = rows.iter().find_map(|(row, click, disclosure)| {
        if !click.is_clicked() { return None; }
        let binding = row.binding.as_ref()?;
        let (node, channel, _) = timeline.row(row.slot)?;
        (binding.node == node && binding.channel == channel
            && timeline.placement(node) == Some(binding.placement.as_str())).then_some((binding.clone(), disclosure))
    }) else { return; };
    let Some(scene) = context.scene(&editor, &session) else { return; };
    if workbench.scene.as_ref() != Some(scene) { return; }
    if binding.channel.is_none() { timeline.toggle(binding.node); }
    if disclosure { return; }
    let Some(record) = context.placement(&session, &binding.placement).filter(|record| Context::can_target(record)) else { return; };
    let additive = keyboard.as_ref().is_some_and(|keys| keys.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]));
    if context.record(&editor, &session).is_some_and(|(_, current)| current.id == record.id) {
        if let Some(channel) = binding.channel { workbench.select_track(channel, additive); }
        return;
    }
    let Some(index) = context.browser.placement_record_index(&record.id, session.placement_structure_revision) else { return; };
    selection.0 = Some(SceneObjectTarget {
        scene_id: scene.clone(), revision: session.revision,
        key: SceneObjectKey::Placement { index, id: record.id.clone(), mesh: None },
        name: super::overview::name(record).to_owned(), hidden: false, locked: false, copyable: true,
    });
    timeline.pending_channel = binding.channel.map(|channel| (record.id.clone(), channel, additive));
    if let Some(sidebar) = sidebar.as_mut() { sidebar.reveal_scene_properties(); }
}

/// 只发布已呈现的场景身份，文档切换使公共控制器取消上一笔捕获。
pub(super) fn publish_dock_target(
    context: Context, editor: Res<SceneEditorState>, session: Res<EditorAuthoringSession>,
    workbench: Res<Workbench>,
    parent: Query<&ComputedNode, With<crate::ui::vegetation_preset_editor::PresetWorkspaceScenePage>>,
    mut splitter: Query<&mut feathrise_editor_ui::animation_timeline::DockTarget, With<super::controls::SceneTimelineSplitter>>,
    guard: Res<crate::resources::SceneEditorNumericScrubMouseGuard>,
    numeric: Option<Res<feathrise_editor_ui::ActiveNumericInputScrub>>,
    mut identity: Local<(Option<feathrise_scene_content::SceneId>, u64)>,
) {
    let Ok(mut target) = splitter.single_mut() else { return; };
    let scene = context.scene(&editor, &session).filter(|scene|
        workbench.scene.as_ref() == Some(scene) && context.can_edit(&editor, &session));
    if identity.0.as_ref() != scene {
        identity.0 = scene.cloned();
        identity.1 = identity.1.wrapping_add(1);
    }
    let available = parent.single().ok().map_or(0.0, |node| node.size().y * node.inverse_scale_factor());
    *target = feathrise_editor_ui::animation_timeline::DockTarget {
        owner: scene.map(|_| 1), revision: identity.1, available,
        can_start: !guard.blocked() && numeric.as_ref().is_none_or(|state| state.entity.is_none()),
    };
}

/// 场景只发布作者会话及权限，滚轮、平移和适配由公共时间轴处理。
pub(super) fn prepare_view_input(
    context: Context, editor: Res<SceneEditorState>, session: Res<EditorAuthoringSession>,
    workbench: Res<Workbench>, mut view: ResMut<SceneTimeline>,
    focus: (Option<Res<feathrise_editor_ui::ActiveNumericInput>>, Option<Res<feathrise_editor_ui::ActiveNumericInputScrub>>,
        Option<Res<crate::resources::EditorTextInputGuard>>), text_focus: super::TextFocus,
    mut targets: Query<&mut feathrise_editor_ui::animation_timeline::TimelineViewInput, With<super::controls::SceneTimelineScroller>>,
) {
    let Ok(mut target) = targets.single_mut() else { return; };
    let identity = context.scene(&editor, &session).zip(workbench.clip_id.as_deref()).filter(|(scene, clip)| {
        workbench.scene.as_ref() == Some(*scene) && context.can_edit(&editor, &session)
            && session.draft.as_ref().is_some_and(|draft| draft.motion.active_clip_id() == Some(*clip))
    }).map(|(scene, clip)| (scene.clone(), clip.to_owned()));
    if view.input_identity != identity {
        view.input_identity = identity;
        view.input_generation = view.input_generation.wrapping_add(1);
    }
    target.identity = view.input_generation;
    target.available = view.input_identity.is_some();
    target.can_start = focus.0.as_ref().is_none_or(|state| state.entity.is_none())
        && focus.1.as_ref().is_none_or(|state| state.entity.is_none())
        && focus.2.as_ref().is_none_or(|state| !state.block_shortcuts);
    target.allow_shortcuts = target.can_start && !text_focus.active();
    target.duration = session.draft.as_ref().map_or(0.0, |draft| draft.motion.timing().duration_seconds);
    target.fps = FPS as u32;
    target.rows = view.len();
    target.viewport = view.viewport;
}

/// 应用公共输入结果前再次核对场景/片段，避免同帧切换把旧视区写到新会话。
pub(super) fn apply_view_input(
    context: Context, editor: Res<SceneEditorState>, session: Res<EditorAuthoringSession>,
    mut workbench: ResMut<Workbench>, mut view: ResMut<SceneTimeline>,
    targets: Query<&feathrise_editor_ui::animation_timeline::TimelineViewInput, With<super::controls::SceneTimelineScroller>>,
    mut guard: ResMut<crate::resources::SceneEditorNumericScrubMouseGuard>,
) {
    workbench.wheel_owned = false;
    let Some(identity) = context.scene(&editor, &session).zip(workbench.clip_id.as_deref()).filter(|(scene, clip)| {
        workbench.scene.as_ref() == Some(*scene) && context.can_edit(&editor, &session)
            && session.draft.as_ref().is_some_and(|draft| draft.motion.active_clip_id() == Some(*clip))
    }) else {
        if workbench.ruler_capture.take().is_some() { guard.advance(true, false, false); }
        return;
    };
    let Ok(target) = targets.single() else { return; };
    if view.input_identity.as_ref().is_none_or(|(scene, clip)| scene != identity.0 || clip.as_str() != identity.1)
        || target.identity != view.input_generation { return; }
    workbench.wheel_owned = target.wheel_owned;
    if target.changed { view.viewport = target.viewport; }
}

#[cfg(feature = "validation")]
pub(super) fn row_for_validation(world: &mut World, placement: &str, channel: Option<Channel>) -> Option<(Entity, bool)> {
    world.query_filtered::<(Entity, &Row, &InheritedVisibility, &ComputedNode),
        (Without<InteractionDisabled>, Without<feathrise_editor_ui::animation_timeline::ChannelDisclosure>)>()
        .iter(world).find_map(|(entity, row, visible, node)| {
            let binding = row.binding.as_ref()?;
            (binding.placement == placement && binding.channel == channel && visible.get() && node.size().min_element() > 1.0)
                .then_some((entity, binding.expanded))
        })
}

/// 每次只保留一个整理任务；换场景或轨道成员后拒绝迟到结果。
pub(super) fn build(
    context: Context, editor: Res<SceneEditorState>, session: Res<EditorAuthoringSession>,
    workbench: Res<Workbench>, mut timeline: ResMut<SceneTimeline>,
) {
    let selected = context.record(&editor, &session).map(|(_, record)| record.id.as_str());
    let wanted = context.scene(&editor, &session).and_then(|scene| {
        let draft = session.draft.as_ref()?;
        let clip = draft.motion.active_clip_id()?;
        if workbench.scene.as_ref() != Some(scene) || workbench.clip_id.as_deref() != Some(clip) { return None; }
        let (structure, tracks) = draft.motion.track_snapshot()?;
        let unkeyed = selected.filter(|id| draft.motion.get(id).is_none()).map(str::to_owned);
        Some((Identity { scene: scene.clone(), clip: clip.to_owned(), structure,
            placements: session.placement_structure_revision, unkeyed }, tracks, draft.motion.timing().duration_seconds))
    });
    // 切到模型标签只是隐藏场景工作台，返回后继续保留原视区和折叠状态。
    if wanted.is_none() { return; }
    let identity = wanted.as_ref().map(|(identity, _, _)| identity);
    let changed_clip = match (timeline.wanted.as_ref(), identity) {
        (Some(old), Some(new)) => old.scene != new.scene || old.clip != new.clip,
        (None, Some(_)) => true,
        _ => false,
    };
    if changed_clip {
        timeline.viewport = Viewport::new(wanted.as_ref().unwrap().2, FPS as u32);
        timeline.pending_channel = None;
    }
    timeline.wanted = identity.cloned();
    if timeline.retired.as_mut().is_some_and(|task| check_ready(task).is_some()) { timeline.retired = None; }
    if timeline.retired.is_some() { return; }
    if let Some(completed) = timeline.task.as_mut().and_then(check_ready) {
        timeline.task = None;
        let (discarded, old_state) = if timeline.wanted.as_ref() == Some(&completed.identity) {
            // 折叠索引可能随对象数增长，主线程只换空状态，旧索引与旧树一并后台释放。
            let old_state = std::mem::take(&mut timeline.state);
            let count = timeline.state.len(0, &completed.tree);
            timeline.viewport.clamp_page(count);
            (timeline.index.replace(completed), Some(old_state))
        } else { (Some(completed), None) };
        if discarded.is_some() || old_state.is_some() {
            timeline.retired = Some(AsyncComputeTaskPool::get().spawn(async move { drop((discarded, old_state)); }));
        }
    }
    if timeline.task.is_none() && timeline.retired.is_none()
        && timeline.current().is_none()
        && let Some((identity, tracks, _)) = wanted
    {
        timeline.task = Some(AsyncComputeTaskPool::get().spawn(async move { Index::build(identity, tracks) }));
    }
}
