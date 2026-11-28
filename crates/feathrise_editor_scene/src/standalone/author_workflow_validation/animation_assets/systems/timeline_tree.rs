//! 在独占多节点 GLB 上用真实窗口输入检查通道树、滚动和视图恢复。

use super::*;
use bevy::{
    input::{ButtonState, keyboard::Key, mouse::{MouseButtonInput, MouseScrollUnit, MouseWheel}, touch::TouchPhase},
    ui::RelativeCursorPosition,
};
use feathrise_editor_animation_model::resources::ChannelTreeRow;

#[derive(Clone, Copy, Debug, Default)]
enum Step {
    #[default]
    Open,
    PressDivider,
    DragDivider,
    ReleaseDivider,
    Resized,
    Collapse,
    Collapsed,
    Expand,
    Expanded,
    Point,
    Scroll,
    Scrolled,
    ControlDown,
    Zoom,
    Zoomed,
    Fit,
    Fitted,
    Screenshot,
    CloseTab,
    Closed,
}

#[derive(Resource, Default)]
struct Check {
    step: Step,
    node: usize,
    count: usize,
    page: usize,
    span: f32,
    start: f32,
    playback: Vec2,
    ruler: Vec2,
    zoomed_span: f32,
    wheel_point: Option<Vec2>,
    tab_scroll_before: Option<f32>,
    wait_frames: u16,
    label: String,
    scroll_y: f32,
    dock_before: Vec2,
    dock_after: Vec2,
    drag_destination: Vec2,
    visible_before: usize,
    visible_after: usize,
}

struct Controls {
    viewport: Entity,
    group: Entity,
    track: Entity,
    playback: Entity,
    ruler: Entity,
    panel: Entity,
    rows: Entity,
}

fn controls(world: &mut World) -> Option<Controls> {
    let (ruler, _) = bridge::timeline_ruler(world)?;
    let playback = bridge::original_button(world, bridge::AnimationCommand::TogglePlayback)?;
    let panel = world.get::<ChildOf>(world.get::<ChildOf>(ruler)?.parent())?.parent();
    // 帧尺和通道视区是同一面板的相邻节点，首个滚动宿主是通道列表。
    let viewport = world.get::<Children>(panel)?.iter().find(|child| {
        world.get::<ScrollPosition>(*child).is_some()
            && world.get::<Node>(*child).is_some_and(|node| node.overflow.y == OverflowAxis::Scroll)
    })?;
    let content = *world.get::<Children>(viewport)?.first()?;
    let rows = *world.get::<Children>(content)?.first()?;
    let row = *world.get::<Children>(rows)?.first()?;
    let parts = world.get::<Children>(row)?;
    Some(Controls { viewport, group: *parts.first()?, track: *parts.get(1)?, playback, ruler, panel, rows })
}

fn center(world: &World, entity: Entity) -> Option<Vec2> {
    Some(world.get::<UiGlobalTransform>(entity)?.translation)
}

fn row_label(world: &World, button: Entity) -> Option<String> {
    let label = *world.get::<Children>(button)?.first()?;
    Some(world.get::<Text>(label)?.as_str().to_owned())
}

fn under(world: &World, entity: Entity, parent: Entity) -> bool {
    let mut cursor = entity;
    for _ in 0..24 {
        if cursor == parent { return true; }
        let Some(next) = world.get::<ChildOf>(cursor) else { return false; };
        cursor = next.parent();
    }
    false
}

fn fit_button(world: &mut World, panel: Entity) -> Option<Entity> {
    world.query::<(Entity, &Text)>().iter(world).find_map(|(entity, text)| {
        (text.as_str() == "适配" && under(world, entity, panel))
            .then(|| world.get::<ChildOf>(entity).map(ChildOf::parent)).flatten()
    })
}

fn wheel(world: &mut World, window: Entity, y: f32) {
    crate::standalone::validation_fixture::window_event(world, MouseWheel {
        window, unit: MouseScrollUnit::Line, x: 0.0, y, phase: TouchPhase::Moved,
    });
}

pub(super) fn advance(world: &mut World, fixture: &mut Fixture, paths: &Paths) -> Result<bool, String> {
    world.init_resource::<Check>();
    world.resource_scope(|world, mut check: Mut<Check>| {
        if matches!(check.step, Step::CloseTab | Step::Closed) {
            if matches!(check.step, Step::Closed) {
                let closed = !world.resource::<AssetPreviewWorkspace>().tabs().any(|tab| tab.path == TIMELINE_ANIMATION);
                if closed {
                    if let Some(proof) = fixture.timeline_tree_proof.as_mut() { proof["fixture_tab_closed"] = json!(true); }
                }
                return Ok(closed);
            }
            let button = world.query_filtered::<(Entity, &crate::ui::external_files::ExternalFileTab),
                (With<feathrise_editor_ui::workspace_tabs::WorkspaceTabButton>, Without<feathrise_editor_animation_model::request::GlbContentDropTarget>)>()
                .iter(world).find_map(|(entity, tab)| (tab.0 == TIMELINE_ANIMATION).then_some(entity));
            if fixture.click.is_none() {
                let Some(button) = button else { return Ok(false); };
                let window = world.query_filtered::<Entity, With<PrimaryWindow>>().single(world)
                    .map_err(|error| error.to_string())?;
                if !reveal_workspace_tab(world, fixture, window, button, &mut check.tab_scroll_before)? { return Ok(false); }
            }
            // 关闭后活动来源可立即切换，必须仍把已开始的窗口点击释放完整。
            if click_window_button(world, fixture, "TimelineCloseFixtureTab", |_| button)? {
                check.step = Step::Closed;
            }
            return Ok(false);
        }
        if !expanded_model_ready(world, TIMELINE_ANIMATION) { return Ok(false); }
        let author = world.resource::<AnimationEditorState>();
        if author.source() != Some(paths.assets.join(TIMELINE_ANIMATION).as_path()) || author.busy() {
            return Ok(false);
        }
        let Some(session) = author.current() else { return Ok(false); };
        let count = session.tree_len();
        let rows = session.visible_tree_rows();
        let page = session.page;
        let start = session.window_start;
        let span = session.window_span;
        let duration = session.metadata.durations[session.clip];
        let visible_rows = session.page_size;
        let Some(ui) = controls(world) else { return Ok(false); };
        let Some(playback) = center(world, ui.playback) else { return Ok(false); };
        let Some(ruler) = center(world, ui.ruler) else { return Ok(false); };
        let window = world.query_filtered::<Entity, With<PrimaryWindow>>().single(world)
            .map_err(|error| error.to_string())?;
        match check.step {
            Step::Open => {
                let Some(ChannelTreeRow::Group { node, expanded: true }) = rows.first().copied() else {
                    return Ok(false);
                };
                let viewport = world.get::<ComputedNode>(ui.viewport).ok_or("通道视区缺少实际布局")?;
                if count != 22 || page != 0 || viewport.size().y < 24.0 / viewport.inverse_scale_factor()
                    || !crate::standalone::validation_fixture::ui_visible(world, ui.group)
                {
                    return Ok(false);
                }
                check.node = node;
                check.count = count;
                let Some(dock) = feathrise_editor_animation::timeline_dock_probe(world) else { return Ok(false); };
                check.dock_before = Vec2::new(dock.canvas_height, dock.timeline_height);
                check.visible_before = visible_rows;
                let scale = world.get::<Window>(window).ok_or("缺少验收窗口")?.scale_factor();
                check.drag_destination = dock.splitter_center - Vec2::Y * 120.0 * scale;
                crate::ui::file_manager_validation::move_cursor(world, window, dock.splitter_center.as_dvec2());
                check.step = Step::PressDivider;
            }
            Step::PressDivider => {
                crate::standalone::validation_fixture::window_event(world, MouseButtonInput {
                    window, button: MouseButton::Left, state: ButtonState::Pressed,
                });
                check.step = Step::DragDivider;
            }
            Step::DragDivider => {
                let Some(dock) = feathrise_editor_animation::timeline_dock_probe(world).filter(|dock| dock.dragging) else { return Ok(false); };
                if dock.splitter_center.y <= 0.0 { return Err("分隔条没有实际窗口位置".into()); }
                crate::ui::file_manager_validation::move_cursor(world, window, check.drag_destination.as_dvec2());
                check.step = Step::ReleaseDivider;
            }
            Step::ReleaseDivider => {
                let Some(dock) = feathrise_editor_animation::timeline_dock_probe(world).filter(|dock| dock.dragging) else { return Ok(false); };
                let sizes = Vec2::new(dock.canvas_height, dock.timeline_height);
                if sizes.y <= check.dock_before.y + 12.0 || visible_rows <= check.visible_before { return Ok(false); }
                check.dock_after = sizes;
                check.visible_after = visible_rows;
                crate::standalone::validation_fixture::window_event(world, MouseButtonInput {
                    window, button: MouseButton::Left, state: ButtonState::Released,
                });
                check.step = Step::Resized;
            }
            Step::Resized => {
                let Some(dock) = feathrise_editor_animation::timeline_dock_probe(world).filter(|dock| !dock.dragging) else { return Ok(false); };
                let sizes = Vec2::new(dock.canvas_height, dock.timeline_height);
                let allocated = world.get::<Children>(ui.rows).map_or(0, |rows| rows.len());
                if !sizes.abs_diff_eq(check.dock_after, 2.0)
                    || sizes.x >= check.dock_before.x - 12.0 || sizes.x <= 0.0
                    || allocated != visible_rows.min(count)
                    || !(dock.canvas_bottom <= dock.splitter_center.y && dock.splitter_center.y <= dock.timeline_top)
                {
                    return Err(format!("分隔条释放后未保留布局或行池：{sizes:?}，可见 {visible_rows}，行槽 {allocated}"));
                }
                check.step = Step::Collapse;
            }
            Step::Collapse => {
                if click_window_button(world, fixture, "TimelineCollapseGroup", |_| Some(ui.group))? {
                    check.step = Step::Collapsed;
                }
            }
            Step::Collapsed => {
                if count == check.count { return Ok(false); }
                if count + 1 != check.count
                    || !matches!(rows.first(), Some(ChannelTreeRow::Group { node, expanded: false }) if *node == check.node)
                {
                    return Err("真实点击没有折叠对应节点及其一条属性通道".into());
                }
                check.step = Step::Expand;
            }
            Step::Expand => {
                if click_window_button(world, fixture, "TimelineExpandGroup", |_| Some(ui.group))? {
                    check.step = Step::Expanded;
                }
            }
            Step::Expanded => {
                if count != check.count { return Ok(false); }
                if !matches!(rows.first(), Some(ChannelTreeRow::Group { node, expanded: true }) if *node == check.node)
                    || !matches!(rows.get(1), Some(ChannelTreeRow::Channel(_)))
                {
                    return Err("展开后未恢复同一节点及其属性行".into());
                }
                check.page = page;
                check.start = start;
                check.span = span;
                check.playback = playback;
                check.ruler = ruler;
                check.label = row_label(world, ui.group).ok_or("通道组缺少实际文字")?;
                check.scroll_y = world.get::<ScrollPosition>(ui.viewport).ok_or("通道视区缺少滚动位置")?.y;
                check.step = Step::Point;
            }
            Step::Point => {
                let Some(point) = center(world, ui.track) else { return Ok(false); };
                crate::ui::file_manager_validation::move_cursor(world, window, point.as_dvec2());
                if world.get::<RelativeCursorPosition>(ui.track).is_some_and(RelativeCursorPosition::cursor_over) {
                    check.step = Step::Scroll;
                }
            }
            Step::Scroll => {
                wheel(world, window, -1.0);
                check.wait_frames = 0;
                check.step = Step::Scrolled;
            }
            Step::Scrolled => {
                let scroll_y = world.get::<ScrollPosition>(ui.viewport).ok_or("通道视区缺少滚动位置")?.y;
                let label = row_label(world, ui.group).ok_or("通道行缺少实际文字")?;
                if page == check.page || scroll_y <= check.scroll_y || label == check.label {
                    check.wait_frames += 1;
                    if check.wait_frames > 120 { return Err("窗口滚轮未移动通道树的视区和实际行文字".into()); }
                    return Ok(false);
                }
                let row = center(world, ui.group).ok_or("通道名称缺少排版")?;
                let track = center(world, ui.track).ok_or("关键帧行缺少排版")?;
                if page <= check.page || start != check.start || span != check.span
                    || (playback.y - check.playback.y).abs() > 1.0
                    || (ruler.y - check.ruler.y).abs() > 1.0
                    || (row.y - track.y).abs() > 1.0
                {
                    return Err(format!("普通滚轮未只滚动通道：{page}，视图 {start}/{span}，播放栏 {playback:?}，帧尺 {ruler:?}"));
                }
                check.step = Step::ControlDown;
            }
            Step::ControlDown => {
                crate::standalone::validation_fixture::key_state(world, window, KeyCode::ControlLeft, Key::Control, ButtonState::Pressed);
                check.step = Step::Zoom;
            }
            Step::Zoom => {
                wheel(world, window, 1.0);
                check.wait_frames = 0;
                check.step = Step::Zoomed;
            }
            Step::Zoomed => {
                if span >= check.span {
                    check.wait_frames += 1;
                    if check.wait_frames > 120 {
                        crate::standalone::validation_fixture::key_state(world, window, KeyCode::ControlLeft, Key::Control, ButtonState::Released);
                        return Err("Ctrl+滚轮未缩小时间范围".into());
                    }
                    return Ok(false);
                }
                crate::standalone::validation_fixture::key_state(world, window, KeyCode::ControlLeft, Key::Control, ButtonState::Released);
                check.zoomed_span = span;
                check.step = Step::Fit;
            }
            Step::Fit => {
                let Some(button) = fit_button(world, ui.panel) else { return Ok(false); };
                if !crate::ui::file_manager_validation::reveal_rules_control(world, window, button, &mut check.wheel_point) {
                    return Ok(false);
                }
                if click_window_button(world, fixture, "TimelineFit", |_| Some(button))? {
                    check.step = Step::Fitted;
                }
            }
            Step::Fitted => {
                if (start - 0.0).abs() > 1e-5 || (span - duration.max(1.0 / 30.0)).abs() > 1e-5 {
                    return Ok(false);
                }
                fixture.timeline_tree_proof = Some(json!({
                    "input":"Bevy WindowEvent cursor, click, wheel and Ctrl; original controls",
                    "fixture":TIMELINE_ANIMATION,"node_groups":11,"tree_rows":check.count,
                    "dock_before":check.dock_before.to_array(),"dock_after":check.dock_after.to_array(),
                    "visible_rows_before":check.visible_before,"visible_rows_after":check.visible_after,
                    "divider_released_and_layout_preserved":true,
                    "collapsed_and_expanded":true,"scroll_before":check.page,"scroll_after":page,
                    "scroll_y_before":check.scroll_y,"scroll_y_after":world.get::<ScrollPosition>(ui.viewport).map(|scroll|scroll.y),
                    "row_label_before":check.label,"row_label_after":row_label(world, ui.group),
                    "playback_y_before":check.playback.y,"playback_y_after":playback.y,
                    "ruler_y_before":check.ruler.y,"ruler_y_after":ruler.y,
                    "start_before":check.start,"span_before":check.span,"span_zoomed":check.zoomed_span,
                    "fit_start":start,"fit_span":span,"clip_duration":duration,
                    "screenshot":"animation-timeline-tree.png","physical_input_verified":false
                }));
                capture_mode(world, "animation-timeline-tree.png")?;
                check.step = Step::Screenshot;
            }
            Step::Screenshot => {
                if mode_captured(world)? { check.step = Step::CloseTab; }
            }
            Step::CloseTab | Step::Closed => unreachable!(),
        }
        Ok(false)
    })
}
