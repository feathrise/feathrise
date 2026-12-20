//! 三角面转四边面的预览参数，滑动只更新编辑意图，确认与取消走同一工具栏。

use super::*;
use bevy::ui_widgets::{SliderValue, ValueChange};
pub(crate) use feathrise_editor_mesh_model::toolbar::AngleTrack;
use feathrise_editor_mesh_model::toolbar::AngleThumb;

pub(in crate::viewport::modes) fn install(app: &mut App) {
    app.add_observer(change_angle)
        .add_systems(Update, sync_angle.in_set(crate::SceneEditorSystemSet::Presentation));
}

#[cfg(test)]
pub(crate) fn quick_angle_drag(app: &mut App) -> Option<MeshEditAction> {
    use bevy::{camera::NormalizedRenderTarget, picking::{backend::HitData,
        events::{Pointer, PointerDrag, PointerDragStart, PointerPress}, hover::PointerCaptureMap,
        pointer::{Location, PointerButton, PointerId}}};
    app.init_resource::<PointerCaptureMap>().init_resource::<UiScale>();
    install(app);
    let world = app.world_mut();
    let entity = world.spawn((AngleTrack, Node::default(), InheritedVisibility::VISIBLE,
        ComputedNode { size: Vec2::new(400., 12.), ..default() }, SliderValue(15. / 180.))).id();
    let pointer = |position| Pointer::new(PointerId::Mouse, Location {
        target: NormalizedRenderTarget::None { width: 400, height: 12 }, position,
    });
    let hit = HitData::new(entity, 0., None, None);
    let button = PointerButton::Primary;
    // 一批输入：点中轨道正中后向右移动一个物理像素，取整后仍应为 90°。
    world.commands().trigger(PointerPress { entity, pointer: pointer(Vec2::ZERO), button, hit: hit.clone(), count: 1 });
    world.commands().trigger(PointerDragStart { entity, pointer: pointer(Vec2::X), button, hit });
    world.commands().trigger(PointerDrag { entity, pointer: pointer(Vec2::X), button, delta: Vec2::X, distance: Vec2::X });
    world.flush();
    world.resource_mut::<MeshEditState>().request.take()
}

fn change_angle(event: On<ValueChange<f32>>, tracks: Query<&InheritedVisibility, With<AngleTrack>>,
    owners: Query<(Option<&ChildOf>, Option<&ViewportHost>, Option<&ViewportCanvas>)>,
    mut state: ResMut<MeshEditState>, commands: Commands) {
    let Ok(visible) = tracks.get(event.source) else { return; };
    // 工作台会把已有工具栏交给新标签，须从当前父链核验画布归属，不能缓存创建时的宿主。
    if !visible.get() || state.viewport_host() != super::super::ui::control_host(event.source, &owners)
        || state.quad_preview().is_none() { return; }
    // 拖动事件可合并，已经按下的取消和确认不能被同一帧的末次滑动覆盖。
    if matches!(state.request, None | Some(MeshEditAction::JoinAngle(_))) {
        state.request = Some(MeshEditAction::JoinAngle((event.value.clamp(0., 1.) * 180.).round() as u8));
        // 同帧按下轨道再移动时，DragStart 立即读取 SliderValue 作为起点，不能等到呈现阶段。
        bevy::ui_widgets::slider_self_update(event, commands);
    }
}

fn sync_angle(mut commands: Commands, state: Option<Res<MeshEditState>>,
    mut tracks: Query<(Entity, &SliderValue, &mut Node), (With<AngleTrack>, Without<AngleThumb>)>,
    mut thumbs: Query<(&mut Node, &mut UiTransform), With<AngleThumb>>) {
    let Some(preview) = state.and_then(|s| s.quad_preview()) else { return; };
    let value = f32::from(preview.degrees) / 180.;
    for (entity, old, mut node) in &mut tracks {
        if node.width != percent(100) { node.width = percent(100); }
        if old.0 != value { commands.entity(entity).insert(SliderValue(value)); }
    }
    for (mut node, mut transform) in &mut thumbs {
        let fraction = value * 100.;
        if node.left != percent(fraction) {
            node.left = percent(fraction);
            transform.translation.x = percent(-fraction);
        }
    }
}
