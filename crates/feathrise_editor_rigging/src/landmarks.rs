//! 在共用视口投影关节点，在按下时冻结视平面，旋转视角后可修正深度。

use bevy::prelude::*;

use feathrise_editor_glb_model::rigging::Landmarks;
use feathrise_editor_ui::localization::EditorLocale;

use super::{
    context::Context,
    resources::RiggingState,
    types::*,
};
use feathrise_editor_ui::colors;
use feathrise_editor_scene_model::viewport::{ViewportPointer, ViewportPointerFrame};
use feathrise_editor_animation_model::{gizmo::handles::MoveCamera, skeleton::{SELECTED_COLOR, bone_color}};

fn plane_point(camera: MoveCamera, cursor: Vec2, anchor: Vec3, normal: Dir3) -> Option<Vec3> {
    let ray = camera.ray(cursor)?;
    let denominator = ray.direction.dot(*normal);
    if denominator.abs() < 1e-5 {
        return None;
    }
    let position = ray.get_point((anchor - ray.origin).dot(*normal) / denominator);
    position.is_finite().then_some(position)
}

fn local_position(drag: &LandmarkDrag, cursor: Vec2) -> Option<Vec3> {
    let anchor = drag.world_from_model.transform_point3(drag.before);
    let position = plane_point(drag.camera, cursor, anchor, drag.normal)?;
    let mut wanted = anchor + (position - drag.start);
    if let Some((snap, horizontal, vertical)) = drag.snap && wanted != anchor {
        // 只吸附冻结视平面的两轴，保持关节深度。镜像在吸附之后一起更新。
        let u = wanted.dot(horizontal);
        let v = wanted.dot(vertical);
        if let (Some(snapped_u), Some(snapped_v)) = (snap.axis(u, 0), snap.axis(v, 1)) {
            wanted += horizontal * (snapped_u - u) + vertical * (snapped_v - v);
        }
    }
    // 只把世界位移换回模型坐标，避免单击或拖回起始处造成浮点漂移。
    let local = drag.before + drag.world_from_model.inverse().transform_vector3(wanted - anchor);
    local.is_finite().then_some(local)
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

pub fn input(
    context: Context,
    mut state: ResMut<RiggingState>,
    input: feathrise_editor_ui::CanvasPointer,
    mut keys: Option<ResMut<ButtonInput<KeyCode>>>,
    settings: Option<Res<feathrise_editor_core::EditorSettings>>,
    pointer: ViewportPointer,
) {
    if state.mouse_owned { state.mouse_owned = false; }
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

    let mouse = &input.buttons;
    let escape = keys.as_ref().is_some_and(|keys| keys.just_pressed(KeyCode::Escape));
    if state.drag.is_none() {
        if !(enabled || manual) || !mouse.just_pressed(MouseButton::Left) || !input.primary_active()
            || escape || host.is_none_or(|host| !pointer.accepts(host))
            || context.mouse_guard.as_ref().is_some_and(|guard| guard.blocked()) { return; }
        let Some(frame) = canvas else { return; };
        let Some(start) = input.start(frame.hovered, frame.cursor) else { return; };
        state.drag = begin_drag(&mut state, frame, start, world_from_model, manual, keys.as_deref(), settings.as_deref());
        if !mouse.just_released(MouseButton::Left) { return; }
    }

    let Some(drag) = state.drag.take() else { return; };
    // 关节和人形标记使用同一冻结平面。失焦、换源或丢失按键时还原，不能把上一帧预览留在草稿里。
    state.mouse_owned = true;
    if escape && let Some(keys) = &mut keys { keys.clear_just_pressed(KeyCode::Escape); }
    let wanted = canvas.filter(|frame| !escape && input.primary_active() && pointer.focused()
        && drag.world_from_model == world_from_model && frame.camera == drag.camera)
        .and_then(|frame| input.position(frame.cursor))
        .and_then(|cursor| local_position(&drag, cursor));
    let mut wanted = wanted.filter(|_| if state.manual.is_some() { manual } else { enabled });
    if let Some(tool) = state.manual.as_mut() {
        tool.move_to(wanted.unwrap_or(drag.before));
        tool.dragged = wanted.is_some() && mouse.just_released(MouseButton::Left)
            && tool.point(drag.index).is_some_and(|p| !p.abs_diff_eq(drag.before, 1e-6));
    } else if let Some(draft) = state.session.as_mut().and_then(|session| session.draft.as_mut()) {
        if let (Some(point), Some(bounds)) = (&mut wanted, context.preview.model_bounds) {
            let padding = ((bounds.maximum - bounds.minimum).max_element() * 0.15).max(0.001);
            *point = point.clamp(bounds.minimum - Vec3::splat(padding), bounds.maximum + Vec3::splat(padding));
        }
        edit_markers(&mut draft.points, &drag, wanted.unwrap_or(drag.before));
    }
    if wanted.is_some() && mouse.pressed(MouseButton::Left) { state.drag = Some(drag); }
}

fn begin_drag(
    state: &mut RiggingState,
    frame: ViewportPointerFrame,
    cursor: Vec2,
    world_from_model: Mat4,
    manual: bool,
    keys: Option<&ButtonInput<KeyCode>>,
    settings: Option<&feathrise_editor_core::EditorSettings>,
) -> Option<LandmarkDrag> {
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
    let (index, before, _) = nearest?;
    if manual {
        let tool = state.manual.as_mut()?;
        let node = tool.node_at(index)?;
        let extend = tool.collections_open
            && keys.is_some_and(|keys| keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]));
        tool.pick_joint(index, extend);
        state.mouse_owned = true;
        // 集合页只改选区，Shift 切换成员。其他页的锁定关节仍可查看，但不进入静置姿态拖动。
        if tool.collections_open || tool.source.upgrade()?.bone_locked(node) { return None; }
    }
    let center = camera.ray(Vec2::ZERO)?;
    let anchor = world_from_model.transform_point3(before);
    if !world_from_model.inverse().is_finite() { return None; }
    let start = plane_point(camera, cursor, anchor, center.direction)?;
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
    if !manual && let Some(draft) = state
        .session
        .as_mut()
        .and_then(|session| session.draft.as_mut())
    {
        draft.selected = Some(index);
    }
    state.mouse_owned = true;
    // 中央和侧栏是同一模型画布，拖动都读取当前画布工具栏的吸附设置。
    let (_, rotation, _) = frame.transform.to_scale_rotation_translation();
    let (horizontal, vertical) = if center.direction.y.abs() > 0.999_999 {
        (Vec3::X, Vec3::Z) // 顶视和水平世界网格使用同一组轴。
    } else {
        (rotation * Vec3::X, rotation * Vec3::Y)
    };
    let control = keys.is_some_and(|keys| keys.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]));
    let snap = feathrise_editor_core::EditorSettings::snapping(settings)
        .translation_snap(control, [anchor.dot(horizontal), anchor.dot(vertical), 0.0]);
    let snap = snap.active().then_some((snap, horizontal, vertical));
    Some(LandmarkDrag { index, before, world_from_model, start, normal: center.direction, camera, snap, mirror })
}

pub(super) fn present(
    context: Context,
    state: Res<RiggingState>,
    locale: Option<Res<EditorLocale>>,
    mut views: ParamSet<(
        ViewportPointer,
        Query<(&RigLandmarkDot, &mut Node, &mut BackgroundColor, &mut BorderColor)>,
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
    let document = manual.and_then(|tool| tool.source.upgrade());
    for (dot, mut node, mut color, mut border) in &mut views.p1() {
        // 隐藏的手动关节不能回退到同槽的人形标记。世界摆放只影响投影。
        let local = match manual {
            Some(tool) => tool.point(dot.0),
            None => view.and_then(|(draft, _)| draft.points.get(LANDMARKS[dot.0].0)).copied().map(Vec3::from_array),
        };
        let position = local.and_then(|local| camera?.project(world_from_model.transform_point3(local)))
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
        let joint = manual.and_then(|tool| tool.node_at(dot.0));
        let selected = manual.zip(joint).is_some_and(|(tool, node)| tool.selected_nodes().binary_search(&node).is_ok());
        let active = match manual {
            Some(tool) => selected && tool.selected() == dot.0,
            None => view.is_some_and(|(draft, _)| draft.selected == Some(dot.0)),
        };
        if active { selected_position = Some((dot.0, position)); }
        let fallback = if active { Color::WHITE }
            else if manual.is_some() || (3..10).contains(&dot.0) { Color::srgb(0.25, 0.82, 0.92) }
            else if dot.0 >= 10 { Color::srgb(0.99, 0.53, 0.24) }
            else { colors::TEXT_ACCENT };
        // 保留集合填色；主选白圈，其他已选关节青圈。取消最后一项后不显示主选和名称。
        let shade = joint.map_or(fallback, |node| bone_color(document.as_deref(), node, fallback));
        color.set_if_neq(BackgroundColor(shade));
        let width = UiRect::all(px(if selected { 2 } else { 1 }));
        if node.border != width { node.border = width; }
        border.set_if_neq(BorderColor::all(if !selected { colors::PANEL_BG_STRONG }
            else if active { Color::WHITE } else { SELECTED_COLOR }));
    }
    // 整个画布只挂一个名称，复用主选点的投影。靠右时翻到左侧，避免名称越过画布边缘。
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
    fn bone_collection_manual_markers_respect_shift_lock_visibility_and_active_page() {
        use feathrise_editor_animation_model::data::{AnimationDocument, BoneCollectionEdit::{Add, Create, SetLocked, SetVisible}};
        use feathrise_editor_glb_model::rigging::manual::Tool;
        use std::{path::Path, sync::Arc};

        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../feathrise_editor_animation/tests/fixtures/animation_preview/skinned_rig.glb");
        let original = Arc::new(AnimationDocument::load(&path).unwrap());
        let transform = GlobalTransform::from(Transform::from_xyz(0., 0., 5.));
        let camera = MoveCamera::from_projection(&Projection::default(), &transform, Vec2::splat(800.), 1.).unwrap();
        let frame = ViewportPointerFrame { camera_entity: Entity::PLACEHOLDER, camera, transform,
            cursor: None, cursor_over: true, hovered: true };
        let mut tool = Tool::default();
        tool.select(0, &original);
        let cursors = [0, 1, 2].map(|node|
            camera.project(tool.point(original.joint_slot(node).unwrap()).unwrap()).unwrap());
        let doc = Arc::new(original.edit_structure(|draft| {
            for (index, (name, node)) in [("Upper", 1), ("Lower", 2)].into_iter().enumerate() {
                draft.edit_bone_collection(Create { name: name.into(), color: [35, 140, 90] })?;
                draft.edit_bone_collection(Add { index, nodes: Arc::from([node]) })?;
            }
            draft.edit_bone_collection(SetLocked { index: 0, locked: true })?;
            draft.edit_bone_collection(SetVisible { index: 1, visible: false }).map(drop)
        }).unwrap());
        tool.select(0, &doc);
        let mut state = RiggingState::default();
        state.manual = Some(tool);
        let click = |state: &mut RiggingState, node: usize, extend: bool| {
            state.mouse_owned = false;
            let mut keys = ButtonInput::default();
            if extend { keys.press(KeyCode::ShiftLeft); }
            begin_drag(state, frame, cursors[node], Mat4::IDENTITY, true, Some(&keys), None)
        };
        assert!(click(&mut state, 1, false).is_none() && state.mouse_owned);
        assert_eq!(state.manual.as_ref().unwrap().selected_nodes(), &[1]);
        assert!(click(&mut state, 2, false).is_none() && !state.mouse_owned);
        state.manual.as_mut().unwrap().collections_open = true;
        assert!(click(&mut state, 0, true).is_none() && state.mouse_owned);
        assert_eq!(state.manual.as_ref().unwrap().selected_nodes(), &[0, 1]);
        assert!(click(&mut state, 1, true).is_none());
        assert!(click(&mut state, 0, true).is_none());
        assert!(state.manual.as_ref().unwrap().selected_nodes().is_empty());
        assert!(click(&mut state, 0, false).is_none() && state.mouse_owned);
        state.manual.as_mut().unwrap().collections_open = false;
        assert!(click(&mut state, 0, true).is_some());
        assert_eq!(state.manual.as_ref().unwrap().selected_nodes(), &[0]);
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
        assert_eq!(local_position(&drag, cursor), Some(initial));
        let next = cursor + Vec2::new(0.04, -0.025);
        let world = world_from_model.transform_point3(local_position(&drag, next).unwrap());
        assert!(camera.project(world).unwrap().abs_diff_eq(next, 0.0001));
        assert!((world - anchor).dot(*normal).abs() < 0.0001);
    }
}
