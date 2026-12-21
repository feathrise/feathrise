//! 读取已布局的作者控件。模态隐藏整窗，普通控件和选择框只让出实际占用的像素。

use bevy::prelude::*;
use feathrise_editor_core::SceneEditorNumericScrubMouseGuard;
use feathrise_editor_scene_model::{
    standalone::SceneHostInput,
    viewport::{DocumentCanvas, ViewportCanvas, ViewportHost},
    workbench::TooltipPositioned,
};
pub use feathrise_editor_scene_model::{
    standalone::ViewportProjectionSet,
    viewport::{EmbeddedRenderView, capture_render},
};

#[path = "embedded_render_controls.rs"]
mod controls;
#[path = "viewport_occlusion.rs"]
mod occlusion;
#[path = "viewport_axis_occlusion.rs"]
mod axis_occlusion;

/// 作者控件实际绘制的物理轮廓；场景作者层不依赖进程协议或原生窗口类型。
#[derive(Clone, Debug, PartialEq)]
pub enum ViewportControlShape {
    Ellipse { outer: Rect, inner: Option<Rect> },
    Quad { points: [Vec2; 4] },
}

/// 坐标直接来自完成布局的 UI 节点，使用主窗口客户区物理像素。
#[derive(Resource, Default, Clone)]
pub struct ViewportHostProjection {
    pub layout: Option<(Vec2, Vec2)>,
    /// 仅表示须整窗让出的模态或无效上下文；普通浮层和作者输入门不切换3D画面来源。
    pub obscured: bool,
    /// 原生child只在这些作者UI像素区域让出窗口；相机、RTT和拾取投影尺寸保持完整。
    pub excluded_rects: Vec<Rect>,
    /// XYZ 透明根不留矩形孔，只让出三条线、六个端点和中心实际占用的像素。
    pub excluded_shapes: Vec<ViewportControlShape>,
    pub error: Option<String>,
}

pub(super) fn install(app: &mut App) {
    app.add_systems(
        Update,
        controls::sync.before(feathrise_editor_core::SceneEditorSystemSet::Input),
    );
    app.init_resource::<ViewportHostProjection>().add_systems(
        PostUpdate,
        publish
            .in_set(ViewportProjectionSet)
            .after(bevy::ui::UiSystems::PostLayout)
            .after(TooltipPositioned)
            .after(bevy::camera::visibility::VisibilitySystems::VisibilityPropagate),
    );
}

fn publish(
    mut projection: ResMut<ViewportHostProjection>,
    nodes: Query<
        (&ViewportCanvas, &ComputedNode, &UiGlobalTransform, &InheritedVisibility, Option<&Children>),
        With<DocumentCanvas>,
    >,
    scene: Res<SceneHostInput>,
    buttons: Option<Res<ButtonInput<MouseButton>>>,
    mut release: Local<SceneEditorNumericScrubMouseGuard>,
    roots: Query<
        (
            &Node,
            &ComputedNode,
            &UiGlobalTransform,
            &InheritedVisibility,
        ),
        occlusion::UiRoots,
    >,
    borders: Query<
        (
            &Node,
            &ComputedNode,
            &UiGlobalTransform,
            &InheritedVisibility,
        ),
        occlusion::SelectionBorders,
    >,
    axes: axis_occlusion::AxisOcclusion,
) {
    // 原生游戏子窗只叠到活动场景，方向轴等遮挡信息由真正承载这些控件的文档画布提供。
    let viewport = nodes.iter().find_map(|(canvas, node, transform, visible, children)| {
        (canvas.0 == ViewportHost::Scene && visible.get() && !node.is_empty())
            .then_some(((node.size(), transform.translation), children))
    });
    projection.layout = viewport.map(|(layout, _)| layout);
    projection.error = None;
    projection.excluded_rects.clear();
    projection.excluded_shapes.clear();
    if let Some(((size, center), children)) = viewport {
        let rect = Rect::from_center_size(center, size);
        match occlusion::capture(rect, roots.iter(), borders.iter()) {
            Ok(rects) => projection.excluded_rects = rects,
            Err(error) => projection.error = Some(error),
        }
        match axes.capture(rect, children) {
            Ok(shapes) => projection.excluded_shapes = shapes,
            Err(error) => projection.error = Some(error),
        }
    }
    let pressed = buttons.as_ref().is_some_and(|buttons| {
        [MouseButton::Left, MouseButton::Middle, MouseButton::Right]
            .into_iter()
            .any(|button| buttons.pressed(button))
    });
    let released = buttons.as_ref().is_some_and(|buttons| {
        [MouseButton::Left, MouseButton::Middle, MouseButton::Right]
            .into_iter()
            .any(|button| buttons.just_released(button))
    });
    release.advance(scene.viewport_modal || projection.error.is_some(), pressed, released);
    projection.obscured = release.blocked();
}
