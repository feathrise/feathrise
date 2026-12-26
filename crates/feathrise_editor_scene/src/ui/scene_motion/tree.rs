//! 场景动画通道树的后台索引与共享视区；作者关键帧仍由场景草稿持有。

use std::sync::Arc;
use bevy::prelude::*;
use feathrise_editor_animation_model::assembly::{SceneClipCommand, SceneTimelineHost};
use super::{Channel, Context, Workbench};
use crate::{authoring::EditorAuthoringSession, resources::SceneEditorState};
use crate::ui::{scene_context_menu::{SceneContextMenuState, SceneObjectKey, SceneObjectTarget},
    scene_layers::SceneLayerSelection, sidebars::SceneEditorSidebarState};
use feathrise_editor_ui::animation_timeline::panel::{Host, PanelState, RowId};
use feathrise_scene_content::ScenePlacementRecord;

pub(super) use feathrise_editor_scene_model::motion::timeline::{SceneTimeline, row_id};
use feathrise_editor_scene_model::motion::timeline::{Binding, Identity, TimelineRequest};

pub(super) fn binding_id(binding: &Binding, context: &Context, session: &EditorAuthoringSession) -> RowId {
    // 失去摆放的旧轨道保留只读行，身份不能命中任何可编辑记录。
    context.browser.placement_record_index(&binding.placement, session.placement_structure_revision)
        .map_or_else(|| match binding.channel {
            None => RowId::Group(usize::MAX - binding.node),
            Some(c) => RowId::Track(usize::MAX - binding.node * Channel::COUNT - c.index()),
        }, |i| row_id(i, binding.channel))
}

/// 片段轨道按摆放 ID 有序，未插键的当前对象独占末尾。导航直接按树索引定位，
/// 无需为工具栏逐帧扫描全部对象，目标与点击行一样受隐藏、锁定和身份校验约束。
pub(super) fn adjacent_node(timeline: &SceneTimeline, context: &Context, editor: &SceneEditorState,
    session: &EditorAuthoringSession, next: bool) -> Option<(usize, RowId)> {
    let index = timeline.current()?;
    let selected = context.record(editor, session).and_then(|(_, record)| {
        if index.identity.unkeyed.is_some() { index.placements.len().checked_sub(1) }
        else { index.placements.binary_search(&record.id).ok() }
    });
    let node = index.tree.adjacent(selected, next)?;
    let record = context.placement(session, index.placement(node)?)?;
    let position = context.browser.placement_record_index(&record.id, session.placement_structure_revision)?;
    Context::can_target(record).then_some((node, RowId::Group(position)))
}

pub(super) fn accepts(timeline: &SceneTimeline, panel: &PanelState, session: &EditorAuthoringSession) -> bool {
    panel.identity == Some(timeline.input_generation)
        && timeline.input_identity.as_ref().is_some_and(|(source, scene, clip, revision)|
            session.revision == *revision && session.draft.as_ref().is_some_and(|draft|
                Arc::ptr_eq(source, &draft.motion.source) && &draft.scene_id == scene && draft.motion.active_clip_id() == Some(clip.as_str())))
}

/// 行身份使用摆放记录下标，每次命令还要核对场景索引与当前记录，排序和折叠只改变显示位置。
pub(super) fn record_for_row<'a>(context: &Context, session: &'a EditorAuthoringSession, row: RowId)
    -> Option<(&'a ScenePlacementRecord, Option<Channel>)>
{
    let (index, channel) = match row {
        RowId::Events => return None,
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
    mut timeline: ResMut<SceneTimeline>, workbench: Res<Workbench>, mut selection: ResMut<SceneLayerSelection>,
    mut sidebar: Option<ResMut<SceneEditorSidebarState>>, panels: Query<(&Host, &PanelState)>,
    host: Option<Res<SceneTimelineHost>>,
) {
    let Some(scene) = context.scene(&editor, &session) else { return; };
    if menu.owns_mouse() || selection.0.is_some() || !context.can_edit(&editor, &session)
        || workbench.scene.as_ref() != Some(scene) || workbench.editing_keys() { return; }
    let Some((_, panel)) = panels.iter().find(|(host, panel)| **host == Host::Animation && accepts(&timeline, panel, &session))
        else { return; };
    // 与单击通道组共用正式选择请求，在 SceneMenuDispatch 前提交并同步场景树和属性栏。
    let step = host.as_deref().filter(|host| host.open && host.editable && host.identity == Some(timeline.input_generation))
        .and_then(|host| match host.command {
            Some(SceneClipCommand::StepNode(next)) if workbench.draft.is_empty() =>
                adjacent_node(&timeline, &context, &editor, &session, next),
            _ => None,
        });
    let row = step.map(|(node, row)| {
        let view = &mut *timeline;
        if let Some(index) = &view.index && let Some(page) = view.state.locate(0, &index.tree, node) {
            view.viewport.page = page;
            view.viewport.clamp_page(view.state.len(0, &index.tree));
        }
        row
    }).or_else(|| panel.focused_row());
    let Some((record, _)) = row.and_then(|row| record_for_row(&context, &session, row)) else { return; };
    if context.record(&editor, &session).is_some_and(|(_, current)| current.id == record.id) { return; }
    let Some(index) = context.browser.placement_record_index(&record.id, session.placement_structure_revision) else { return; };
    selection.0 = Some(SceneObjectTarget {
        scene_id: scene.clone(), revision: session.revision,
        key: SceneObjectKey::Placement { index, id: record.id.clone(), mesh: None },
        name: super::overview::name(record).to_owned(), hidden: false, locked: false, copyable: true,
    });
    if let Some(sidebar) = sidebar.as_mut() { sidebar.reveal_scene_properties(); }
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

/// 只捕获轨道快照与当前身份，动画插件负责异步构建、采用和退休。
pub(super) fn request(
    context: Context, editor: Res<SceneEditorState>, session: Res<EditorAuthoringSession>,
    workbench: Res<Workbench>, mut timeline: ResMut<SceneTimeline>,
) {
    let selected = context.record(&editor, &session).map(|(_, record)| record);
    timeline.request = context.scene(&editor, &session).and_then(|scene| {
        let draft = session.draft.as_ref()?;
        let clip = draft.motion.active_clip_id()?;
        if !workbench.shows_clip(scene, clip) { return None; }
        let (structure, tracks) = draft.motion.track_snapshot()?;
        let unkeyed = selected.filter(|record| draft.motion.get(&record.id).is_none())
            .map(|record| (record.id.clone(), super::supports_material(record)));
        Some(TimelineRequest { identity: Identity { source: draft.motion.source.clone(), scene: scene.clone(), clip: clip.to_owned(), structure,
            placements: session.placement_structure_revision, unkeyed }, tracks, duration: draft.motion.timing().duration_seconds, fps: workbench.clock.fps })
    });
}
