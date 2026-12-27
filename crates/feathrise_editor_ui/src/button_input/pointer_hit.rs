//! 编辑器按有序指针事件的位置拾取 UI，时间轴和场景树共用相机、裁剪及遮挡规则。

use bevy::{
    camera::RenderTarget,
    ecs::system::SystemParam,
    picking::{Pickable, pointer::{Location, PointerAction, PointerButton, PointerId, PointerInput}},
    prelude::*,
    ui::{CalculatedClip, UiStack},
    window::PrimaryWindow,
};

use super::DocumentCanvas;

/// 同一帧可能先按下、移动、松开，再移到别处。手势两端使用各自的事件，连续拖动读取当前光标。
#[derive(SystemParam)]
pub struct CanvasPointer<'w, 's> {
    pub buttons: Res<'w, ButtonInput<MouseButton>>,
    events: Option<Res<'w, Messages<PointerInput>>>,
    hit: UiPointerHit<'w, 's>,
    document: Query<'w, 's, Entity, With<DocumentCanvas>>,
    parents: Query<'w, 's, &'static ChildOf>,
    controls: Query<'w, 's, (), With<crate::UiInteraction>>,
}

impl CanvasPointer<'_, '_> {
    /// 丢失按键状态或同时导航时结束捕获，不能把输入中断当作确认。
    pub fn primary_active(&self) -> bool {
        let mouse = &self.buttons;
        (mouse.pressed(MouseButton::Left) || mouse.just_released(MouseButton::Left))
            && ![MouseButton::Right, MouseButton::Middle].into_iter()
                .any(|button| mouse.pressed(button) || mouse.just_released(button))
    }

    pub fn start(&self, hovered: bool, cursor: Option<Vec2>) -> Option<Vec2> {
        self.start_on(self.document.single().ok(), PointerButton::Primary, cursor.filter(|_| hovered))
    }

    pub fn start_on(&self, canvas: Option<Entity>, button: PointerButton, fallback: Option<Vec2>) -> Option<Vec2> {
        self.visible_point(canvas, button, true, fallback)
    }

    /// 连线等需要命中可见目标的拖放使用松开时的裁剪与遮挡，既有时间轴仍允许拖出画布。
    pub fn release_inside(&self, canvas: Entity, button: PointerButton, fallback: Option<Vec2>) -> Option<Vec2> {
        self.visible_point(Some(canvas), button, false, fallback)
    }

    fn visible_point(&self, canvas: Option<Entity>, button: PointerButton, down: bool, fallback: Option<Vec2>) -> Option<Vec2> {
        let Some(location) = self.location(button, down) else { return fallback; };
        let canvas = canvas?;
        if !self.hit.covers(location, canvas) { return None; }
        let point = self.hit.normalized(location, canvas)?;
        // 松开时拖动仍被捕获，不能用悬停态代替实际遮挡。渲染层可冒泡到画布，按钮和浮窗不能穿透。
        if !down || fallback != Some(point) {
            let hit = self.hit.target_at(location, |_| true)?;
            let owner = std::iter::once(hit).chain(self.parents.iter_ancestors(hit))
                .find(|entity| self.controls.contains(*entity))?;
            if owner != canvas { return None; }
        }
        Some(point)
    }

    pub fn position(&self, cursor: Option<Vec2>) -> Option<Vec2> {
        if !self.buttons.just_released(MouseButton::Left) { return cursor; }
        self.release_on(self.document.single().ok(), PointerButton::Primary, cursor)
    }

    /// 捕获后允许拖出画布。只在没有原始事件时沿用当前光标。
    pub fn release_on(&self, canvas: Option<Entity>, button: PointerButton, fallback: Option<Vec2>) -> Option<Vec2> {
        let Some(release) = self.location(button, false) else { return fallback; };
        self.hit.normalized(release, canvas?)
    }

    fn location(&self, button: PointerButton, down: bool) -> Option<&Location> {
        self.events.as_ref()?.iter_current_update_messages()
            .filter(|event| event.pointer_id == PointerId::Mouse && match event.action {
                PointerAction::Press(b) => down && b == button,
                PointerAction::Release(b) => !down && b == button,
                _ => false,
            }).last().map(|event| &event.location)
    }
}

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
    pub fn normalized(&self, location: &Location, entity: Entity) -> Option<Vec2> {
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
