//! 场景、资产和前景渲染共用的视口与相机身份。

use bevy::prelude::*;

/// 唯一的三维文档工作台，时间线与视口共享它的可用尺寸。
#[derive(Component, Default, Clone)]
pub struct ViewportWorkspace;

/// 场景和资产可以同屏展示，实例状态分开，构造、导航和渲染系统共用。
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ViewportHost {
    #[default]
    Scene,
    Asset,
}

/// 编辑器独立三维相机。
#[derive(Component, Clone, Copy, Default, bevy::render::extract_component::ExtractComponent)]
#[extract_app(bevy::render::RenderApp)]
pub struct SceneEditorCamera;

#[derive(Component, Clone, Copy, bevy::render::extract_component::ExtractComponent)]
#[extract_app(bevy::render::RenderApp)]
pub struct ViewportCamera(pub ViewportHost);

/// 中央视口右上角的固定屏幕空间XYZ方向轴根节点。
#[derive(Component, Clone, Copy, Default)]
pub struct SceneEditorOrientationAxisRoot;

/// XYZ方向轴从中心指向正方向端点的彩色线段。
#[derive(Component, Clone, Copy, Debug)]
pub struct SceneEditorOrientationAxisLine {
    /// 该线段代表的单位世界轴，只允许使用`Vec3::X/Y/Z`。
    pub world_axis: Vec3,
}

/// XYZ方向轴的正向实心端点或负向空心端点。
#[derive(Component, Clone, Copy, Debug)]
pub struct SceneEditorOrientationAxisEndpoint {
    /// 该端点代表的单位世界轴，只允许使用`Vec3::X/Y/Z`。
    pub world_axis: Vec3,
    /// `true`表示带字母的正方向，`false`表示无文字的负方向。
    pub positive: bool,
}

#[derive(Component)]
pub struct OrientationProjectionToggle;

// 两组都写 Node 和 Visibility，用互斥标记约束共享查询的借用范围。
pub type OrientationLines<'w, 's> = Query<
    'w,
    's,
    (
        &'static SceneEditorOrientationAxisLine,
        Option<&'static ViewportHost>,
        &'static mut Node,
        &'static mut UiTransform,
        &'static mut Visibility,
    ),
    (Without<SceneEditorOrientationAxisEndpoint>, Without<SceneEditorOrientationAxisRoot>),
>;
pub type OrientationEndpoints<'w, 's> = Query<
    'w,
    's,
    (
        &'static SceneEditorOrientationAxisEndpoint,
        Option<&'static ViewportHost>,
        &'static mut Node,
        &'static mut Visibility,
        &'static mut ZIndex,
    ),
    (Without<SceneEditorOrientationAxisLine>, Without<SceneEditorOrientationAxisRoot>),
>;

/// 供测试和清理验证编辑器离屏资源身份。
#[derive(Component, Clone, Copy, Default)]
pub struct SceneEditorOwnedEntity;
