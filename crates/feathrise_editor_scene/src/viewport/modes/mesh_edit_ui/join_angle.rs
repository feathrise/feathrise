//! 三角面转四边面的预览参数，滑动只更新编辑意图，确认与取消走同一工具栏。

use super::*;
use bevy::ui_widgets::{Slider, SliderPrecision, SliderStep, SliderThumb, SliderValue, TrackClick, ValueChange};
use feathrise_editor_ui::{SliderVisual, spawn_slider_with_visual};

#[derive(Component)]
#[require(Slider { track_click: TrackClick::Snap, ..default() }, SliderStep(1. / 180.), SliderPrecision(4))]
pub(crate) struct AngleTrack;

#[derive(Component)]
#[require(SliderThumb)]
struct AngleThumb;

pub(in crate::viewport::modes) fn install(app: &mut App) {
    app.add_observer(change_angle)
        .add_systems(Update, sync_angle.in_set(crate::SceneEditorSystemSet::Presentation));
}

pub(super) fn spawn(parent: &mut ChildSpawnerCommands, font: &Handle<Font>) {
    let style = TextFont { font: font.clone().into(), font_size: 12.0.into(), ..default() };
    parent.spawn((
        MeshEditInfo::JoinControls,
        Node { display: Display::None, width: percent(100), align_items: AlignItems::Center, flex_wrap: FlexWrap::Wrap,
            column_gap: px(6), row_gap: px(4), padding: UiRect::all(px(5)), ..default() },
    )).with_children(|panel| {
        panel.spawn((editor_label("三角面转四边面"), style.clone(), TextColor(colors::TEXT_ACCENT), Pickable::IGNORE));
        panel.spawn((editor_label("最大面夹角"), style.clone(), TextColor(colors::TEXT_MUTED), Pickable::IGNORE));
        panel.spawn((MeshEditInfo::JoinDegrees, Text::default(), style.clone(), TextColor(colors::TEXT_VALUE),
            Node { width: px(34), ..default() }, Pickable::IGNORE));
        panel.spawn(Node { max_width: percent(100), flex_basis: px(140), flex_grow: 1.,
            margin: UiRect::top(px(6)), ..default() }).with_children(|track| {
            spawn_slider_with_visual(track, AngleTrack, AngleThumb, font.clone(), 0., &[],
                SliderVisual { track_width: 190., track_height: 8., thumb_width: 10., thumb_height: 16., ..default() });
        });
        panel.spawn((MeshEditInfo::JoinCounts, Text::default(), style, TextColor(colors::TEXT_PRIMARY),
            Node { width: percent(100), ..default() }, Pickable::IGNORE));
    });
}

fn change_angle(event: On<ValueChange<f32>>, tracks: Query<&InheritedVisibility, With<AngleTrack>>,
    owners: Query<(Option<&ChildOf>, Option<&ViewportHost>, Option<&ViewportCanvas>)>,
    mut state: ResMut<MeshEditState>) {
    let Ok(visible) = tracks.get(event.source) else { return; };
    // 工作台会把已有工具栏交给新标签，须从当前父链核验画布归属，不能缓存创建时的宿主。
    if !visible.get() || state.viewport_host() != super::super::ui::control_host(event.source, &owners)
        || state.quad_preview().is_none() { return; }
    // 拖动事件可合并，已经按下的取消和确认不能被同一帧的末次滑动覆盖。
    if matches!(state.request, None | Some(MeshEditAction::JoinAngle(_))) {
        state.request = Some(MeshEditAction::JoinAngle((event.value.clamp(0., 1.) * 180.).round() as u8));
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
