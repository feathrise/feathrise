//! 剧情演出向公共时间轴提供轨道、样式和编辑命令，演出事务仍由原文档处理。
use super::{model::{LANES, scene_animation_action_label}, scene_animation, *};
use crate::authoring::EditorAuthoringSession;
use bevy::input_focus::InputFocus;
use feathrise_cinematic::SceneAnimationAction;
use feathrise_editor_core::animation_timeline::Viewport;
use feathrise_editor_ui::animation_timeline::panel::{
    self, Action, Command, Host, KeyStyle, PanelInput, PanelKeys, PanelRow, PanelState, RowId,
};

const FPS: u32 = 30;

#[derive(Clone, Copy)]
enum Row {
    Lane(Lane),
    Animation(usize),
}

impl Row {
    fn from_id(id: RowId) -> Option<Self> {
        let RowId::Track(index) = id else { return None };
        Some(LANES.get(index).copied().map_or_else(|| Self::Animation(index - LANES.len()), Self::Lane))
    }

    fn at(index: usize, animation_rows: usize) -> Self {
        let start = Lane::Animation.index() + 1;
        if index < start { Self::Lane(LANES[index]) }
        else if index < start + animation_rows { Self::Animation(index - start) }
        else { Self::Lane(LANES[index - animation_rows]) }
    }

    fn id(self) -> RowId {
        RowId::Track(match self {
            Self::Lane(lane) => lane.index(),
            Self::Animation(index) => LANES.len() + index,
        })
    }

    fn lane(self) -> Lane {
        match self { Self::Lane(lane) => lane, Self::Animation(_) => Lane::Animation }
    }

    fn marker(self, timeline: &Timeline, index: usize) -> Option<model::Marker> {
        match self {
            Self::Lane(lane) => timeline.lanes[lane.index()].get(index).cloned(),
            Self::Animation(track) => {
                let cue = timeline.film.scene_animations.get(track)?.cues.get(index)?;
                Some(model::Marker { at: cue.time, end: cue.time, item: Item::SceneAnimation(track, index) })
            }
        }
    }
}

struct Keys {
    timeline: Arc<Timeline>,
    row: Row,
    preferred: Option<usize>,
    preview: Option<f32>,
}

impl PanelKeys for Keys {
    fn len(&self) -> usize {
        match self.row {
            Row::Lane(lane) => self.timeline.lanes[lane.index()].len(),
            Row::Animation(track) => self.timeline.film.scene_animations[track].cues.len(),
        }
    }

    fn time(&self, index: usize) -> f32 { self.row.marker(&self.timeline, index).unwrap().at }
    fn end(&self, index: usize) -> f32 {
        if let Row::Animation(track) = self.row {
            // 色带末端由下一个生效动作决定，事务编辑仍将场景动画当作零时长的键。
            let bands = &self.timeline.scene_animation_bands[track];
            if let Ok(at) = bands.binary_search_by_key(&index, |band| band.cue) { return bands[at].end; }
        }
        self.row.marker(&self.timeline, index).unwrap().end
    }
    fn selected(&self, index: usize) -> bool { self.preferred == Some(index) }
    fn preferred(&self) -> Option<usize> { self.preferred }
    fn preview_time(&self, index: usize) -> Option<f32> { self.preview.filter(|_| self.selected(index)) }

    fn overlapping(&self, time: f32) -> Option<usize> {
        if let Row::Animation(track) = self.row {
            let bands = &self.timeline.scene_animation_bands[track];
            let band = bands.get(bands.partition_point(|band| band.end <= time))?;
            return (self.time(band.cue) < time).then_some(band.cue);
        }
        let Row::Lane(lane) = self.row else { return None };
        let ends = &self.timeline.interval_ends[lane.index()];
        let index = ends.partition_point(|&end| end <= time);
        let marker = self.timeline.lanes[lane.index()].get(index)?;
        (marker.at < time && marker.end > time).then_some(index)
    }

    fn style(&self, index: usize) -> Option<KeyStyle<'_>> {
        let marker = self.row.marker(&self.timeline, index)?;
        if let Item::SceneAnimation(track, cue) = marker.item {
            let action = self.timeline.film.scene_animations[track].cues[cue].action;
            let color = match action {
                SceneAnimationAction::Play | SceneAnimationAction::Resume => Color::srgb(0.38, 0.74, 0.56),
                SceneAnimationAction::Pause => Color::srgb(0.91, 0.68, 0.38),
            };
            return Some(KeyStyle { label: scene_animation_action_label(action).into(), color, width: 35.0 });
        }
        let color = match self.row.lane() {
            Lane::Camera => Color::srgb(0.44, 0.68, 0.92),
            Lane::Actor => Color::srgb(0.36, 0.72, 0.53),
            Lane::Object => Color::srgb(0.86, 0.62, 0.40),
            Lane::Dialogue => Color::srgb(0.73, 0.60, 0.90),
            Lane::Animation => return None,
        };
        let (label, width) = if marker.end > marker.at {
            (self.timeline.label(marker.item), 14.0)
        } else {
            ("".into(), 8.0)
        };
        Some(KeyStyle { label, color, width })
    }
}

pub(super) struct Preview {
    pub(super) original: f32,
    pub(super) time: f32,
    pub(super) field: String,
}

pub(super) fn prepare(
    studio: Res<Studio>,
    docs: Res<DocumentState>,
    editor: Res<SceneEditorState>,
    workspace: Res<VegetationPresetEditorState>,
    authoring: Option<Res<EditorAuthoringSession>>,
    mut panels: Query<(&Host, &mut PanelState)>,
    mut source: Local<(Option<Identity>, u64)>,
) {
    let Some((_, mut panel)) = panels.iter_mut().find(|(host, _)| **host == Host::Cinematic) else { return };
    let identity = active(&docs).filter(|key| docs.cinematic_in_scene(&editor, workspace.active_tab)
        && studio.key.as_ref() == Some(key) && studio.timeline.is_some());
    if identity != source.0 || panel.identity.is_none() && identity.is_some() {
        let same_document = identity.as_ref().zip(source.0.as_ref()).is_some_and(|(a, b)|
            a.path == b.path && a.generation == b.generation);
        if let Some(timeline) = studio.timeline.as_ref().filter(|_| !same_document || panel.identity.is_none()) {
            panel.viewport = Viewport::new(timeline.film.duration, FPS);
        }
        source.0 = identity;
        source.1 = source.1.wrapping_add(1);
    }
    panel.identity = source.0.as_ref().map(|_| source.1);
    project(&studio, &mut panel, authoring.as_deref());
}

fn project(studio: &Studio, panel: &mut PanelState, authoring: Option<&EditorAuthoringSession>) {
    panel.rows.clear();
    let timeline = studio.timeline.as_ref().filter(|_| panel.identity.is_some());
    panel.row_count = timeline.map_or(0, |t| LANES.len() + t.film.scene_animations.len());
    panel.can_start = timeline.is_some() && !studio.pending_text && !studio.busy();
    panel.can_seek = panel.can_start;
    panel.editable = panel.can_start && !studio.has_form_edits();
    panel.allow_shortcuts = true;
    panel.controls.clear();
    let Some(timeline) = timeline else { return };
    panel.fps = FPS;
    panel.viewport.sanitize(timeline.film.duration, FPS);
    panel.viewport.clamp_page(panel.row_count);
    panel.position = studio.cursor;
    panel.duration = timeline.film.duration;
    panel.playing = studio.playing;
    panel.controls.extend([
        (Action::Play, panel.can_start),
        (Action::PreviousKey, panel.editable), (Action::NextKey, panel.editable),
        (Action::Fit, panel.can_start), (Action::ZoomIn, panel.can_start), (Action::ZoomOut, panel.can_start),
    ]);

    let draft = &studio.draft;
    let end = panel.row_count.min(panel.viewport.page.saturating_add(panel.viewport.page_size));
    for index in panel.viewport.page..end {
        let row = Row::at(index, timeline.film.scene_animations.len());
        let (label, preferred, selected) = match row {
            Row::Lane(lane) => {
                let preferred = (lane == draft.lane && lane != Lane::Animation && draft.selection.is_some())
                    .then_some(draft.selected_marker);
                (lane.label().into(), preferred, lane == draft.lane)
            }
            Row::Animation(index) => {
                let track = &timeline.film.scene_animations[index];
                let name = scene_animation::clip_name(authoring, track).unwrap_or(&track.clip_id);
                let preferred = match draft.selection {
                    Some(Item::SceneAnimation(track, cue)) if track == index => Some(cue),
                    _ => None,
                };
                let selected = draft.lane == Lane::Animation && draft.form.target == track.clip_id
                    && draft.form.instance == track.instance.as_deref().unwrap_or_default();
                (format!("  {name}"), preferred, selected)
            }
        };
        let keys = (!matches!(row, Row::Lane(Lane::Animation))).then(|| Arc::new(Keys {
            timeline: timeline.clone(), row, preferred, preview: studio.drag_preview.as_ref().map(|preview| preview.time),
        }) as Arc<dyn PanelKeys>);
        panel.rows.push(PanelRow { id: row.id(), label, nested: false, expanded: None, selected, selectable: true, keys });
    }
}

fn pick(studio: &mut Studio, row: Row, index: usize, marker: model::Marker) {
    let lane = row.lane();
    let index = if matches!(row, Row::Animation(_)) {
        // 动作子行按片段取索引，上一项／下一项仍沿场景动画的演出顺序跳转。
        let markers = &studio.timeline.as_ref().unwrap().lanes[lane.index()];
        let start = markers.partition_point(|key| key.at < marker.at);
        start + markers[start..].iter().take_while(|key| key.at == marker.at)
            .position(|key| key.item == marker.item).unwrap_or_default()
    } else { index };
    studio.select(lane, Some(marker.item));
    studio.draft.selected_marker = index;
}

fn move_key(studio: &mut Studio, docs: &mut DocumentState, delta: f32, commit: bool) {
    let Some(timeline) = studio.timeline.as_ref() else { return };
    let Some(marker) = timeline.lanes[studio.draft.lane.index()].get(studio.draft.selected_marker)
        .filter(|marker| studio.draft.selection == Some(marker.item)) else { return };
    let (original, item) = (marker.at, marker.item);
    let time = (original + delta).clamp(0.0, (timeline.film.duration - (marker.end - original)).max(0.0));
    if commit && time == original {
        studio.cancel_drag();
        return;
    }
    studio.drag_preview = Some(Preview { original, time, field: time.to_string() });
    studio.seek(time);
    if commit {
        // 后台校验与重排完成才发布一次公共文档编辑，失败时恢复拖动前的播放头。
        match start(studio, docs, Some(Edit::Move { item, time })) {
            Ok(()) => studio.protect_form(docs),
            Err(error) => {
                studio.cancel_drag();
                studio.notice = error;
            }
        }
    }
}

pub(super) fn apply(
    mut events: MessageReader<PanelInput>,
    mut studio: ResMut<Studio>,
    mut docs: ResMut<DocumentState>,
    mut panels: Query<(&Host, &mut PanelState)>,
    mut sidebar: ResMut<SceneEditorSidebarState>,
    mut focus: ResMut<InputFocus>,
    authoring: Option<Res<EditorAuthoringSession>>,
) {
    let panel = panels.iter_mut().find(|(host, _)| **host == Host::Cinematic);
    let Some((_, mut panel)) = panel.filter(|_| active(&docs).as_ref() == studio.key.as_ref())
        else { events.clear(); return };
    let identity = panel.identity;
    let mut changed = false;
    for event in events.read().filter(|event| event.host == Host::Cinematic && Some(event.identity) == identity) {
        changed = true;
        match event.command {
            Command::SetViewport(view) => panel.viewport = view,
            Command::Seek(time) => studio.seek(time),
            Command::Action(Action::Play) => {
                let Some(timeline) = studio.timeline.as_ref() else { continue };
                let duration = timeline.film.duration;
                if !studio.playing && (!studio.previewing || studio.cursor >= duration) { studio.cursor = 0.0; }
                studio.playing = !studio.playing;
                studio.previewing = true;
                focus.clear();
            }
            Command::SelectRow { row, .. } => {
                sidebar.reveal_cinematic_properties();
                if studio.has_form_edits() {
                    studio.notice = FORM_NOTICE.into();
                    continue;
                }
                let Some(row) = Row::from_id(row) else { continue };
                focus.clear();
                studio.select(row.lane(), None);
                if let Row::Animation(index) = row { scene_animation::bind_track(&mut studio, index); }
            }
            Command::PickKey { row, index, time, .. } => {
                let Some(row) = Row::from_id(row) else { continue };
                let Some(marker) = studio.timeline.as_ref().and_then(|t| row.marker(t, index))
                    .filter(|marker| marker.at == time) else { continue };
                sidebar.reveal_cinematic_properties();
                focus.clear();
                pick(&mut studio, row, index, marker);
            }
            Command::Action(action @ (Action::PreviousKey | Action::NextKey)) => {
                let Some(timeline) = studio.timeline.as_ref() else { continue };
                let lane = studio.draft.lane;
                let markers = &timeline.lanes[lane.index()];
                if markers.is_empty() {
                    studio.notice = "此轨道还没有内容".into();
                    continue;
                }
                let forward = action == Action::NextKey;
                let index = if let Some(index) = studio.draft.selection.map(|_| studio.draft.selected_marker)
                    .filter(|&index| index < markers.len())
                {
                    (index + if forward { 1 } else { markers.len() - 1 }) % markers.len()
                } else if forward {
                    markers.partition_point(|marker| marker.at < studio.cursor).min(markers.len() - 1)
                } else {
                    markers.partition_point(|marker| marker.at <= studio.cursor).saturating_sub(1)
                };
                let marker = markers[index].clone();
                panel::reveal_time(&mut panel.viewport, marker.at);
                let visual_row = match marker.item {
                    Item::SceneAnimation(track, _) => Lane::Animation.index() + 1 + track,
                    _ if lane.index() > Lane::Animation.index() => lane.index() + timeline.film.scene_animations.len(),
                    _ => lane.index(),
                };
                if visual_row < panel.viewport.page {
                    panel.viewport.page = visual_row;
                } else if visual_row >= panel.viewport.page.saturating_add(panel.viewport.page_size) {
                    panel.viewport.page = (visual_row + 1).saturating_sub(panel.viewport.page_size);
                }
                sidebar.reveal_cinematic_properties();
                focus.clear();
                pick(&mut studio, Row::Lane(lane), index, marker);
            }
            Command::PreviewMove(None) if !studio.busy() => studio.cancel_drag(),
            Command::PreviewMove(Some(delta)) if panel.editable => move_key(&mut studio, &mut docs, delta, false),
            Command::MoveKeys(delta) if panel.editable => move_key(&mut studio, &mut docs, delta, true),
            _ => {}
        }
    }
    if changed { project(&studio, &mut panel, authoring.as_deref()); }
}
