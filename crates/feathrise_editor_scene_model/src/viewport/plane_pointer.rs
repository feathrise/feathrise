//! 场景区域工具共用视口像素换算与水平面取点，交点始终来自场景离屏相机。
use super::SceneEditorViewportState;
use bevy::{
    ecs::system::SystemParam, prelude::*, ui::RelativeCursorPosition, window::PrimaryWindow,
};

/// 中央离屏三维视口图像节点。
#[derive(Component, Clone, Copy, Default)]
pub struct SceneEditorViewport;

/// F12笔刷使用独立Gizmo组，避免修改项目其他调试线框的显示设置。
#[derive(Default, Reflect, GizmoConfigGroup)]
pub struct SceneEditorBrushGizmos;

#[derive(Default, Reflect, GizmoConfigGroup)]
pub struct SpatialBrushGizmos; // 固定笔刷可移入地下，独立前置轮廓不改变普通地表刷圈；允许嵌入视口只读投影。

#[derive(SystemParam)]
pub struct PlanePointer<'w, 's> {
    pub viewport: Option<Res<'w, SceneEditorViewportState>>,
    canvas: Query<'w, 's, &'static RelativeCursorPosition, With<SceneEditorViewport>>,
    pub cameras: Query<'w, 's, (&'static Camera, &'static Transform)>,
    pub windows: Query<'w, 's, &'static Window, With<PrimaryWindow>>,
}

impl PlanePointer<'_, '_> {
    pub fn on_plane(&self, y: f32) -> Option<Vec3> {
        let view = self.viewport.as_ref()?;
        let cursor = self.canvas.single().ok()?;
        if !cursor.cursor_over() {
            return None;
        }
        let pixel = (cursor.normalized? + Vec2::splat(0.5)) * view.render_size.as_vec2();
        let (camera, pose) = self.cameras.get(view.camera).ok()?;
        let ray = camera
            .viewport_to_world(&GlobalTransform::from(*pose), pixel)
            .ok()?;
        let distance = ray.intersect_plane(Vec3::Y * y, InfinitePlane3d::new(Vec3::Y))?;
        Some(ray.get_point(distance))
    }

    pub fn project(&self, world: Vec3) -> Option<Vec2> {
        let (camera, pose) = self.cameras.get(self.viewport.as_ref()?.camera).ok()?;
        camera
            .world_to_viewport(&GlobalTransform::from(*pose), world)
            .ok()
    }
}
