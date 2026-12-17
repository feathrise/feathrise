//! 场景视口逐帧发布的命中结果。

use bevy::prelude::*;

/// 只有当前视口拥有这一份命中，不随文档停放，也不触发编辑器会话和面板的变更检测。
/// 相机先清除上帧结果，地形、水面等系统依次发布或撤回本帧可用的操作点。
#[derive(Resource, Default, PartialEq)]
pub struct SceneCursorHit {
    /// 视口光标当前严格场景命中；摆放、传送、边界与取水位不得读取外扩笔刷坐标。
    pub cursor_world: Option<Vec3>,
    /// 后台完成的冻结单击仅发布一帧，松键不会丢失落点，也不会重复创建对象。
    pub ground_click_world: Option<Vec3>,
    pub(crate) ground_click_is_lower_layer: bool,
    /// 视口光标当前实际命中的地形三角序号；建筑联合整平据此冻结洞穴中的真实表层。
    pub(crate) cursor_triangle: Option<u32>,
    /// 圆形作者笔刷当前世界坐标；允许圆心位于场景外，但只在笔刷圆仍覆盖场景时存在。
    pub brush_cursor_world: Option<Vec3>,
    pub(crate) brush_terrain_id: Option<feathrise_scene_content::TerrainId>,
    /// 地形笔刷当前实际命中的源三角序号；用于避免同一X/Z的洞顶与洞底被一笔同时修改。
    pub(crate) brush_cursor_triangle: Option<u32>,
}
