//! 空气墙是对象变换的作者数据适配。手柄命中、投影、吸附和鼠标捕获由公共变换提供。

use super::{
    input::MoveInputContext,
    math::{MoveCamera, MoveSample, handle_point},
    rotation::rotation_yaw,
    scale::scale_values,
    types::MoveHandle,
};
use crate::{
    authoring::{EditorAuthoringSession, boundary::{self, BoundaryPose}},
    resources::{SceneEditorState, SceneEditorViewportState},
    viewport::{LayerCandidateState, modes::ViewportMode},
};
use bevy::{prelude::*, ui::RelativeCursorPosition};
use feathrise_editor_core::{EditorSnapSettings, EditorTranslationSnap};
use feathrise_scene_content::{SceneBoundaryPath, SceneId};

pub(super) struct Target<'a> {
    pub index: usize,
    pub path: &'a SceneBoundaryPath,
    scene: &'a SceneId,
}

impl<'a> Target<'a> {
    pub(super) fn selected(editor: &SceneEditorState, session: &'a EditorAuthoringSession,
        selection: &LayerCandidateState, view: &SceneEditorViewportState) -> Option<Self> {
        let (index, path) = boundary::confirmed_path(editor, session, selection)?;
        let scene = &session.draft.as_ref()?.scene_id;
        (view.framed_scene_id.as_ref() == Some(scene) && path.visible && (path.surface.is_some() || path.points.len() >= 2))
            .then_some(Self { index, path, scene })
    }

    pub(super) fn yaw(&self) -> f32 {
        self.path.surface.as_ref().map_or(0.0, |surface| surface.yaw_degrees)
    }

    pub(super) fn scale_basis(&self) -> Mat3 {
        Mat3::from_rotation_y(self.yaw().to_radians())
    }
}

struct Pivot {
    scene: SceneId,
    id: String,
    revision: u64,
    count: usize,
    min: Vec2,
    max: Vec2,
}

impl Pivot {
    fn current(&self, target: &Target<'_>, revision: u64) -> bool {
        &self.scene == target.scene && self.id == target.path.id && self.revision == revision
    }

    fn center(&self, path: &SceneBoundaryPath) -> Option<Vec3> {
        let p = (self.min + self.max) * 0.5;
        let origin = Vec3::new(p.x, path.bottom_y + (path.top_y - path.bottom_y) * 0.5, p.y);
        (self.count == path.points.len() && origin.is_finite()).then_some(origin)
    }
}

struct WallDrag {
    index: usize,
    scene: SceneId,
    id: String,
    author_revision: u64,
    boundary_revision: u64,
    mode: ViewportMode,
    camera: MoveCamera,
    ui_size: Vec2,
    cursor: Vec2,
    start: Vec3,
    handle: MoveHandle,
    pose: BoundaryPose,
    snapping: EditorSnapSettings,
    scale_basis: Mat3,
    scale: Vec3,
}

#[derive(Default)]
pub(super) struct WallMoveState {
    pivot: Option<Pivot>,
    drag: Option<WallDrag>,
}

impl WallMoveState {
    pub(super) fn origin(&mut self, target: &Target<'_>, revision: u64) -> Option<Vec3> {
        if let Some(surface) = &target.path.surface {
            let [min, max] = surface.bounds();
            return Some((min + max) * 0.5);
        }
        if self.pivot.as_ref().is_none_or(|pivot| !pivot.current(target, revision)) {
            self.pivot = Some(Pivot { scene: target.scene.clone(), id: target.path.id.clone(), revision,
                count: 0, min: Vec2::splat(f32::INFINITY), max: Vec2::splat(f32::NEG_INFINITY) });
        }
        let pivot = self.pivot.as_mut()?;
        // 沿用整墙聚焦的分帧预算；通常一道墙两到四点，当帧即可显示箭头。
        for &point in target.path.points[pivot.count..].iter().take(512) {
            let point = Vec2::from_array(point);
            pivot.min = pivot.min.min(point);
            pivot.max = pivot.max.max(point);
            pivot.count += 1;
        }
        pivot.center(target.path)
    }

    pub(super) fn displayed_origin(&self, target: &Target<'_>, revision: u64) -> Option<Vec3> {
        self.preview(target.index, target.path, revision).map(|pose| pose.position).or_else(||
            if let Some(surface) = &target.path.surface {
                let [min, max] = surface.bounds();
                Some((min + max) * 0.5)
            } else {
                self.pivot.as_ref().filter(|pivot| pivot.current(target, revision))?.center(target.path)
            })
    }

    pub(super) fn preview(&self, index: usize, path: &SceneBoundaryPath, revision: u64) -> Option<BoundaryPose> {
        let drag = self.drag.as_ref()?;
        (drag.index == index && drag.id == path.id && drag.boundary_revision == revision).then_some(drag.pose)
    }

    pub(super) fn dragging(&self) -> bool { self.drag.is_some() }

    pub(super) fn active_handle(&self) -> Option<MoveHandle> { self.drag.as_ref().map(|drag| drag.handle) }

    pub(super) fn grid_reference(&self, control: bool) -> Option<(Vec3, Vec3, EditorTranslationSnap)> {
        let drag = self.drag.as_ref()?;
        Some((drag.pose.origin, drag.pose.position, drag.snapping.translation_snap(control, drag.pose.origin.to_array())))
    }

    pub(super) fn start(&mut self, target: Target<'_>, session: &EditorAuthoringSession, mode: ViewportMode,
        camera: MoveCamera, ui_size: Vec2, origin: Vec3, handle: MoveHandle, cursor: Vec2,
        snapping: EditorSnapSettings, editor: &mut SceneEditorState) {
        let Some(start) = camera.ray(cursor).and_then(|ray| handle_point(ray, origin, handle)) else { return; };
        self.drag = Some(WallDrag {
            index: target.index, scene: target.scene.clone(), id: target.path.id.clone(),
            author_revision: session.revision, boundary_revision: session.boundary_revision,
            mode, camera, ui_size, cursor, start, handle, pose: BoundaryPose::at(origin), snapping,
            scale_basis: target.scale_basis(),
            scale: target.path.surface.as_ref().map_or(Vec3::ONE, |surface| surface.scale),
        });
        editor.status = format!("正在拖动 {}；Ctrl 吸附，Esc 取消", handle.label());
    }
}

impl WallDrag {
    fn sample(&self, cursor: Vec2, control: bool) -> Option<BoundaryPose> {
        let origin = self.pose.origin;
        let sample = MoveSample::new(self.camera, origin, self.handle, self.cursor, cursor)?;
        let mut pose = BoundaryPose::at(origin);
        if !sample.moved { return Some(pose); }
        let snap = self.snapping.active(control);
        match self.handle.mode() {
            ViewportMode::Move => {
                pose.position = sample.translation(origin, self.start, self.handle,
                    self.snapping.translation_snap(control, origin.to_array()))?;
            }
            ViewportMode::Rotate => {
                let step = if snap { self.snapping.rotation_degrees } else { 0.0 };
                pose.yaw = rotation_yaw(0.0, origin, self.start, sample.point, step)?;
            }
            ViewportMode::Scale => {
                let step = if snap { self.snapping.scale_factor } else { 0.0 };
                let scale = scale_values(self.camera, origin, self.scale_basis, self.cursor, cursor,
                    self.handle, self.scale.to_array(), step)?;
                pose.scale = Vec3::from_array(scale) / self.scale;
            }
            _ => return None,
        }
        Some(pose)
    }
}

pub(super) fn update(state: &mut WallMoveState, editor: &mut SceneEditorState,
    session: &mut EditorAuthoringSession, context: &MoveInputContext, mouse: &ButtonInput<MouseButton>,
    keyboard: &mut ButtonInput<KeyCode>, available: bool, view: Option<&SceneEditorViewportState>,
    camera: Option<MoveCamera>, node: Option<(&RelativeCursorPosition, &ComputedNode)>) {
    let Some(mut drag) = state.drag.take() else { return; };
    let cancel = !available || context.mode.mode != drag.mode || camera != Some(drag.camera)
        || session.revision != drag.author_revision || session.boundary_revision != drag.boundary_revision
        || keyboard.just_pressed(KeyCode::Escape) || mouse.any_pressed([MouseButton::Right, MouseButton::Middle]);
    keyboard.clear();
    let target = view.filter(|_| !cancel).and_then(|view| Target::selected(editor, session, &context.candidates, view))
        .filter(|target| target.index == drag.index && target.path.id == drag.id && *target.scene == drag.scene);
    let cursor = node.filter(|(cursor, node)| cursor.cursor_over() && node.size() == drag.ui_size)
        .and_then(|(cursor, _)| cursor.normalized);
    let control = keyboard.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]);
    let sample = target.zip(cursor).and_then(|(target, cursor)|
        drag.sample(cursor, control).map(|pose| (target, pose)));
    let Some((target, pose)) = sample else {
        editor.status = "已取消空气墙变换".into();
        return;
    };
    if mouse.pressed(MouseButton::Left) {
        drag.pose = pose;
        state.drag = Some(drag);
    } else if mouse.just_released(MouseButton::Left) {
        let index = target.index;
        let before = target.path.clone();
        let after = pose.apply(&before);
        if before == after {
            editor.status = "姿态未变化".into();
        } else if let Err(error) = boundary::commit_geometry_change(session, editor, index, before, after, "已更新空气墙变换，可撤销") {
            editor.status = error;
        }
    }
}
