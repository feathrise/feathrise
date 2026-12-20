//! 作者视口交给渲染世界的完整前景，独立于工具、选区与文档会话。

use super::{
    ForegroundVertex, OrientationEndpoints, OrientationLines, SceneEditorOrientationAxisEndpoint,
    ViewportHost, ViewportView, NavigationCanvas, NavigationCapture, NavigationFrame, ViewportDrag,
};
use bevy::prelude::*;

/// 一帧只属于一个宿主。相机和编辑目标可以独立换代，不能跨视口复用投影。
#[derive(Resource, Default)]
pub struct ExtractedForeground {
    pub vertices: Vec<ForegroundVertex>,
    pub host: ViewportHost,
}

/// 插件在启动时一次性提供公共视口操作。宿主仍在原输入与表现阶段调用，不跨帧排队。
#[derive(Resource, Clone, Copy)]
pub struct ViewportControls {
    pub navigate: fn(&mut NavigationFrame, NavigationCanvas, &mut ViewportView) -> NavigationCapture,
    pub spawn_axis: fn(&mut ChildSpawnerCommands, &Handle<Font>, ViewportHost),
    pub align_axis: fn(&mut ViewportView, f32, &SceneEditorOrientationAxisEndpoint),
    pub sync_axis: fn(Quat, ViewportHost, &mut OrientationLines, &mut OrientationEndpoints),
    pub project: fn(ViewportView, Vec2, Mut<Transform>, Mut<Projection>),
}

/// 一个鼠标只能捕获一个实例，移出画布后继续处理原手势，松键帧仍归原实例。
#[derive(Resource, Default, Clone, Copy, PartialEq, Eq)]
pub struct ViewportNavigationState {
    pub drag: Option<ViewportDrag>,
    pub captured: bool,
    pub wheel_captured: bool,
}

impl ViewportNavigationState {
    pub fn owns_mouse(&self) -> bool {
        self.drag.is_some() || self.captured
    }

    pub fn drag_target(&self) -> Option<(Entity, MouseButton)> {
        self.drag.map(|drag| (drag.canvas, drag.button))
    }
}
