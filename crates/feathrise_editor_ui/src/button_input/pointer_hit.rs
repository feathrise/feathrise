//! 编辑器按有序指针事件的位置拾取 UI，时间轴和场景树共用相机、裁剪及遮挡规则。

use bevy::{
    camera::RenderTarget,
    ecs::system::SystemParam,
    picking::{Pickable, pointer::Location},
    prelude::*,
    ui::{CalculatedClip, UiStack},
    window::PrimaryWindow,
};

/// 输入系统从原事件传入位置，同帧后续移动不会改变这次按下的目标。
#[derive(SystemParam)]
pub struct UiPointerHit<'w, 's> {
    stack: Option<Res<'w, UiStack>>,
    nodes: Query<'w, 's, (
        &'static ComputedNode, &'static UiGlobalTransform, &'static InheritedVisibility,
        &'static ComputedUiTargetCamera, Option<&'static CalculatedClip>, Option<&'static Pickable>,
    )>,
    cameras: Query<'w, 's, (&'static Camera, &'static RenderTarget)>,
    primary: Query<'w, 's, Entity, With<PrimaryWindow>>,
}

impl UiPointerHit<'_, '_> {
    /// 先检查少量业务候选的可见区域。覆盖在候选上的浮窗由 target_at 统一判定。
    pub fn contains(&self, location: &Location, entity: Entity) -> bool {
        self.pick_at(location, entity, self.primary.single().ok()).is_some_and(|pick| pick.is_hoverable)
    }

    /// 标签等穿透输入的子节点只限定点击区域，由可拾取的父行统一处理事件。
    pub fn covers(&self, location: &Location, entity: Entity) -> bool {
        self.pick_at(location, entity, self.primary.single().ok()).is_some()
    }

    /// 已捕获的控件允许鼠标移出，但控件本身仍需保有可见的拾取布局。
    pub(crate) fn has_visible_layout(&self, entity: Entity) -> bool {
        self.nodes.get(entity).is_ok_and(|(node, _, visible, ..)| !node.is_empty() && visible.get())
    }

    /// 已捕获的轨道可以拖出边缘。沿用按下命中的相机与坐标变换，保留超出节点的坐标。
    pub(crate) fn normalized(&self, location: &Location, entity: Entity) -> Option<Vec2> {
        let (node, transform, visible, target, ..) = self.nodes.get(entity).ok()?;
        if !visible.get() || node.is_empty() { return None; }
        let point = self.viewport_point(location, target, self.primary.single().ok(), false)?;
        node.normalize_point(*transform, point)
    }

    /// 沿实际 UI 栈由前往后查找。忽略装饰可穿透，阻挡输入的控件截住其后的目标。
    pub fn target_at(&self, location: &Location, accepts: impl Fn(Entity) -> bool) -> Option<Entity> {
        let primary = self.primary.single().ok();
        for &entity in self.stack.as_deref()?.uinodes.iter().rev() {
            let Some(pick) = self.pick_at(location, entity, primary) else { continue; };
            if pick.is_hoverable && accepts(entity) { return Some(entity); }
            if pick.should_block_lower { return None; }
        }
        None
    }

    fn pick_at(&self, location: &Location, entity: Entity, primary: Option<Entity>) -> Option<Pickable> {
        let (node, transform, visible, target, clip, pickable) = self.nodes.get(entity).ok()?;
        if node.is_empty() || !visible.get() { return None; }
        let point = self.viewport_point(location, target, primary, true)?;
        if !node.contains_point(*transform, point)
            || clip.is_some_and(|clip| !clip.contains_point(point)) { return None; }
        Some(pickable.copied().unwrap_or_default())
    }

    fn viewport_point(&self, location: &Location, target: &ComputedUiTargetCamera, primary: Option<Entity>, clip_to_viewport: bool) -> Option<Vec2> {
        let (camera, render_target) = self.cameras.get(target.get()?).ok()?;
        if !camera.is_active || render_target.normalize(primary).as_ref() != Some(&location.target) {
            return None;
        }
        // Location 属于目标窗口；UI 布局使用目标相机视口内的物理像素。
        let mut point = location.position * camera.target_scaling_factor().unwrap_or(1.0);
        if let Some(viewport) = camera.physical_viewport_rect() {
            if clip_to_viewport && !viewport.as_rect().contains(point) { return None; }
            point -= viewport.min.as_vec2();
        }
        point.is_finite().then_some(point)
    }
}
