//! 拖动在当前时间轴上预览位置，释放时按原始标记身份提交一笔公共文档编辑。
use super::{view::MarkerWidget, *};
use bevy::{
    input_focus::InputFocus,
    ui::{ComputedStackIndex, RelativeCursorPosition},
    window::PrimaryWindow,
};
use feathrise_editor_ui::{EditorButtonClick, UiInteraction};

pub(super) struct Gesture {
    key: Identity,
    marker: Entity,
    lane: Lane,
    index: usize,
    item: Item,
    row: Entity,
    pointer_start: f32,
    original: f32,
    length: f32,
}

pub(super) struct Preview {
    marker: Entity,
    pub(super) original: f32,
    pub(super) time: f32,
    pub(super) field: String,
}

pub(super) fn drag(
    mut studio: ResMut<Studio>,
    mut docs: ResMut<DocumentState>,
    editor: Res<SceneEditorState>,
    workspace: Res<VegetationPresetEditorState>,
    mut sidebar: ResMut<SceneEditorSidebarState>,
    mut focus: ResMut<InputFocus>,
    mouse: Res<ButtonInput<MouseButton>>,
    keyboard: Res<ButtonInput<KeyCode>>,
    windows: Query<&Window, With<PrimaryWindow>>,
    mut markers: Query<(
        Entity,
        &MarkerWidget,
        &ChildOf,
        &UiInteraction,
        Option<&ComputedStackIndex>,
        &mut EditorButtonClick,
    )>,
    rows: Query<(&RelativeCursorPosition, &ComputedNode, &InheritedVisibility), With<view::LaneWidget>>,
    mut gesture: Local<Option<Gesture>>,
) {
    let pressed = mouse.just_pressed(MouseButton::Left);
    if !pressed && gesture.is_none() {
        return;
    }
    let key = active(&docs).filter(|key| {
        docs.cinematic_in_scene(&editor, workspace.active_tab)
            && studio.key.as_ref() == Some(key)
            && studio.job.is_none()
            && !studio.pending_text
            && !studio.has_form_edits()
            && !keyboard.just_pressed(KeyCode::Escape)
            && windows.iter().all(|window| window.focused)
    });
    let key = key.filter(|key| gesture.as_ref().is_none_or(|g| &g.key == key));
    let duration = studio.timeline.as_ref().map(|timeline| timeline.film.duration);
    let Some((key, duration)) = key.zip(duration) else {
        if gesture.take().is_some() {
            studio.cancel_drag();
        }
        return;
    };
    if pressed {
        studio.cancel_drag();
        *gesture = markers
            .iter()
            .filter(|(_, w, _, interaction, _, _)| {
                w.index != usize::MAX && **interaction == UiInteraction::Pressed
            })
            .max_by_key(|(_, _, _, _, stack, _)| stack.map_or(0, |stack| stack.0))
            .and_then(|(marker, widget, parent, ..)| {
                let row = parent.parent();
                let (pos, _, _) = rows.get(row).ok()?;
                let m = studio.timeline.as_ref()?.lanes[widget.lane.index()].get(widget.index)?;
                Some(Gesture {
                    key,
                    marker,
                    lane: widget.lane,
                    index: widget.index,
                    item: m.item,
                    row,
                    pointer_start: pos.normalized?.x,
                    original: m.at,
                    length: m.end - m.at,
                })
            });
    }
    let Some(g) = gesture.take() else { return };
    let held = mouse.pressed(MouseButton::Left);
    let released = !held && mouse.just_released(MouseButton::Left);
    let pointer = rows.get(g.row).ok().and_then(|(pos, node, visible)| {
        let x = pos.normalized?.x;
        (visible.get() && !node.is_empty() && x.is_finite()).then_some((x, node.size().x))
    });
    let Some((pointer, width)) = pointer.filter(|_| held || released) else {
        studio.cancel_drag();
        return;
    };
    let Ok((_, widget, parent, _, _, mut click)) = markers.get_mut(g.marker) else {
        studio.cancel_drag();
        return;
    };
    if parent.parent() != g.row || widget.lane != g.lane || widget.index != g.index {
        studio.cancel_drag();
        return;
    }
    let delta = pointer - g.pointer_start;
    let time = (g.original + delta * duration).clamp(0., (duration - g.length).max(0.));

    if studio.drag_preview.is_none() && delta.abs() * width >= 3. {
        // 越过拖动阈值后注销该次普通点击，松手只交给拖动提交处理。
        click.invalidate();
        sidebar.reveal_cinematic_properties();
        focus.clear();
        studio.select(g.lane, Some(g.item));
        studio.draft.selected_marker = g.index;
        studio.drag_preview = Some(Preview {
            marker: g.marker,
            original: g.original,
            time,
            field: time.to_string(),
        });
        studio.seek(time);
    } else if let Some(preview) = &mut studio.drag_preview
        && preview.time != time
    {
        preview.time = time;
        preview.field = time.to_string();
        studio.seek(time);
    }

    if held {
        *gesture = Some(g);
    } else if studio.drag_preview.is_some() {
        if time == g.original {
            studio.cancel_drag();
        } else {
            // 后台校验和排序完成前保留试拖画面。成功随文档和历史一起发布，失败恢复原位置。
            match start(&mut studio, &docs, Some(Edit::Move { item: g.item, time })) {
                Ok(()) => studio.protect_form(&mut docs),
                Err(error) => {
                    studio.cancel_drag();
                    studio.notice = error;
                }
            }
        }
    }
}

pub(super) fn display(
    studio: Res<Studio>,
    mut markers: Query<(&MarkerWidget, &mut Node)>,
    mut painted: Local<Option<Entity>>,
) {
    let Some(timeline) = &studio.timeline else {
        *painted = None;
        return;
    };
    let preview = studio.drag_preview.as_ref();
    let target = preview.map(|preview| preview.marker);
    if target.is_none() && painted.is_none() {
        return;
    }
    let duration = timeline.film.duration;
    if let Some(previous) = *painted
        && Some(previous) != target
        && let Ok((widget, mut node)) = markers.get_mut(previous)
        && let Some(marker) = timeline.lanes[widget.lane.index()].get(widget.index)
    {
        let left = view::marker_left(marker.at, duration);
        if node.left != left { node.left = left; }
    }
    if let Some(preview) = preview
        && let Ok((_, mut node)) = markers.get_mut(preview.marker)
    {
        let left = view::marker_left(preview.time, duration);
        if node.left != left { node.left = left; }
    }
    *painted = target;
}
