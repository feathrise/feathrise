//! 场景与 GLB 共用的变换曲线。手柄和控制点只在释放时提交一笔原有关键帧历史。

mod angles;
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
    assembly::{SceneClipCommand, SceneCurve, SceneCurveTrack, SceneTimelineHost},
    data::{Channel, key_edit::KeyBatch},
    media::{AssetPreviewState, AssetPreviewWorkspace},
};
use feathrise_editor_ui::{
    EditorButtonClick, InteractionButton, NumericInputValue, animation_timeline::icons::{Icon, icon}, colors, localization::label_scene, metrics,
};
use plot::Plot;

// 绘图采样与原时间轴的图形槽同量级；完整轨道仍按当前秒制窗口二分采样。
const SEGMENTS: usize = feathrise_editor_ui::animation_timeline::KEY_SLOTS;
const AXIS_COLORS: [Color; 3] = [Color::srgb(0.94, 0.42, 0.35), colors::TEXT_GREEN, Color::srgb(0.38, 0.67, 0.95)];
#[derive(Component, Clone, Copy)]
enum ButtonKind {
    Toggle,
    Collapse,
    Axis(usize),
    Overlay,
    Pin,
    Batch(KeyBatch),
}
#[derive(Component, Clone, Default)]
struct Graph;
#[derive(Component, Clone, Copy, PartialEq)]
enum Parameter { Factor, Tolerance }
#[derive(Component, Clone, Copy)]
struct Field(Parameter);
#[derive(Component, Clone, Copy)]
enum ScaleLabel {
    High,
    Low,
    Start,
    End,
    Reference,
}
#[derive(Component, Clone, Default)]
struct GraphArea;
#[derive(Component, Clone, Copy)]
enum Part {
    Segment(usize, usize),
    Join(usize, usize),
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
#[derive(Clone, Copy, PartialEq)]
struct Drag {
    target: Target,
    size: Vec2,
    plot: Plot,
    // None 是关键帧本体；Some(false/true) 对应左右切线。
    outgoing: Option<bool>,
    initial: Vec2,
    edited: Vec2,
    xyz: Vec3,
    origin: Vec2,
    handle: Vec2,
}
struct Pin {
    binding: angles::Binding,
    axis: usize,
    path: String,
    name: String,
    guide: Option<angles::Guide>,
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
    overlay: bool,
    pin: Option<Pin>,
    angles: angles::Cache,
    drag: Option<Drag>,
}

impl CurveEditor {
    pub(super) fn open_for(&self, state: &AnimationEditorState, scene: Option<&SceneTimelineHost>) -> bool {
        selection(state, scene).is_some_and(|(target, ..)| self.open_source == Some(target.source))
    }
}
#[derive(Component, Clone, Default)]
struct Displayed(Option<(Target, Plot)>, Vec3);

fn button(label: &'static str, kind: ButtonKind) -> impl Scene {
    let mut children: Vec<Box<dyn Scene>> = Vec::new();
    if matches!(kind, ButtonKind::Toggle) {
        children.push(Box::new(icon(Icon::Curve, colors::TEXT_PRIMARY)));
    }
    let tint = match kind { ButtonKind::Axis(i) => AXIS_COLORS[i], _ => colors::TEXT_PRIMARY };
    children.push(Box::new(bsn! { Text(label) @label_scene(label) Pickable::IGNORE
        TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(feathrise_editor_core::FONT_PATH)),
            font_size: px(metrics::FONT_CONTROL) } TextColor(tint) }));
    bsn! { InteractionButton ~{kind}
        Node { height: px(feathrise_editor_ui::animation_timeline::CONTROL_HEIGHT), flex_shrink: 0., padding: UiRect::horizontal(px(5)), column_gap: px(3), align_items: AlignItems::Center, border: px(1) }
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
    button("曲线", ButtonKind::Toggle)
}

fn toolbar() -> impl Scene {
    use ButtonKind::*;
    // 展开后原“曲线”入口可能已滚出底栏，图表内保留同一开关的收起入口。
    bsn! { Node { width: percent(100), flex_wrap: FlexWrap::Wrap, column_gap: px(3), row_gap: px(3), flex_shrink: 0. }
        Children [
            @button("收起曲线", Collapse)--
            @button("X", Axis(0))-- @button("Y", Axis(1))-- @button("Z", Axis(2))--
            @button("XYZ", Overlay)-- @button("固定对照", Pin)--
            @button("自动切线", Batch(KeyBatch::Auto))-- @button("平滑切线", Batch(KeyBatch::Smooth))--
            ~{Field(Parameter::Factor)} Node { flex_shrink: 0. }--
            @button("缩放选区", Batch(KeyBatch::Scale(1.)))--
            @button("反转选区", Batch(KeyBatch::Reverse))--
            ~{Field(Parameter::Tolerance)} Node { flex_shrink: 0. }--
            @button("精简选区", Batch(KeyBatch::Simplify(0.01)))--
            @button("首尾闭合", Batch(KeyBatch::CloseLoop))
        ]
    }
}

fn setup_fields(mut commands: Commands, slots: Query<(Entity, &Field), Added<Field>>, assets: Res<AssetServer>) {
    use feathrise_editor_ui::{NumericInputScrubConfig, NumericInputSpec, NumericScrubFieldOptions,
        NumericScrubFieldStyle, NumericValue, spawn_localized_numeric_scrub_field};
    for (slot, field) in &slots {
        let (label, value, step) = match field.0 {
            Parameter::Factor => ("时长倍率", 1., 0.01),
            Parameter::Tolerance => ("精简误差", 0.01, 0.001),
        };
        let spec = NumericInputSpec::f32(5).with_replace_on_first_key(true)
            .with_step_buttons(false).with_min(NumericValue::F32(0.));
        let options = NumericScrubFieldOptions::new(label, "", NumericValue::F32(value), spec,
            NumericInputScrubConfig::linear(step, step, 0., f32::MAX, 1.))
            .with_style(NumericScrubFieldStyle { width: 130., height: feathrise_editor_ui::animation_timeline::CONTROL_HEIGHT, ..default() });
        let font = feathrise_editor_core::editor_font(&assets, feathrise_editor_core::FONT_PATH);
        commands.entity(slot).with_children(|parent| {
            spawn_localized_numeric_scrub_field(parent, field.0, font, options);
        });
    }
}

pub(super) fn panel() -> impl Scene {
    bsn! { Node { width: percent(100), flex_direction: FlexDirection::Column, flex_shrink: 0.0 }
        Children [
            GraphArea Node { display: Display::None, flex_direction: FlexDirection::Column, row_gap: px(3), flex_shrink: 0.0 }
            Children [
                @toolbar()--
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
                Children [@scale_label(ScaleLabel::Start)-- @scale_label(ScaleLabel::Reference)
                    Node { min_width: px(0), overflow: Overflow::clip_x() }-- @scale_label(ScaleLabel::End)]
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
            (setup, setup_fields, render)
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
        curve.pin = None;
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
            // 三个轴和一个跨骨骼参考通道共用同一张图、同一量程。主曲线最后绘制。
            for line in (0..4).rev() {
                for i in 0..SEGMENTS {
                    add(Part::Segment(line, i), colors::TEXT_ACCENT);
                    add(Part::Join(line, i), colors::TEXT_ACCENT);
                }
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
    visible_tool(world, "graph")
}

#[cfg(feature = "validation")]
pub(super) fn visible_control(world: &mut World, grip: bool) -> Option<Entity> {
    visible_tool(world, if grip { "grip" } else { "toggle" })
}

#[cfg(feature = "validation")]
pub(super) fn visible_tool(world: &mut World, action: &str) -> Option<Entity> {
    let expanded = world.get_resource::<CurveEditor>().is_some_and(|curve| curve.open_source.is_some());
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
            let chosen = match action {
                "graph" => displayed.is_some_and(|graph| graph.0.is_some()),
                "grip" => matches!(part, Some(Part::Grip(true))),
                "key" => matches!(part, Some(Part::Key)),
                "toggle" if expanded => matches!(button, Some(ButtonKind::Collapse)),
                "toggle" => matches!(button, Some(ButtonKind::Toggle)),
                "xyz" => matches!(button, Some(ButtonKind::Overlay)),
                "pin" => matches!(button, Some(ButtonKind::Pin)),
                "reverse" => matches!(button, Some(ButtonKind::Batch(KeyBatch::Reverse))),
                "auto" => matches!(button, Some(ButtonKind::Batch(KeyBatch::Auto))),
                "smooth" => matches!(button, Some(ButtonKind::Batch(KeyBatch::Smooth))),
                "loop" => matches!(button, Some(ButtonKind::Batch(KeyBatch::CloseLoop))),
                "scale" => matches!(button, Some(ButtonKind::Batch(KeyBatch::Scale(_)))),
                "simplify" => matches!(button, Some(ButtonKind::Batch(KeyBatch::Simplify(_)))),
                _ => false,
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

impl<'a> Track<'a> {
    fn path(self) -> &'a str {
        match self { Self::Channel(c, _) => &c.path, Self::Placement(p) => p.path }
    }

    fn step(self) -> bool { matches!(self, Self::Channel(c, _) if c.interpolation == "STEP") }

    fn sample(self, time: f32) -> Vec3 {
        match self {
            Self::Channel(channel, _) => plot::xyz(channel, time),
            Self::Placement(curve) => Vec3::from_array(curve.track.sample_xyz(curve.path, time)),
        }
    }

    /// 旧场景的直线在首次编辑以前还没有原生通道，按需把相邻三键投影到同一手柄逻辑。
    fn editable(self, local: &'a mut Option<Channel>) -> Option<(&'a Channel, usize)> {
        match self {
            Self::Channel(c, Some(i)) => Some((c,i)),
            Self::Placement(curve) => {
                let time = curve.key_time?;
                *local = curve.track.linear_neighbors(curve.path, time);
                let channel = local.as_ref()?;
                let i = channel.keys.binary_search_by(|key| key.time.total_cmp(&time)).ok()?;
                Some((channel, i))
            }
            _ => None,
        }
    }
}

impl Pin {
    /// 对照曲线只借当前同一片段的轨道；场景换代后不保留大数组或已删除的摆放。
    fn sample(&self, state: &AnimationEditorState, target: Target, start: f32, span: f32) -> Option<([f32; SEGMENTS + 1], bool)> {
        let scene = self.binding.scene.as_ref().and_then(|track| track.upgrade());
        let channel = if let Some(track) = &scene {
            track.channel(&self.path)
        } else {
            let session = state.current()?;
            let channel = session.document.clips.get(target.clip)?.channels.get(self.binding.target.channel)?;
            if channel.path != self.path { return None; }
            Some(channel)
        };
        let values = plot::sample_window(start, span, self.guide.as_deref(), |time| {
            if let Some(channel) = channel { plot::xyz(channel, time) }
            else { Vec3::from_array(scene.as_ref().unwrap().sample_xyz(&self.path, time)) }
        });
        Some((values.map(|v| v[self.axis]), channel.is_some_and(|c| c.interpolation == "STEP")))
    }
}

fn graph_binding(target: Target, state: &AnimationEditorState, scene: Option<&SceneTimelineHost>) -> angles::Binding {
    angles::Binding::new(target, state.current().map(|s| &s.document),
        scene.filter(|s| s.open).and_then(|s| s.curve.as_ref()).map(|c| &c.track))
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
    if !matches!(channel.path.as_str(), "translation" | "rotation" | "scale") || channel.keys.is_empty() {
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
    fields: Query<(&Parameter, &NumericInputValue)>,
) {
    let scene = scene.filter(|s| s.open);
    let Some((target, track, start, span)) = selection(&state, scene.as_deref()) else {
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
    let writable = scene.as_ref().is_none_or(|s| s.view.editable && !s.can_reset && s.command.is_none());
    for (kind, click) in &buttons {
        if !click.is_clicked() { continue; }
        curve.drag = None;
        match *kind {
            ButtonKind::Toggle | ButtonKind::Collapse => {
                curve.open_source = (matches!(kind, ButtonKind::Toggle)
                    && curve.open_source != Some(target.source)).then_some(target.source);
                curve.reveal = curve.open_source.is_some();
                if !curve.reveal { curve.pin = None; }
            }
            _ if curve.open_source != Some(target.source) => continue,
            ButtonKind::Axis(axis) => curve.axis = axis,
            ButtonKind::Overlay => curve.overlay = !curve.overlay,
            ButtonKind::Pin => {
                let name = if let Some(scene) = &scene { scene.view.bone_name.clone() }
                    else if let Track::Channel(channel, _) = track { channel.node_name.clone() } else { return; };
                if track.path() == "rotation" && curve.angles.ready.is_none() { return; }
                curve.pin = curve.pin.is_none().then(|| Pin {
                    binding: graph_binding(target, &state, scene.as_deref()), name, axis: curve.axis,
                    path: track.path().into(), guide: curve.angles.ready.clone(),
                });
            }
            ButtonKind::Batch(tool) => {
                if !writable { return; }
                let input = |parameter| fields.iter().find(|(id,_)| **id == parameter).and_then(|(_,v)| v.0.as_f32());
                let tool = match tool {
                    KeyBatch::Scale(_) => KeyBatch::Scale(input(Parameter::Factor).unwrap_or(1.)),
                    KeyBatch::Simplify(_) => KeyBatch::Simplify(input(Parameter::Tolerance).unwrap_or(0.01)),
                    _ => tool,
                };
                if let Some(mut scene) = scene { scene.command = Some(SceneClipCommand::KeyBatch(tool)); }
                else if let Some(session) = state.current() {
                    let mut selection = session.selected.clone();
                    if selection.0.is_empty() && let Some(time) = target.key_time {
                        selection = crate::types::KeySelection::single(target.channel, time);
                    }
                    state.pending = Some(PendingAction::Command(crate::editing::Command::KeyBatch {
                        clip: target.clip, selection, tool,
                    }));
                }
                return;
            }
        }
    }
    if !writable || curve.open_source != Some(target.source) {
        curve.drag = None;
        return;
    }
    // 没有交互时不复制邻键。按下时核对已显示的轨道、时间窗和按键归属。
    if curve.drag.is_none() && !mouse.just_pressed(MouseButton::Left) { return; }
    let mut local = None;
    let Some((channel, index)) = track.editable(&mut local) else { curve.drag = None; return; };
    let Ok((graph, cursor, node, displayed)) = graph.single() else { curve.drag = None; return; };
    let Some((_, plot)) = displayed.0.filter(|(shown, plot)|
        *shown == target && plot.start == start && plot.span == span)
    else { curve.drag = None; return; };
    let Some(key) = channel.keys.get(index) else { return; };
    let size = node.size() * node.inverse_scale_factor();
    let primary = bevy::picking::pointer::PointerButton::Primary;
    let center = Vec2::splat(0.5);
    let axis = curve.axis;
    if mouse.just_pressed(MouseButton::Left) && pointer.primary_active()
        && let Some(origin) = pointer.start_on(Some(graph), primary, cursor.normalized.filter(|_| cursor.cursor_over()))
    {
        let xyz = displayed.1;
        let origin = origin + center;
        let point = Vec2::new(key.time, xyz[axis]);
        // 密集键的手柄可能也在控制点的命中半径内。取最近中心，完全重合时优先控制点。
        let mut nearest = f32::INFINITY;
        for outgoing in [None, Some(false), Some(true)] {
            let (handle, initial) = if let Some(out) = outgoing {
                let Some((handle, slope)) = plot::handle(channel, index, axis, out, span, xyz) else { continue; };
                (handle, Vec2::new(key.time, slope))
            } else { (point, point) };
            let distance = ((plot.point(handle.x, handle.y) - origin) * size).length_squared();
            if distance <= 8. * 8. && distance < nearest {
                nearest = distance;
                curve.drag = Some(Drag { target, size, plot, outgoing, initial, edited: initial, xyz, origin, handle });
            }
        }
    }
    let Some(drag) = &mut curve.drag else { return; };
    let cursor = if mouse.just_released(MouseButton::Left) {
        pointer.release_on(Some(graph), primary, cursor.normalized)
    } else { cursor.normalized };
    let Some(position) = cursor.filter(|_| drag.target == target && drag.size == size) else {
        curve.drag = None;
        return;
    };
    drag.update(channel, index, axis, position + center, scene.as_ref().map(|s| s.view.duration));
    if mouse.pressed(MouseButton::Left) {
        if scene.is_none() { state.mouse_owned = true; }
        return;
    }
    let drag = curve.drag.take().unwrap();
    let Some(mut preview) = drag.preview(channel, index, axis) else { return; };
    let after = preview.keys.remove(index.min(1));
    if *key == after { return; }
    let before = key.clone();
    if let Some(mut scene) = scene {
        scene.command = Some(SceneClipCommand::SetCurveKey { time: before.time, key: after });
    } else {
        state.pending = Some(PendingAction::Edit(Edit::Key {
            clip: target.clip, channel: target.channel, before: Some(before), after: Some(after),
        }));
        state.mouse_owned = true;
    }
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
    mut curve: ResMut<CurveEditor>,
    mut graphs: Query<(&ComputedNode, &mut Node, &mut Displayed), (With<Graph>, Without<Part>, Without<GraphArea>)>,
    mut areas: Query<&mut Node, (With<GraphArea>, Without<Graph>, Without<Part>)>,
    mut parts: Query<(&Part, &mut Node, &mut UiTransform, &mut BackgroundColor), Without<ButtonKind>>,
    mut buttons: Query<(
        Entity,
        &ButtonKind,
        &mut EditorButtonClick,
        Has<InteractionDisabled>,
        &mut BackgroundColor,
    )>,
    mut labels: Query<(&ScaleLabel, &mut Text)>,
    mut binding: Local<Option<Target>>,
    mut last: Local<Option<(Target, usize, Vec2, u32, u32, bool, Option<(Target, usize)>, Option<Drag>)>>,
) {
    let Ok((computed, mut node, mut displayed)) = graphs.single_mut() else {
        return;
    };
    let selected = selection(&state, scene.as_deref());
    let visible = selected.is_some_and(|(target, ..)| curve.open_source == Some(target.source));
    let active = selected.filter(|(_, track, ..)| visible && track.path() == "rotation")
        .map(|(target, ..)| graph_binding(target, &state, scene.as_deref()));
    let ready = curve.angles.update(active);
    if let Some(pin) = &curve.pin && !selected.is_some_and(|(target, ..)| {
        target.source == pin.binding.target.source && target.clip == pin.binding.target.clip
            && match target.source {
                Source::Scene => pin.binding.target.revision == target.revision
                    && pin.binding.scene.as_ref().is_some_and(|track| track.strong_count() > 0),
                Source::Glb(_) => state.current().is_some_and(|s| pin.binding.document.ptr_eq(&std::sync::Arc::downgrade(&s.document))),
            }
    }) { curve.pin = None; }
    let display = if visible {
        Display::Flex
    } else {
        Display::None
    };
    let graph_display = if ready { display } else { Display::None };
    if node.display != graph_display {
        node.display = graph_display;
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
        // 没有变换曲线时隐藏编辑区并禁用入口。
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
            ButtonKind::Overlay => curve.overlay,
            ButtonKind::Pin => curve.pin.is_some(),
            ButtonKind::Collapse | ButtonKind::Batch(_) => false,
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
    if !visible || !ready || size.min_element() <= 0.0 {
        displayed.0 = None;
        *last = None;
        return;
    }
    let (target, track, start, span) = selected.unwrap();
    let axis = curve.axis;
    let drag = curve.drag.filter(|drag| drag.target == target);
    let pin = curve.pin.as_ref();
    let stamp = (target, axis, size, start.to_bits(), span.to_bits(), curve.overlay,
        pin.map(|p| (p.binding.target, p.axis)), drag);
    if last.as_ref() == Some(&stamp) { return; }
    *last = Some(stamp);
    let mut local = None;
    let editing = track.editable(&mut local);
    let preview = editing.and_then(|(c,k)| drag.and_then(|d| d.preview(c, k, axis)));
    // 仅在拖动键及相邻段内替换采样器。边界键之外的常量延伸也跟随首末键一起预览。
    let rotation = track.path() == "rotation";
    let guide = curve.angles.ready.as_deref();
    let samples = plot::sample_window(start, span, guide, |time| {
        if let Some(c) = &preview && let Some((original, i)) = editing
            && (time >= c.keys[0].time || i == 0)
            && (time <= c.keys.last().unwrap().time || i + 1 == original.keys.len()) {
            return plot::xyz(c, time);
        }
        track.sample(time)
    });
    let mut handles = [None; 2];
    let mut key_point = None;
    if let Some((channel, i)) = editing {
        let (c, k) = preview.as_ref().map_or((channel, i), |c| (c, i.min(1)));
        if let Some(key) = c.keys.get(k) {
            let mut value = plot::xyz(c, key.time);
            if let Some(guide) = guide { value = angles::continuous(guide, key.time, value); }
            displayed.1 = value;
            key_point = Some(Vec2::new(key.time, value[axis]));
            handles = [false, true].map(|out| plot::handle(c, k, axis, out, span, value).map(|p| p.0));
        }
    }
    let reference = pin.and_then(|p| p.sample(&state, target, start, span));
    let mut lines = [None; 4];
    // 首条是可编辑轴，其余是只读叠显。三轴只需一次采样。
    for line in 0..if curve.overlay { 3 } else { 1 } {
        lines[line] = Some((samples.map(|v| v[(line + axis) % 3]), track.step()));
    }
    lines[3] = reference;
    let plot = drag.map_or_else(
        || {
            let extra = handles.iter().flatten().chain(key_point.iter()).map(|p| p.y);
            let (lo, hi) = lines.iter().flatten().flat_map(|(values, _)| values.iter().copied())
                .chain(extra).fold((samples[0][axis], samples[0][axis]), |(l, h), v| (l.min(v), h.max(v)));
            let margin = if lo == hi {
                (lo.abs() * 0.1).max(if rotation { 5. } else { 0.1 })
            } else { (hi - lo) * 0.12 };
            Plot { start, span, low: lo - margin, high: hi + margin }
        },
        |d| d.plot,
    );
    // 刻度和指针共用冻结的 Plot。拖动时保持量程不变，松开后按新曲线重新计算。
    let unit = |path: &str| match path { "rotation" => "°", "translation" => "m", _ => "×" };
    let pin_label = if let Some(p) = pin.filter(|_| reference.is_some()) {
        format!("◇ {} · {} ({})", p.name, ["X","Y","Z"][p.axis], unit(&p.path))
    } else { String::new() };
    let unit = unit(track.path());
    for (label, mut text) in &mut labels {
        let (value, unit) = match label {
            ScaleLabel::Reference => {
                if text.as_str() != pin_label { **text = pin_label.clone(); }
                continue;
            }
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
    let key_point = key_point.map(|p| plot.point(p.x, p.y) * size);
    let handle = |outgoing: bool| handles[outgoing as usize].map(|p| plot.point(p.x, p.y) * size);
    for (part, mut node, mut transform, mut color) in &mut parts {
        let segment = match *part {
            Part::Segment(line, i) | Part::Join(line, i) => {
                let Some((values, step)) = &lines[line] else {
                    if node.display != Display::None { node.display = Display::None; }
                    continue;
                };
                let tint = if line == 3 { colors::TEXT_PRIMARY } else if curve.overlay {
                    AXIS_COLORS[(axis + line) % 3]
                } else { colors::TEXT_ACCENT };
                if color.0 != tint { color.0 = tint; }
                let at = |i: usize| plot.point(start + span * i as f32 / SEGMENTS as f32, values[i]) * size;
                let (a, b) = (at(i), at(i+1));
                let corner = Vec2::new(b.x, a.y);
                let width = if line == 0 { 2. } else { 1. };
                match (part, *step) {
                    (Part::Join(..), true) if a.y != b.y => Some((corner, b, width, false)),
                    (Part::Join(..), _) => None,
                    (_, true) => Some((a, corner, width, false)),
                    _ => Some((a, b, width, false)),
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
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while app.world().get::<Displayed>(graph).unwrap().0.is_none() {
            assert!(std::time::Instant::now() < deadline, "等待旋转索引超时");
            std::thread::yield_now();
            app.update();
        }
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
    fn rotation_chart_unwraps_euler_flips_and_full_turns_without_rewriting_the_sampler() {
        use std::sync::atomic::AtomicBool;
        let channel = Channel::transform("rotation", (0..=320).map(|i| {
            let q = Quat::from_rotation_x((i % 4) as f32 * std::f32::consts::FRAC_PI_2);
            crate::data::Keyframe { time: i as f32 / 4., value: q.to_array().to_vec(),
                in_tangent: vec![], out_tangent: vec![] }
        }).collect());
        assert!(angles::build_channel(&channel, &AtomicBool::new(true)).is_none());
        let guide = angles::build_channel(&channel, &AtomicBool::new(false)).unwrap();
        let window = |start, span| plot::sample_window(start, span, Some(&guide), |t| plot::xyz(&channel,t));
        assert!((window(0., 80.)[SEGMENTS].x - 28800.).abs() < 0.01);
        let values = window(39.5, 2.);
        assert!((values[0].x - 39.5 * 360.).abs() < 0.01);
        assert!((values[SEGMENTS].x - 41.5 * 360.).abs() < 0.01);
        assert!(values.windows(2).all(|p| (p[1].x - p[0].x).abs() < 15.));
        let near = plot::nearest(Vec3::new(-170., 89., -160.), Vec3::new(10., 89., 20.));
        assert!(near.distance(Vec3::new(10., 91., 20.)) < 0.001);
    }

    #[test]
    fn rotation_drag_updates_time_and_degrees_on_the_scene_only() {
        let mut channel = crate::data::tests::test_document().clips[0].channels[0].clone();
        channel.path = "rotation".into();
        for (key, angle) in channel.keys.iter_mut().zip([170_f32, 190.]) {
            key.value = Quat::from_rotation_x(angle.to_radians()).to_array().to_vec();
        }
        let (mut app, graph, _) = graph_with(SceneCurve {
            row: 1, path: "rotation", key_time: Some(0.), start: 0., span: 2.,
            track: std::sync::Arc::new(SceneChannel(channel)),
        });
        app.world_mut().resource_mut::<SceneTimelineHost>().view.duration = 2.;
        let (_, plot) = app.world().get::<Displayed>(graph).unwrap().0.unwrap();
        assert!((plot.low - 167.6).abs() < 0.01 && (plot.high - 192.4).abs() < 0.01);
        let press = plot.point(0., 170.) - Vec2::splat(0.5);
        app.world_mut().get_mut::<RelativeCursorPosition>(graph).unwrap().normalized = Some(press);
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
        app.update();
        assert!(app.world().resource::<CurveEditor>().drag.is_some());
        app.world_mut().get_mut::<RelativeCursorPosition>(graph).unwrap().normalized =
            Some(plot.point(0.5, 180.) - Vec2::splat(0.5));
        let mut mouse = app.world_mut().resource_mut::<ButtonInput<MouseButton>>();
        mouse.clear_just_pressed(MouseButton::Left);
        mouse.release(MouseButton::Left);
        app.update();
        let Some(SceneClipCommand::SetCurveKey { time, key }) =
            app.world_mut().resource_mut::<SceneTimelineHost>().command.take() else { panic!("应提交原场景事务"); };
        assert_eq!(time, 0.);
        assert!((key.time - 0.5).abs() < 1e-5);
        assert!((Quat::from_slice(&key.value).dot(Quat::from_rotation_x(std::f32::consts::PI)) - 1.).abs() < 1e-5);
        assert!(app.world().resource::<AnimationEditorState>().pending.is_none());
    }

    #[test]
    fn overlay_pinned_curve_and_batch_button_use_the_same_graph() {
        let (mut app, _, _) = graph_with(SceneCurve {
            row: 7, path: "scale", key_time: Some(0.5), start: 0.25, span: 0.5,
            track: std::sync::Arc::new(ScaleTrack),
        });
        let click = |app: &mut App, action| {
            app.world_mut().spawn((action, EditorButtonClick::triggered(), BackgroundColor::default()));
            app.update();
        };
        click(&mut app, ButtonKind::Pin);
        click(&mut app, ButtonKind::Overlay);
        let world = app.world_mut();
        let count = world.query::<(&Part, &Node)>().iter(world)
            .filter(|(part, node)| matches!(part, Part::Segment(_, 0)) && node.display == Display::Flex).count();
        assert_eq!(count, 4);
        click(&mut app, ButtonKind::Batch(KeyBatch::Reverse));
        assert!(matches!(app.world().resource::<SceneTimelineHost>().command, Some(SceneClipCommand::KeyBatch(KeyBatch::Reverse))));
        assert!(app.world().resource::<AnimationEditorState>().pending.is_none());
    }

    #[test]
    fn dense_tangent_uses_the_nearest_center_and_escape_discards_the_drag() {
        let mut channel = crate::data::tests::test_document().clips[0].channels[1].clone();
        channel.keys[1].time = 0.06;
        channel.set_interpolation("CUBICSPLINE").unwrap();
        let (mut app, graph, _) = graph_with(SceneCurve {
            row: 2, path: "scale", key_time: Some(0.), start: 0., span: 2.,
            track: std::sync::Arc::new(SceneChannel(channel)),
        });
        let (_, plot) = app.world().get::<Displayed>(graph).unwrap().0.unwrap();
        // 400 像素图中，控制点与右手柄只差 4 像素。
        for (t, expected) in [(0., None), (0.02, Some(true))] {
            let world = app.world_mut();
            *world.resource_mut::<ButtonInput<KeyCode>>() = default();
            *world.resource_mut::<ButtonInput<MouseButton>>() = default();
            world.get_mut::<RelativeCursorPosition>(graph).unwrap().normalized =
                Some(plot.point(t, 0.) - Vec2::splat(0.5));
            world.resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
            app.update();
            assert_eq!(app.world().resource::<CurveEditor>().drag.unwrap().outgoing, expected);
            app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Escape);
            app.world_mut().resource_mut::<ButtonInput<MouseButton>>().release(MouseButton::Left);
            app.update();
            assert!(app.world().resource::<CurveEditor>().drag.is_none());
            assert!(app.world().resource::<SceneTimelineHost>().command.is_none());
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
        assert_eq!(track.sample(1.0).x, 0.0, "阶梯区段保持首键值");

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
        for end in ["松手", "丢失左键", "右键取消", "手柄退回控制点", "切换轨道"] {
            *app.world_mut().resource_mut::<ButtonInput<MouseButton>>() = default();
            app.world_mut().get_mut::<RelativeCursorPosition>(graph).unwrap().normalized = Some(origin);
            app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
            app.update();
            assert!(app.world().resource::<CurveEditor>().drag.is_some());
            assert!(app.world().resource::<SceneTimelineHost>().command.is_none());
            app.world_mut().get_mut::<RelativeCursorPosition>(graph).unwrap().normalized =
                Some(origin - Vec2::Y * 0.1);
            if end == "手柄退回控制点" {
                app.world_mut().resource_mut::<ButtonInput<MouseButton>>().clear_just_pressed(MouseButton::Left);
                app.update();
                let drag = app.world().resource::<CurveEditor>().drag.unwrap();
                assert_ne!(drag.edited, drag.initial);
                app.world_mut().get_mut::<RelativeCursorPosition>(graph).unwrap().normalized =
                    Some(plot.point(0., 0.) - Vec2::splat(0.5));
            }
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
                assert!(matches!(command, Some(SceneClipCommand::SetCurveKey { time, key })
                    if time == 0.0 && key.out_tangent[0] > 0.0));
            }
            assert!(app.world().resource::<AnimationEditorState>().pending.is_none());
        }
    }
}
