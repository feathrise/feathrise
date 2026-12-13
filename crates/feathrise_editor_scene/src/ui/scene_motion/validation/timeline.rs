//! 在同一独占场景里用真实窗口事件验收共用时间轴和标签切换。

#[path = "key_gestures.rs"]
mod key_gestures;
#[path = "timeline_edit.rs"]
mod editing;
#[path = "timeline_style.rs"]
mod style;
#[path = "viewport.rs"]
mod viewport;
#[path = "workspace_tree.rs"]
mod workspace_tree;

use super::*;
use bevy::{
    ecs::message::MessageCursor,
    input::{ButtonState, keyboard::Key, mouse::{MouseButtonInput, MouseScrollUnit, MouseWheel}, touch::TouchPhase},
    picking::pointer::{PointerAction, PointerId, PointerInput},
    ui::ScrollPosition,
};
use feathrise_editor_core::animation_timeline::{DockLayout, Viewport};
use feathrise_editor_ui::{UiInteraction, animation_timeline as shared};
use crate::{
    asset_catalog::{EditorAssetCatalog, request_asset_reveal},
    ui::{asset_preview::{AssetPreviewState, AssetPreviewWorkspace, OpenAssetPreview,
            animation::workflow_validation as animation_bridge},
        scene_documents::SceneDocumentButton},
};
use feathrise_editor_animation_model::media::{AssetPreviewContent, AssetPreviewPhase};
use super::super::{controls, tree::SceneTimeline};

const MODEL: &str = "motions.glb";
const SCREENSHOT: &str = "scene-timeline-shared.png";
const REDESIGN_SCREENSHOT: &str = "scene-timeline-redesigned.png";
const MATERIAL_KEY_TIME: f32 = 3.5;
const PLATFORM_ROWS: usize = 1 + Channel::COUNT;
const OPEN_ROWS: usize = PLATFORM_ROWS + 4;
const MODEL_FOLDED_ROWS: usize = PLATFORM_ROWS + 1;

#[derive(Clone, Copy, Debug, Default)]
enum Step {
    #[default] SceneEditing, SelectOther, AwaitOther,
    AimShrink, PressShrink, MoveShrink, ReleaseShrink, Shrunk,
    Point, Scroll, Scrolled, CollapseGroup, GroupCollapsed, ControlDown, Zoom, Zoomed,
    FastAway, FastBatch, FastVerify, FastSettled,
    SceneViewport, CaptureSceneViewport, AwaitSceneViewport, RevealAsset, AimCapture, PressCapture, ReleaseCapture,
    OpenAsset, AssetOpened, OpenAnimationTree, SelectClip, EditClip, VerifyTimeline,
    AssetTree, AssetViewport, CaptureAssetViewport, AwaitAssetViewport, AssetEditing, AssetDockSwitch, ReturnScene, Returned,
    ExpandGroup, GroupExpanded, Fit, Fitted, AimExpand, PressExpand, MoveExpand, ReleaseExpand, Expanded,
    FoldPlatform, FoldModel, BothFolded, UnfoldModel, BothUnfolded, ClickAll { expand: bool }, AllRestored,
    Capture, AwaitCapture, RestoreTree, SelectPlatform, SelectMaterial, SeekMaterialPreview, PickMaterialKey,
    CaptureRedesign, AwaitRedesign, RestoreKeyRows, KeyGestures, SceneCurve, Restored,
}

#[derive(Debug, Default)]
pub(super) struct Check {
    step: Step,
    preflight: viewport::Preflight,
    editing: editing::Check,
    key_gestures: key_gestures::Check,
    scene_viewport: viewport::InputCheck,
    asset_viewport: viewport::InputCheck,
    asset_tree: workspace_tree::Check,
    dock_switch: viewport::Switch,
    destination: DVec2,
    before: Option<Layout>,
    small: Option<Layout>,
    large: Option<Layout>,
    resize_observed: Option<String>,
    fast_before: Option<Layout>,
    fast_after: Option<Layout>,
    fast_height: f32,
    scrolled_page: usize,
    scroll_before: f32,
    scroll_after: f32,
    start_span: f32,
    zoomed_span: f32,
    saved_view: Option<Viewport>,
    saved_frame: f64,
    saved_height: f32,
    capture_layout: Option<Layout>,
    capture_window_scale: f32,
    capture_before_release: Option<f32>,
    capture_after_release: Option<f32>,
    capture_cursor: MessageCursor<PointerInput>,
    capture_events: Vec<(PointerAction, Vec2)>,
    clip: Option<String>,
    widgets: Option<[Entity; 6]>,
    scene_style: Option<Value>,
    asset_style: Option<Value>,
    color_key_style: Option<Value>,
}

#[derive(Clone, Copy, Debug)]
struct Layout {
    splitter: Entity,
    center: Vec2,
    dock: f32,
    canvas: f32,
    rows: usize,
    playback: Vec2,
    ruler: Vec2,
    scroller: Entity,
}

fn under(world: &World, mut entity: Entity, ancestor: Entity) -> bool {
    for _ in 0..24 {
        if entity == ancestor { return true; }
        let Some(parent) = world.get::<ChildOf>(entity) else { return false; };
        entity = parent.parent();
    }
    false
}

fn has_ancestor<T: Component>(world: &World, mut entity: Entity) -> bool {
    for _ in 0..24 {
        if world.get::<T>(entity).is_some() { return true; }
        let Some(parent) = world.get::<ChildOf>(entity) else { return false; };
        entity = parent.parent();
    }
    false
}

fn inside_scroller(world: &World, entity: Entity, scroller: Entity) -> bool {
    let (Some(row), Some(row_transform), Some(view), Some(view_transform)) = (
        world.get::<ComputedNode>(entity), world.get::<UiGlobalTransform>(entity),
        world.get::<ComputedNode>(scroller), world.get::<UiGlobalTransform>(scroller),
    ) else { return false; };
    let row_half = row.size().y / 2.0;
    let view_half = view.size().y / 2.0;
    row_transform.translation.y - row_half >= view_transform.translation.y - view_half - 1.0
        && row_transform.translation.y + row_half <= view_transform.translation.y + view_half + 1.0
}

fn visible<T: Component>(world: &mut World) -> Option<Entity> {
    world.query_filtered::<(Entity, &Node, &ComputedNode, &InheritedVisibility, Option<&shared::panel::Host>), With<T>>()
        .iter(world).find_map(|(entity, node, computed, visibility, host)| {
            (host.is_none_or(|host| *host == shared::panel::Host::Animation) && node.display != Display::None && visibility.get() && !computed.is_empty()).then_some(entity)
        })
}

/// 切换到模型再返回后核对原实体，单靠相同外观无法区分重新创建或藏起的第二套工作台。
fn widgets(world: &mut World) -> Result<[Entity; 6], String> {
    let mut roots = world.query_filtered::<(Entity, &shared::panel::Host), With<shared::TimelineViewRoot>>();
    let mut panels = roots.iter(world).filter(|(_, host)| **host == shared::panel::Host::Animation);
    let (panel, _) = panels.next().ok_or("找不到动画面板")?;
    if panels.next().is_some() { return Err("存在多个动画面板".into()); }
    Ok([panel, visible::<controls::SceneTimelineDock>(world).ok_or("找不到动画停靠区")?,
        visible::<controls::SceneTimelineSplitter>(world).ok_or("找不到动画分隔条")?,
        visible::<shared::panel::Playbar>(world).ok_or("找不到播放栏")?,
        visible::<shared::Ruler>(world).ok_or("找不到帧尺")?, visible::<shared::Channels>(world).ok_or("找不到轨道")?])
}

fn model_ready(world: &World) -> bool {
    let asset = world.resource::<AssetPreviewWorkspace>();
    let preview = world.resource::<AssetPreviewState>();
    asset.central_active && asset.expanded.as_ref().is_some_and(|tab| tab.path == MODEL)
        && preview.selected_path.as_deref() == Some(MODEL) && preview.external_preview.is_none() && preview.render_visible
        && matches!(&preview.content, AssetPreviewContent::Model { phase: AssetPreviewPhase::Ready, .. })
}

fn layout(world: &mut World) -> Option<Layout> {
    let dock = visible::<controls::SceneTimelineDock>(world)?;
    let splitter = visible::<controls::SceneTimelineSplitter>(world)?;
    let scroller = visible::<shared::Channels>(world)?;
    let ruler = visible::<shared::Ruler>(world)?;
    let playback = visible::<shared::panel::Playbar>(world)?;
    let canvas = visible::<SceneEditorViewport>(world)?;
    // 确认场景宿主实际挂载的是与 GLB 相同的公共部件，而非相似的另一套布局。
    if world.get::<shared::Dock>(dock).is_none() || world.get::<shared::DockSplitter>(splitter).is_none()
        || world.get::<shared::Channels>(scroller).is_none() || world.get::<shared::Ruler>(ruler).is_none()
        || !under(world, scroller, dock) || !under(world, splitter, dock) { return None; }
    let scroller_node = world.get::<ComputedNode>(scroller)?;
    let scroller_center = world.get::<UiGlobalTransform>(scroller)?.translation;
    let bounds = (scroller_center.y - scroller_node.size().y / 2.0, scroller_center.y + scroller_node.size().y / 2.0);
    let rows = world.query_filtered::<(Entity, &Node, &ComputedNode, &UiGlobalTransform), With<shared::ChannelRow>>()
        .iter(world).filter(|(entity, node, computed, transform)| {
            let half = computed.size().y / 2.0;
            under(world, *entity, scroller) && node.display != Display::None && !computed.is_empty()
                && transform.translation.y - half >= bounds.0 - 1.0 && transform.translation.y + half <= bounds.1 + 1.0
        }).count();
    let height = |entity| world.get::<ComputedNode>(entity).map(|node| node.size().y * node.inverse_scale_factor());
    Some(Layout {
        splitter, center: world.get::<UiGlobalTransform>(splitter)?.translation,
        dock: height(dock)?, canvas: height(canvas)?, rows,
        playback: world.get::<UiGlobalTransform>(playback)?.translation,
        ruler: world.get::<UiGlobalTransform>(ruler)?.translation, scroller,
    })
}

fn window(world: &mut World) -> Result<Entity, String> {
    world.query_filtered::<Entity, With<PrimaryWindow>>().single(world).map_err(|error| error.to_string())
}

/// 窗口后端可能在拖动后补报起点。保持捕获，等窗口确认目标像素后才松手。
fn cursor_arrived(world: &mut World, window: Entity, destination: DVec2) -> bool {
    if world.get::<Window>(window).and_then(Window::physical_cursor_position) == Some(destination.round().as_vec2()) {
        return true;
    }
    crate::ui::file_manager_validation::move_cursor(world, window, destination);
    false
}

fn mouse(world: &mut World, window: Entity, state: ButtonState) {
    crate::standalone::validation_fixture::window_event(world, MouseButtonInput {
        window, button: MouseButton::Left, state,
    });
}

fn wheel(world: &mut World, window: Entity, amount: f32) {
    crate::standalone::validation_fixture::window_event(world, MouseWheel {
        window, unit: MouseScrollUnit::Line, x: 0.0, y: amount, phase: TouchPhase::Moved,
    });
}

fn scene_tab(world: &mut World) -> Option<Entity> {
    world.query::<(Entity, &SceneDocumentButton, &Node, &ComputedNode, &InheritedVisibility)>()
        .iter(world).find_map(|(entity, button, node, computed, visible)| {
            (matches!(button, SceneDocumentButton::Activate(scene) if scene.as_str() == SCENE)
                && node.display != Display::None && !computed.is_empty() && visible.get()).then_some(entity)
        })
}

fn point(world: &mut World, window: Entity, entity: Entity) -> Option<()> {
    let cursor = world.get::<UiGlobalTransform>(entity)?.translation.as_dvec2();
    crate::ui::file_manager_validation::move_cursor(world, window, cursor);
    Some(())
}

/// 只发送窗口滚轮，等共享行池实际绑定到目标后再返回可点击实体。
pub(super) fn reveal_row(world: &mut World, placement: &str, channel: Option<Channel>) -> Result<Option<(Entity, bool)>, String> {
    let Some(scroller) = visible::<shared::Channels>(world) else { return Ok(None); };
    if let Some(row) = super::super::tree::row_for_validation(world, placement, channel)
        && inside_scroller(world, row.0, scroller) { return Ok(Some(row)); }
    if let Some(direction) = world.resource::<SceneTimeline>().scroll_direction(placement, channel) {
        let window = window(world)?;
        point(world, window, scroller);
        if world.get::<RelativeCursorPosition>(scroller).is_some_and(RelativeCursorPosition::cursor_over) {
            // 一格滚轮跨三行。逐行查找可以在窄面板中抵达只露出两行的目标。
            wheel(world, window, direction / 3.0);
        }
    }
    Ok(None)
}

fn reveal_disclosure(world: &mut World, placement: &str, expanded: bool) -> Result<Option<Entity>, String> {
    if reveal_row(world, placement, None)?.is_none() { return Ok(None); }
    Ok(super::super::tree::disclosure_for_validation(world, placement)
        .filter(|(_, current)| *current == expanded).map(|(entity, _)| entity))
}

pub(super) fn advance(world: &mut World, run: &mut Run) -> Result<Option<Value>, String> {
    let mut check = std::mem::take(&mut run.timeline);
    let result = check.advance(world, run);
    run.timeline = check;
    result
}

pub(super) fn preflight(world: &mut World, run: &mut Run) -> Result<bool, String> {
    let mut check = std::mem::take(&mut run.timeline);
    let result = check.preflight.advance(world, run);
    run.timeline = check;
    result
}

impl Check {
    fn advance(&mut self, world: &mut World, run: &mut Run) -> Result<Option<Value>, String> {
        use self::Step::*;
        let window = window(world)?;
        if matches!(self.step, PressCapture | OpenAsset | ReleaseCapture) {
            let events = world.resource::<Messages<PointerInput>>();
            for event in self.capture_cursor.read(events).filter(|event| event.pointer_id == PointerId::Mouse) {
                // 保留最初和最近事件，防止等待异常时输入噪声无限增长。
                if self.capture_events.len() == 32 { self.capture_events.remove(1); }
                self.capture_events.push((event.action, event.location.position));
            }
        }
        match self.step {
            SceneEditing => if self.editing.advance(world, run)? { self.step = SelectOther; },
            SelectOther => {
                let scene = feathrise_scene_content::SceneId::parse(SCENE)?;
                let row = visible_placement_row(world, &scene, REFERENCED_MODEL).map(|(row, _)| row);
                if click(world, run, row)? { self.step = AwaitOther; }
            }
            AwaitOther => {
                let selected = world.resource::<EditorGltfBrowserState>().selected_placement_id.as_deref() == Some(REFERENCED_MODEL);
                let timeline = world.resource::<SceneTimeline>();
                // 电梯有五条可编辑通道，外部 GLB 摆放保留三个变换通道。
                if selected && timeline.len() == OPEN_ROWS && layout(world).is_some()
                    && reveal_row(world, PLATFORM, None)?.is_some()
                {
                    self.step = AimShrink;
                }
            }
            AimShrink | AimExpand => {
                if world.resource::<crate::resources::SceneEditorNumericScrubMouseGuard>().blocked() { return Ok(None); }
                let Some(layout) = layout(world) else { return Ok(None); };
                if world.resource::<DockLayout>().dragging() { return Err("开始拖动时分隔条仍被捕获".into()); }
                let scale = f64::from(world.get::<Window>(window).ok_or("缺少窗口")?.scale_factor());
                let distance = if matches!(self.step, AimShrink) { 70.0 } else { -170.0 };
                self.destination = layout.center.as_dvec2() + DVec2::Y * distance * scale;
                if matches!(self.step, AimShrink) { self.before = Some(layout); }
                point(world, window, layout.splitter);
                self.step = if matches!(self.step, AimShrink) { PressShrink } else { PressExpand };
            }
            PressShrink | PressExpand => {
                mouse(world, window, ButtonState::Pressed);
                self.step = if matches!(self.step, PressShrink) { MoveShrink } else { MoveExpand };
            }
            MoveShrink | MoveExpand => {
                if !world.resource::<DockLayout>().dragging() { return Ok(None); }
                crate::ui::file_manager_validation::move_cursor(world, window, self.destination);
                self.step = if matches!(self.step, MoveShrink) { ReleaseShrink } else { ReleaseExpand };
            }
            ReleaseShrink | ReleaseExpand => {
                let layout = layout(world);
                let window_state = world.get::<Window>(window);
                let dock = world.resource::<DockLayout>();
                let target = layout.and_then(|layout| world.get::<shared::DockTarget>(layout.splitter))
                    .map(|target| (target.owner, target.revision, target.available, target.can_start));
                // 未松开前捕获丢失是失败；保留每帧快照，让等待超时也能区分输入与布局问题。
                self.resize_observed = Some(format!(
                    "focused={:?}, physical_cursor={:?}, left_pressed={:?}, owner={:?}, preferred_height={}, target={:?}, layout={:?}",
                    window_state.map(|window| window.focused),
                    window_state.and_then(|window| window.physical_cursor_position()),
                    world.get_resource::<ButtonInput<MouseButton>>().map(|mouse| mouse.pressed(MouseButton::Left)),
                    dock.owner(), dock.preferred_height, target, layout,
                ));
                if !dock.dragging() {
                    return Err(format!("分隔条移动后、松开前捕获丢失：{}", self.resize_observed.as_deref().unwrap_or_default()));
                }
                if !cursor_arrived(world, window, self.destination) { return Ok(None); }
                let Some(layout) = layout else { return Ok(None); };
                let base = if matches!(self.step, ReleaseShrink) { self.before } else { self.small }.ok_or("缺少拖动前布局")?;
                let delta = layout.dock - base.dock;
                if (matches!(self.step, ReleaseShrink) && delta > -12.0)
                    || (matches!(self.step, ReleaseExpand) && delta < 12.0) { return Ok(None); }
                if (layout.canvas - base.canvas + delta).abs() > 4.0 { return Err("时间轴拖动没有相应调整场景画布高度".into()); }
                if matches!(self.step, ReleaseShrink) { self.small = Some(layout); } else { self.large = Some(layout); }
                mouse(world, window, ButtonState::Released);
                self.step = if matches!(self.step, ReleaseShrink) { Shrunk } else { Expanded };
            }
            Shrunk => {
                if world.resource::<DockLayout>().dragging() { return Ok(None); }
                let Some(layout) = layout(world) else { return Ok(None); };
                let released = self.small.ok_or("缺少松开前的缩小布局")?;
                if (layout.dock - released.dock).abs() > 2.0 || (layout.canvas - released.canvas).abs() > 2.0 {
                    return Err("场景分帧缩小后，松开鼠标没有保留高度".into());
                }
                let view = world.resource::<SceneTimeline>().viewport;
                if layout.rows == 0 || view.page_size == 0 || view.page_size >= OPEN_ROWS { return Ok(None); }
                self.small = Some(layout);
                self.start_span = view.span;
                self.scroll_before = world.get::<ScrollPosition>(layout.scroller).ok_or("通道缺少滚动位置")?.y;
                self.step = Point;
            }
            Point => {
                let Some(layout) = layout(world) else { return Ok(None); };
                point(world, window, layout.scroller);
                if world.get::<RelativeCursorPosition>(layout.scroller).is_some_and(RelativeCursorPosition::cursor_over) {
                    self.step = Scroll;
                }
            }
            Scroll => { wheel(world, window, -100.0); self.step = Scrolled; }
            Scrolled => {
                let Some(layout) = layout(world) else { return Ok(None); };
                let view = world.resource::<SceneTimeline>().viewport;
                let scroll = world.get::<ScrollPosition>(layout.scroller).ok_or("通道缺少滚动位置")?.y;
                if view.page == 0 || scroll <= self.scroll_before || view.page + view.page_size < OPEN_ROWS { return Ok(None); }
                let Some((last, _)) = super::super::tree::row_for_validation(world, REFERENCED_MODEL, Some(Channel::Scale)) else {
                    return Ok(None);
                };
                if !inside_scroller(world, last, layout.scroller) { return Ok(None); }
                let small = self.small.ok_or("缺少缩小布局")?;
                if (layout.playback.y - small.playback.y).abs() > 1.0 || (layout.ruler.y - small.ruler.y).abs() > 1.0
                    || (view.span - self.start_span).abs() > 1e-5
                { return Err("普通滚轮应只滚动通道，播放栏、帧尺和时间范围应保持".into()); }
                self.scrolled_page = view.page;
                self.scroll_after = scroll;
                self.step = CollapseGroup;
            }
            CollapseGroup => {
                let arrow = reveal_disclosure(world, REFERENCED_MODEL, true)?;
                if click(world, run, arrow)? { self.step = GroupCollapsed; }
            }
            GroupCollapsed => {
                if world.resource::<SceneTimeline>().len() != MODEL_FOLDED_ROWS
                    || super::super::tree::row_for_validation(world, REFERENCED_MODEL, None).is_none_or(|(_, expanded)| expanded)
                { return Ok(None); }
                self.step = ControlDown;
            }
            ControlDown => {
                crate::standalone::validation_fixture::key_state(world, window, KeyCode::ControlLeft, Key::Control, ButtonState::Pressed);
                self.step = Zoom;
            }
            Zoom => { wheel(world, window, 1.0); self.step = Zoomed; }
            Zoomed => {
                let view = world.resource::<SceneTimeline>().viewport;
                if view.span >= self.start_span { return Ok(None); }
                crate::standalone::validation_fixture::key_state(world, window, KeyCode::ControlLeft, Key::Control, ButtonState::Released);
                self.zoomed_span = view.span;
                // 先释放既有夹具的视口指针覆盖，再交给同一真实输入控制器。
                world.resource_mut::<Pointer>().cursor = None;
                self.step = FastAway;
            }
            FastAway => {
                if world.resource::<crate::resources::SceneEditorNumericScrubMouseGuard>().blocked() { return Ok(None); }
                let Some(layout) = layout(world) else { return Ok(None); };
                if world.resource::<DockLayout>().dragging() { return Err("快速拖动前仍存在分隔条捕获".into()); }
                let scale = f64::from(world.get::<Window>(window).ok_or("缺少窗口")?.scale_factor());
                self.destination = layout.center.as_dvec2() - DVec2::Y * 40.0 * scale;
                crate::ui::file_manager_validation::move_cursor(world, window, self.destination);
                self.step = FastBatch;
            }
            FastBatch => {
                let Some(layout) = layout(world) else { return Ok(None); };
                let target = world.get::<Window>(window).ok_or("缺少窗口")?;
                let scale = f64::from(target.scale_factor());
                let away = target.physical_cursor_position().is_some_and(|cursor| cursor.distance(self.destination.as_vec2()) < 2.0);
                if !away || world.get::<UiInteraction>(layout.splitter) != Some(&UiInteraction::None) {
                    crate::ui::file_manager_validation::move_cursor(world, window, self.destination);
                    return Ok(None);
                }
                self.fast_before = Some(layout);
                let start = layout.center.as_dvec2();
                // 不预悬停：起点、按下、移动与释放在同一批真实窗口事件中依序产生。
                // 把面板拉回最初高度，使接下来的 GLB 编辑态与场景编辑态都有空间显示数值栏。
                let restore = self.before.ok_or("缺少初始停靠区高度")?.dock - layout.dock;
                crate::ui::asset_preview::rigging_validation::drag_window_in_one_batch(
                    world, window, start, start - DVec2::Y * f64::from(restore) * scale,
                );
                self.step = FastVerify;
            }
            FastVerify => {
                if world.resource::<DockLayout>().dragging() { return Ok(None); }
                let Some(layout) = layout(world) else { return Ok(None); };
                let before = self.fast_before.ok_or("缺少快速拖动前布局")?;
                let delta = layout.dock - before.dock;
                if delta < 12.0 { return Ok(None); }
                if layout.splitter != before.splitter || (layout.canvas - before.canvas + delta).abs() > 4.0 {
                    return Err("场景快速拖动没有同步调整画布与时间轴".into());
                }
                self.fast_after = Some(layout);
                self.fast_height = world.resource::<DockLayout>().preferred_height;
                self.step = FastSettled;
            }
            FastSettled => {
                let Some(layout) = layout(world) else { return Ok(None); };
                let after = self.fast_after.ok_or("缺少快速拖动后的布局")?;
                let dock = world.resource::<DockLayout>();
                if dock.dragging() || (dock.preferred_height - self.fast_height).abs() > 1e-4
                    || (layout.dock - after.dock).abs() > 2.0 || (layout.canvas - after.canvas).abs() > 2.0
                { return Err("场景快速拖动松开后未保留高度或仍有捕获".into()); }
                self.step = SceneViewport;
            }
            SceneViewport => if self.scene_viewport.advance(world, run, crate::viewport::components::ViewportHost::Scene)? {
                self.step = CaptureSceneViewport;
            },
            CaptureSceneViewport => {
                self.widgets = Some(widgets(world)?);
                request_screenshot(world, run.directory.join("scene-workspace-shared.png"));
                self.step = AwaitSceneViewport;
            }
            AwaitSceneViewport => if let Some(result) = screenshot_result(world) { result?; self.step = RevealAsset; },
            RevealAsset => {
                world.resource_scope(|world, mut catalog: Mut<EditorAssetCatalog>| {
                    world.resource_scope(|world, mut editor: Mut<SceneEditorState>| {
                        request_asset_reveal(&mut catalog, &mut editor, &mut world.resource_mut::<SceneEditorSidebarState>(), MODEL)
                    })
                })?;
                self.saved_view = Some(world.resource::<SceneTimeline>().viewport);
                self.saved_frame = world.resource::<Workbench>().frame_time();
                self.clip = world.resource::<Workbench>().clip_id.clone();
                self.saved_height = world.resource::<DockLayout>().preferred_height;
                self.step = AimCapture;
            }
            AimCapture => {
                if world.resource::<crate::resources::SceneEditorNumericScrubMouseGuard>().blocked() { return Ok(None); }
                let Some(layout) = layout(world) else { return Ok(None); };
                self.capture_layout = Some(layout);
                self.capture_window_scale = world.get::<Window>(window).ok_or("缺少窗口")?.scale_factor();
                self.capture_cursor.clear(world.resource::<Messages<PointerInput>>());
                point(world, window, layout.splitter);
                self.step = PressCapture;
            }
            PressCapture => { mouse(world, window, ButtonState::Pressed); self.step = OpenAsset; }
            OpenAsset => {
                if !world.resource::<DockLayout>().dragging() { return Ok(None); }
                self.capture_before_release = Some(world.resource::<DockLayout>().preferred_height);
                mouse(world, window, ButtonState::Released);
                self.step = ReleaseCapture;
            }
            ReleaseCapture => {
                // 原输入门阻止拖动期间切页，须真实松开并等待捕获和保护门消退。
                if !world.resource::<DockLayout>().dragging() && self.capture_after_release.is_none() {
                    self.capture_after_release = Some(world.resource::<DockLayout>().preferred_height);
                }
                if world.resource::<DockLayout>().dragging() || world.resource::<crate::resources::SceneEditorNumericScrubMouseGuard>().blocked()
                    || world.resource::<SceneEditorState>().selected_asset.as_deref() != Some(MODEL)
                    || world.resource::<SceneEditorSidebarState>().right != EditorRightSidebarTab::Assets { return Ok(None); }
                world.write_message(OpenAssetPreview { path: MODEL.into() });
                self.step = AssetOpened;
            }
            AssetOpened => {
                if !model_ready(world) { return Ok(None); }
                if world.resource::<DockLayout>().dragging() { return Err("松开分隔条后仍存在拖动捕获".into()); }
                if (world.resource::<DockLayout>().preferred_height - self.saved_height).abs() > 1e-4 {
                    return Err(format!("切换动画 GLB 标签时改变了时间轴高度偏好：saved={}, before_release={:?}, after_release={:?}, current={}, layout={:?}, window_scale={}, pointer_inputs_logical={:?}",
                        self.saved_height, self.capture_before_release, self.capture_after_release,
                        world.resource::<DockLayout>().preferred_height, self.capture_layout, self.capture_window_scale, self.capture_events));
                }
                self.step = OpenAnimationTree;
            }
            OpenAnimationTree => {
                let tab = sidebar(world, EditorSidebarTab::Navigator(EditorNavigatorTab::SceneTree));
                if (world.resource::<SceneEditorSidebarState>().scene_tree_visible() && !click_pending(run))
                    || click(world, run, tab)? { self.step = SelectClip; }
            }
            SelectClip => {
                use feathrise_editor_animation_model::data::{ContentItem, ContentKind};
                let clip = ContentItem { kind: ContentKind::Animation, id: 0 };
                if crate::standalone::glb_tree_validation::select_item(world, &mut run.click, clip)? { self.step = EditClip; }
            }
            EditClip => {
                use crate::standalone::validation_fixture::{reveal_property_control, ui_visible};
                let button = visible::<feathrise_editor_animation_model::request::OpenTreeClip>(world);
                if !click_pending(run) && let Some(button) = button && !ui_visible(world, button) {
                    reveal_property_control(world, button)?;
                    return Ok(None);
                }
                if click(world, run, button)? { self.step = VerifyTimeline; }
            }
            VerifyTimeline => {
                let Some((ruler, _)) = animation_bridge::timeline_ruler(world) else { return Ok(None); };
                if world.resource::<feathrise_editor_animation_model::resources::AnimationEditorState>().editing_animation() {
                    return Err("从模型属性打开时间轴时应先预览".into());
                }
                if self.widgets != Some(widgets(world)?) { return Err("打开模型替换了原场景时间轴实体".into()); }
                if !has_ancestor::<shared::Dock>(world, ruler) {
                    return Err("模型动画帧尺未使用共享时间轴宿主".into());
                }
                self.step = AssetTree;
            }
            AssetTree => if self.asset_tree.advance(world, run)? { self.step = AssetViewport; },
            AssetViewport => if self.asset_viewport.advance(world, run, crate::viewport::components::ViewportHost::Asset)? {
                self.scene_viewport.chrome.as_ref().ok_or("缺少场景公共宿主布局")?
                    .compare(self.asset_viewport.chrome.as_ref().ok_or("缺少 GLB 公共宿主布局")?)?;
                self.step = CaptureAssetViewport;
            },
            CaptureAssetViewport => {
                let Some(style) = style::measure(world)? else { return Ok(None); };
                self.asset_style = Some(style);
                request_screenshot(world, run.directory.join("glb-workspace-shared.png"));
                self.step = AwaitAssetViewport;
            }
            AwaitAssetViewport => if let Some(result) = screenshot_result(world) { result?; self.step = AssetEditing; },
            AssetEditing => if self.editing.advance(world, run)? { self.step = AssetDockSwitch; },
            AssetDockSwitch => if self.dock_switch.advance(world, run)? { self.step = ReturnScene; },
            ReturnScene => {
                let tab = scene_tab(world);
                if click(world, run, tab)? { self.step = Returned; }
            }
            Returned => {
                if !current_scene_timeline(world) || world.resource::<SceneTimeline>().len() != MODEL_FOLDED_ROWS { return Ok(None); }
                let Some(rows) = layout(world).map(|layout| layout.rows) else { return Ok(None); };
                // 同一行池切回场景后须恢复切换前的实际可见行，再核对文档视区和折叠状态。
                if self.capture_layout.is_some_and(|before| rows != before.rows) { return Ok(None); }
                if self.widgets != Some(widgets(world)?) { return Err("返回场景替换了原模型时间轴实体".into()); }
                if !self.dock_switch.scene_retained(world) { return Err("切回场景时三维视口观察状态发生变化".into()); }
                let view = world.resource::<SceneTimeline>().viewport;
                let saved = self.saved_view.ok_or("缺少切换前视区")?;
                if view != saved || world.resource::<Workbench>().clip_id != self.clip
                    || (world.resource::<Workbench>().frame_time() - self.saved_frame).abs() > 1e-4
                    || (world.resource::<DockLayout>().preferred_height - self.saved_height).abs() > 1e-4
                    || super::super::tree::row_for_validation(world, REFERENCED_MODEL, None).is_none_or(|(_, expanded)| expanded)
                { return Err(format!("切回场景时未保留片段、帧位、时间轴视区或高度：{saved:?} -> {view:?}")); }
                self.step = ExpandGroup;
            }
            ExpandGroup => {
                let group = super::super::tree::disclosure_for_validation(world, REFERENCED_MODEL).map(|(entity, _)| entity);
                if click(world, run, group)? { self.step = GroupExpanded; }
            }
            GroupExpanded => {
                if world.resource::<SceneTimeline>().len() == OPEN_ROWS
                    && super::super::tree::row_for_validation(world, REFERENCED_MODEL, None).is_some_and(|(_, expanded)| expanded)
                { self.step = Fit; }
            }
            Fit => if click_button(world, run, SceneMotionButton::Fit)? { self.step = Fitted; },
            Fitted => {
                let view = world.resource::<SceneTimeline>().viewport;
                if view.start.abs() > 1e-5 || (view.span - clip_settings(world).0).abs() > 1e-5 { return Ok(None); }
                self.step = AimExpand;
            }
            Expanded => {
                if world.resource::<DockLayout>().dragging() { return Ok(None); }
                let Some(layout) = layout(world) else { return Ok(None); };
                let released = self.large.ok_or("缺少松开前的扩展布局")?;
                if (layout.dock - released.dock).abs() > 2.0 || (layout.canvas - released.canvas).abs() > 2.0 {
                    return Err("场景分帧扩展后，松开鼠标没有保留高度".into());
                }
                let small = self.small.ok_or("缺少缩小布局")?;
                if layout.rows <= small.rows { return Ok(None); }
                self.large = Some(layout);
                self.step = FoldPlatform;
            }
            FoldPlatform => {
                let arrow = reveal_disclosure(world, PLATFORM, true)?;
                if click(world, run, arrow)? { self.step = FoldModel; }
            }
            FoldModel => {
                if world.resource::<SceneTimeline>().len() != OPEN_ROWS - Channel::COUNT { return Ok(None); }
                let arrow = reveal_disclosure(world, REFERENCED_MODEL, true)?;
                if click(world, run, arrow)? { self.step = BothFolded; }
            }
            BothFolded => {
                if world.resource::<SceneTimeline>().len() != 2 { return Ok(None); }
                let arrow = reveal_disclosure(world, PLATFORM, false)?;
                if click(world, run, arrow)? { self.step = UnfoldModel; }
            }
            UnfoldModel => {
                if world.resource::<SceneTimeline>().len() != MODEL_FOLDED_ROWS { return Ok(None); }
                let arrow = reveal_disclosure(world, REFERENCED_MODEL, false)?;
                if click(world, run, arrow)? { self.step = BothUnfolded; }
            }
            BothUnfolded | AllRestored => {
                if world.resource::<SceneTimeline>().len() != OPEN_ROWS { return Ok(None); }
                if !at_frame(world, PEAK_FRAME) || world.resource::<Workbench>().clip_id != self.clip {
                    return Err("连续折叠和展开两个对象组后未保留片段与播放头".into());
                }
                self.step = if matches!(self.step, BothUnfolded) { ClickAll { expand: false } } else { Capture };
            }
            ClickAll { expand } => {
                // 使用与 GLB 验收相同的公共按钮定位，核对场景的两个对象组也能一次收起。
                use animation_bridge::AnimationCommand::{CollapseAll, ExpandAll};
                if expand && !click_pending(run) && world.resource::<SceneTimeline>().len() != 2 { return Ok(None); }
                let button = animation_bridge::original_button(world, if expand { ExpandAll } else { CollapseAll });
                if click(world, run, button)? {
                    self.step = if expand { AllRestored } else { ClickAll { expand: true } };
                }
            }
            Capture => { request_screenshot(world, run.directory.join(SCREENSHOT)); self.step = AwaitCapture; }
            AwaitCapture => if let Some(result) = screenshot_result(world) { result?; self.step = RestoreTree; },
            RestoreTree => {
                let tab = sidebar(world, EditorSidebarTab::Navigator(EditorNavigatorTab::SceneTree));
                if (world.resource::<SceneEditorSidebarState>().scene_tree_visible() && !click_pending(run))
                    || click(world, run, tab)? { self.step = SelectPlatform; }
            }
            SelectPlatform => {
                let scene = feathrise_scene_content::SceneId::parse(SCENE)?;
                let row = visible_placement_row(world, &scene, PLATFORM).map(|(row, _)| row);
                if click(world, run, row)? { self.step = SelectMaterial; }
            }
            SelectMaterial => {
                if !platform_selected(world) { return Ok(None); }
                let row = reveal_row(world, PLATFORM, Some(Channel::MaterialColor))?.map(|(entity, _)| entity);
                if click(world, run, row)? { self.step = SeekMaterialPreview; }
            }
            SeekMaterialPreview => {
                if !world.resource::<Workbench>().keys_channel(Channel::MaterialColor) { return Ok(None); }
                // 先离开目标帧，点击菱形后必须由原轨道把播放头送回 105 帧。
                if commit(world, SceneMotionField::Frame, END_FRAME * 0.5) { self.step = PickMaterialKey; }
            }
            PickMaterialKey => {
                if run.click.is_none() && !at_frame(world, END_FRAME * 0.5) { return Ok(None); }
                // 选中材质后底栏会增加颜色控件，窄视口需重新滚到目标行。
                let Some((row, _)) = reveal_row(world, PLATFORM, Some(Channel::MaterialColor))? else { return Ok(None); };
                let Some(marker) = style::material_key(world, row, MATERIAL_KEY_TIME) else { return Ok(None); };
                let position = world.get::<UiGlobalTransform>(marker).ok_or("缺少材质关键帧的实际点击位置")?.translation;
                // 点击实际菱形中心，由公共轨道命中逻辑选择关键帧并定位播放头。
                if pointer_click(world, &mut run.click, window, position.as_dvec2(), MouseButton::Left) {
                    self.step = CaptureRedesign;
                }
            }
            CaptureRedesign => {
                let selected = world.resource::<Workbench>().keys.get(PLATFORM)
                    .is_some_and(|keys| keys.contains(Channel::MaterialColor.index(), MATERIAL_KEY_TIME));
                if !selected || !at_frame(world, PEAK_FRAME) || world.resource::<DockLayout>().dragging() { return Ok(None); }
                // 选中材质后底栏会增加颜色控件，窄视口需重新滚到目标行。
                let Some((row, _)) = reveal_row(world, PLATFORM, Some(Channel::MaterialColor))? else { return Ok(None); };
                let Some(marker) = style::material_key(world, row, MATERIAL_KEY_TIME) else { return Ok(None); };
                let Some(style) = style::measure(world)? else { return Ok(None); };
                self.color_key_style = Some(style::measure_material_key(world, marker)?);
                self.scene_style = Some(style);
                request_screenshot(world, run.directory.join(REDESIGN_SCREENSHOT));
                self.step = AwaitRedesign;
            }
            AwaitRedesign => if let Some(result) = screenshot_result(world) { result?; self.step = RestoreKeyRows; },
            RestoreKeyRows => {
                if reveal_row(world, PLATFORM, Some(Channel::Position))?.is_some() { self.step = KeyGestures; }
            }
            KeyGestures => {
                if platform_selected(world) && self.key_gestures.advance(world, window)? { self.step = SceneCurve; }
            }
            SceneCurve => if self.editing.advance(world, run)? { self.step = Restored; },
            Restored => {
                if !platform_selected(world) || !at_frame(world, PEAK_FRAME) || !at_peak(world, true) || !at_scale_peak(world) {
                    return Ok(None);
                }
                let (small, large) = (self.small.ok_or("缺少缩小布局")?, self.large.ok_or("缺少扩展布局")?);
                let (fast_before, fast_after) = (self.fast_before.ok_or("缺少快速拖动前布局")?, self.fast_after.ok_or("缺少快速拖动后布局")?);
                return Ok(Some(json!({
                    "passed":true,"input":"Bevy WindowEvent 和原场景及资产入口",
                    "viewport_rows_before":small.rows,"viewport_rows_after":large.rows,
                    "dock_height_before":small.dock,"dock_height_after":large.dock,
                    "fast_drag":{"prehover":false,"before":[fast_before.canvas,fast_before.dock],
                        "after":[fast_after.canvas,fast_after.dock],"released":true,"retained_next_frame":true},
                    "scroll_page":self.scrolled_page,"scroll_y_before":self.scroll_before,"scroll_y_after":self.scroll_after,
                    "last_row_fully_visible":true,
                    "playback_y":small.playback.y,"ruler_y":small.ruler.y,
                    "span_before":self.start_span,"span_zoomed":self.zoomed_span,"fit_span":clip_settings(world).0,
                    "asset_tab":MODEL,"capture_released_before_tab_switch":true,"scene_view_retained":true,
                    // 成功回执也保留真实事件，避免只能从失败文本追查原位点击与高度变化。
                    "capture_trace":{"saved_height":self.saved_height,"before_release":self.capture_before_release,
                        "after_release":self.capture_after_release,"window_scale":self.capture_window_scale,
                        "pointer_inputs_logical":self.capture_events.iter().map(|(action, position)|
                            json!({"action":format!("{action:?}"),"position":[position.x,position.y]})).collect::<Vec<_>>()},
                    "group_state_retained":true,"consecutive_group_folds":true,"key_gestures":self.key_gestures.report(),
                    "same_panel_dock_splitter_playbar_ruler_channels":true,
                    "shared_editing":self.editing.report(),
                    "shared_panel_style":{"scene":self.scene_style,"glb":self.asset_style,"selected_material_key":self.color_key_style,
                        "scene_screenshot":REDESIGN_SCREENSHOT,"glb_screenshot":"glb-workspace-shared.png"},
                    "shared_scene_tree":self.asset_tree.report(),
                    "shared_viewport":{"asset_without_active_scene":true,"shared_canvas_camera":true,
                        "scene_controls":true,"asset_controls":true,"asset_sidebar_and_center_retained":true,
                        "scene_unaffected_by_asset_controls":true,"shared_workspace_layout":true,
                        "scene_chrome":self.scene_viewport.chrome.as_ref().map(viewport::ChromeLayout::report),
                        "asset_chrome":self.asset_viewport.chrome.as_ref().map(viewport::ChromeLayout::report),
                        "screenshots":["scene-workspace-shared.png","glb-workspace-shared.png"]},
                    "screenshot":SCREENSHOT,"physical_input_verified":false
                })));
            }
        }
        Ok(None)
    }
}
