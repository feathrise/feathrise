//! 按下时冻结网格编辑手势。场景文档、投影回执和 Bevy 资产句柄不进入交互状态。
use crate::{geometry::WorldMesh, MeshElementKind, ShapeEdit, selection::MeshSelection, tools::*};
use bevy::prelude::*;
use feathrise_editor_animation_model::gizmo::{GizmoCamera, MeshEditTool, MoveConstraint, handles::{MoveCamera, MoveHandle}};
use feathrise_editor_core::viewport::ViewportMode;
use std::sync::{Arc, OnceLock};

#[derive(Clone, Copy)]
pub struct MoveConfirmation {
    pub cursor: Option<Vec2>,
    pub control: bool,
}

#[derive(Clone, Copy)]
pub struct SelectionTransform {
    pub mode: ViewportMode,
    pub camera: MoveCamera,
    pub cursor: Option<Vec2>,
    pub constraint: MoveConstraint,
    pub confirmation: Option<MoveConfirmation>,
}

impl SelectionTransform {
    pub fn new(mode: ViewportMode, camera: MoveCamera, cursor: Option<Vec2>) -> Self {
        Self { mode, camera, cursor, constraint: MoveConstraint::View, confirmation: None }
    }
}

/// 用户切换模式时可以取消旧选区。不同等待阶段使用同一判断，重复点选当前模式保留选区。
#[derive(Default, Clone, Copy)]
pub struct Intent {
    pub requested_kind: Option<MeshElementKind>,
    pub tool_change: Option<ViewportMode>,
    pub select_all: bool,
    pub topology_shortcut: Option<MeshEditAction>,
    pub requested_transform: Option<ViewportMode>,
    pub resumed_transform: Option<SelectionTransform>,
}

/// 一笔移动只绑定一个冻结网格和影响范围。预览后台任务共享对称排除集，取消的计算不发布半成品。
#[derive(Clone)]
pub struct SnapTarget {
    pub kind: MeshElementKind,
    pub exclusions: Arc<OnceLock<MeshSelection>>,
}

impl From<MeshElementKind> for SnapTarget {
    fn from(kind: MeshElementKind) -> Self { Self { kind, exclusions: Default::default() } }
}

#[derive(Clone)]
pub struct Gesture {
    pub selected_vertices: MeshSelection,
    pub selected_elements: MeshSelection,
    /// 按下时冻结几何吸附目标。数值变换已有明确落点，不再受鼠标、轴键和网格步长影响。
    pub snap_target: Option<SnapTarget>,
    pub exact: Option<crate::ElementTransform>,
    pub symmetry_x: bool,
    pub proportional: Proportional,
    pub origin: Vec3,
    pub start_cursor: Option<Vec2>, // 从工具栏开始时，首次真实视口指针才绑定起点，防止模型跳到按钮处。
    pub camera: MoveCamera,
    pub constraint: MoveConstraint,
    pub handle: Option<MoveHandle>, // 捕获的共用手柄身份，包含平面约束。
    pub tool: MeshEditTool,
    pub topology: Option<TopologyOperation>,
    /// 微调键锁住阈值或滑移比例，指针移向确认按钮时不继续改变几何。
    pub parameter: Option<f32>,
    /// 手柄捕获到释放时提交；G/R/S及拓扑预览采用一次点击或Enter确认的模态操作。
    pub dragging: bool,
    pub valid: bool,
    pub snapping: feathrise_editor_core::EditorSnapSettings,
    pub last_input: Option<(Vec2, bool, MoveConstraint)>,
    pub confirm_pending: bool,
    /// 快速拖动或等待来源校验时，先保存释放落点，下一次计算仍使用该位置与吸附状态。
    pub confirmation: Option<MoveConfirmation>,
}

impl Gesture {
    pub fn label(&self) -> &'static str {
        self.topology.map_or_else(|| self.tool.label(), TopologyOperation::label)
    }

    pub fn adjustment(&self) -> Option<(bool, f32)> {
        let (cursor, control) = self.last_input.map_or((Vec2::ZERO, false), |(p, c, _)| (p, c));
        match self.topology? {
            TopologyOperation::Slide => Some((true, slide_factor(self, cursor, control))),
            TopologyOperation::Shape(ShapeEdit::MergeByDistance) =>
                Some((false, merge_distance(self, cursor, control).unwrap_or_default())),
            _ => None,
        }
    }

    pub fn active_handle(&self) -> Option<MoveHandle> {
        self.handle.filter(|handle| handle_constraint(*handle) == self.constraint)
    }
}

pub fn handle_constraint(handle: MoveHandle) -> MoveConstraint {
    match handle {
        MoveHandle::Axis(axis) | MoveHandle::AxisScale(axis) =>
            [MoveConstraint::X, MoveConstraint::Y, MoveConstraint::Z][axis.index()],
        MoveHandle::AnimationRotation(constraint) => constraint,
        _ => MoveConstraint::View,
    }
}

/// 与环切共用逻辑像素。Ctrl 按 10% 吸附，终点留在相邻边内，防止整圈塌缩。
pub fn slide_factor(movement: &Gesture, cursor: Vec2, control: bool) -> f32 {
    if let Some(factor) = movement.parameter { return factor; }
    let pixels = (cursor - movement.start_cursor.unwrap_or(cursor)) * movement.camera.size * movement.camera.inverse_scale;
    let factor = pixels.x / 100.;
    (if control { (factor * 10.).round() / 10. } else { factor }).clamp(-0.99, 0.99)
}

/// 焊接容差按世界米制调节。起点只处理重合点，水平移动与现有建模手柄同尺度。
pub fn merge_distance(movement: &Gesture, cursor: Vec2, control: bool) -> Result<f32, String> {
    if let Some(distance) = movement.parameter { return Ok(distance); }
    let start = movement.start_cursor.unwrap_or(cursor);
    let pixels = (cursor - start) * movement.camera.size * movement.camera.inverse_scale;
    let handle = movement.camera.handle_length(movement.origin).ok_or("合并中心不在有效视口内")?;
    let mut distance = (pixels.x / 80.0 * handle).max(0.0);
    if movement.snapping.active(control) {
        let step = movement.snapping.translation_meters;
        distance = (distance / step).round() * step;
    }
    Ok(distance)
}

impl Intent {
    pub fn changes(&self, current: MeshElementKind) -> bool {
        self.requested_kind.is_some_and(|kind| kind != current) || self.select_all || self.tool_change.is_some()
    }
}

pub struct StepInput {
    pub request: Option<MeshEditAction>,
    pub deferred_confirmation: Option<MoveConfirmation>,
    pub cursor: Option<Vec2>,
    pub pointer_over_viewport: bool,
    pub control: bool,
    pub busy: bool,
}

pub enum Step {
    Idle,
    Refresh(TopologyOperation),
    Preview { cursor: Vec2, control: bool, accumulate: bool },
}

/// B先武装框选，再由一次左键拖动冻结起止；只改选择，不写历史。
#[derive(Debug)]
pub struct BoxSelection {
    pub start: Option<Vec2>,
    pub current: Option<Vec2>,
    pub before: MeshSelection,
    pub add: bool,
    pub subtract: bool,
    pub camera: MoveCamera, // 同时冻结画布尺寸和 DPI，侧栏布局可先于渲染相机改变。
}

pub struct BoxInput<'a> {
    pub camera: MoveCamera,
    pub mouse: &'a ButtonInput<MouseButton>,
    pub primary_active: bool,
    pub keys: &'a mut ButtonInput<KeyCode>,
    pub request: Option<MeshEditAction>,
    pub press: Option<Vec2>,
    pub cursor: Option<Vec2>,
}

pub enum BoxStep {
    Pending,
    Cancel(&'static str),
    Apply { start: Vec2, end: Vec2 },
}

/// 小网格即时拾取与大网格后台拾取共用同一函数，射线查询内部不再跨插件派发。
pub type PickElement = fn(&WorldMesh, MeshElementKind, GizmoCamera, Vec2,
    Option<&std::sync::atomic::AtomicBool>) -> Option<usize>;

/// 所有入口都由同一组手势函数解释输入，主场景和文件标签只负责提供当前画布与来源。
pub struct InputOperations {
    pub pick: PickElement,
    pub update_box: fn(&mut BoxSelection, BoxInput<'_>) -> BoxStep,
    pub in_box: fn(&WorldMesh, MeshElementKind, GizmoCamera, Vec2, Vec2,
        &std::sync::atomic::AtomicBool) -> Result<MeshSelection, String>,
    pub read: fn(Option<MeshEditAction>, &ButtonInput<KeyCode>, bool) -> Intent,
    pub confirm: fn(Option<MeshEditAction>, &ButtonInput<KeyCode>, &ButtonInput<MouseButton>, bool, bool) -> bool,
    pub capture: fn(&mut ButtonInput<KeyCode>, &mut MoveConstraint, &mut Option<MoveConfirmation>, Option<Vec2>, bool),
    pub update_axis: fn(&mut ButtonInput<KeyCode>, &mut MoveConstraint, bool),
    pub advance: fn(&mut Gesture, StepInput, &mut Option<Vec2>) -> Step,
    pub background: fn(&Gesture, bool, bool, usize) -> bool,
}
