//! 在共用视口投影关节点，在按下时冻结视平面，旋转视角后可修正深度。

use bevy::prelude::*;

use feathrise_editor_glb_model::rigging::Landmarks;
use feathrise_editor_ui::localization::EditorLocale;

use super::{
    context::Context,
    resources::RiggingState,
    types::*,
};
use crate::{
    ui::theme as colors,
    viewport::{context::ViewportPointer, placement_move::MoveCamera},
};

fn plane_point(camera: MoveCamera, cursor: Vec2, anchor: Vec3, normal: Dir3) -> Option<Vec3> {
    let ray = camera.ray(cursor)?;
    let denominator = ray.direction.dot(*normal);
    if denominator.abs() < 1e-5 {
        return None;
    }
    let position = ray.get_point((anchor - ray.origin).dot(*normal) / denominator);
    position.is_finite().then_some(position)
}

impl LandmarkDrag {
    fn local_position(&self, cursor: Vec2) -> Option<Vec3> {
        let anchor = self.world_from_model.transform_point3(self.before);
        let position = plane_point(self.camera, cursor, anchor, self.normal)?;
        let mut wanted = anchor + (position - self.start);
        if let Some((snap, horizontal, vertical)) = self.snap && wanted != anchor {
            // 只吸附冻结视平面的两轴，保持关节深度。镜像在吸附之后一起更新。
            let u = wanted.dot(horizontal);
            let v = wanted.dot(vertical);
            if let (Some(snapped_u), Some(snapped_v)) = (snap.axis(u, 0), snap.axis(v, 1)) {
                wanted += horizontal * (snapped_u - u) + vertical * (snapped_v - v);
            }
        }
        // 只把世界位移换回模型坐标，避免单击或拖回起始处造成浮点漂移。
        let local = self.before + self.world_from_model.inverse().transform_vector3(wanted - anchor);
        local.is_finite().then_some(local)
    }
}

fn opposite(index: usize) -> Option<usize> {
    // 两侧七组点按同一顺序登记，头、颈、骨盆没有镜像配对。
    match index {
        3..=9 => Some(index + 7),
        10..=16 => Some(index - 7),
        _ => None,
    }
}

fn edit_markers(points: &mut Landmarks, drag: &LandmarkDrag, wanted: Vec3) {
    if let Some(point) = points.get_mut(LANDMARKS[drag.index].0) {
        *point = wanted.to_array();
    }
    if let Some(mirror) = &drag.mirror
        && let Some(point) = points.get_mut(LANDMARKS[mirror.index].0)
    {
        // 单击、回到起点和取消都保留原估计，真实位移才按冻结的人体中线镜像。
        *point = if wanted == drag.before { mirror.before } else { mirror.frame.reflect(wanted) }.to_array();
    }
}

pub(super) fn input(
    context: Context,
    mut state: ResMut<RiggingState>,
    mouse: Res<ButtonInput<MouseButton>>,
    mut keys: Option<ResMut<ButtonInput<KeyCode>>>,
    settings: Option<Res<feathrise_editor_core::EditorSettings>>,
    pointer: ViewportPointer,
) {
    if state.mouse_owned {
        state.mouse_owned = false;
    }
    let source = context.candidate();
    let enabled = state.panel_open && context.central()
        && state.work.is_none()
        && context.can_input()
        && state
            .session
            .as_ref()
            .is_some_and(|session| source.is_some_and(|source| session.matches(source)));
    let host = pointer.document_host();
    let canvas = host.and_then(|host| pointer.frame(host));
    let world_from_model = context.world_from_model();
    let manual = state.manual_active(&context.preview)
        && context.rigging_sidebar_shown() && context.can_input();

    if state.drag.is_some() {
        let drag = state.drag.take().expect("已核对关节点拖动存在");
        // 鼠标拖出或换源后，释放帧仍归原手势，不能落进场景放置或相机操作。
        state.mouse_owned = true;
        let escape = keys
            .as_ref()
            .is_some_and(|keys| keys.just_pressed(KeyCode::Escape));
        if escape && let Some(keys) = &mut keys {
            keys.clear_just_pressed(KeyCode::Escape);
        }
        if let Some(tool) = state.manual.as_mut() {
            if escape || !manual || drag.world_from_model != world_from_model
                || canvas.is_none_or(|frame| frame.camera.size != drag.camera.size) {
                tool.move_to(drag.before);
            } else {
                if let Some(position) = canvas.and_then(|frame| frame.cursor).and_then(|cursor| drag.local_position(cursor)) {
                    tool.move_to(position);
                }
                if mouse.pressed(MouseButton::Left) { state.drag = Some(drag); }
                else { tool.dragged = tool.point(drag.index).is_some_and(|p| !p.abs_diff_eq(drag.before, 1e-6)); }
            }
            return;
        }
        let Some(draft) = state
            .session
            .as_mut()
            .and_then(|session| session.draft.as_mut())
        else {
            return;
        };
        if escape || !enabled || drag.world_from_model != world_from_model
            || canvas.is_none_or(|frame| frame.camera.size != drag.camera.size)
        {
            edit_markers(&mut draft.points, &drag, drag.before);
            return;
        }
        if let Some(frame) = canvas
            && let Some(cursor) = frame.cursor
            && let Some(mut wanted) = drag.local_position(cursor)
        {
            if let Some(bounds) = context.preview.model_bounds {
                let padding = ((bounds.maximum - bounds.minimum).max_element() * 0.15).max(0.001);
                wanted = wanted.clamp(
                    bounds.minimum - Vec3::splat(padding),
                    bounds.maximum + Vec3::splat(padding),
                );
            }
            edit_markers(&mut draft.points, &drag, wanted);
        }
        if mouse.pressed(MouseButton::Left) {
            state.drag = Some(drag);
        }
        return;
    }

    if !(enabled || manual)
        || host.is_none_or(|host| !pointer.accepts(host))
        || context
            .mouse_guard
            .as_ref()
            .is_some_and(|guard| guard.blocked())
        || !mouse.just_pressed(MouseButton::Left)
        || [MouseButton::Right, MouseButton::Middle]
            .into_iter()
            .any(|button| mouse.pressed(button) || mouse.just_released(button))
    {
        return;
    }
    let Some(frame) = canvas else {
        return;
    };
    if !frame.hovered {
        return;
    }
    let Some(cursor) = frame.cursor else { return };
    let camera = frame.camera;
    let draft = state
        .session
        .as_ref()
        .and_then(|session| session.draft.as_ref());
    let nearest = LANDMARKS
        .iter()
        .enumerate()
        .filter_map(|(index, (key, _))| {
            let local = if manual { state.manual.as_ref()?.point(index)? }
                else { Vec3::from_array(*draft?.points.get(*key)?) };
            let point = camera.project(world_from_model.transform_point3(local))?;
            let pixels = (point - cursor) * camera.size * camera.inverse_scale;
            (pixels.length_squared() <= 100.0).then_some((index, local, pixels.length_squared()))
        })
        .min_by(|a, b| a.2.total_cmp(&b.2));
    let (Some((index, before, _)), Some(center)) = (nearest, camera.ray(Vec2::ZERO)) else {
        return;
    };
    let anchor = world_from_model.transform_point3(before);
    if !world_from_model.inverse().is_finite() { return; }
    let Some(start) = plane_point(camera, cursor, anchor, center.direction) else {
        return;
    };
    let mirror = if state.independent_markers || manual {
        None
    } else {
        opposite(index).zip(draft.and_then(|draft| draft.frame)).and_then(|(index, frame)| {
            Some(MirrorDrag {
                index,
                before: Vec3::from_array(*draft?.points.get(LANDMARKS[index].0)?),
                frame,
            })
        })
    };
    if let Some(draft) = state
        .session
        .as_mut()
        .and_then(|session| session.draft.as_mut())
    {
        draft.selected = Some(index);
    }
    state.mouse_owned = true;
    if let Some(tool) = state.manual.as_mut() { tool.pick(index); }
    if mouse.pressed(MouseButton::Left) {
        // 中央和侧栏是同一模型画布，拖动都读取当前画布工具栏的吸附设置。
        let (_, rotation, _) = frame.transform.to_scale_rotation_translation();
        let (horizontal, vertical) = if center.direction.y.abs() > 0.999_999 {
            (Vec3::X, Vec3::Z) // 顶视和水平世界网格使用同一组轴。
        } else {
            (rotation * Vec3::X, rotation * Vec3::Y)
        };
        let control = keys.as_ref().is_some_and(|keys| {
            keys.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight])
        });
        let snap = feathrise_editor_core::EditorSettings::snapping(settings.as_deref()).translation_snap(
            control,
            [anchor.dot(horizontal), anchor.dot(vertical), 0.0],
        );
        let snap = snap.active().then_some((snap, horizontal, vertical));
        state.drag = Some(LandmarkDrag {
            index,
            before,
            world_from_model,
            start,
            normal: center.direction,
            camera,
            snap,
            mirror,
        });
    }
}

pub(super) fn present(
    context: Context,
    state: Res<RiggingState>,
    locale: Option<Res<EditorLocale>>,
    mut views: ParamSet<(
        ViewportPointer,
        Query<(&RigLandmarkDot, &mut Node, &mut BackgroundColor)>,
        Query<(&mut Node, &mut Text), With<RigLandmarkCaption>>,
    )>,
) {
    // 先读取公共视口，再写标记布局；两者都访问 Node，必须依次借用。
    let camera = {
        let pointer = views.p0();
        pointer.document_host().and_then(|host| pointer.current_frame(host)).map(|frame| frame.camera)
    };
    let world_from_model = context.world_from_model();
    let view = (|| {
        if !context.central() { return None; }
        let source = context.candidate()?;
        let session = state
            .session
            .as_ref()
            .filter(|session| state.panel_open && session.matches(source))?;
        let draft = session.draft.as_ref()?;
        Some((draft, camera?))
    })();
    let mut selected_position = None;
    let manual = state.manual.as_ref().filter(|tool| context.rigging_sidebar_shown() && tool.matches(&context.preview));
    for (dot, mut node, mut color) in &mut views.p1() {
        // 关节点始终按原件存储，世界摆放只影响投影。
        let position = manual.and_then(|tool| tool.point(dot.0))
            .or_else(|| Some(Vec3::from_array(*view?.0.points.get(LANDMARKS[dot.0].0)?)))
            .and_then(|local| camera?.project(world_from_model.transform_point3(local)))
            .filter(|position| position.abs().max_element() <= 0.5);
        let display = if position.is_some() {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != display {
            node.display = display;
        }
        let Some(position) = position else {
            continue;
        };
        let position = (position + Vec2::splat(0.5)) * 100.0;
        let (left, top) = (percent(position.x), percent(position.y));
        if node.left != left || node.top != top {
            node.left = left;
            node.top = top;
        }
        let selected = manual.is_some_and(|tool| tool.selected() == dot.0)
            || view.is_some_and(|(draft, _)| draft.selected == Some(dot.0));
        let shade = if selected {
            selected_position = Some((dot.0, position));
            Color::WHITE
        } else if manual.is_some() || (3..10).contains(&dot.0) {
            Color::srgb(0.25, 0.82, 0.92)
        } else if dot.0 >= 10 {
            Color::srgb(0.99, 0.53, 0.24)
        } else {
            colors::TEXT_ACCENT
        };
        if color.0 != shade {
            color.0 = shade;
        }
    }
    // 整个画布只挂一个名称，复用白点的投影。靠右时翻到左侧，避免名称越过画布边缘。
    for (mut node, mut text) in &mut views.p2() {
        let (Some((index, position)), Some(camera)) = (selected_position, camera) else {
            if node.display != Display::None { node.display = Display::None; }
            continue;
        };
        let joint = manual.and_then(|tool| tool.name());
        let name = joint.as_deref().unwrap_or_else(|| locale.as_deref().copied().unwrap_or_default().text(LANDMARKS[index].1));
        if text.as_str() != name { **text = name.to_owned(); }
        let (left, right, margin) = if position.x > 64.0 {
            (Val::Auto, percent(100.0 - position.x), UiRect::right(px(13)))
        } else {
            (percent(position.x), Val::Auto, UiRect::left(px(13)))
        };
        let height = camera.size.y * camera.inverse_scale;
        let top = px((position.y * height / 100.0 - 12.0).clamp(0.0, (height - 24.0).max(0.0)));
        if node.display != Display::Flex || node.left != left || node.top != top || node.right != right {
            node.display = Display::Flex;
            node.left = left;
            node.right = right;
            node.top = top;
            node.margin = margin;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::system::{IntoSystem, System};

    #[test]
    fn landmark_presentation_initializes_with_shared_viewport_queries() {
        let mut world = World::new();
        let mut system = IntoSystem::into_system(present);
        system.initialize(&mut world); // 锁定真实系统参数；Node 重叠时 Bevy 在此报告 B0001。
    }

    #[test]
    fn rig_marker_pick_and_drag_share_the_visible_camera_plane() {
        let projection = Projection::Perspective(PerspectiveProjection::default());
        let transform =
            GlobalTransform::from(Transform::from_xyz(3.0, 2.0, 4.0).looking_at(Vec3::Y, Vec3::Y));
        let camera =
            MoveCamera::from_projection(&projection, &transform, Vec2::new(960.0, 640.0), 0.75)
                .unwrap();
        let initial = Vec3::new(0.4, 1.25, -0.05);
        let cursor = camera.project(initial).unwrap();
        let normal = camera.ray(Vec2::ZERO).unwrap().direction;
        let same = plane_point(camera, cursor, initial, normal).unwrap();
        assert!(same.abs_diff_eq(initial, 0.0001));

        let next_cursor = cursor + Vec2::new(0.04, -0.025);
        let moved = plane_point(camera, next_cursor, initial, normal).unwrap();
        assert!((moved - initial).dot(*normal).abs() < 0.0001);
        assert!(
            camera
                .project(moved)
                .unwrap()
                .abs_diff_eq(next_cursor, 0.0001)
        );
        // 平移、转向、非均匀缩放后的摆放仍投到同一像素，写回关节时不带入场景变换。
        let world_from_model = Mat4::from_scale_rotation_translation(Vec3::new(0.7, 1.3, 2.0),
            Quat::from_rotation_y(0.6), Vec3::new(0.2, 0.0, -0.8));
        let anchor = world_from_model.transform_point3(initial);
        let cursor = camera.project(anchor).unwrap();
        let drag = LandmarkDrag { index: 0, camera, normal, world_from_model, before: initial,
            start: plane_point(camera, cursor, anchor, normal).unwrap(), mirror: None, snap: None };
        assert_eq!(drag.local_position(cursor), Some(initial));
        let next = cursor + Vec2::new(0.04, -0.025);
        let world = world_from_model.transform_point3(drag.local_position(next).unwrap());
        assert!(camera.project(world).unwrap().abs_diff_eq(next, 0.0001));
        assert!((world - anchor).dot(*normal).abs() < 0.0001);
    }
}
