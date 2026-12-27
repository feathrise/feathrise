//! 场景宿主的交互夹具借用原动画系统与控件身份。

use bevy::{app::{HierarchyPropagatePlugin, PropagateSet}, camera::RenderTarget, ecs::system::IntoSystem,
    picking::pointer::{Location, PointerAction, PointerButton, PointerId, PointerInput},
    prelude::*, ui::{RelativeCursorPosition, UiStack, update::propagate_ui_target_cameras}, window::{PrimaryWindow, WindowRef}};
use feathrise_editor_core::animation_timeline::ROW_HEIGHT;
use feathrise_editor_ui::{UiInteraction, animation_timeline::{Channels, TimelineLane, TimelineViewInput, TimelineViewRoot, TimelineDockInputPlugin, TimelineViewInputSet, panel::{Host, Lane, PanelState}}};
use std::any::TypeId;

pub use crate::{
    components::{
        AnimationAction, AnimationButton,
        AnimationNumericField, AnimationNumericInput, AnimationPanel, RigAction,
    },
    editing::copy,
    scene::panel,
};

pub fn install_controls(app: &mut App) {
    crate::install_controls(app);
}

/// 场景回归直接运行同一动画文档任务，不以模拟回执代替真实历史。
pub fn install_document_drive(app: &mut App) {
    app.add_systems(Update, crate::drive::drive.in_set(feathrise_editor_animation_model::assembly::AnimationSystems::Drive));
}

/// 夹具触发真实 WorldInstanceReady，沿生产绑定观察器验证换代行为。
pub fn install_binding_ready(app: &mut App) {
    app.add_observer(crate::binding::ready);
}

/// 源文件先存髋骨再存包装根，目标顺序相反。树选骨需使用正式映射，不能按显示名或同号猜测。
pub fn reordered_hip_binding() -> (crate::data::AnimationDocument, crate::types::SkeletonMapping) {
    use crate::{data::{Keyframe, tests::test_scene}, retarget};
    let target = retarget::tests::test_rig(1., 0., 0.);
    let mut raw = target.source_structure().json().clone();
    raw["nodes"].as_array_mut().unwrap().swap(0, 1);
    raw["nodes"][1]["children"][0] = 0.into();
    raw["scenes"][0]["nodes"][0] = 1.into();
    raw["skins"][0]["joints"][0] = 0.into();
    let mut source = test_scene(&raw);
    let mut clip = source.new_imported_clip("转身");
    clip.push_transform_channel(0, &source.nodes[0].name, "rotation", vec![Keyframe {
        time: 0., value: Quat::from_rotation_y(0.5).to_array().into(), in_tangent: vec![], out_tangent: vec![],
    }]).unwrap();
    source.clips.push(clip);
    let mapping = retarget::mapping(&source, &target).unwrap();
    (source, mapping)
}

pub fn spawn_bound_model(world: &mut World, bank: usize) -> Entity {
    world.spawn((crate::components::BoundModel(bank), Visibility::Inherited)).id()
}

pub fn timeline_input_type() -> TypeId {
    crate::timeline::apply.system_type_id()
}

/// 公共视区按实际时间轴根和可见轨道分派，轻量夹具也需要这层身份。
pub fn spawn_timeline_track(app: &mut App, row: Option<usize>, cursor: Vec2) -> Entity {
    app.init_resource::<UiScale>()
        .add_plugins(HierarchyPropagatePlugin::<ComputedUiTargetCamera>::new(PostUpdate))
        .configure_sets(PostUpdate, PropagateSet::<ComputedUiTargetCamera>::default().after(propagate_ui_target_cameras))
        .add_systems(PostUpdate, propagate_ui_target_cameras);
    let world = app.world_mut();
    let window = world.query_filtered::<Entity, With<PrimaryWindow>>().iter(world).next()
        .unwrap_or_else(|| world.spawn((Window { focused: true, ..default() }, PrimaryWindow)).id());
    let camera = world.spawn((Camera::default(), RenderTarget::Window(WindowRef::Entity(window)))).id();
    let root = world.spawn((Host::Animation, PanelState::default(), TimelineViewRoot, Node::default(),
        UiTargetCamera(camera), InheritedVisibility::VISIBLE, RelativeCursorPosition { cursor_over: true, normalized: Some(cursor) })).id();
    world.spawn((
        Host::Animation, Channels, TimelineViewInput::default(),
        ChildOf(root), InheritedVisibility::VISIBLE,
        // 夹具的可见行数与公共时间轴的真实行高保持一致，避免旧布局掩盖翻页和命中行为。
        ComputedNode { size: Vec2::new(400.0, (row.unwrap_or(0) + 1).max(2) as f32 * ROW_HEIGHT), inverse_scale_factor: 1.0, ..default() },
        RelativeCursorPosition { cursor_over: false, normalized: Some(Vec2::ZERO) },
    ));
    let lane = world.spawn((
        Host::Animation, Lane(row), TimelineLane, Node::default(), ChildOf(root), InheritedVisibility::VISIBLE,
        UiGlobalTransform::from_xy(200.0, ROW_HEIGHT * 0.5),
        ComputedNode { size: Vec2::new(400.0, ROW_HEIGHT), inverse_scale_factor: 1.0, ..default() },
        RelativeCursorPosition { cursor_over: true, normalized: Some(cursor) },
        UiInteraction::Hovered,
    )).id();
    world.insert_resource(UiStack { partition: vec![0..1], uinodes: vec![lane] });
    lane
}

/// 测试直接发送 Bevy 原始指针事件；捕获、排序、命中和松键沿公共输入系统执行。
fn pointer_event(app: &mut App, lane: Entity, action: PointerAction) {
    let world = app.world_mut();
    let window = world.query_filtered::<Entity, With<PrimaryWindow>>().single(world).unwrap();
    let cursor = world.get::<RelativeCursorPosition>(lane).unwrap().normalized.unwrap();
    let target = RenderTarget::Window(WindowRef::Entity(window)).normalize(Some(window)).unwrap();
    let position = (cursor + Vec2::splat(0.5)) * Vec2::new(400.0, ROW_HEIGHT);
    world.write_message(PointerInput::new(PointerId::Mouse, Location { target, position }, action));
}

pub fn move_pointer(app: &mut App, lane: Entity, at: Vec2) {
    app.world_mut().get_mut::<RelativeCursorPosition>(lane).unwrap().normalized = Some(at);
    pointer_event(app, lane, PointerAction::Move { delta: Vec2::ZERO });
}

pub fn pointer_button(app: &mut App, lane: Entity, down: bool) {
    let mut buttons = app.world_mut().resource_mut::<ButtonInput<MouseButton>>();
    let action = if down {
        buttons.press(MouseButton::Left);
        PointerAction::Press(PointerButton::Primary)
    } else {
        buttons.release(MouseButton::Left);
        PointerAction::Release(PointerButton::Primary)
    };
    pointer_event(app, lane, action);
}

pub fn set_track_hover(app: &mut App, lane: Entity, inside: bool) {
    let world = app.world_mut();
    let root = world.get::<ChildOf>(lane).unwrap().parent();
    for target in [root, lane] { world.get_mut::<RelativeCursorPosition>(target).unwrap().cursor_over = inside; }
}

pub fn action_button(world: &mut World, root: Entity, action: feathrise_editor_ui::animation_timeline::panel::Action) -> Entity {
    world.spawn((Host::Animation, feathrise_editor_ui::animation_timeline::panel::Button(action), ChildOf(root),
        Node::default(), Visibility::Inherited, UiInteraction::None, BackgroundColor::default(),
        feathrise_editor_ui::EditorButtonClick::default())).id()
}

pub fn install_ui(app: &mut App) {
    if !app.is_plugin_added::<TimelineDockInputPlugin>() { app.add_plugins(TimelineDockInputPlugin); }
    app.init_resource::<crate::timeline::InputBinding>()
        .add_systems(Update, crate::timeline::prepare.in_set(TimelineViewInputSet::Prepare))
        .add_systems(Update, crate::timeline::apply.in_set(TimelineViewInputSet::Apply))
        .add_systems(
        Update,
        (
            crate::scene::setup_numeric_inputs,
            crate::presentation::sync,
        )
            .chain(),
    );
}

/// 场景缩小夹具复用生产挂载与保存，不再自行拼接空操作。
pub fn operations() -> feathrise_editor_animation_model::assembly::AnimationOperations {
    crate::operations()
}
