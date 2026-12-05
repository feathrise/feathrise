//! 场景底部四轨时间轴和右栏属性。关键帧沿用公共时间轴的取时与绘制组件。
use super::{model::*, *};
use bevy::{
    prelude::*,
    text::{EditableText, LineHeight},
    ui::{FocusPolicy, RelativeCursorPosition},
};
use feathrise_editor_ui::{InteractionButton, animation_timeline as axis, colors as c};
#[derive(Component, Clone, Copy, Default)]
pub(super) struct Panel;
#[derive(Component, Clone, Copy, Default)]
pub(super) struct Splitter;
#[derive(Component, Clone, Copy, Default)]
pub(super) struct TimelineHost;
#[derive(Component, Clone, Copy, Default)]
pub(super) struct PropertiesHost;
#[derive(Component)]
pub(super) struct PropertyTitle;
#[derive(Component, Clone, Copy, Default)]
pub(super) struct PropertiesBody;
#[derive(Component)]
pub(crate) struct Subtitle;
#[derive(Component)]
pub(super) struct Status;
#[derive(Component)]
pub(super) struct Clock;
#[derive(Component)]
pub(super) struct Tick(usize);
#[derive(Component)]
pub(super) struct MarkerCaption;
#[derive(Component)]
pub(super) struct LaneWidget(pub Option<Lane>);
#[derive(Component)]
pub(super) struct Playhead;
#[derive(Component)]
pub(super) struct MarkerWidget {
    pub lane: Lane,
    pub index: usize,
    pub slot: usize,
}
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    Play,
    PreviewFrame,
    Stop,
    Export,
    Close,
    Settings,
    Lane(Lane),
    New,
    Replace,
    Remove,
    Capture,
    Pose,
    Clip,
    Subtitle,
    Yarn,
    Previous,
    Next,
    Smooth,
    Wait,
    ControlCamera,
    ControlPlayer,
    ApplySettings,
    Discard,
    UseSelection,
    PickClip,
    Go,
    Policy(super::policy::Action),
}
#[derive(Component, Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Field {
    At,
    Length,
    Target,
    Instance,
    Name,
    Position,
    Rotation,
    Scale,
    Fov,
    Policy(super::policy::Field),
}
const FIELDS: [Field; 9] = [
    Field::At,
    Field::Length,
    Field::Target,
    Field::Instance,
    Field::Name,
    Field::Position,
    Field::Rotation,
    Field::Scale,
    Field::Fov,
];
#[derive(Component)]
pub(super) struct FieldRow(pub Field);
#[derive(Component)]
pub(super) struct Label(Field);
#[derive(Component)]
pub(super) struct OptionLabel(pub(super) Action);
pub(super) fn font(h: &Handle<Font>, size: f32) -> TextFont {
    TextFont {
        font: h.clone().into(),
        font_size: size.into(),
        ..default()
    }
}
pub(super) fn row() -> Node {
    Node {
        width: percent(100),
        min_width: px(0),
        align_items: AlignItems::Center,
        column_gap: px(3),
        row_gap: px(2),
        flex_wrap: FlexWrap::Wrap,
        flex_shrink: 0.,
        ..default()
    }
}
pub(super) fn button(p: &mut ChildSpawnerCommands, h: &Handle<Font>, label: &str, action: Action) {
    p.spawn((
        InteractionButton,
        action,
        FocusPolicy::Block,
        Node {
            height: px(22),
            align_items: AlignItems::Center,
            padding: UiRect::horizontal(px(5)),
            border: UiRect::all(px(1)),
            border_radius: BorderRadius::all(px(3)),
            ..default()
        },
        BackgroundColor(c::SLOT_BG),
        BorderColor::all(c::COPPER_BORDER_WEAK),
    ))
    .with_child((
        OptionLabel(action),
        Text::new(label),
        font(h, 11.),
        TextColor(c::TEXT_PRIMARY),
        Pickable::IGNORE,
    ));
}
pub(super) fn field(p: &mut ChildSpawnerCommands, h: &Handle<Font>, kind: Field) {
    p.spawn((FieldRow(kind), row())).with_children(|r| {
        r.spawn((
            Label(kind),
            Text::default(),
            font(h, 11.),
            TextColor(c::TEXT_MUTED),
            Node {
                width: px(65),
                ..default()
            },
        ));
        r.spawn((
            kind,
            crate::ui::text_input::EditorTextInput,
            bevy::input_focus::tab_navigation::TabIndex(0),
            FocusPolicy::Block,
            bevy::text::TextCursorStyle::default(),
            EditableText {
                allow_newlines: false,
                ..default()
            },
            TextLayout::no_wrap(),
            font(h, 11.),
            LineHeight::Px(16.),
            TextColor(c::TEXT_VALUE),
            BackgroundColor(c::INPUT_BG),
            BorderColor::all(c::COPPER_BORDER_WEAK),
            Node {
                flex_grow: 1.,
                flex_basis: px(0),
                min_width: px(30),
                height: px(21),
                border: UiRect::all(px(1)),
                padding: UiRect::horizontal(px(3)),
                overflow: Overflow::clip(),
                ..default()
            },
        ));
    });
}
/// 公共分隔条和滚动正文停靠在场景画布下方，视口仍占据工作区剩余高度。
pub(crate) fn dock() -> impl Scene {
    bsn! {
        Panel @axis::dock() Children [
            Splitter @axis::dock_splitter()--
            @axis::dock_body() Children [
                TimelineHost ScrollPosition::default() feathrise_editor_ui::EditorScrollArea
                Node { width: percent(100), min_width: px(0), min_height: px(0), flex_grow: 1.0,
                    flex_direction: FlexDirection::Column, padding: UiRect::all(px(4)),
                    row_gap: px(3), overflow: Overflow::scroll_y() }
            ]
        ]
    }
}

pub(crate) fn properties_page() -> impl Scene {
    use crate::ui::sidebars::{EditorRightSidebarTab, EditorSidebarTab, SceneEditorSidebarPage};
    bsn! {
        PropertiesHost SceneEditorSidebarPage(EditorSidebarTab::Right(EditorRightSidebarTab::Cinematic))
        ScrollPosition::default() RelativeCursorPosition::default()
        feathrise_editor_ui::EditorScrollArea crate::components::SceneEditorRightPanelScroll
        Node { display: Display::None, width: percent(100), min_width: px(0), min_height: px(0),
            flex_grow: 1.0, flex_direction: FlexDirection::Column, padding: UiRect::all(px(4)),
            row_gap: px(3), overflow: Overflow::scroll_y() }
        Children [
            PropertiesBody Node { display: Display::None, width: percent(100), min_width: px(0),
                flex_direction: FlexDirection::Column, flex_shrink: 0.0, row_gap: px(3) }
        ]
    }
}

pub(super) fn mount(
    mut commands: Commands,
    timelines: Query<Entity, Added<TimelineHost>>,
    properties: Query<Entity, Added<PropertiesBody>>,
    viewports: Query<Entity, Added<crate::components::SceneEditorViewport>>,
    server: Res<AssetServer>,
    mut studio: ResMut<Studio>,
) {
    if timelines.is_empty() && properties.is_empty() && viewports.is_empty() { return; }
    let h = feathrise_editor_core::editor_font(&server, feathrise_editor_core::FONT_PATH);
    for host in &timelines {
        commands.entity(host).with_children(|p| timeline(p, &h));
    }
    for host in &properties {
        commands.entity(host).with_children(|p| properties_fields(p, &h));
        studio.refresh(); // 编辑器重开会重建字段实体，重新投影当前演出草稿。
    }
    for viewport in &viewports {
        // 字幕始终贴在原场景画布底部，鼠标输入继续交给同一画布。
        commands.entity(viewport).with_children(|canvas| {
            canvas.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: px(8), right: px(8), bottom: px(8),
                    justify_content: JustifyContent::Center,
                    ..default()
                },
                ZIndex(4), FocusPolicy::Pass, Pickable::IGNORE,
            )).with_child((
                Subtitle, Visibility::Hidden, Text::default(), font(&h, 17.), TextColor(Color::WHITE),
                BackgroundColor(Color::srgba(0., 0., 0., 0.65)), FocusPolicy::Pass, Pickable::IGNORE,
            ));
        });
    }
}

fn properties_fields(form: &mut ChildSpawnerCommands, h: &Handle<Font>) {
    form.spawn((PropertyTitle, Text::default(), font(h, 12.), TextColor(c::TEXT_PRIMARY)));
    form.spawn(row()).with_children(|r| {
        for (name, action) in [
            ("变换", Action::Pose),
            ("已有动作", Action::Clip),
            ("字幕", Action::Subtitle),
            ("Yarn 节点", Action::Yarn),
        ] {
            button(r, h, name, action);
        }
    });
    for kind in FIELDS {
        field(form, h, kind);
    }
    form.spawn(row()).with_children(|r| {
        for (name, action) in [
            ("平滑", Action::Smooth),
            ("等待对白", Action::Wait),
            ("接管镜头", Action::ControlCamera),
            ("接管玩家", Action::ControlPlayer),
        ] {
            button(r, h, name, action);
        }
    });
    super::policy::mount(form, h);
    let host = form.target_entity();
    form.commands().spawn_scene(super::binding::panel()).insert(ChildOf(host));
}

fn timeline(p: &mut ChildSpawnerCommands, h: &Handle<Font>) {
    p.spawn(row()).with_children(|r| {
        for (name, action) in [
            ("播放 / 暂停", Action::Play),
            ("试播当前帧", Action::PreviewFrame),
            ("退出试播", Action::Stop),
            ("演出设置", Action::Settings),
            ("导出视频…", Action::Export),
            ("关闭时间轴", Action::Close),
        ] {
            button(r, h, name, action);
        }
        let host = r.target_entity();
        r.commands().spawn_scene(super::binding::toggle_button()).insert(ChildOf(host));
        r.commands().spawn_scene(super::binding::create_button()).insert(ChildOf(host));
    });
    p.spawn(row()).with_children(|r| {
        for (name, action) in [
            ("记录视口机位", Action::Capture),
            ("新增", Action::New),
            ("更新选中", Action::Replace),
            ("删除选中", Action::Remove),
            ("应用设置", Action::ApplySettings),
            ("放弃输入", Action::Discard),
            ("采用所选物件", Action::UseSelection),
            ("选择已有动作…", Action::PickClip),
            ("定位时间", Action::Go),
            ("上一项", Action::Previous),
            ("下一项", Action::Next),
        ] {
            button(r, h, name, action);
        }
    });
    p.spawn(row()).with_children(|r| {
        r.spawn((Clock, Text::default(), font(h, 12.), TextColor(c::TEXT_VALUE)));
    });
    for lane in std::iter::once(None).chain(super::model::LANES.map(Some)) {
        let camera_lane = lane == Some(Lane::Camera);
        p.spawn(Node {
            width: percent(100),
            height: px(if camera_lane { super::thumbnails::ROW_HEIGHT } else { 22. }),
            flex_shrink: 0.,
            align_items: if camera_lane { AlignItems::Start } else { AlignItems::Center },
            ..default()
        })
        .with_children(|r| {
            r.spawn(Node {
                width: px(58),
                ..default()
            })
            .with_children(|side| {
                if let Some(lane) = lane {
                    button(side, h, lane.label(), Action::Lane(lane));
                } else {
                    side.spawn((
                        Text::new("时间 / 秒"),
                        font(h, 10.),
                        TextColor(c::TEXT_MUTED),
                    ));
                }
            });
            let parent = r.target_entity();
            r.commands()
                .spawn_scene(axis::lane(lane.is_none()))
                .insert((LaneWidget(lane), ChildOf(parent)))
                .with_children(|axis_row| {
                    let canvas = axis_row.target_entity();
                    axis_row.commands().spawn_scene(axis::playhead()).insert((
                        Playhead,
                        ZIndex(4),
                        ChildOf(canvas),
                    ));
                    if let Some(lane) = lane {
                        for slot in 0..axis::KEY_SLOTS {
                            let mut marker = axis_row
                                .spawn((
                                    MarkerWidget {
                                        lane,
                                        index: usize::MAX,
                                        slot,
                                    },
                                    InteractionButton,
                                    FocusPolicy::Block,
                                    Node {
                                        display: Display::None,
                                        position_type: PositionType::Absolute,
                                        top: px(3),
                                        min_width: px(5),
                                        height: px(14),
                                        overflow: if camera_lane { Overflow::visible() } else { Overflow::clip() },
                                        padding: UiRect::horizontal(px(2)),
                                        border: UiRect::right(px(1)),
                                        ..default()
                                    },
                                    BackgroundColor(c::TEXT_ACCENT),
                                    BorderColor::all(c::TRACK_BG),
                                ));
                            marker.with_child((
                                MarkerCaption,
                                Text::default(),
                                font(h, 9.),
                                TextLayout::no_wrap(),
                                TextColor(Color::BLACK),
                                Pickable::IGNORE,
                            ));
                            if camera_lane {
                                marker.insert(ZIndex(0)).with_child(super::thumbnails::card());
                            }
                        }
                    } else {
                        for i in 0..=8 {
                            axis_row
                                .spawn((
                                    axis::tick_node(i),
                                    BorderColor::all(c::COPPER_BORDER_WEAK),
                                    Pickable::IGNORE,
                                ))
                                .with_child((
                                    Tick(i),
                                    Text::default(),
                                    font(h, 10.),
                                    TextColor(c::TEXT_MUTED),
                                    Pickable::IGNORE,
                                ));
                        }
                    }
                });
        });
    }
    p.spawn((
        Status, Text::default(), font(h, 11.), TextColor(c::TEXT_MUTED),
        Node { min_height: px(17), flex_shrink: 0.0, ..default() },
    ));
}

pub(super) fn dock_target(
    docs: Res<DocumentState>,
    studio: Res<Studio>,
    parents: Query<&ComputedNode, With<crate::ui::vegetation_preset_editor::PresetWorkspaceScenePage>>,
    mut splitters: Query<(Entity, &mut axis::DockTarget), With<Splitter>>,
) {
    let available = parents.single().map_or(0.0, |node| node.size().y * node.inverse_scale_factor());
    for (entity, mut target) in &mut splitters {
        *target = axis::DockTarget {
            owner: in_scene(&docs).then_some(entity.to_bits()),
            revision: studio.key.as_ref().map_or(0, |key| key.generation),
            available,
            can_start: true,
        };
    }
}
pub(super) fn display(
    s: Res<Studio>,
    doc: Res<DocumentState>,
    mut sidebar: ResMut<SceneEditorSidebarState>,
    layout: Res<feathrise_editor_core::animation_timeline::DockLayout>,
    parent: Query<&ComputedNode, With<crate::ui::vegetation_preset_editor::PresetWorkspaceScenePage>>,
    mut panels: Query<(&mut Node, Has<Panel>), Or<(With<Panel>, With<PropertiesBody>)>>,
    mut texts: Query<(&mut Text, Has<Status>), Or<(With<Status>, With<Clock>)>>,
) {
    let yes = in_scene(&doc);
    for (mut n, dock) in &mut panels {
        let display = if yes && (dock || s.timeline.is_some()) { Display::Flex } else { Display::None };
        if n.display != display {
            n.display = display;
        }
        if yes && dock && let Ok(parent) = parent.single() {
            let height = px(layout.height(parent.size().y * parent.inverse_scale_factor()));
            if n.height != height { n.height = height; }
        }
    }
    if !yes {
        if sidebar.inspector == crate::ui::sidebars::EditorInspectorTarget::Cinematic {
            sidebar.leave_cinematic_properties();
        }
        return;
    }
    for (mut txt, status) in &mut texts {
        let value = if status {
            let saved = if s.has_form_edits() {
                FORM_NOTICE
            } else {
                doc.current().map_or(doc.error.as_str(), |d| d.status.as_str())
            };
            [s.notice.as_str(), saved]
                .into_iter()
                .filter(|v| !v.is_empty())
                .collect::<Vec<_>>()
                .join(" · ")
        } else if let Some(t) = &s.timeline {
            format!(
                "{}    {:.2} / {:.2} 秒    {}    {}",
                t.film.name,
                s.cursor,
                t.film.duration,
                s.draft.lane.label(),
                if s.playing { "播放中" } else if s.previewing { "镜头试播" } else { "自由构图" }
            )
        } else if doc.error.is_empty() {
            "正在读取演出…".into()
        } else {
            String::new()
        };
        if txt.as_str() != value {
            **txt = value;
        }
    }
}
pub(super) fn field_value(s: &Studio, k: Field) -> &str {
    let f = &s.draft.form;
    match k {
        Field::At => s.drag_preview.as_ref().map_or(f.at.as_str(), |preview| preview.field.as_str()),
        Field::Length => &f.length,
        Field::Target => &f.target,
        Field::Instance => &f.instance,
        Field::Name => &f.name,
        Field::Position => &f.position,
        Field::Rotation => &f.rotation,
        Field::Scale => &f.scale,
        Field::Fov => &f.fov,
        Field::Policy(field) => s.draft.policy.value(field),
    }
}
pub(super) fn label(k: Field, s: &Studio) -> Option<&'static str> {
    if s.draft.settings {
        return match k {
            Field::Name => Some("演出名称"),
            Field::Length => Some("总时长 秒"),
            Field::Policy(field) => s.draft.policy.label(field),
            _ => None,
        };
    }
    match k {
        Field::At => Some("时间 秒"),
        Field::Length => (s.draft.kind != Kind::Pose).then_some("时长 秒"),
        Field::Target => match s.draft.lane {
            Lane::Camera => None,
            Lane::Dialogue => Some("台词 ID"),
            _ => Some("目标 ID"),
        },
        Field::Instance => matches!(s.draft.lane, Lane::Actor | Lane::Object).then_some("实例路径"),
        Field::Name => match s.draft.kind {
            Kind::Clip => Some("动作名"),
            Kind::Subtitle => Some("字幕正文"),
            Kind::Yarn => Some("Yarn 节点"),
            _ => None,
        },
        Field::Position => (s.draft.kind == Kind::Pose).then_some("位置 XYZ"),
        Field::Rotation => (s.draft.kind == Kind::Pose).then_some("旋转 °XYZ"),
        Field::Scale => (s.draft.kind == Kind::Pose).then_some("缩放 XYZ"),
        Field::Fov => (s.draft.lane == Lane::Camera).then_some("视角 °"),
        Field::Policy(_) => None,
    }
}
pub(super) fn form(
    mut commands: Commands,
    mut s: ResMut<Studio>,
    mut version: Local<Option<(u64, bool, bool, bool)>>,
    mut painted_time: Local<Option<f32>>,
    mut inputs: Query<(Entity, &Field, &mut EditableText, Has<bevy::ui::InteractionDisabled>)>,
    mut labels: Query<(&Label, &mut Text), (Without<OptionLabel>, Without<PropertyTitle>)>,
    mut rows: Query<(&FieldRow, &mut Node), Without<Action>>,
    mut buttons: Query<(&Action, &mut Node), Without<FieldRow>>,
    mut captions: Query<(&OptionLabel, &mut Text), (Without<Label>, Without<PropertyTitle>)>,
    mut titles: Query<&mut Text, With<PropertyTitle>>,
    mut properties: Query<&mut ScrollPosition, With<PropertiesHost>>,
) {
    let state = (s.form_revision, s.has_form_edits(), s.previewing, s.busy());
    let redraw = *version != Some(state);
    let drag_time = s.drag_preview.as_ref().map(|preview| preview.time);
    if s.timeline.is_none() || !redraw && *painted_time == drag_time {
        return;
    }
    *version = Some(state);
    *painted_time = drag_time;
    for (entity, k, mut input, disabled) in &mut inputs {
        // 试拖仅更改时间控件的显示，需要提交的表单与基线仍由实际文档持有。
        if !redraw && *k != Field::At { continue; }
        // 事务接收确认后的输入。等待后台回执时保持字段可见，采用或报错后恢复输入。
        if s.busy() && !disabled {
            commands.entity(entity).insert(bevy::ui::InteractionDisabled);
        } else if !s.busy() && disabled {
            commands.entity(entity).remove::<bevy::ui::InteractionDisabled>();
        }
        let value = field_value(&s, *k);
        if input.value() != value && !super::super::ui_layout::input_pending(&input) {
            crate::ui::text_input::replace_single_line_value(&mut input, value, None);
        }
    }
    if !redraw { return; }
    s.rendered_form = Some(s.form_revision);
    for mut title in &mut titles {
        let label = if s.draft.settings { "演出设置" } else { s.draft.lane.label() };
        if title.as_str() != label {
            title.0 = label.into();
            if let Ok(mut scroll) = properties.single_mut() { scroll.y = 0.; }
        }
    }
    for (row, mut n) in &mut rows {
        n.display = if label(row.0, &s).is_some() {
            Display::Flex
        } else {
            Display::None
        };
    }
    for (k, mut text) in &mut labels {
        if let Some(l) = label(k.0, &s) {
            **text = l.into();
        }
    }
    for (a, mut n) in &mut buttons {
        let visible = match a {
            Action::ControlCamera | Action::ControlPlayer | Action::ApplySettings => s.draft.settings,
            Action::Smooth => !s.draft.settings && s.draft.kind == Kind::Pose,
            Action::Wait => !s.draft.settings && matches!(s.draft.kind, Kind::Subtitle | Kind::Yarn),
            Action::Policy(action) => s.draft.settings && s.draft.policy.shown(*action),
            Action::Capture => !s.previewing && !s.draft.settings && s.draft.lane == Lane::Camera,
            Action::Discard => s.has_form_edits(),
            Action::PickClip => !s.draft.settings && s.draft.kind == Kind::Clip,
            Action::UseSelection => !s.draft.settings && s.draft.lane == Lane::Object,
            Action::Pose | Action::Clip => {
                !s.draft.settings && matches!(s.draft.lane, Lane::Actor | Lane::Object)
            }
            Action::Subtitle | Action::Yarn => !s.draft.settings && s.draft.lane == Lane::Dialogue,
            Action::Replace | Action::Remove => !s.draft.settings && s.draft.selection.is_some(),
            Action::New | Action::Go => !s.draft.settings,
            _ => true,
        };
        n.display = if visible {
            Display::Flex
        } else {
            Display::None
        };
    }
    for (a, mut text) in &mut captions {
        let (l, v) = match a.0 {
            Action::Smooth => ("平滑", s.draft.form.smooth),
            Action::Wait => ("等待对白", s.draft.form.wait),
            Action::ControlCamera => ("接管镜头", s.draft.control_camera),
            Action::ControlPlayer => ("接管玩家", s.draft.control_player),
            _ => continue,
        };
        **text = format!("{l} {}", if v { "✓" } else { "–" });
    }
}
pub(super) fn marker_left(time: f32, duration: f32) -> Val {
    percent((100. * time / duration.max(f32::EPSILON)).min(99.))
}

pub(super) fn markers(
    s: Res<Studio>,
    mut markers: Query<
        (
            &mut MarkerWidget,
            &mut Node,
            &mut BackgroundColor,
            &Children,
        ),
        Without<Playhead>,
    >,
    mut heads: Query<&mut Node, (With<Playhead>, Without<MarkerWidget>)>,
    mut ticks: Query<(&Tick, &mut Text), Without<MarkerCaption>>,
    mut captions: Query<&mut Text, With<MarkerCaption>>,
    mut painted: Local<Option<(usize, Option<Item>)>>,
) {
    let Some(t) = &s.timeline else { return };
    let total = t.film.duration.max(f32::EPSILON);
    for mut n in &mut heads {
        let left = percent(100. * s.cursor / total);
        if n.left != left {
            n.left = left;
        }
    }
    let key = (Arc::as_ptr(t) as usize, s.draft.selection);
    if *painted == Some(key) {
        return;
    }
    *painted = Some(key);
    for (tick, mut text) in &mut ticks {
        let sec = total * tick.0 as f32 / 8.;
        let label = format!("{sec:.1}");
        if text.as_str() != label {
            **text = label;
        }
    }
    for (mut w, mut n, mut color, children) in &mut markers {
        let m = &t.lanes[w.lane.index()];
        let i = if m.len() <= axis::KEY_SLOTS {
            w.slot
        } else {
            let start = total * (w.slot as f32 / axis::KEY_SLOTS as f32);
            let end = total * ((w.slot + 1) as f32 / axis::KEY_SLOTS as f32);
            let selected = s.draft.selected_marker;
            // 镜头密集时保留公共行池，上一项／下一项选中的机位进入所属槽并显示该机位的分镜。
            if w.lane == Lane::Camera && m.get(selected).is_some_and(|marker| {
                s.draft.selection == Some(marker.item) && marker.at >= start
                    && (marker.at < end || w.slot + 1 == axis::KEY_SLOTS)
            }) {
                selected
            } else {
                m.partition_point(|k| k.at < start)
            }
        };
        let marker = m.get(i).filter(|v| {
            m.len() <= axis::KEY_SLOTS
                || w.slot + 1 == axis::KEY_SLOTS
                || v.at < total * ((w.slot + 1) as f32 / axis::KEY_SLOTS as f32)
        });
        if let Some(v) = marker {
            if let Some(&child) = children.first()
                && let Ok(mut caption) = captions.get_mut(child)
            {
                let label = if v.end > v.at {
                    t.label(v.item).chars().take(48).collect::<String>()
                } else {
                    String::new()
                };
                if caption.as_str() != label {
                    **caption = label;
                }
            }
            w.index = i;
            n.display = Display::Flex;
            n.left = marker_left(v.at, total);
            n.width = if v.end > v.at {
                percent(100. * (v.end - v.at) / total)
            } else {
                px(7)
            };
            color.0 = if s.draft.selection == Some(v.item) {
                c::TEXT_ACCENT
            } else {
                [
                    Color::srgb(0.38, 0.65, 0.93),
                    Color::srgb(0.32, 0.75, 0.51),
                    Color::srgb(0.88, 0.60, 0.35),
                    Color::srgb(0.70, 0.54, 0.88),
                ][w.lane.index()]
            };
        } else {
            w.index = usize::MAX;
            n.display = Display::None;
        }
    }
}
