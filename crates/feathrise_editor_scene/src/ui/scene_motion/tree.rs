//! 场景动画通道树的后台索引与共享视区；作者关键帧仍由场景草稿持有。

use std::sync::Arc;
use bevy::{prelude::*, tasks::{AsyncComputeTaskPool, Task, futures::check_ready}};
use feathrise_editor_core::animation_timeline::{ChannelTree, ChannelTreeRow, TreeState, Viewport};
use feathrise_editor_animation_model::assembly::{SceneClipCommand, SceneTimelineHost};
use crate::authoring::scene_motion::SceneMotionTrack;
use super::{Channel, Context, FPS, Workbench};
use crate::{authoring::EditorAuthoringSession, resources::SceneEditorState};
use crate::ui::{scene_context_menu::{SceneContextMenuState, SceneObjectKey, SceneObjectTarget},
    scene_layers::SceneLayerSelection, sidebars::SceneEditorSidebarState};
use feathrise_editor_ui::animation_timeline::panel::{Command, Host, PanelInput, RowId};
use feathrise_scene_content::ScenePlacementRecord;

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Binding {
    pub(super) node: usize,
    pub(super) placement: String,
    pub(super) channel: Option<Channel>,
    pub(super) expanded: bool,
}

impl Binding {
    pub(super) fn id(&self, context: &Context, session: &EditorAuthoringSession) -> RowId {
        // 失去摆放的旧轨道保留只读行，身份不能命中任何可编辑记录。
        context.browser.placement_record_index(&self.placement, session.placement_structure_revision)
            .map_or_else(|| match self.channel {
                None => RowId::Group(usize::MAX - self.node),
                Some(c) => RowId::Track(usize::MAX - self.node * Channel::COUNT - c.index()),
            }, |i| row_id(i, self.channel))
    }
}

#[derive(Clone)]
struct Identity {
    source: Arc<()>,
    scene: feathrise_scene_content::SceneId,
    clip: String,
    structure: u64,
    placements: u64,
    unkeyed: Option<(String, bool)>,
}

impl PartialEq for Identity {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.source, &other.source) && self.scene == other.scene && self.clip == other.clip
            && self.structure == other.structure && self.placements == other.placements && self.unkeyed == other.unkeyed
    }
}

struct Index {
    identity: Identity,
    placements: Vec<String>,
    tree: ChannelTree,
}

impl Index {
    fn build(identity: Identity, tracks: Arc<Vec<Arc<SceneMotionTrack>>>) -> Self {
        // 后台只保留稳定 ID，释放轨道快照后插键无需复制整份轨道指针数组。
        let entries = tracks.iter().map(|track| {
            (track.placement_id.as_str(), track.supports_material || !track.material.is_empty())
        }).chain(identity.unkeyed.iter().map(|(id, material)| (id.as_str(), *material)));
        let placements = entries.clone().map(|(id, _)| id.to_owned()).collect();
        // 素材未公开静态材质属性时仅显示变换通道。已存在的材质键仍保留可见。
        let tree = ChannelTree::new(entries.enumerate().flat_map(|(node, (_, has_material))| {
            Channel::ALL.into_iter().filter(move |channel| has_material || !channel.is_material())
                .map(move |channel| (node, node * Channel::COUNT + channel.index()))
        }));
        Self { identity, placements, tree }
    }

    fn placement(&self, node: usize) -> Option<&str> {
        self.placements.get(node).map(String::as_str)
    }
}

#[derive(Resource)]
pub(super) struct SceneTimeline {
    pub(super) viewport: Viewport,
    duration: f32,
    pub(super) state: TreeState,
    wanted: Option<Identity>,
    index: Option<Index>,
    task: Option<Task<Index>>,
    retired: Option<Task<()>>,
    pub(super) pending_channel: Option<(String, Channel, bool)>,
    input_identity: Option<(Arc<()>, feathrise_scene_content::SceneId, String, u64)>,
    input_generation: u64,
}

impl Default for SceneTimeline {
    fn default() -> Self {
        Self { viewport: Viewport::new(2.0, FPS), duration: 2.0, state: TreeState::default(),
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
                ChannelTreeRow::Channel(value) =>
                    (value / Channel::COUNT, Some(Channel::ALL[value % Channel::COUNT]), false),
            };
            Some(Binding { node, placement: self.placement(node)?.to_owned(), channel, expanded })
        }).collect()
    }

    #[cfg(feature = "validation")]
    pub(super) fn scroll_direction(&self, placement: &str, channel: Option<Channel>) -> Option<f32> {
        let index = self.current()?;
        let node = index.placements.iter().position(|id| id == placement)?;
        let rank = |n, c: Option<Channel>| (n, c.map_or(0, |c| c.index() + 1));
        let target = rank(node, channel);
        let rows = self.bindings();
        let first = rows.first()?;
        if target < rank(first.node, first.channel) { return Some(1.0); }
        let last = rows.last()?;
        (target > rank(last.node, last.channel)).then_some(-1.0)
    }

    pub(super) fn placement(&self, node: usize) -> Option<&str> { self.current()?.placement(node) }

    /// 片段轨道按摆放 ID 有序，未插键的当前对象独占末尾。导航直接按树索引定位，
    /// 无需为工具栏逐帧扫描全部对象，目标与点击行一样受隐藏、锁定和身份校验约束。
    pub(super) fn adjacent_node(&self, context: &Context, editor: &SceneEditorState,
        session: &EditorAuthoringSession, next: bool) -> Option<(usize, RowId)> {
        let index = self.current()?;
        let count = index.placements.len();
        if count == 0 { return None; }
        let node = if let Some((_, current)) = context.record(editor, session) {
            if count < 2 { return None; }
            let pos = if index.identity.unkeyed.is_some() { count - 1 }
                else { index.placements.binary_search(&current.id).ok()? };
            if next { (pos + 1) % count } else { (pos + count - 1) % count }
        } else if next { 0 } else { count - 1 };
        let record = context.placement(session, index.placement(node)?)?;
        let position = context.browser.placement_record_index(&record.id, session.placement_structure_revision)?;
        Context::can_target(record).then_some((node, RowId::Group(position)))
    }

    pub(super) fn toggle(&mut self, node: usize) {
        if let Some(index) = self.index.as_ref().filter(|index| self.wanted.as_ref() == Some(&index.identity)) {
            self.state.toggle(0, &index.tree, node);
            self.viewport.clamp_page(self.state.len(0, &index.tree));
        }
    }

    /// 同一面板按奇数绑定场景、偶数绑定模型。切文档或修订使旧捕获失效，选轨道和定位不换代。
    pub(super) fn bind(&mut self, source: Option<(Arc<()>, feathrise_scene_content::SceneId, String, u64)>) -> Option<u64> {
        let same = match (&self.input_identity, &source) {
            (Some((old, a, b, c)), Some((new, x, y, z))) => Arc::ptr_eq(old, new) && (a, b, c) == (x, y, z),
            (None, None) => true, _ => false,
        };
        if !same { self.input_generation = self.input_generation.wrapping_add(2) | 1; self.input_identity = source; }
        self.input_identity.as_ref().map(|_| self.input_generation)
    }

    pub(super) fn accepts(&self, message: &PanelInput, session: &EditorAuthoringSession) -> bool {
        message.host == Host::Animation && message.identity == self.input_generation
            && self.input_identity.as_ref().is_some_and(|(source, scene, clip, revision)|
                session.revision == *revision && session.draft.as_ref().is_some_and(|draft|
                    Arc::ptr_eq(source, &draft.motion.source) && &draft.scene_id == scene && draft.motion.active_clip_id() == Some(clip.as_str())))
    }
}

pub(super) fn row_id(index: usize, channel: Option<Channel>) -> RowId {
    channel.map_or(RowId::Group(index), |channel| RowId::Track(index * Channel::COUNT + channel.index()))
}

/// 行身份使用摆放记录下标，每次命令还要核对场景索引与当前记录，排序和折叠只改变显示位置。
pub(super) fn record_for_row<'a>(context: &Context, session: &'a EditorAuthoringSession, row: RowId)
    -> Option<(&'a ScenePlacementRecord, Option<Channel>)>
{
    let (index, channel) = match row {
        RowId::Group(index) => (index, None),
        RowId::Track(i) => (i / Channel::COUNT, Some(Channel::ALL[i % Channel::COUNT])),
    };
    let record = session.draft.as_ref()?.placements.placements.get(index)?;
    context.placement(session, &record.id)
        .filter(|record| Context::can_target(record) && channel.is_none_or(|channel| channel.supported_by(record)))
        .map(|record| (record, channel))
}

pub(super) fn select(
    context: Context, editor: Res<SceneEditorState>, session: Res<EditorAuthoringSession>, menu: Res<SceneContextMenuState>,
    mut timeline: ResMut<SceneTimeline>, mut workbench: ResMut<Workbench>, mut selection: ResMut<SceneLayerSelection>,
    mut sidebar: Option<ResMut<SceneEditorSidebarState>>, mut input: MessageReader<PanelInput>,
    host: Option<Res<SceneTimelineHost>>,
) {
    let Some(scene) = context.scene(&editor, &session) else { input.clear(); return; };
    if menu.owns_mouse() || selection.0.is_some() || !context.can_edit(&editor, &session) || workbench.scene.as_ref() != Some(scene) {
        input.clear(); return;
    }
    // 与单击通道组共用正式选择请求，在 SceneMenuDispatch 前提交并同步场景树和属性栏。
    let step = host.as_deref().filter(|host| host.open && host.editable && host.identity == Some(timeline.input_generation))
        .and_then(|host| match host.command {
            Some(SceneClipCommand::StepNode(next)) if workbench.draft.is_empty() =>
                timeline.adjacent_node(&context, &editor, &session, next),
            _ => None,
        });
    let navigate = step.map(|(node, row)| {
        let view = &mut *timeline;
        if let Some(index) = &view.index && let Some(page) = view.state.locate(0, &index.tree, node) {
            view.viewport.page = page;
            view.viewport.clamp_page(view.state.len(0, &index.tree));
        }
        PanelInput { host: Host::Animation, identity: view.input_generation,
            command: Command::SelectRow { row, disclosure: false, additive: false } }
    });
    for event in navigate.iter().chain(input.read()) {
        if !timeline.accepts(event, &session) { continue; }
        let (row, disclosure, additive, pick) = match event.command {
            Command::SelectRow { row, disclosure, additive } => (row, disclosure, additive, false),
            Command::PickKey { row, .. } => (row, false, false, true),
            _ => continue,
        };
        if disclosure {
            // 隐藏和锁定只限制作者写入，仍可展开查看其动画。
            if let Some(binding) = timeline.bindings().into_iter().find(|b| b.channel.is_none() && b.id(&context, &session) == row) {
                timeline.toggle(binding.node);
            }
            continue;
        }
        let Some((record, channel)) = record_for_row(&context, &session, row) else { continue; };
        if context.record(&editor, &session).is_some_and(|(_, current)| current.id == record.id) {
            if let Some(channel) = channel && (!pick || !workbench.keys_channel(channel)) { workbench.select_track(channel, additive); }
            continue;
        }
        let Some(index) = context.browser.placement_record_index(&record.id, session.placement_structure_revision) else { continue; };
        selection.0 = Some(SceneObjectTarget {
            scene_id: scene.clone(), revision: session.revision,
            key: SceneObjectKey::Placement { index, id: record.id.clone(), mesh: None },
            name: super::overview::name(record).to_owned(), hidden: false, locked: false, copyable: true,
        });
        timeline.pending_channel = channel.map(|channel| (record.id.clone(), channel, additive));
        if let Some(sidebar) = sidebar.as_mut() { sidebar.reveal_scene_properties(); }
    }
}

#[cfg(feature = "validation")]
pub(super) fn row_for_validation(world: &mut World, placement: &str, channel: Option<Channel>) -> Option<(Entity, bool)> {
    validation_row(world, placement, channel, false)
}

#[cfg(feature = "validation")]
pub(super) fn disclosure_for_validation(world: &mut World, placement: &str) -> Option<(Entity, bool)> {
    validation_row(world, placement, None, true)
}

#[cfg(feature = "validation")]
fn validation_row(world: &mut World, placement: &str, channel: Option<Channel>, disclosure: bool) -> Option<(Entity, bool)> {
    let session = world.resource::<EditorAuthoringSession>();
    let browser = world.resource::<crate::ui::gltf_browser::EditorGltfBrowserState>();
    let id = row_id(browser.placement_record_index(placement, session.placement_structure_revision)?, channel);
    timeline_row(world, id, disclosure)
}

#[cfg(feature = "validation")]
pub(super) fn timeline_row(world: &mut World, id: RowId, disclosure: bool) -> Option<(Entity, bool)> {
    use feathrise_editor_ui::animation_timeline::panel::{PanelState, RowButton};
    let expanded = world.query::<(&Host, &PanelState)>().iter(world)
        .find(|(host, _)| **host == Host::Animation)?.1.rows.iter().find(|row| row.id == id)?.expanded.unwrap_or(false);
    world.query_filtered::<(Entity, &Host, &RowButton, &InheritedVisibility, &ComputedNode), Without<bevy::ui::InteractionDisabled>>()
        .iter(world).find_map(|(entity, host, row, visible, node)| {
            (*host == Host::Animation && row.row == Some(id) && row.disclosure == disclosure && visible.get() && node.size().min_element() > 1.0)
                .then_some((entity, expanded))
        })
}

/// 每次只保留一个整理任务；换场景或轨道成员后拒绝迟到结果。
pub(super) fn build(
    context: Context, editor: Res<SceneEditorState>, session: Res<EditorAuthoringSession>,
    workbench: Res<Workbench>, mut timeline: ResMut<SceneTimeline>,
) {
    let selected = context.record(&editor, &session).map(|(_, record)| record);
    let wanted = context.scene(&editor, &session).and_then(|scene| {
        let draft = session.draft.as_ref()?;
        let clip = draft.motion.active_clip_id()?;
        if !workbench.shows_clip(scene, clip) { return None; }
        let (structure, tracks) = draft.motion.track_snapshot()?;
        let unkeyed = selected.filter(|record| draft.motion.get(&record.id).is_none())
            .map(|record| (record.id.clone(), super::supports_material(record)));
        Some((Identity { source: draft.motion.source.clone(), scene: scene.clone(), clip: clip.to_owned(), structure,
            placements: session.placement_structure_revision, unkeyed }, tracks, draft.motion.timing().duration_seconds))
    });
    // 切到模型标签只是隐藏场景工作台，返回后继续保留原视区和折叠状态。
    if wanted.is_none() { return; }
    let identity = wanted.as_ref().map(|(identity, _, _)| identity);
    let changed_clip = match (timeline.wanted.as_ref(), identity) {
        (Some(old), Some(new)) => !Arc::ptr_eq(&old.source, &new.source) || old.scene != new.scene || old.clip != new.clip,
        (None, Some(_)) => true,
        _ => false,
    };
    let duration = wanted.as_ref().unwrap().2;
    let previous = timeline.duration;
    if changed_clip {
        timeline.viewport = Viewport::new(duration, workbench.clock.fps);
        timeline.pending_channel = None;
    } else if duration != previous {
        // 与模型时间轴一起处理时长修改，包括从场景历史恢复的结束帧。
        timeline.viewport.resize_duration(previous, duration, workbench.clock.fps);
    }
    timeline.duration = duration;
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
