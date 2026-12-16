//! 所选位置或缩放轨道的分量曲线。手柄只在释放时提交一笔原有关键帧历史。

mod plot;
use super::{
    context::AnimationContext,
    resources::{AnimationEditorState, Edit, PendingAction},
};
use bevy::{
    prelude::*,
    text::FontSourceTemplate,
    ui::{InteractionDisabled, RelativeCursorPosition},
};
use feathrise_editor_animation_model::{
    assembly::{SceneClipCommand, SceneCurve, SceneTimelineHost},
    data::Channel,
    media::{AssetPreviewState, AssetPreviewWorkspace},
};
use feathrise_editor_ui::{
    EditorButtonClick, InteractionButton, animation_timeline::icons::{Icon, icon}, colors, localization::label_scene, metrics,
};
use plot::Plot;

// 绘图采样与原时间轴的图形槽同量级；完整轨道仍按当前秒制窗口二分采样。
const SEGMENTS: usize = feathrise_editor_ui::animation_timeline::KEY_SLOTS;
#[derive(Component, Clone, Copy)]
enum ButtonKind {
    Toggle,
    Axis(usize),
}
#[derive(Component, Clone, Default)]
struct Graph;
#[derive(Component, Clone, Default)]
struct AxisRow;
#[derive(Component, Clone, Copy)]
enum ScaleLabel {
    High,
    Low,
    Start,
    End,
}
#[derive(Component, Clone, Default)]
struct GraphArea;
#[derive(Component, Clone, Copy)]
enum Part {
    Segment(usize),
    Join(usize),
    Arm(bool),
    Grip(bool),
    Key,
}
#[derive(Clone, Copy, PartialEq)]
enum Source {
    Glb(u64),
    Scene,
}

#[derive(Clone, Copy, PartialEq)]
struct Target {
    source: Source,
    revision: u64,
    clip: usize,
    channel: usize,
    key_time: Option<f32>,
}
#[derive(Clone, Copy)]
struct Drag {
    target: Target,
    size: Vec2,
    plot: Plot,
    outgoing: bool,
    slope: f32,
    origin: Vec2,
    handle: Vec2,
}
#[derive(Clone, Copy)]
struct ScrollReveal {
    scroller: Entity,
    before: f32,
    shown: f32,
}
#[derive(Resource, Default)]
pub(super) struct CurveEditor {
    open_source: Option<Source>,
    reveal: bool,
    scroll: Option<ScrollReveal>,
    axis: usize,
    drag: Option<Drag>,
}

impl CurveEditor {
    pub(super) fn open_for(&self, state: &AnimationEditorState, scene: Option<&SceneTimelineHost>) -> bool {
        selection(state, scene).is_some_and(|(target, ..)| self.open_source == Some(target.source))
    }
}
#[derive(Component, Clone, Default)]
struct Displayed(Option<(Target, Plot)>);

fn button(label: &'static str, kind: ButtonKind) -> impl Scene {
    let mut children: Vec<Box<dyn Scene>> = Vec::new();
    if matches!(kind, ButtonKind::Toggle) {
        children.push(Box::new(icon(Icon::Curve, colors::TEXT_PRIMARY)));
    }
    children.push(Box::new(bsn! { Text(label) @label_scene(label) Pickable::IGNORE
        TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(feathrise_editor_core::FONT_PATH)),
            font_size: px(metrics::FONT_CONTROL) } TextColor(colors::TEXT_PRIMARY) }));
    bsn! { InteractionButton ~{kind}
        Node { height: px(feathrise_editor_ui::animation_timeline::CONTROL_HEIGHT), padding: UiRect::horizontal(px(5)), column_gap: px(3), align_items: AlignItems::Center, border: px(1) }
        BorderColor::all(colors::COPPER_BORDER_WEAK) BackgroundColor(colors::SLOT_BG)
        Children [{children}]
    }
}

const VALUE_GUTTER: f32 = 76.0;

fn scale_label(label: ScaleLabel) -> impl Scene {
    bsn! {
        ~{label} Text("") Pickable::IGNORE TextLayout::no_wrap()
        TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(feathrise_editor_core::FONT_PATH)),
            font_size: px(metrics::FONT_HINT) } TextColor(colors::TEXT_MUTED)
    }
}

pub(super) fn tools() -> impl Scene {
    bsn! { Node { column_gap: px(4), flex_shrink: 0.0 }
        Children [@button("曲线", ButtonKind::Toggle)--
            AxisRow Node { display: Display::None, column_gap: px(3) }
            Children [@button("X", ButtonKind::Axis(0))-- @button("Y", ButtonKind::Axis(1))-- @button("Z", ButtonKind::Axis(2))]]
    }
}

pub(super) fn panel() -> impl Scene {
    bsn! { Node { width: percent(100), flex_direction: FlexDirection::Column, flex_shrink: 0.0 }
        Children [
            GraphArea Node { display: Display::None, flex_direction: FlexDirection::Column, row_gap: px(3), flex_shrink: 0.0 }
            Children [
                Node { min_width: px(0), height: px(102), flex_shrink: 0.0 }
                Children [
                    Node { width: px(VALUE_GUTTER), flex_shrink: 0.0, flex_direction: FlexDirection::Column,
                        justify_content: JustifyContent::SpaceBetween }
                    Children [@scale_label(ScaleLabel::High)-- @scale_label(ScaleLabel::Low)]--
                    Graph Displayed::default() InteractionButton RelativeCursorPosition::default()
                    Node { flex_grow: 1.0, min_width: px(0), overflow: Overflow::clip(), border: px(1) }
                    BackgroundColor(colors::PANEL_BG_STRONG) BorderColor::all(colors::COPPER_BORDER_WEAK)
                ]--
                Node { margin: UiRect::left(px(VALUE_GUTTER)), justify_content: JustifyContent::SpaceBetween }
                Children [@scale_label(ScaleLabel::Start)-- @scale_label(ScaleLabel::End)]
            ]
        ]
    }
}

pub(super) fn install(app: &mut App) {
    use feathrise_editor_animation_model::assembly::AnimationSystems;
    app.init_resource::<CurveEditor>()
        .add_systems(
            Update,
            input
                // 先处理数值和片段管理，再把本帧松手交给当前文档的时间轴命令接收器。
                .after(super::clip_management::input)
                .before(feathrise_editor_ui::animation_timeline::TimelineViewInputSet::Input)
                .in_set(AnimationSystems::Input)
                .in_set(feathrise_editor_core::SceneEditorSystemSet::Input),
        )
        .add_systems(
            Update,
            (setup, render)
                .chain()
                .in_set(AnimationSystems::Presentation)
                .in_set(feathrise_editor_core::SceneEditorSystemSet::Presentation),
        )
        .add_systems(PostUpdate, reveal_graph.after(bevy::ui::UiSystems::Layout));
}

/// 展开后只滚动一次所属时间轴面板，依据实际布局露出整张曲线，后续滚轮仍由作者控制。
fn reveal_graph(
    mut curve: ResMut<CurveEditor>,
    state: Res<AnimationEditorState>,
    scene: Option<Res<SceneTimelineHost>>,
    graph: Query<(Entity, &ComputedNode, &UiGlobalTransform), With<GraphArea>>,
    parents: Query<&ChildOf>,
    mut scrollers: Query<(
        &Node,
        &ComputedNode,
        &UiGlobalTransform,
        &mut ScrollPosition,
    )>,
) {
    if curve.open_source.is_none() && curve.scroll.is_none() {
        return;
    }
    if !curve.open_for(&state, scene.as_deref()) {
        curve.open_source = None;
        curve.reveal = false;
        // 收起或切换资产后回到展开前的位置；手动滚动过的面板保留作者选择。
        if let Some(saved) = curve.scroll.take()
            && let Ok((_, viewport, _, mut scroll)) = scrollers.get_mut(saved.scroller)
        {
            let maximum = (viewport.content_size().y - viewport.size().y).max(0.0)
                * viewport.inverse_scale_factor();
            if (scroll.y - saved.shown).abs() < 0.5
                || (scroll.y - saved.shown.min(maximum)).abs() < 0.5
            {
                scroll.y = saved.before.min(maximum);
            }
        }
        return;
    }
    if !curve.reveal {
        return;
    }
    let Ok((entity, node, position)) = graph.single() else {
        return;
    };
    if node.size().y <= 1.0 {
        return;
    }
    curve.reveal = false;
    for ancestor in parents.iter_ancestors(entity) {
        let Ok((style, viewport, center, mut scroll)) = scrollers.get_mut(ancestor) else {
            continue;
        };
        if style.overflow.y != OverflowAxis::Scroll {
            continue;
        }
        let top = position.translation.y - node.size().y * 0.5;
        let bottom = top + node.size().y;
        let visible_top = center.translation.y - viewport.size().y * 0.5;
        let visible_bottom = visible_top + viewport.size().y;
        let delta = if top < visible_top || node.size().y > viewport.size().y {
            top - visible_top
        } else {
            (bottom - visible_bottom).max(0.0)
        };
        if delta != 0.0 {
            let before = scroll.y;
            let maximum = (viewport.content_size().y - viewport.size().y).max(0.0)
                * viewport.inverse_scale_factor();
            scroll.y = (before + delta * viewport.inverse_scale_factor()).clamp(0.0, maximum);
            curve.scroll = Some(ScrollReveal {
                scroller: ancestor,
                before,
                shown: scroll.y,
            });
        }
        break;
    }
}

fn setup(mut commands: Commands, graphs: Query<Entity, Added<Graph>>) {
    for graph in &graphs {
        commands.entity(graph).with_children(|parent| {
            let mut add = |part, color| {
                parent.spawn((
                    part,
                    Pickable::IGNORE,
                    Node {
                        display: Display::None,
                        position_type: PositionType::Absolute,
                        ..default()
                    },
                    BackgroundColor(color),
                ));
            };
            for i in 0..SEGMENTS {
                add(Part::Segment(i), colors::TEXT_ACCENT);
                add(Part::Join(i), colors::TEXT_ACCENT);
            }
            for outgoing in [false, true] {
                add(Part::Arm(outgoing), colors::TEXT_MUTED);
            }
            for outgoing in [false, true] {
                add(Part::Grip(outgoing), colors::TEXT_PRIMARY);
            }
            add(Part::Key, colors::TEXT_ACCENT);
        });
    }
}

#[cfg(feature = "validation")]
pub(super) fn visible_graph(world: &mut World) -> Option<Entity> {
    visible_item(world, None)
}

#[cfg(feature = "validation")]
pub(super) fn visible_control(world: &mut World, grip: bool) -> Option<Entity> {
    visible_item(world, Some(grip))
}

#[cfg(feature = "validation")]
fn visible_item(world: &mut World, grip: Option<bool>) -> Option<Entity> {
    world
        .query::<(
            Entity,
            Option<&ButtonKind>,
            Option<&Part>,
            Option<&Displayed>,
            &ComputedNode,
            &UiGlobalTransform,
            Option<&bevy::ui::CalculatedClip>,
            &InheritedVisibility,
        )>()
        .iter(world)
        .find_map(|(e, button, part, displayed, node, position, clip, v)| {
            let chosen = match grip {
                None => displayed.is_some_and(|graph| graph.0.is_some()),
                Some(true) => matches!(part, Some(Part::Grip(true))),
                Some(false) => matches!(button, Some(ButtonKind::Toggle)),
            };
            if !chosen || node.size().min_element() <= 1.0 || !v.get() {
                return None;
            }
            let bounds = Rect::from_center_size(position.translation, node.size());
            clip.is_none_or(|clip| {
                feathrise_editor_ui::helpers::clipped_ui_bounds(clip, bounds)
                    .is_some_and(|visible| visible.contains(position.translation))
            })
            .then_some(e)
        })
}

#[derive(Clone, Copy)]
enum Track<'a> {
    Channel(&'a Channel, Option<usize>),
    Placement(&'a SceneCurve),
}

impl Track<'_> {
    fn sample(self, time: f32, axis: usize) -> f32 {
        match self {
            Self::Channel(channel, _) => channel.sample(time)[axis],
            Self::Placement(curve) => curve.track.sample_xyz(curve.path, time)[axis],
        }
    }
}

/// 只借活动文档的轨道。空场景轨道不能回退到后台文件或沿用其切线手柄。
fn selection<'a>(
    state: &'a AnimationEditorState,
    scene: Option<&'a SceneTimelineHost>,
) -> Option<(Target, Track<'a>, f32, f32)> {
    if let Some(scene) = scene.filter(|s| s.open) {
        if !scene.editing { return None; }
        let curve = scene.curve.as_ref()?;
        let target = Target {
            source: Source::Scene,
            revision: scene.identity?,
            clip: scene.view.clip_index,
            channel: curve.row,
            key_time: curve.key_time,
        };
        // 带插值的摆放轨道直接借同一份 Channel，按选中键的秒值定位，不按显示帧取整。
        let track = if let Some(channel) = curve.track.channel(curve.path) {
            if channel.path != curve.path || channel.keys.is_empty() { return None; }
            let key = curve.key_time.and_then(|time|
                channel.keys.binary_search_by(|key| key.time.total_cmp(&time)).ok());
            Track::Channel(channel, key)
        } else {
            Track::Placement(curve)
        };
        return Some((target, track, curve.start, curve.span));
    }
    if !state.editable() { return None; }
    let s = state.current()?;
    let index = s.channel?;
    let channel = s.document.clips.get(s.clip)?.channels.get(index)?;
    if !matches!(channel.path.as_str(), "translation" | "scale") {
        return None;
    }
    Some((
        Target {
            source: Source::Glb(state.source_revision),
            revision: state.revision,
            clip: s.clip,
            channel: index,
            key_time: s.key.and_then(|i| channel.keys.get(i)).map(|k| k.time),
        },
        Track::Channel(channel, s.key),
        s.window_start,
        s.window_span,
    ))
}

fn input(
    context: AnimationContext,
    preview: Res<AssetPreviewState>,
    media: Res<AssetPreviewWorkspace>,
    mut state: ResMut<AnimationEditorState>,
    scene: Option<ResMut<SceneTimelineHost>>,
    mut curve: ResMut<CurveEditor>,
    pointer: feathrise_editor_ui::CanvasPointer,
    keys: Res<ButtonInput<KeyCode>>,
    buttons: Query<(&ButtonKind, &EditorButtonClick), Changed<EditorButtonClick>>,
    graph: Query<(Entity, &RelativeCursorPosition, &ComputedNode, &Displayed), With<Graph>>,
) {
    let scene = scene.filter(|s| s.open);
    let Some((target, track, _, span)) = selection(&state, scene.as_deref()) else {
        curve.drag = None;
        return;
    };
    let allowed = if let Some(scene) = scene.as_deref() {
        scene.editable && context.window_accepts_input()
    } else {
        context.available(&preview, &media)
            && context.source_matches(&state, &preview, &media, context.host.asset_root())
            && !state.busy() && !state.playing && !context.host.weights_own_viewport
            && !state.current().is_some_and(|s| s.pose.is_some())
    };
    let mouse = &pointer.buttons;
    if !allowed || keys.just_pressed(KeyCode::Escape) || curve.drag.is_some() && !pointer.primary_active() {
        curve.drag = None;
        return;
    }
    for (kind, click) in &buttons {
        if !click.is_clicked() {
            continue;
        }
        match *kind {
            ButtonKind::Toggle => {
                curve.open_source = (curve.open_source != Some(target.source)).then_some(target.source);
                curve.reveal = curve.open_source.is_some();
            }
            ButtonKind::Axis(axis) => curve.axis = axis,
        }
        curve.drag = None;
    }
    // 线性通道同样支持开关与切换分量，只有实际带切线的键可以进入拖动。
    let Track::Channel(channel, Some(index)) = track else {
        curve.drag = None;
        return;
    };
    if channel.interpolation != "CUBICSPLINE" || scene.as_ref().is_some_and(|s|
        !s.view.editable || s.can_reset || s.command.is_some())
    {
        curve.drag = None;
        return;
    }
    let Ok((graph, cursor, node, displayed)) = graph.single() else {
        curve.drag = None;
        return;
    };
    let Some((shown, plot)) = displayed
        .0
        .filter(|(shown, _)| *shown == target && curve.open_source == Some(target.source))
    else {
        curve.drag = None;
        return;
    };
    let Some(key) = channel.keys.get(index) else {
        return;
    };
    let size = node.size() * node.inverse_scale_factor();
    let primary = bevy::picking::pointer::PointerButton::Primary;
    let center = Vec2::splat(0.5);
    if mouse.just_pressed(MouseButton::Left) && pointer.primary_active()
        && let Some(start) = pointer.start_on(Some(graph), primary, cursor.normalized.filter(|_| cursor.cursor_over()))
    {
        let position = start + center;
        for outgoing in [false, true] {
            let Some(point) = plot::handle(channel, index, curve.axis, outgoing, span) else {
                continue;
            };
            if ((plot.point(point.x, point.y) - position) * size).length() <= 8.0 {
                let slope = if outgoing {
                    &key.out_tangent
                } else {
                    &key.in_tangent
                }[curve.axis];
                curve.drag = Some(Drag {
                    target: shown,
                    size,
                    plot,
                    outgoing,
                    slope,
                    origin: position,
                    handle: plot.point(point.x, point.y),
                });
                break;
            }
        }
    }
    let axis = curve.axis;
    let Some(drag) = &mut curve.drag else {
        return;
    };
    let position = if mouse.just_released(MouseButton::Left) {
        pointer.release_on(Some(graph), primary, cursor.normalized)
    } else { cursor.normalized };
    let Some(position) = position.filter(|_| drag.target == target && drag.size == size).map(|p| p + center) else {
        curve.drag = None;
        return;
    };
    if position != drag.origin {
        // 保留抓取点与手柄中心的偏移，单击手柄不会创建一笔微小的浮点修改。
        let desired = drag.plot.sample(drag.handle + (position - drag.origin));
        let dt = desired.x - key.time;
        // 手柄保持在关键帧各自的一侧；跨过关键帧时沿用上次有效斜率。
        if dt.abs() * size.x / span >= 1.0 && (dt > 0.0) == drag.outgoing {
            let slope = (desired.y - key.value[axis]) / dt;
            if slope.is_finite() {
                drag.slope = slope;
            }
        }
    } else {
        drag.slope = if drag.outgoing {
            &key.out_tangent
        } else {
            &key.in_tangent
        }[axis];
    }
    if mouse.pressed(MouseButton::Left) {
        if scene.is_none() { state.mouse_owned = true; }
        return;
    }
    let drag = curve.drag.take().unwrap();
    let mut after = key.clone();
    let tangent = if drag.outgoing {
        &mut after.out_tangent
    } else {
        &mut after.in_tangent
    };
    if tangent[axis] != drag.slope {
        if target.source == Source::Scene {
            // 只提交变化的分量。场景适配器按当前对象再核对一次，不能触碰后台文件的历史。
            let command = SceneClipCommand::SetTangent {
                time: key.time, axis, outgoing: drag.outgoing, slope: drag.slope,
            };
            if let Some(mut scene) = scene { scene.command = Some(command); }
            return;
        }
        tangent[axis] = drag.slope;
        state.pending = Some(PendingAction::Edit(Edit::Key {
            clip: target.clip,
            channel: target.channel,
            before: Some(key.clone()),
            after: Some(after),
        }));
    }
    if scene.is_none() { state.mouse_owned = true; }
}

fn layout(node: &mut Node, transform: &mut UiTransform, a: Vec2, b: Vec2, width: f32, dot: bool) {
    let center = (a + b) * 0.5;
    let length = if dot { width } else { a.distance(b).max(1.0) };
    node.display = Display::Flex;
    node.width = px(length);
    node.height = px(width);
    node.left = px(center.x - length * 0.5);
    node.top = px(center.y - width * 0.5);
    transform.rotation = if dot {
        Rot2::IDENTITY
    } else {
        Rot2::radians((b.y - a.y).atan2(b.x - a.x))
    };
}

#[allow(clippy::type_complexity)]
fn render(
    mut commands: Commands,
    state: Res<AnimationEditorState>,
    scene: Option<Res<SceneTimelineHost>>,
    curve: Res<CurveEditor>,
    mut graphs: Query<
        (&ComputedNode, &mut Node, &mut Displayed),
        (
            With<Graph>,
            Without<Part>,
            Without<AxisRow>,
            Without<GraphArea>,
        ),
    >,
    mut areas: Query<
        &mut Node,
        (
            Or<(With<AxisRow>, With<GraphArea>)>,
            Without<Graph>,
            Without<Part>,
        ),
    >,
    mut parts: Query<(&Part, &mut Node, &mut UiTransform)>,
    mut buttons: Query<(
        Entity,
        &ButtonKind,
        &mut EditorButtonClick,
        Has<InteractionDisabled>,
        &mut BackgroundColor,
    )>,
    mut labels: Query<(&ScaleLabel, &mut Text)>,
    mut binding: Local<Option<Target>>,
    mut last: Local<Option<(Target, usize, Vec2, u32, u32, Option<(bool, u32)>)>>,
) {
    let Ok((computed, mut node, mut displayed)) = graphs.single_mut() else {
        return;
    };
    let selected = selection(&state, scene.as_deref());
    let visible = selected.is_some_and(|(target, ..)| curve.open_source == Some(target.source));
    let display = if visible {
        Display::Flex
    } else {
        Display::None
    };
    if node.display != display {
        node.display = display;
    }
    for mut area in &mut areas {
        if area.display != display {
            area.display = display;
        }
    }
    let target = selected.map(|(target, ..)| target);
    let rebound = *binding != target;
    *binding = target;
    for (entity, action, mut click, disabled, mut background) in &mut buttons {
        if rebound { click.invalidate(); }
        // 旋转和其他无曲线轨道不会再留下一个点击后无反馈的入口。
        if matches!(action, ButtonKind::Toggle) {
            let available = selected.is_some();
            if available == disabled {
                if available {
                    commands.entity(entity).remove::<InteractionDisabled>();
                } else {
                    commands.entity(entity).insert(InteractionDisabled);
                }
            }
        }
        let selected = match *action {
            ButtonKind::Toggle => visible,
            ButtonKind::Axis(i) => i == curve.axis,
        };
        let color = if selected {
            colors::SELECT_BG
        } else {
            colors::SLOT_BG
        };
        if background.0 != color {
            background.0 = color;
        }
    }
    let size = computed.size() * computed.inverse_scale_factor();
    if !visible || size.min_element() <= 0.0 {
        displayed.0 = None;
        *last = None;
        return;
    }
    let (target, track, start, span) = selected.unwrap();
    let axis = curve.axis;
    let drag = curve.drag.filter(|drag| drag.target == target);
    let stamp = (
        target,
        axis,
        size,
        start.to_bits(),
        span.to_bits(),
        drag.map(|d| (d.outgoing, d.slope.to_bits())),
    );
    if last.as_ref() == Some(&stamp) {
        return;
    }
    *last = Some(stamp);
    let (path, interpolation) = match track {
        Track::Channel(channel, _) => (channel.path.as_str(), channel.interpolation.as_str()),
        Track::Placement(curve) => (curve.path, "LINEAR"),
    };
    let mut handles = [None; 2];
    let mut preview = None;
    if let Track::Channel(channel, Some(k)) = track
        && let Some(key) = channel.keys.get(k)
    {
        preview = drag.and_then(|d| channel.preview_tangent(k, axis, d.outgoing, d.slope));
        for (i, outgoing) in [false, true].into_iter().enumerate() {
            handles[i] = plot::handle(channel, k, axis, outgoing, span).map(|mut p| {
                if let Some(d) = drag.filter(|d| d.outgoing == outgoing) {
                    p.y = key.value[axis] + (p.x - key.time) * d.slope;
                }
                p
            });
        }
    }
    // 复用时间轴的固定采样点数。场景直接二分原轨道，不复制完整关键帧数组。
    let values: [f32; SEGMENTS + 1] = std::array::from_fn(|i| {
        let time = start + span * i as f32 / SEGMENTS as f32;
        preview.as_ref()
            .filter(|c| time >= c.keys[0].time && time <= c.keys.last().unwrap().time)
            .map_or(track, |c| Track::Channel(c, None)).sample(time, axis)
    });
    let plot = drag.map_or_else(
        || {
            let extra = handles.iter().flatten().map(|p| p.y);
            let (lo, hi) = values
                .iter()
                .copied()
                .chain(extra)
                .fold((values[0], values[0]), |(l, h), v| (l.min(v), h.max(v)));
            let margin = if lo == hi {
                (lo.abs() * 0.1).max(0.1)
            } else {
                (hi - lo) * 0.12
            };
            Plot {
                start,
                span,
                low: lo - margin,
                high: hi + margin,
            }
        },
        |d| d.plot,
    );
    // 刻度和指针共用冻结的 Plot。拖动时保持量程不变，松开后按新曲线重新计算。
    let unit = if path == "translation" {
        "m"
    } else {
        "×"
    };
    for (label, mut text) in &mut labels {
        let (value, unit) = match label {
            ScaleLabel::High => (plot.high, unit),
            ScaleLabel::Low => (plot.low, unit),
            ScaleLabel::Start => (plot.start, "s"),
            ScaleLabel::End => (plot.start + plot.span, "s"),
        };
        let caption = if value == 0.0 || (0.001..1000.0).contains(&value.abs()) {
            format!("{value:.3} {unit}")
        } else {
            format!("{value:.2e} {unit}")
        };
        if text.as_str() != caption {
            **text = caption;
        }
    }
    displayed.0 = Some((target, plot));
    let key_point = target.key_time.map(|time| plot.point(time, track.sample(time, axis)) * size);
    let handle = |outgoing: bool| handles[outgoing as usize].map(|p| plot.point(p.x, p.y) * size);
    for (part, mut node, mut transform) in &mut parts {
        let segment = match *part {
            Part::Segment(i) | Part::Join(i) => {
                let a = plot.point(start + span * i as f32 / SEGMENTS as f32, values[i]) * size;
                let b = plot.point(
                    start + span * (i + 1) as f32 / SEGMENTS as f32,
                    values[i + 1],
                ) * size;
                let corner = Vec2::new(b.x, a.y);
                match (part, interpolation) {
                    (Part::Join(_), "STEP") if a.y != b.y => Some((corner, b, 1.5, false)),
                    (Part::Join(_), _) => None,
                    (_, "STEP") => Some((a, corner, 1.5, false)),
                    _ => Some((a, b, 1.5, false)),
                }
            }
            Part::Arm(out) => key_point.zip(handle(out)).map(|(a, b)| (a, b, 1.0, false)),
            Part::Grip(out) => handle(out).map(|p| (p, p, 8.0, true)),
            Part::Key => key_point.map(|p| (p, p, 6.0, true)),
        };
        if let Some((a, b, w, dot)) = segment {
            layout(&mut node, &mut transform, a, b, w, dot);
        } else if node.display != Display::None {
            node.display = Display::None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use feathrise_editor_animation_model::assembly::SceneCurveTrack;

    struct ScaleTrack;
    impl SceneCurveTrack for ScaleTrack {
        fn sample_xyz(&self, path: &str, time: f32) -> [f32; 3] {
            assert_eq!(path, "scale");
            [1.0 + time, 2.0 + time, 3.0 + time]
        }
    }

    fn graph_with(curve: SceneCurve) -> (App, Entity, Entity) {
        let (mut app, _, _) = crate::editor_tests::app_context();
        app.init_resource::<ButtonInput<KeyCode>>()
            .init_resource::<CurveEditor>()
            .add_systems(Update, (input, setup, render).chain());
        let world = app.world_mut();
        world.resource_mut::<AnimationEditorState>().current_mut().unwrap().channel = Some(0);
        world.insert_resource(SceneTimelineHost {
            open: true, editing: true, editable: true, identity: Some(3),
            view: crate::types::AnimationView { editable: true, ..default() },
            curve: Some(curve),
            ..default()
        });
        let graph = world.spawn((Graph, Displayed::default(), Node::default(),
            RelativeCursorPosition { cursor_over: true, normalized: None }, ComputedNode {
            size: Vec2::new(400.0, 100.0), inverse_scale_factor: 1.0, ..default()
        })).id();
        let toggle = world.spawn((ButtonKind::Toggle, EditorButtonClick::triggered(), BackgroundColor::default())).id();
        app.update();
        (app, graph, toggle)
    }

    #[test]
    fn one_curve_graph_uses_only_the_active_track() {
        let (mut app, graph, toggle) = graph_with(SceneCurve {
            row: 7, path: "scale", key_time: Some(0.5), start: 0.25, span: 0.5,
            track: std::sync::Arc::new(ScaleTrack),
        });
        let displayed = |app: &App| app.world().get::<Displayed>(graph).unwrap().0;
        let (target, plot) = displayed(&app).expect("场景曲线应使用自己的窗口和量程");
        assert!(target.source == Source::Scene && target.channel == 7 && target.key_time == Some(0.5));
        assert_eq!((plot.start, plot.span), (0.25, 0.5));
        assert!((plot.low - 1.19).abs() < 1e-5 && (plot.high - 1.81).abs() < 1e-5);
        app.world_mut().spawn((ButtonKind::Axis(1), EditorButtonClick::triggered(), BackgroundColor::default()));
        app.update();
        assert!((displayed(&app).unwrap().1.low - 2.19).abs() < 1e-5);
        assert!(app.world().resource::<AnimationEditorState>().pending.is_none());

        // 删除最后一个场景键不能露出后台 GLB。切回 GLB 时仍通过同一个按钮展开。
        app.world_mut().resource_mut::<SceneTimelineHost>().curve = None;
        app.update();
        assert!(displayed(&app).is_none() && app.world().get::<InteractionDisabled>(toggle).is_some());
        app.world_mut().resource_mut::<SceneTimelineHost>().open = false;
        app.update();
        assert!(displayed(&app).is_none() && app.world().get::<InteractionDisabled>(toggle).is_none());
        app.world_mut().entity_mut(toggle).insert(EditorButtonClick::triggered());
        app.update();
        let (target, _) = displayed(&app).expect("切回原文件");
        assert!(matches!(target.source, Source::Glb(_)));
    }

    struct SceneChannel(Channel);
    impl SceneCurveTrack for SceneChannel {
        fn sample_xyz(&self, _: &str, _: f32) -> [f32; 3] { panic!("已有原始通道，不得改用线性采样") }
        fn channel(&self, path: &str) -> Option<&Channel> {
            (self.0.path == path).then_some(&self.0)
        }
    }

    #[test]
    fn scene_step_and_cubic_share_the_graph_and_commit_only_the_bound_handle() {
        let mut channel = crate::data::tests::test_document().clips[0].channels[1].clone();
        channel.set_interpolation("STEP").unwrap();
        let (mut app, graph, _) = graph_with(SceneCurve {
            row: 2, path: "scale", key_time: Some(0.0), start: 0.0, span: 2.0,
            track: std::sync::Arc::new(SceneChannel(channel.clone())),
        });
        let state = app.world().resource::<AnimationEditorState>();
        let scene = app.world().resource::<SceneTimelineHost>();
        let (_, track, ..) = selection(state, Some(scene)).unwrap();
        assert_eq!(track.sample(1.0, 0), 0.0, "阶梯区段保持首键值");

        channel.set_interpolation("CUBICSPLINE").unwrap();
        {
            let mut scene = app.world_mut().resource_mut::<SceneTimelineHost>();
            scene.identity = Some(5);
            scene.curve.as_mut().unwrap().track = std::sync::Arc::new(SceneChannel(channel));
        }
        app.update();
        // 第一键的出切线水平，手柄位于时间窗的 1/8 处。
        let (_, plot) = app.world().get::<Displayed>(graph).unwrap().0.unwrap();
        let origin = plot.point(0.25, 0.0) - Vec2::splat(0.5);
        for end in ["松手", "丢失左键", "右键取消", "切换轨道"] {
            *app.world_mut().resource_mut::<ButtonInput<MouseButton>>() = default();
            app.world_mut().get_mut::<RelativeCursorPosition>(graph).unwrap().normalized = Some(origin);
            app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
            app.update();
            assert!(app.world().resource::<CurveEditor>().drag.is_some());
            assert!(app.world().resource::<SceneTimelineHost>().command.is_none());
            app.world_mut().get_mut::<RelativeCursorPosition>(graph).unwrap().normalized =
                Some(origin - Vec2::Y * 0.1);
            if end == "切换轨道" { app.world_mut().resource_mut::<SceneTimelineHost>().identity = Some(7); }
            let mut mouse = app.world_mut().resource_mut::<ButtonInput<MouseButton>>();
            mouse.clear_just_pressed(MouseButton::Left);
            mouse.release(MouseButton::Left);
            if end == "丢失左键" { mouse.clear(); }
            if end == "右键取消" { mouse.press(MouseButton::Right); }
            app.update();
            let command = app.world_mut().resource_mut::<SceneTimelineHost>().command.take();
            if end != "松手" {
                assert!(command.is_none(), "{end}后不能改动轨道");
            } else {
                assert!(matches!(command, Some(SceneClipCommand::SetTangent {
                    time, axis: 0, outgoing: true, slope,
                }) if time == 0.0 && slope > 0.0));
            }
            assert!(app.world().resource::<AnimationEditorState>().pending.is_none());
        }
    }
}
