//! 在独占多节点 GLB 上用真实窗口输入检查通道树、滚动和视图恢复。

use super::*;
use crate::ui::asset_preview::gltf_tree::{FocusTarget, Slot, TreeState};
use crate::viewport::tool_preview::{AuthorToolGizmos, line_count};
use bevy::{
    input::{ButtonState, keyboard::Key, mouse::{MouseButtonInput, MouseScrollUnit, MouseWheel}, touch::TouchPhase},
    ui::RelativeCursorPosition,
    ui_widgets::{ControlOrientation, Scrollbar, ScrollbarDragState},
};
use feathrise_editor_animation_model::resources::ChannelTreeRow;
use feathrise_editor_core::animation_timeline::ROW_HEIGHT;
use feathrise_editor_ui::animation_timeline::{
    ChannelCaption, ChannelDisclosure, ChannelName, Channels, SELECTED, TimelineGrid, TimelineViewRoot,
};

mod pose_repair;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Step {
    #[default]
    OpenSourceTree,
    SelectInitialClip,
    OpenInitialTimeline,
    Open,
    PressDivider,
    DragDivider,
    ReleaseDivider,
    Resized,
    PositionPlayhead,
    SelectBone,
    BoneSelected,
    Collapse,
    Collapsed,
    CollapseParent,
    ParentCollapsed,
    ExpandParent,
    ParentExpanded,
    Expand,
    Expanded,
    ClickAll { expand: bool },
    CheckAll { expand: bool },
    SelectTrack,
    TrackSelected,
    EnterRoleEditing,
    FirstEditedFrame,
    CaptureEditSelection,
    EditScreenshot,
    LeaveRoleEditing,
    PrepareScroll,
    Point,
    Scroll,
    Scrolled,
    ControlDown,
    Zoom,
    Zoomed,
    Fit,
    Fitted,
    Screenshot,
    PointScrollbar,
    PressScrollbar,
    DragScrollbar,
    ReleaseScrollbar,
    ScrollbarReleased,
    MeshSceneTree,
    MeshPick,
    MeshSelected,
    MeshScreenshot,
    CloseTab,
    Closed,
}

#[derive(Resource, Default)]
struct Check {
    step: Step,
    node: usize,
    selected_bone: usize,
    selected_channel: Option<usize>,
    edit_pass: bool,
    edit_selection: Option<Value>,
    repair: Option<pose_repair::Run>,
    repair_proof: Option<Value>,
    step_started: Option<(Step, Instant)>,
    held_position: f32,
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
    top_label: String,
    scroll_y: f32,
    scrollbar_before: usize,
    dock_before: Vec2,
    dock_after: Vec2,
    drag_destination: Vec2,
    visible_before: usize,
    visible_after: usize,
}

struct Controls {
    viewport: Entity,
    group: Entity,
    disclosure: Entity,
    track: Entity,
    playback: Entity,
    ruler: Entity,
    panel: Entity,
    rows: Entity,
}

fn controls(world: &mut World) -> Option<Controls> {
    let (ruler, _) = bridge::timeline_ruler(world)?;
    let playback = bridge::original_button(world, bridge::AnimationCommand::TogglePlayback)?;
    let grid = ancestor::<TimelineGrid>(world, ruler)?;
    let panel = ancestor::<TimelineViewRoot>(world, grid)?;
    // 网格里的帧尺和通道共用横向范围，操作栏仍在整个面板下方。
    let viewport = world.get::<Children>(grid)?.iter().find(|child| world.get::<Channels>(*child).is_some())?;
    let content = *world.get::<Children>(viewport)?.first()?;
    let rows = *world.get::<Children>(content)?.first()?;
    let row = *world.get::<Children>(rows)?.first()?;
    let parts = world.get::<Children>(row)?;
    Some(Controls { viewport, group: row_control::<ChannelName>(world, rows, 0)?,
        disclosure: row_control::<ChannelDisclosure>(world, rows, 0)?, track: *parts.get(1)?, playback, ruler, panel, rows })
}

fn ancestor<C: Component>(world: &World, mut entity: Entity) -> Option<Entity> {
    while let Some(parent) = world.get::<ChildOf>(entity) {
        entity = parent.parent();
        if world.get::<C>(entity).is_some() { return Some(entity); }
    }
    None
}

fn row_control<C: Component>(world: &World, rows: Entity, slot: usize) -> Option<Entity> {
    let row = *world.get::<Children>(rows)?.get(slot)?;
    let caption = *world.get::<Children>(row)?.first()?;
    world.get::<Children>(caption)?.iter().find(|entity| world.get::<C>(*entity).is_some())
}

fn center(world: &World, entity: Entity) -> Option<Vec2> {
    Some(world.get::<UiGlobalTransform>(entity)?.translation)
}

fn scrollbar(world: &World, viewport: Entity) -> Option<(Entity, Entity)> {
    let track = world.get::<Children>(viewport)?.iter().find(|&child| {
        world.get::<Scrollbar>(child).is_some_and(|bar| bar.target == viewport && bar.orientation == ControlOrientation::Vertical)
    })?;
    let thumb = world.get::<Children>(track)?.iter().find(|&child| world.get::<ScrollbarDragState>(child).is_some())?;
    Some((track, thumb))
}

fn row_label(world: &World, button: Entity) -> Option<String> {
    let label = *world.get::<Children>(button)?.first()?;
    Some(world.get::<Text>(label)?.as_str().to_owned())
}

fn mesh_row(world: &mut World) -> Option<Entity> {
    world.query::<(Entity, &Text, &ChildOf)>().iter(world)
        .filter(|(_, text, _)| text.starts_with("网格 0 ") && text.contains("图元"))
        .find_map(|(_, _, parent)| {
            let row = world.get::<ChildOf>(parent.parent())?.parent();
            (world.get::<Slot>(row).is_some()
                && crate::standalone::validation_fixture::ui_visible(world, row)).then_some(row)
        })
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

/// 属性区由原作者表现系统绘制。滚入窗口后读取显示文本，可发现会话选择已变而属性仍停在上一根骨骼。
fn bone_property_visible(world: &mut World, window: Entity, name: &str, scroll: &mut Option<Vec2>) -> bool {
    let label = format!("骨骼 {name}");
    let entity = world.query::<(Entity, &Text, &ComputedNode, &InheritedVisibility)>().iter(world)
        .find_map(|(entity, text, node, visible)| (text.as_str() == label && !node.is_empty() && visible.get()).then_some(entity));
    entity.is_some_and(|entity| crate::ui::file_manager_validation::reveal_rules_control(world, window, entity, scroll)
        && crate::standalone::validation_fixture::ui_visible(world, entity))
}

fn wheel(world: &mut World, window: Entity, y: f32) {
    crate::standalone::validation_fixture::window_event(world, MouseWheel {
        window, unit: MouseScrollUnit::Line, x: 0.0, y, phase: TouchPhase::Moved,
    });
}

pub(super) fn advance(world: &mut World, fixture: &mut Fixture, paths: &Paths) -> Result<bool, String> {
    world.init_resource::<Check>();
    world.resource_scope(|world, mut check: Mut<Check>| {
        // 蒙皮页可暂时隐藏时间轴，修权阶段直接驱动自己的窗口控件。
        if let Some(repair) = check.repair.as_mut() {
            if let Some(proof) = repair.advance(world, fixture)? {
                if super::super::pose_weights_only() {
                    fixture.timeline_tree_proof = Some(json!({"fixture":TIMELINE_ANIMATION, "pose_weight_repair":proof}));
                    check.step = Step::CloseTab;
                } else {
                    check.repair_proof = Some(proof);
                }
                check.repair = None;
                check.step_started = None;
            }
            return Ok(false);
        }
        if let Some((previous, started)) = check.step_started && previous == check.step {
            if started.elapsed() > Duration::from_secs(25) {
                let rows = world.resource::<AnimationEditorState>().current()
                    .map(|session| (session.page, session.page_size, session.selected_node, session.visible_tree_rows()));
                let tree = crate::ui::asset_preview::gltf_tree::validation_rows(world);
                let dock = feathrise_editor_animation::timeline_dock_probe(world).map(|dock|
                    (dock.canvas_height, dock.timeline_height, dock.dragging));
                let sizes = controls(world).map(|ui| (ui.panel, ui.viewport)).map(|(panel, viewport)| {
                    let node = |entity| world.get::<ComputedNode>(entity).map(|node| (node.size(), node.inverse_scale_factor()));
                    (node(panel), node(viewport))
                });
                return Err(format!("角色通道窗口停在 {:?}，编辑回合 {}，可见轨道 {:?}，分隔前 {:?}、当前 {:?}，面板与通道尺寸 {:?}，左树 {:?}，点击 {:?}；{}",
                    check.step, check.edit_pass, rows, check.dock_before, dock, sizes, tree, fixture.click, bridge::diagnostic(world)));
            }
        } else {
            check.step_started = Some((check.step, Instant::now()));
        }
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
        // 左树打开片段后先核对预览布局，只有点击共用面板的编辑按钮才开始编辑回合。
        match check.step {
            Step::OpenSourceTree => {
                if crate::standalone::validation_fixture::open_scene_tree(world)? { check.step = Step::SelectInitialClip; }
                return Ok(false);
            }
            Step::SelectInitialClip => {
                if click_tree_item(world, fixture, ContentKind::Animation, 0)? { check.step = Step::OpenInitialTimeline; }
                return Ok(false);
            }
            Step::OpenInitialTimeline => {
                let button = bridge::composition_button(world, "open-clip");
                if click_property_button(world, fixture, "TimelineOpenInitialClip", button)? { check.step = Step::Open; }
                return Ok(false);
            }
            _ => {}
        }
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
        let (selected_node, selected_channel, position, playing) =
            (session.selected_node, session.channel, session.position, author.playing);
        let joints = session.document.skin_preview_topology();
        let selected_name = selected_node.and_then(|index| session.document.nodes.get(index)).map(|node| node.name.clone());
        let editable = author.editable();
        let surface = session.document.nodes.iter().position(|node| node.name == "FixtureSurface");
        let left_arm = session.document.nodes.iter().position(|node| node.name == "LeftUpperArm");
        let Some(ui) = controls(world) else { return Ok(false); };
        let Some(playback) = center(world, ui.playback) else { return Ok(false); };
        let Some(ruler) = center(world, ui.ruler) else { return Ok(false); };
        let window = world.query_filtered::<Entity, With<PrimaryWindow>>().single(world)
            .map_err(|error| error.to_string())?;
        match check.step {
            Step::OpenSourceTree | Step::SelectInitialClip | Step::OpenInitialTimeline => unreachable!(),
            Step::Open => {
                if editable { return Err("打开角色时间轴时应先进入只读预览".into()); }
                let Some(ChannelTreeRow::Group { node, expanded: true }) = rows.get(1).copied() else {
                    return Ok(false);
                };
                let viewport = world.get::<ComputedNode>(ui.viewport).ok_or("通道视区缺少实际布局")?;
                if count != 23 || page != 0 || viewport.size().y < ROW_HEIGHT / viewport.inverse_scale_factor()
                    || !crate::standalone::validation_fixture::ui_visible(world, ui.group)
                {
                    return Ok(false);
                }
                let Some(label) = row_label(world, ui.group).filter(|label| label == "Player") else { return Ok(false); };
                check.top_label = label;
                check.node = node;
                check.count = count;
                // 定向修权沿用相同的角色、选片及点骨操作，分隔条和滚动仍由完整通道树专项单独验证。
                if super::super::pose_weights_only() {
                    check.step = Step::EnterRoleEditing;
                    return Ok(false);
                }
                let Some(dock) = feathrise_editor_animation::timeline_dock_probe(world) else { return Ok(false); };
                check.dock_before = Vec2::new(dock.canvas_height, dock.timeline_height);
                check.visible_before = visible_rows;
                let scale = world.get::<Window>(window).ok_or("缺少验收窗口")?.scale_factor();
                check.drag_destination = dock.splitter_center - Vec2::Y * 120.0 * scale;
                crate::ui::file_manager_validation::move_cursor(world, window, dock.splitter_center.as_dvec2());
                check.step = Step::PressDivider;
            }
            Step::PressDivider => {
                let Some(dock) = feathrise_editor_animation::timeline_dock_probe(world) else { return Ok(false); };
                // 合成位置先经 UI 拾取，悬停回执到达后才能按下，否则系统鼠标事件可能抢先。
                crate::ui::file_manager_validation::move_cursor(world, window, dock.splitter_center.as_dvec2());
                if world.get::<feathrise_editor_ui::UiInteraction>(dock.splitter)
                    != Some(&feathrise_editor_ui::UiInteraction::Hovered) { return Ok(false); }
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
                if sizes.y <= check.dock_before.y + 12.0 || visible_rows <= check.visible_before {
                    // 窗口后端可能在合成移动后补报旧指针位置；按住时持续指向目标，等真实布局回执。
                    crate::ui::file_manager_validation::move_cursor(world, window, check.drag_destination.as_dvec2());
                    return Ok(false);
                }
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
                check.step = Step::PositionPlayhead;
            }
            Step::PositionPlayhead => {
                // 停在两个关键帧之间，选择行如果意外定位到关键帧，随后能从播放头发现。
                if click_animation_button(world, fixture, bridge::AnimationCommand::NextFrame)? {
                    check.step = Step::SelectBone;
                }
            }
            Step::SelectBone => {
                if playing || position <= 0.0 { return Ok(false); }
                if super::super::pose_weights_only() {
                    // 时间轴可能仅显示根骨和它的第一条通道，左侧 GLB 骨骼行仍可直接选中同一关节。
                    let node = left_arm.ok_or("角色夹具缺少左上臂")?;
                    check.selected_bone = node;
                    check.held_position = position;
                    if click_tree_item(world, fixture, ContentKind::Node, node)? { check.step = Step::BoneSelected; }
                    return Ok(false);
                }
                let Some(ChannelTreeRow::Group { node, .. }) = rows.get(3) else { return Ok(false); };
                if !joints.iter().any(|joint| joint.node == *node) || !joints.iter().any(|joint| joint.node == check.node) {
                    return Err("名称点击验收缺少两个真实蒙皮关节".into());
                }
                check.selected_bone = *node;
                check.held_position = position;
                let button = row_control::<ChannelName>(world, ui.rows, 3);
                if click_window_button(world, fixture, "TimelineSelectBoneName", |_| button)? {
                    check.step = Step::BoneSelected;
                }
            }
            Step::BoneSelected => {
                if selected_node != Some(check.selected_bone) || count != check.count || position != check.held_position {
                    return Err(format!("骨名点击没有只选中关节：当前 {selected_node:?}，行数 {count}，时间 {position}"));
                }
                if check.edit_pass && !bone_property_visible(world, window, selected_name.as_deref().unwrap_or_default(), &mut check.wheel_point) {
                    return Ok(false);
                }
                check.selected_channel = selected_channel;
                if check.edit_pass {
                    check.repair = Some(pose_repair::Run::start(world, check.selected_bone)?);
                }
                check.step = Step::Collapse;
            }
            Step::Collapse => {
                let button = row_control::<ChannelDisclosure>(world, ui.rows, 1);
                if click_window_button(world, fixture, "TimelineCollapseGroup", |_| button)? {
                    check.step = Step::Collapsed;
                }
            }
            Step::Collapsed => {
                if count == check.count { return Ok(false); }
                if count + 1 != check.count || selected_node != Some(check.selected_bone)
                    || selected_channel != check.selected_channel || position != check.held_position
                    || !matches!(rows.get(1), Some(ChannelTreeRow::Group { node, expanded: false }) if *node == check.node)
                    || !matches!(rows.get(2), Some(ChannelTreeRow::Group { node, .. }) if *node == check.selected_bone)
                {
                    return Err("真实点击没有折叠对应节点及其一条属性通道".into());
                }
                check.step = Step::CollapseParent;
            }
            Step::CollapseParent => {
                if click_window_button(world, fixture, "TimelineCollapseParent", |_| Some(ui.disclosure))? {
                    check.step = Step::ParentCollapsed;
                }
            }
            Step::ParentCollapsed => {
                if count + 1 == check.count { return Ok(false); }
                // 折叠后只剩父行及六个普通对象的名称、位置轨道，骨骼选区仍在。
                if count != 13 || !matches!(rows.first(), Some(ChannelTreeRow::Group { expanded: false, .. }))
                    || selected_node != Some(check.selected_bone) || selected_channel != check.selected_channel
                    || position != check.held_position
                { return Err("收起骨架时影响了普通对象、选区或播放头".into()); }
                check.step = Step::ExpandParent;
            }
            // 点击需要跨帧完成释放，行数先变化也要让原输入流程完成，再检查新布局。
            Step::ExpandParent => {
                if click_window_button(world, fixture, "TimelineExpandParent", |_| Some(ui.disclosure))? {
                    check.step = Step::ParentExpanded;
                }
            }
            Step::ParentExpanded => {
                if count != check.count - 1 { return Ok(false); }
                if !matches!(rows.get(1), Some(ChannelTreeRow::Group { node, expanded: false }) if *node == check.node) {
                    return Err("重新展开父对象后根骨的折叠状态丢失".into());
                }
                check.step = Step::Expand;
            }
            Step::Expand => {
                let button = row_control::<ChannelDisclosure>(world, ui.rows, 1);
                if click_window_button(world, fixture, "TimelineExpandGroup", |_| button)? {
                    check.step = Step::Expanded;
                }
            }
            Step::Expanded => {
                if count != check.count { return Ok(false); }
                if !matches!(rows.get(1), Some(ChannelTreeRow::Group { node, expanded: true }) if *node == check.node)
                    || !matches!(rows.get(2), Some(ChannelTreeRow::Channel(_)))
                    || selected_node != Some(check.selected_bone) || selected_channel != check.selected_channel
                    || position != check.held_position
                {
                    return Err("展开后未恢复同一节点及其属性行".into());
                }
                check.step = Step::ClickAll { expand: false };
            }
            Step::ClickAll { expand } => {
                let action = if expand { bridge::AnimationCommand::ExpandAll } else { bridge::AnimationCommand::CollapseAll };
                if click_animation_button(world, fixture, action)? {
                    check.step = Step::CheckAll { expand };
                }
            }
            Step::CheckAll { expand } => {
                // 折叠后只剩 Player 和六个独立对象，展开后连屏幕外的通道也要恢复。
                let expected = if expand { check.count } else { 7 };
                if count != expected { return Ok(false); }
                if page != 0 || selected_node != Some(check.selected_bone)
                    || selected_channel != check.selected_channel || position != check.held_position
                    || (!expand && !rows.iter().all(|row| matches!(row, ChannelTreeRow::Group { expanded: false, .. })))
                { return Err("整体开合后的通道、选区或播放头不符".into()); }
                check.step = if expand { Step::SelectTrack } else { Step::ClickAll { expand: true } };
            }
            Step::SelectTrack => {
                let button = row_control::<ChannelName>(world, ui.rows, 2)
                    .filter(|button| crate::standalone::validation_fixture::ui_visible(world, *button));
                if click_window_button(world, fixture, "TimelineSelectTrackName", |_| button)? {
                    check.step = Step::TrackSelected;
                }
            }
            Step::TrackSelected => {
                let Some(ChannelTreeRow::Channel(channel)) = rows.get(2) else { return Err("首个骨骼的属性行消失".into()); };
                if selected_node != Some(check.node) || selected_channel != Some(*channel)
                    || count != check.count || position != check.held_position
                { return Err(format!("属性名称没有选中对应骨骼和通道：{selected_node:?}/{selected_channel:?}，时间 {position}")); }
                check.step = if check.edit_pass { Step::CaptureEditSelection } else { Step::EnterRoleEditing };
            }
            Step::EnterRoleEditing => {
                if click_animation_button(world, fixture, bridge::AnimationCommand::ToggleEditing)? {
                    check.playback = playback;
                    check.step = Step::FirstEditedFrame;
                }
            }
            Step::FirstEditedFrame => {
                // 只读和角色编辑两种模式通过同一组实际骨名、箭头、轨道点击，分别核对结果。
                if !editable || !bridge::pose_toolbar_visible(world)? { return Ok(false); }
                if click_animation_button(world, fixture, bridge::AnimationCommand::FirstFrame)? {
                    check.edit_pass = true;
                    check.step = Step::PositionPlayhead;
                }
            }
            Step::CaptureEditSelection => {
                let name = selected_name.as_deref().ok_or("角色编辑缺少所选骨骼")?;
                if !editable || !bridge::pose_toolbar_visible(world)? || page != 0 || position != check.held_position {
                    return Err("角色编辑截图缺少姿势工具栏、所选行或正确播放头".into());
                }
                let author = world.resource::<AnimationEditorState>();
                let session = author.current().ok_or("角色编辑缺少动画会话")?;
                let pose = world.resource::<PreviewRuntime>().published_pose.as_ref()
                    .filter(|pose| !author.in_place_rig_preview() && pose.matches_session(session) && (pose.time - position).abs() < 1e-5);
                let Some(published_time) = pose.map(|p| p.time) else { return Ok(false); };
                if !bone_property_visible(world, window, name, &mut check.wheel_point) { return Ok(false); }
                let bone = row_control::<ChannelName>(world, ui.rows, 1).ok_or("根骨缺少名称")?;
                let attribute = row_control::<ChannelName>(world, ui.rows, 2).ok_or("位置通道缺少名称")?;
                // 移开悬停，检查名称按钮所在整列的选中色和实际属性文字。
                crate::ui::file_manager_validation::move_cursor(world, window, ruler.as_dvec2());
                let highlighted = [bone, attribute].into_iter().all(|id| {
                    crate::standalone::validation_fixture::ui_visible(world, id)
                        && ancestor::<ChannelCaption>(world, id)
                            .and_then(|caption| world.get::<BackgroundColor>(caption))
                            .is_some_and(|color| color.0 == SELECTED)
                });
                if !highlighted { return Ok(false); }
                let track_name = row_label(world, attribute).ok_or("位置轨道缺少文字")?;
                if row_label(world, bone).as_deref() != Some(name) || track_name.trim() != "位置" { return Err("界面显示的骨骼或轨道与实际选中身份不符".into()); }
                if check.playback.distance(playback) > 1.0 {
                    return Err(format!("进入编辑时播放键发生跳动：{:?} → {playback:?}", check.playback));
                }
                let target = format!("位置 / {name}");
                for (root, label) in [(attribute, "当前通道"), (ui.panel, target.as_str()), (ui.panel, "插入位置键")] {
                    if !world.query::<(Entity, &Text)>().iter(world).any(|(id, text)| {
                        text.as_str() == label && under(world, id, root)
                            && crate::standalone::validation_fixture::ui_visible(world, id)
                    }) { return Err(format!("当前通道缺少可见的「{label}」")); }
                }
                check.edit_selection = Some(json!({"first_selected_bone":check.selected_bone, "track_node":selected_node,
                    "preview_before_play_center":check.playback.to_array(),"play_center":playback.to_array(),
                    "insert_target":target,"insert_button":"插入位置键","current_channel_badge":true,
                    "selected_channel":selected_channel,"selected_bone_name":name,"track_name":track_name.trim(),
                    "bone_property":format!("骨骼 {name}"),"position":position,"embedded_pose_time":published_time,"disclosure_preserved_selection":true,
                    "two_highlighted_rows_visible":true,"pose_toolbar_visible":true,"screenshot":"animation-role-edit-selection.png"}));
                check.playback = playback;
                capture_mode(world, "animation-role-edit-selection.png")?;
                check.step = Step::EditScreenshot;
            }
            Step::EditScreenshot => {
                if mode_captured(world)? { check.step = Step::LeaveRoleEditing; }
            }
            Step::LeaveRoleEditing => {
                let button = bridge::original_button(world, bridge::AnimationCommand::ToggleEditing);
                if click_property_button(world, fixture, "TimelineLeaveRoleEditing", button)? { check.step = Step::PrepareScroll; }
            }
            Step::PrepareScroll => {
                if editable { return Ok(false); }
                if check.edit_selection.is_some() && check.playback.distance(playback) > 1.0 {
                    return Err(format!("退出编辑时播放键发生跳动：{:?} → {playback:?}", check.playback));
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
                    || (ruler.x - track.x).abs() > 1.0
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
                    "fixture":TIMELINE_ANIMATION,"node_groups":12,"tree_rows":check.count,
                    "skeleton_parent":check.top_label,"parent_fold_preserved_bone_state":true,
                    "all_groups_buttons_preserved_selection":true,
                    "dock_before":check.dock_before.to_array(),"dock_after":check.dock_after.to_array(),
                    "visible_rows_before":check.visible_before,"visible_rows_after":check.visible_after,
                    "divider_released_and_layout_preserved":true,
                    "bone_name_selected":check.selected_bone,"track_name_selected":check.node,
                    "skin_joints":joints.len(),"selection_playhead":check.held_position,"disclosure_preserved_selection":true,
                    "edit_mode":check.edit_selection,
                    "pose_weight_repair":check.repair_proof,
                    "collapsed_and_expanded":true,"scroll_before":check.page,"scroll_after":page,
                    "scroll_y_before":check.scroll_y,"scroll_y_after":world.get::<ScrollPosition>(ui.viewport).map(|scroll|scroll.y),
                    "row_label_before":check.label,"row_label_after":row_label(world, ui.group),
                    "preview_play_center":check.playback.to_array(),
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
                if mode_captured(world)? { check.step = Step::PointScrollbar; }
            }
            Step::PointScrollbar => {
                let Some((track, thumb)) = scrollbar(world, ui.viewport) else { return Ok(false); };
                let Some(layout) = world.get::<ComputedNode>(track).filter(|layout| !layout.is_empty()) else { return Ok(false); };
                let Some(thumb_center) = center(world, thumb) else { return Ok(false); };
                let top = center(world, track).ok_or("滑块轨道缺少实际布局")?.y - layout.size().y * 0.5;
                // 原生滑块拖到轨道顶端外，验证仍能把行池拖到第一行。
                check.drag_destination = Vec2::new(thumb_center.x, top - 5.0);
                check.scrollbar_before = page;
                crate::ui::file_manager_validation::move_cursor(world, window, thumb_center.as_dvec2());
                // 原生滑块的按下目标来自拾取表，不能仅按几何中心推断目标已悬停。
                let hovered = world.get_resource::<bevy::picking::hover::HoverMap>()
                    .and_then(|map| map.get(&bevy::picking::pointer::PointerId::Mouse))
                    .is_some_and(|hits| hits.contains_key(&thumb));
                if hovered { check.step = Step::PressScrollbar; }
            }
            Step::PressScrollbar => {
                let Some((_, thumb)) = scrollbar(world, ui.viewport) else { return Ok(false); };
                if !world.get_resource::<bevy::picking::hover::HoverMap>()
                    .and_then(|map| map.get(&bevy::picking::pointer::PointerId::Mouse))
                    .is_some_and(|hits| hits.contains_key(&thumb))
                {
                    check.step = Step::PointScrollbar;
                    return Ok(false);
                }
                crate::ui::file_manager_validation::mouse(world, window, ButtonState::Pressed);
                check.step = Step::DragScrollbar;
            }
            Step::DragScrollbar => {
                // 等窗口按下真正进入输入系统，再发拖动，避免位置和按下被合并成一次移动。
                if !world.resource::<ButtonInput<MouseButton>>().pressed(MouseButton::Left) { return Ok(false); }
                crate::ui::file_manager_validation::move_cursor(world, window, check.drag_destination.as_dvec2());
                check.step = Step::ReleaseScrollbar;
            }
            Step::ReleaseScrollbar => {
                let Some((_, thumb)) = scrollbar(world, ui.viewport) else { return Ok(false); };
                if page != 0 || world.get::<ScrollPosition>(ui.viewport).is_none_or(|scroll| scroll.y != 0.0)
                    || world.get::<ScrollbarDragState>(thumb).is_none_or(|drag| !drag.dragging)
                {
                    // 与分隔条一样等待真实滚动回执，避免旧窗口指针回报抵消唯一一次移动。
                    crate::ui::file_manager_validation::move_cursor(world, window, check.drag_destination.as_dvec2());
                    return Ok(false);
                }
                crate::ui::file_manager_validation::mouse(world, window, ButtonState::Released);
                check.step = Step::ScrollbarReleased;
            }
            Step::ScrollbarReleased => {
                let Some((_, thumb)) = scrollbar(world, ui.viewport) else { return Ok(false); };
                if world.get::<ScrollbarDragState>(thumb).is_some_and(|drag| drag.dragging) { return Ok(false); }
                if check.scrollbar_before == 0 || page != 0 || row_label(world, ui.group).is_none_or(|label| label != check.top_label) {
                    return Err("拖动通道滑块后未显示实际的首行".into());
                }
                if let Some(proof) = fixture.timeline_tree_proof.as_mut() {
                    proof["native_scrollbar"] = json!({"page_before":check.scrollbar_before,"page_after":page,
                        "first_row":check.top_label,"released":true});
                }
                check.step = Step::MeshSceneTree;
            }
            Step::MeshSceneTree => {
                if fixture.click.is_none() && world.resource::<SceneEditorSidebarState>().scene_tree_visible() {
                    check.step = Step::MeshPick;
                } else if click_window_button(world, fixture, "TimelineMeshSceneTree", |world| {
                    world.query::<(Entity, &SceneEditorSidebarTabButton)>().iter(world)
                        .find_map(|(entity, tab)| (tab.0 == EditorSidebarTab::Navigator(EditorNavigatorTab::SceneTree)
                            && crate::standalone::validation_fixture::ui_visible(world, entity)).then_some(entity))
                })? {
                    check.step = Step::MeshPick;
                }
            }
            Step::MeshPick => {
                if click_window_button(world, fixture, "TimelineMeshRow", mesh_row)? {
                    check.step = Step::MeshSelected;
                }
            }
            Step::MeshSelected => {
                let index = surface.ok_or("角色夹具缺少实际蒙皮网格节点")?;
                let media = world.resource::<AssetPreviewWorkspace>();
                let Some(tab) = media.expanded.as_ref() else { return Ok(false); };
                let preview = world.resource::<AssetPreviewState>();
                let Some(model) = preview.model.as_ref() else { return Ok(false); };
                let selected = world.resource::<TreeState>().focus_target(
                    &paths.assets, TIMELINE_ANIMATION, model.generation, tab.id);
                if selected != Some(FocusTarget::Node(index)) { return Ok(false); }
                let node = model.scene_nodes.get(&index).ok_or("角色网格节点未进入预览实例")?;
                if node.local_bounds.is_none() || !preview.render_visible {
                    return Err("选中的角色网格没有正在显示的图元范围".into());
                }
                // 蒙皮表面不能用静态剪影，公共作者工具应提交完整的范围框。
                if line_count::<AuthorToolGizmos>(world) != Some(12) { return Ok(false); }
                capture_mode(world, "animation-mesh-selection.png")?;
                check.step = Step::MeshScreenshot;
            }
            Step::MeshScreenshot => {
                if mode_captured(world)? {
                    if let Some(proof) = fixture.timeline_tree_proof.as_mut() {
                        proof["mesh_selection"] = json!({"node": surface, "selection_lines": line_count::<AuthorToolGizmos>(world),
                            "screenshot": "animation-mesh-selection.png"});
                    }
                    check.step = Step::CloseTab;
                }
            }
            Step::CloseTab | Step::Closed => unreachable!(),
        }
        Ok(false)
    })
}
