//! 所有三维工具使用当前文档的实际相机、浮层和画布，拖动可越过画布边缘。
use super::*;
use bevy::{ecs::system::SystemParam, prelude::*, ui::RelativeCursorPosition, window::PrimaryWindow};
use feathrise_editor_core::{PresetWorkspaceState, PresetWorkspaceTab, viewport::SceneEditorOrientationAxisRoot};
use feathrise_editor_ui::UiInteraction;
use feathrise_editor_animation_model::{gizmo::handles::MoveCamera, media::AssetPreviewState};

/// 三维视口、蒙皮和动画工具共用着色浮层命中判断。
#[derive(SystemParam)]
pub struct ShadingPointer<'w, 's> {
    roots: Query<'w, 's, (&'static ViewportHost, &'static Node, &'static RelativeCursorPosition), With<ViewShadingRoot>>,
}
impl ShadingPointer<'_, '_> {
    pub fn cursor_over(&self) -> bool { self.cursor_over_host(ViewportHost::Asset) }
    pub fn cursor_over_host(&self, host: ViewportHost) -> bool {
        self.roots.iter().any(|(owner, node, cursor)| *owner == host && node.display != Display::None && cursor.cursor_over())
    }
}

/// 内容层换挂和标签切换可能不在同一系统。只有二者相符，工作台才接受该文档的工具。
#[derive(SystemParam)]
pub struct ActiveDocument<'w, 's> {
    canvas: Query<'w, 's, &'static ViewportCanvas, With<DocumentCanvas>>,
    workspace: Option<Res<'w, PresetWorkspaceState>>,
}

impl ActiveDocument<'_, '_> {
    pub fn host(&self) -> Option<ViewportHost> {
        let host = self.canvas.single().ok()?.0;
        let tab = match host {
            ViewportHost::Scene => PresetWorkspaceTab::Scene,
            ViewportHost::Asset => PresetWorkspaceTab::AssetPreview,
        };
        self.workspace.as_ref().is_none_or(|workspace| workspace.active_tab == tab).then_some(host)
    }
}

pub fn scene_document(document: ActiveDocument) -> bool {
    document.host() == Some(ViewportHost::Scene)
}

/// 共用实际画布和相机取样；来源身份由调用方核对，拖动期间可继续读取画布外光标。
#[derive(SystemParam)]
pub struct ViewportPointer<'w, 's> {
    scene: Option<Res<'w, SceneEditorViewportState>>,
    asset: Option<Res<'w, AssetPreviewState>>,
    document: ActiveDocument<'w, 's>,
    canvases: Query<'w, 's, (&'static ViewportCanvas, &'static ComputedNode, &'static RelativeCursorPosition, &'static UiInteraction)>,
    cameras: Query<'w, 's, (&'static ViewportCamera, &'static Projection, &'static GlobalTransform, &'static Transform)>,
    controls: Query<'w, 's, (&'static ViewportHost, &'static Node, &'static RelativeCursorPosition),
        Or<(With<SceneEditorOrientationAxisRoot>, With<feathrise_editor_ui::viewport_tools::ToolRail>)>>,
    shading: ShadingPointer<'w, 's>,
    windows: Query<'w, 's, &'static Window, With<PrimaryWindow>>,
}

#[derive(Clone, Copy)]
pub struct ViewportPointerFrame {
    pub camera_entity: Entity,
    pub camera: MoveCamera,
    pub transform: GlobalTransform,
    pub cursor: Option<Vec2>,
    pub cursor_over: bool,
    pub hovered: bool,
}

impl ViewportPointer<'_, '_> {
    /// 编辑手势和高亮跟随唯一文档画布，不能用同屏的文件预览推断当前对象。
    pub fn document_host(&self) -> Option<ViewportHost> {
        self.document.host()
    }

    /// 对象手柄和网格编辑共用文档画布，浮层只阻挡起手，捕获后仍可读到画布外光标。
    pub fn document_input(&self, host: ViewportHost) -> Option<ViewportPointerFrame> {
        if self.document_host()? != host { return None; }
        let mut frame = self.current_frame(host)?;
        frame.hovered &= !self.over_controls(host);
        Some(frame)
    }

    pub fn frame(&self, host: ViewportHost) -> Option<ViewportPointerFrame> {
        self.sample(host, false)
    }

    /// 两个编辑相机都是无父根，表现阶段可直接取本帧姿态，避免标记跟随视角延迟一帧。
    pub fn current_frame(&self, host: ViewportHost) -> Option<ViewportPointerFrame> {
        self.sample(host, true)
    }

    fn sample(&self, host: ViewportHost, current: bool) -> Option<ViewportPointerFrame> {
        let camera = match host {
            ViewportHost::Scene => self.scene.as_ref()?.camera,
            ViewportHost::Asset => self.asset.as_ref()?.camera?,
        };
        let mut canvases = self.canvases.iter().filter(|(canvas, _, _, _)| canvas.0 == host);
        let (_, node, cursor, interaction) = canvases.next()?;
        if canvases.next().is_some() { return None; } // 身份不唯一时不得把输入投到另一画布。
        let (owner, projection, global, local) = self.cameras.get(camera).ok()?;
        if owner.0 != host { return None; }
        let transform = if current { GlobalTransform::from(*local) } else { *global };
        Some(ViewportPointerFrame {
            camera_entity: camera,
            camera: MoveCamera::from_projection(projection, &transform, node.size(), node.inverse_scale_factor())?,
            transform,
            cursor: cursor.normalized.filter(|position| position.is_finite()),
            cursor_over: cursor.cursor_over(),
            hovered: cursor.cursor_over() && *interaction != UiInteraction::None,
        })
    }

    pub fn focused(&self) -> bool {
        self.windows.single().is_ok_and(|window| window.focused)
    }

    /// 浮层和焦点只阻止开始手势，已捕获的拖动仍使用 frame 继续追踪。
    pub fn accepts(&self, host: ViewportHost) -> bool {
        self.focused() && !self.over_controls(host)
    }

    fn over_controls(&self, host: ViewportHost) -> bool {
        self.shading.cursor_over_host(host)
            || self.controls.iter().any(|(owner, node, cursor)| *owner == host
                && node.display != Display::None && cursor.cursor_over())
    }

    pub fn ray(&self, host: ViewportHost) -> Option<(Ray3d, Vec2)> {
        if !self.accepts(host) { return None; }
        let frame = self.current_frame(host)?;
        if !frame.hovered { return None; }
        let cursor = frame.cursor?;
        Some((frame.camera.ray(cursor)?, cursor))
    }
}
