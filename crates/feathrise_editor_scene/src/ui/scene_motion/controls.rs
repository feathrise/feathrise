//! 场景动画使用公共时间轴，可选轨道插键。位置和旋转数值由对象属性栏编辑。

use bevy::{prelude::*, text::FontSourceTemplate, ui::{FocusPolicy, InteractionDisabled, RelativeCursorPosition}};
use feathrise_editor_ui::{
    ActiveNumericInput, ActiveNumericInputScrub, EditorButtonClick, InteractionButton, NumericInputDisabled, NumericInputScrubConfig,
    NumericInputSetValue, NumericInputSpec, NumericInputValue, NumericScrubFieldOptions, NumericScrubFieldStyle,
    NumericValue, UiInteraction, animation_timeline as timeline, colors, metrics, spawn_numeric_scrub_field,
};
use feathrise_scene_content::SceneId;
use crate::{
    authoring::{EditorAuthoringSession, scene_motion::{SceneMotionPlayback, SceneMotionTrack}},
    resources::SceneEditorState,
    ui::scene::FONT_PATH,
};
use super::{Channel, Context, FPS, SceneMotionButton, SceneMotionField, SelectedKey, Workbench, overview, preview, tree};

#[derive(Component, Clone, Copy)]
enum Panel { Entry, CopyId, Workbench, Create, Track, TrackRow(usize), EmptyObjects, KeyControls }
#[derive(Component, Clone, Copy)]
enum Caption { Subject, TrackHeading, Disclosure(usize), TrackRow(usize), Play, Playback, AutoPlay, Pending, Tick(usize) }
#[derive(Component, Clone, Copy)]
struct Slot(SceneMotionField);
#[derive(Component, Clone, Copy)]
pub(super) struct Lane(pub(super) Option<usize>);
#[derive(Component, Clone, Copy, Default)]
pub(super) struct TimelineHitArea;
#[derive(Component, Clone, Copy, Default)]
struct Playhead;
#[derive(Component, Clone, Copy)]
pub(super) struct Marker { pub(super) row: usize, slot: usize }
#[derive(Component, Clone, Copy, Default)] pub(super) struct SceneTimelineDock;
#[derive(Component, Clone, Copy, Default)] pub(super) struct SceneTimelineSplitter;
#[derive(Component, Clone, Copy, Default)] pub(super) struct SceneTimelineScroller;
#[derive(Component, Clone, Copy, Default)] pub(super) struct SceneTimelineRuler;
#[derive(Component, Clone, Copy, Default)] pub(super) struct SceneTimelinePlaybar;
#[derive(Component, Clone, Copy, Default)] struct SceneTimelineContent;
#[derive(Component, Clone, Copy, Default)] struct SceneTimelineRows;
#[derive(Component, Clone, Copy)] struct SceneTimelinePoolRow(usize);
#[derive(Component)]
pub(super) struct FieldTarget(pub(super) SceneId, pub(super) String);

impl SceneMotionField {
    fn label(self) -> &'static str {
        use SceneMotionField::*;
        match self {
            Frame => "当前帧",
            EndFrame => "结束帧",
        }
    }

    fn value(self, state: &Workbench, duration: f32) -> f32 {
        let seconds = match self { Self::Frame => state.seconds, Self::EndFrame => f64::from(duration) };
        (seconds * FPS).round() as f32
    }
}

fn label(text: &str, tone: Color) -> impl Scene {
    bsn! {
        Text(text)
        TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)),
            font_size: px(metrics::FONT_CONTROL) }
        TextColor(tone) ~{FocusPolicy::Pass}
    }
}

fn button_shell(action: SceneMotionButton) -> impl Scene {
    bsn! {
        InteractionButton ~{action}
        Node { height: px(26), padding: UiRect::horizontal(px(6)), flex_shrink: 0.0,
            align_items: AlignItems::Center, justify_content: JustifyContent::Center,
            border: px(1), border_radius: BorderRadius::all(px(2)) }
        BackgroundColor(colors::SLOT_BG) BorderColor::all(colors::COPPER_BORDER_WEAK)
    }
}

fn button(action: SceneMotionButton, text: &str) -> impl Scene {
    bsn! { @button_shell(action) Children [@label(text, colors::TEXT_PRIMARY)] }
}

fn changing_button(action: SceneMotionButton, text: &str, caption: Caption) -> impl Scene {
    bsn! { @button_shell(action)
        Children [~{caption} @label(text, colors::TEXT_PRIMARY)]
    }
}

pub(in crate::ui) fn entry() -> impl Scene {
    bsn! {
        ~{Panel::Entry}
        @row()
        Node { display: Display::None, flex_shrink: 0.0 }
        Children [
            @button(SceneMotionButton::Open, "编辑场景动画")
            --
            ~{Panel::CopyId} @button(SceneMotionButton::CopyId, "复制动画 ID")
        ]
    }
}

fn slot(field: SceneMotionField) -> impl Scene {
    bsn! { ~{Slot(field)}
        Node { flex_grow: 1.0, flex_basis: px(84), min_width: px(0), height: px(26) }
    }
}

fn row() -> impl Scene {
    bsn! {
        Node { width: percent(100), min_width: px(0), flex_wrap: FlexWrap::Wrap,
            column_gap: px(4), row_gap: px(3), align_items: AlignItems::Center }
    }
}

fn tick(index: usize) -> impl Scene {
    let node = timeline::tick_node(index);
    let caption = Caption::Tick(index);
    bsn! { ~{node} BorderColor::all(colors::COPPER_BORDER_WEAK) ~{FocusPolicy::Pass}
        Children [~{caption} @label("0", colors::TEXT_PRIMARY)]
    }
}

fn ruler() -> impl Scene {
    bsn! {
        SceneTimelineRuler @timeline::ruler_shell()
        Children [
            @timeline::caption_cell() Children [~{Caption::TrackHeading} @label("通道 · 帧", colors::TEXT_PRIMARY)]
        --
            ~{Lane(None)} ~{SceneMotionButton::Seek} @timeline::lane(true)
            Children [@tick(0)-- @tick(2)-- @tick(4)-- @tick(6)-- @tick(8)-- Playhead @timeline::playhead()]
        ]
    }
}

fn marker(row: usize, slot: usize) -> impl Scene {
    bsn! { ~{Marker { row, slot }} @timeline::key_marker() }
}

// 沿用动作时间线的固定可见池，密集轨道仍可用帧尺定位实际键。
fn markers(row: usize, start: usize) -> Box<dyn Scene> {
    Box::new(bsn! { ~{FocusPolicy::Pass}
        Node { position_type: PositionType::Absolute, left: px(0), top: px(0),
            width: percent(100), height: percent(100) }
        Children [@marker(row, start)-- @marker(row, start+1)-- @marker(row, start+2)--
            @marker(row, start+3)-- @marker(row, start+4)-- @marker(row, start+5)--
            @marker(row, start+6)-- @marker(row, start+7)]
    })
}

fn channel_button(slot: usize, caption: Caption) -> impl Scene {
    bsn! { ~{SceneMotionButton::ChooseObject} ~{tree::Row::new(slot)}
        Children [~{caption} @label("", colors::TEXT_PRIMARY) TextLayout::no_wrap() Pickable::IGNORE] }
}

fn channel(slot: usize) -> impl Scene {
    bsn! {
        ~{Panel::TrackRow(slot)} ~{SceneTimelinePoolRow(slot)} @timeline::channel_row_shell()
        Children [
            @timeline::channel_caption_controls(channel_button(slot, Caption::Disclosure(slot)), channel_button(slot, Caption::TrackRow(slot)))
        --
            ~{Lane(Some(slot))} @timeline::lane(false)
            Children [Playhead @timeline::playhead()--
                @markers(slot, 0)-- @markers(slot, 8)-- @markers(slot, 16)-- @markers(slot, 24)--
                @markers(slot, 32)-- @markers(slot, 40)-- @markers(slot, 48)-- @markers(slot, 56)]
        ]
    }
}

pub(in crate::ui) fn workbench() -> impl Scene {
    use SceneMotionButton::*;
    use SceneMotionField::*;
    bsn! {
        ~{Panel::Workbench} SceneTimelineDock @timeline::dock()
        Children [
            SceneTimelineSplitter @timeline::dock_splitter()
        --
            TimelineHitArea RelativeCursorPosition::default() @timeline::dock_body()
            Children [
            Node { width: percent(100), min_width: px(0), min_height: px(0), flex_grow: 1.0,
                flex_direction: FlexDirection::Column, row_gap: px(3), padding: UiRect::all(px(4)) }
            Children [
            Node { width: percent(100), min_width: px(0), justify_content: JustifyContent::SpaceBetween,
                align_items: AlignItems::Center }
            Children [
                ~{Caption::Subject} @label("场景动画", colors::TEXT_PRIMARY)
                --
                Node { align_items: AlignItems::Center, column_gap: px(4) }
                Children [@button(Close, "关闭动画")]
            ]
        --
            ~{Panel::Create} @row()
            Children [@button(Add, "新建动画")]
        --
            ~{Panel::Track} ~{timeline::TimelineViewRoot}
            Node { width: percent(100), min_width: px(0), min_height: px(0), flex_grow: 1.0,
                flex_direction: FlexDirection::Column, row_gap: px(3) }
            Children [
                SceneTimelinePlaybar @row() Children [
                    @button(First, "首帧")-- @button(PreviousFrame, "前帧")--
                    @changing_button(TogglePlay, "播放", Caption::Play)-- @button(NextFrame, "后帧")-- @button(Last, "末帧")--
                    @changing_button(CyclePlayback, "单次", Caption::Playback)--
                    @changing_button(ToggleAutoPlay, "手动播放", Caption::AutoPlay)-- @slot(Frame)-- @slot(EndFrame)
                ]
            --
                @ruler()
            --
                SceneTimelineScroller @timeline::channels() Children [
                    SceneTimelineContent @timeline::channel_content() Children [
                        SceneTimelineRows @timeline::channel_rows() Children [
                            @channel(0)-- @channel(1)-- @channel(2)-- @channel(3)--
                            @channel(4)-- @channel(5)-- @channel(6)-- @channel(7)
                        ]
                    ]
                ]
            --
                ~{Panel::EmptyObjects} @row() Children [@label("选择场景对象后插入关键帧。", colors::TEXT_MUTED)]
            --
                ~{Panel::KeyControls} @row() Children [
                    @button(Fit, "适配")-- @button(ZoomIn, "+")-- @button(ZoomOut, "−")--
                    @button(InsertKey, "插入关键帧 (I)")-- @button(DeleteKey, "删除关键帧")--
                    @button(ResetPose, "还原当前帧")-- ~{Caption::Pending} @label("", colors::TEXT_ACCENT)
                ]
            ]
            ]
            ]
        ]
    }
}

pub(super) fn install(app: &mut App) {
    app.add_systems(Update,
        (spawn_fields, tree::build, sync_layout, preview::apply, sync).chain()
            .after(crate::viewport::placement_move::handle_placement_move)
            .in_set(crate::SceneEditorSystemSet::Presentation));
}

fn spawn_fields(mut commands: Commands, assets: Res<AssetServer>, slots: Query<(Entity, &Slot), Added<Slot>>) {
    for (slot, &Slot(field)) in &slots {
        let minimum = if field == SceneMotionField::EndFrame { 1.0 } else { 0.0 };
        let spec = NumericInputSpec::f32(0).with_step(NumericValue::F32(1.0)).with_step_buttons(false)
            .with_live_update(false).with_replace_on_first_key(true).with_min(NumericValue::F32(minimum));
        let options = NumericScrubFieldOptions::new(
            field.label(), "帧", NumericValue::F32(0.0), spec,
            NumericInputScrubConfig::linear(4.0, 1.0, minimum, f32::MAX / 2.0, 1.0),
        ).with_style(NumericScrubFieldStyle {
            width: 120.0, height: 26.0, border_radius: 2.0, column_gap: 3.0,
            label_font_size: metrics::FONT_CONTROL, value_font_size: metrics::FONT_CONTROL, unit_font_size: 9.0,
        });
        let font = feathrise_editor_core::editor_font(&assets, FONT_PATH);
        commands.entity(slot).with_children(|slot| {
            let root = spawn_numeric_scrub_field(slot, field, font, options);
            slot.commands().entity(root).insert(NumericInputDisabled)
                .remove::<feathrise_editor_ui::NumericInputScrubSettingsKey>()
                .entry::<Node>().and_modify(|mut node| {
                    node.width = percent(100);
                    node.min_width = px(0);
                });
        });
    }
}

// 只分配当前可见高度所需的行，滚动时复用这些实体。
fn sync_layout(
    mut commands: Commands, mut timeline: ResMut<tree::SceneTimeline>,
    dock: Res<feathrise_editor_core::animation_timeline::DockLayout>,
    parent: Query<&ComputedNode, With<crate::ui::vegetation_preset_editor::PresetWorkspaceScenePage>>,
    mut docks: Query<&mut Node, (With<SceneTimelineDock>, Without<SceneTimelineContent>, Without<SceneTimelineRows>)>,
    mut scrollers: Query<(&ComputedNode, &mut ScrollPosition, &mut timeline::TimelineViewInput), With<SceneTimelineScroller>>,
    mut content: Query<&mut Node, (With<SceneTimelineContent>, Without<SceneTimelineDock>, Without<SceneTimelineRows>)>,
    mut rows: Query<(Entity, &mut Node), (With<SceneTimelineRows>, Without<SceneTimelineDock>, Without<SceneTimelineContent>)>,
    pool: Query<(Entity, &SceneTimelinePoolRow)>,
) {
    if let (Ok(parent), Ok(mut node)) = (parent.single(), docks.single_mut()) {
        let height = dock.height(parent.size().y * parent.inverse_scale_factor());
        if node.height != px(height) { node.height = px(height); }
    }
    let Ok((computed, mut scroll, mut input)) = scrollers.single_mut() else { return; };
    if computed.size().y <= 0.0 { return; }
    let view_height = computed.size().y * computed.inverse_scale_factor();
    let capacity = feathrise_editor_core::animation_timeline::viewport_capacity(view_height);
    timeline.viewport.page_size = capacity;
    let count = timeline.len();
    timeline.viewport.clamp_page(count);
    let top = input.project_rows(&mut scroll, timeline.viewport.page);
    if let Ok(mut node) = content.single_mut() {
        // 保留不足一行的底部余量，使 Bevy 的滚动钳制仍能对齐末页的整行。
        let height = px(count as f32 * 24.0 + (view_height - capacity as f32 * 24.0).max(0.0));
        if node.height != height { node.height = height; }
    }
    if let Ok((parent, mut node)) = rows.single_mut() {
        if node.top != px(top) { node.top = px(top); }
        let mut existing = 0;
        for (entity, slot) in &pool {
            if slot.0 >= capacity { commands.entity(entity).despawn(); }
            else { existing += 1; }
        }
        for slot in existing..capacity { commands.spawn_scene(channel(slot)).insert(ChildOf(parent)); }
    }
}

fn sync(
    mut commands: Commands, editor: Res<SceneEditorState>, session: Res<EditorAuthoringSession>,
    context: Context, state: Res<Workbench>, timeline: Res<tree::SceneTimeline>,
    mut panels: Query<(&mut Node, &Panel), (Without<Playhead>, Without<Marker>)>,
    mut playheads: Query<&mut Node, (With<Playhead>, Without<Panel>, Without<Marker>)>,
    mut markers: Query<(&mut Node, &Marker, &Children), (Without<Playhead>, Without<Panel>)>,
    mut marker_colors: Query<&mut TextColor>, mut captions: Query<(&mut Text, &Caption)>,
    mut buttons: Query<(Entity, &mut SceneMotionButton, Has<InteractionDisabled>, &UiInteraction,
        &mut BackgroundColor, Option<(&mut tree::Row, &mut EditorButtonClick)>,
        Option<(&timeline::ChannelDisclosure, &mut Visibility)>), With<InteractionButton>>,
    fields: Query<(Entity, &SceneMotionField, &NumericInputValue, Has<NumericInputDisabled>, Option<&FieldTarget>)>,
    active: Res<ActiveNumericInput>, scrub: Res<ActiveNumericInputScrub>,
    mut values: MessageWriter<NumericInputSetValue>,
) {
    let scene = context.scene(&editor, &session);
    let selected = context.record(&editor, &session);
    let selected_clip = scene.and_then(|scene| context.browser.selected_scene_animation(scene))
        .filter(|id| session.draft.as_ref().is_some_and(|draft| draft.motion.clip_name_for(id).is_some()));
    let show_entry = selected.is_some() || selected_clip.is_some()
        || scene.is_some_and(|scene| context.browser.is_main_glb_selected(scene));
    let opened = state.scene.as_ref().zip(scene).is_some_and(|(a, b)| a == b);
    let motion = session.draft.as_ref().map(|draft| &draft.motion);
    let active_clip = motion.and_then(|motion| motion.active_clip_id());
    let created = opened && active_clip.is_some() && state.clip_id.as_deref() == active_clip;
    let bindings = timeline.bindings();
    let track = selected.and_then(|(_, record)| motion?.get(&record.id));
    let timing = motion.map(|motion| motion.timing()).unwrap_or_default();
    let duration = timing.duration_seconds;
    let editing = opened && context.can_edit(&editor, &session);
    let can_pose = editing && selected.is_some_and(|(scene, record)| state.can_pose(scene, &record.id));
    let can_add = editing && motion.is_some_and(|motion| motion.available()) && !created;
    let dirty_pose = state.draft.position.is_some() || state.draft.rotation.is_some() || state.draft.scale.is_some();
    let valid_key = track.zip(state.selected_key).is_some_and(|(track, selected)| {
        selected.channel.keys(track).binary_search_by(|key| key.time.total_cmp(&selected.time)).is_ok()
    });

    for (mut node, panel) in &mut panels {
        let visible = match panel {
            Panel::Entry => show_entry, Panel::CopyId => selected_clip.is_some(),
            Panel::Workbench => opened, Panel::Create => opened && !created, Panel::Track => created,
            Panel::TrackRow(slot) => created && bindings.get(*slot).is_some(),
            Panel::EmptyObjects => created && bindings.is_empty(), Panel::KeyControls => created,
        };
        let display = if visible { Display::Flex } else { Display::None };
        if node.display != display { node.display = display; }
    }
    use SceneMotionButton::*;
    for (entity, mut button, disabled, interaction, mut background, row, disclosure) in &mut buttons {
        let mut selectable = false;
        let mut row_selected = None;
        if let Some((mut row, mut click)) = row {
            let binding = bindings.get(row.slot).cloned();
            if row.bind(binding.clone()) { click.invalidate(); }
            let has_children = binding.as_ref().is_some_and(|binding| binding.channel.is_none());
            let is_disclosure = disclosure.is_some();
            if let Some((_, mut visibility)) = disclosure {
                visibility.set_if_neq(if has_children { Visibility::Inherited } else { Visibility::Hidden });
            }
            if let Some(binding) = binding {
                let action = binding.channel.map_or(ChooseObject, Channel::select_button);
                if *button != action { *button = action; }
                selectable = (!is_disclosure || has_children)
                    && context.placement(&session, &binding.placement).is_some_and(Context::can_target);
                row_selected = Some(selected.is_some_and(|(_, record)| record.id == binding.placement)
                    && binding.channel.is_none_or(|channel| state.keys_channel(channel)));
            }
        }
        let enabled = match *button {
            Open => show_entry && context.can_edit(&editor, &session)
                && (!opened || selected_clip.is_some_and(|id| Some(id) != state.clip_id.as_deref())),
            CopyId => selected_clip.is_some() && context.can_edit(&editor, &session),
            Close => editing, Add => can_add, InsertKey => can_pose && state.has_keying_tracks(),
            DeleteKey => can_pose && valid_key, ResetPose => can_pose && dirty_pose,
            ChooseObject | SelectPosition | SelectRotation | SelectScale => editing && created && selectable,
            _ => editing && created,
        };
        if enabled == disabled {
            if enabled { commands.entity(entity).remove::<InteractionDisabled>(); }
            else { commands.entity(entity).insert(InteractionDisabled); }
        }
        let selected = row_selected.unwrap_or(matches!(*button, ToggleAutoPlay) && timing.auto_play);
        let color = if !enabled { colors::SLOT_BG_DISABLED } else if *interaction == UiInteraction::Pressed {
            colors::SELECT_BG_PRESSED
        } else if *interaction == UiInteraction::Hovered { colors::SELECT_BG_HOVER }
        else if selected { colors::SELECT_BG } else { colors::SLOT_BG };
        if background.0 != color { background.0 = color; }
    }
    for (entity, field, current, disabled, binding) in &fields {
        let enabled = editing && created;
        if enabled == disabled {
            if enabled { commands.entity(entity).remove::<NumericInputDisabled>(); }
            else { commands.entity(entity).insert(NumericInputDisabled); }
        }
        // 数值输入异步提交时，前一个片段的字段禁止落到新片段。
        let bound = scene.zip(active_clip).filter(|_| enabled);
        let rebound = binding.map(|binding| (&binding.0, binding.1.as_str())) != bound;
        if rebound {
            if let Some((scene, id)) = bound { commands.entity(entity).insert(FieldTarget(scene.clone(), id.to_owned())); }
            else { commands.entity(entity).remove::<FieldTarget>(); }
        } else if active.entity == Some(entity) || scrub.entity == Some(entity) { continue; }
        let value = field.value(&state, duration);
        if rebound || current.0.as_f32() != Some(value) {
            values.write(NumericInputSetValue { entity, value: NumericValue::F32(value), cancel_edit: true });
        }
    }
    let clip_name = motion.and_then(|motion| motion.clip_name()).unwrap_or("场景动画");
    for (mut text, caption) in &mut captions {
        let value = match caption {
            Caption::Subject => clip_name.to_owned(), Caption::TrackHeading => "通道 · 帧".into(),
            Caption::Disclosure(slot) => bindings.get(*slot).map_or("", |binding| timeline::disclosure_text(binding.expanded)).into(),
            Caption::TrackRow(slot) => bindings.get(*slot).map_or_else(String::new, |binding| {
                if let Some(channel) = binding.channel {
                    timeline::channel_caption(match channel { Channel::Position => "translation", Channel::Rotation => "rotation", Channel::Scale => "scale" })
                } else {
                    let name = context.placement(&session, &binding.placement).map_or(binding.placement.as_str(), overview::name);
                    name.to_owned()
                }
            }),
            Caption::Play => if state.playing { "暂停" } else { "播放" }.into(),
            Caption::Playback => match timing.playback {
                SceneMotionPlayback::Once => "单次", SceneMotionPlayback::Loop => "循环", SceneMotionPlayback::PingPong => "往返",
            }.into(),
            Caption::AutoPlay => if timing.auto_play { "自动播放" } else { "手动播放" }.into(),
            Caption::Pending if state.draft.scale.is_some() => "变换待插帧".into(),
            Caption::Pending => match (state.draft.position.is_some(), state.draft.rotation.is_some()) {
                (true, true) => "位置和旋转待插帧", (true, false) => "位置待插帧",
                (false, true) => "旋转待插帧", (false, false) => "",
            }.into(),
            Caption::Tick(index) => format!("{:.0}", f64::from(timeline.viewport.start + timeline.viewport.span * *index as f32 / 8.0) * FPS),
        };
        if text.0 != value { text.0 = value; }
    }
    let position = (state.seconds as f32 - timeline.viewport.start) / timeline.viewport.span;
    for mut playhead in &mut playheads {
        let display = if (0.0..=1.0).contains(&position) { Display::Flex } else { Display::None };
        if playhead.display != display { playhead.display = display; }
        let left = percent(position * 100.0);
        if playhead.left != left { playhead.left = left; }
    }
    for (mut node, marker, children) in &mut markers {
        let binding = bindings.get(marker.row);
        let channel = binding.and_then(|binding| binding.channel);
        let time = binding.zip(channel).and_then(|(binding, channel)| {
            let track = motion?.get(&binding.placement)?;
            displayed_key(track, channel, marker.slot, timeline.viewport.start, timeline.viewport.span).map(|key| key.time)
        });
        let display = if time.is_some() { Display::Flex } else { Display::None };
        if node.display != display { node.display = display; }
        if let Some(time) = time {
            let left = percent(100.0 * (time - timeline.viewport.start) / timeline.viewport.span);
            if node.left != left { node.left = left; }
            let selected = binding.is_some_and(|binding| selected.is_some_and(|(_, record)| record.id == binding.placement))
                && channel.is_some_and(|channel| state.selected_key == Some(SelectedKey { channel, time }));
            if let Some(mut color) = children.first().and_then(|entity| marker_colors.get_mut(*entity).ok()) {
                let tone = if selected { colors::TEXT_ACCENT } else { colors::TEXT_VALUE };
                if color.0 != tone { color.0 = tone; }
            }
        }
    }
}

fn displayed_key(track: &SceneMotionTrack, channel: Channel, slot: usize, start: f32, span: f32) -> Option<&crate::authoring::scene_motion::SceneMotionKey> {
    let keys = channel.keys(track);
    // 先二分可见区间，再抽样显示槽：放大密集曲线时仍能看到当前窗口内的键。
    let first = keys.partition_point(|key| key.time < start);
    let end = keys.partition_point(|key| key.time <= start + span);
    let visible = &keys[first..end];
    let index = if visible.len() > timeline::KEY_SLOTS { slot * (visible.len() - 1) / (timeline::KEY_SLOTS - 1) } else { slot };
    visible.get(index)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::authoring::scene_motion::{SceneMotionKey, SceneMotionPlayback};

    #[test]
    fn dense_track_zooms_into_visible_keys_before_sampling() {
        let track = SceneMotionTrack {
            placement_id: "fixture".into(), duration_seconds: 1000.0, playback: SceneMotionPlayback::Once,
            position: (0..=1000).map(|time| SceneMotionKey { time: time as f32, value: [0.0; 3] }).collect(),
            rotation: Vec::new(), scale: Vec::new(), collider: None,
        };
        let time = |slot| displayed_key(&track, Channel::Position, slot, 333.0, 3.0).map(|key| key.time);
        assert_eq!((time(0), time(1), time(2), time(3), time(4)), (Some(333.0), Some(334.0), Some(335.0), Some(336.0), None));
        let dense = |slot| displayed_key(&track, Channel::Position, slot, 100.0, 500.0).map(|key| key.time);
        assert_eq!((dense(0), dense(timeline::KEY_SLOTS - 1)), (Some(100.0), Some(600.0)));
    }
}
