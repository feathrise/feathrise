//! 网格工具栏与三维交互共享操作类型、可调参数及笔触快照，文档和提交归各自会话所有。
use crate::{JoinCounts, MeshElementKind, ShapeEdit, SubdivisionCorner, SubdivisionOptions,
    brush::{BrushOperations, SculptTip}, geometry::WorldMesh, selection::MeshSelection};
use bevy::math::Vec3;
use feathrise_editor_core::viewport::ViewportMode;
use serde::{Deserialize, Serialize};
use std::sync::atomic::AtomicBool;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeshEditAction {
    Toggle,
    Kind(MeshElementKind),
    Tool(ViewportMode),
    Move,
    Rotate,
    Scale,
    BoxSelect,
    Extrude,
    Shape(ShapeEdit),
    ToggleSymmetry,
    SnapTarget(MeshElementKind),
    ToggleProportional,
    ProportionalRadius(bool),
    ToggleLinearFalloff,
    Sculpt(SculptAction),
    Inset,
    Bevel,
    LoopCut,
    SelectLoop { ring: bool },
    Slide,
    Inspect,
    SelectIssue(super::quality::Issue),
    Modifier(ModifierAction),
    Object(ObjectAction),
    Precision(crate::precision::Action),
    AdjustParameter(i8),
    PointerParameter,
    Knife,
    Subdivide,
    JoinTriangles,
    JoinAngle(u8),
    SubdivisionCutsDelta(i8),
    SubdivisionCorner(SubdivisionCorner),
    ToggleSubdivisionNgons,
    Surface(MeshSurfaceAction),
    SelectAll,
    Cancel,
    Confirm,
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub enum UvMode {
    #[default]
    Island,
    Face,
    Edge,
    Move,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UvAction {
    Expand,
    Mode(UvMode),
    Fit,
    Zoom(i8),
    Mark(bool),
    UnwrapSeams,
    Pack,
    CommitMove,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeshSurfaceAction {
    Uv(UvAction),
    Check(UvCheck),
    Nodes(NodeAction),
    Paint(PaintAction),
    Toggle,
    Unwrap,
    Translate(i8, i8),
    Rotate(i8),
    Scale(i8),
    StepMaterial(i8),
    Palette,
    Color(usize),
    NewMaterial,
    Assign,
    Texture,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UvCheck {
    Toggle,
    Overlap,
    Stretch,
    Collapsed,
    Missing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PaintAction {
    Toggle,
    #[default]
    Brush,
    Erase,
    Fill,
    Sample,
    Radius(i8),
    Mirror,
    Blank,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum NodeKind {
    Color,
    Checker,
    Gradient,
    Noise,
    Mix,
    Multiply,
}

impl NodeKind {
    pub fn title(self) -> &'static str {
        match self {
            Self::Color => "颜色",
            Self::Checker => "棋格",
            Self::Gradient => "渐变",
            Self::Noise => "噪波",
            Self::Mix => "混合",
            Self::Multiply => "正片叠底",
        }
    }
    pub fn blend(self) -> bool {
        matches!(self, Self::Mix | Self::Multiply)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NodeAction {
    Toggle,
    Add(NodeKind),
    Remove,
    Select(i8),
    Link(usize),
    Adjust(i8),
    Output(usize),
    Load,
    Apply,
    Tint,
}

/// 比例编辑按相连边的世界距离衰减，每次手势启动时冻结本次参数。
#[derive(Clone, Copy)]
pub struct Proportional {
    pub enabled: bool,
    pub radius: f32,
    pub linear: bool,
}

impl Default for Proportional {
    fn default() -> Self { Self { enabled: false, radius: 1.0, linear: false } }
}

/// 方向只由活动网格 A 和作者标记的 B 决定，差集固定为 A 减 B。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BooleanOperation { Union, Difference, Intersection }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObjectAction {
    MarkOperand,
    ClearOperand,
    Separate,
    Join,
    Boolean(BooleanOperation),
}

/// 各参数都在原始控制网格上重算，只有显式应用才固化几何。
/// 厚度、倒角宽度以毫米增减，阵列步距以 0.1 米增减。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModifierAction {
    Mirror, Subdivision(i8), Solidify(i8), Array(i8), Axis, Spacing(i8), Bevel(i8), Segments(i8),
    ToggleBase, Apply, Remove,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SculptAction {
    Toggle, Exit, Tip(SculptTip), Radius(bool), Strength(bool), Mask,
}

/// 半径统一使用逻辑像素，强度以百分比显示。手势中冻结按下时的工具、修饰键和遮罩。
#[derive(Clone, Copy, Debug)]
pub struct SculptBrush {
    pub active: Option<SculptTip>,
    pub radius: f32,
    pub strength: u8,
    pub mask: bool,
}

impl Default for SculptBrush {
    fn default() -> Self { Self { active: None, radius: 64.0, strength: 25, mask: false } }
}

/// 预览统计由后台针对冻结选区生成。滑块换代时清空旧计数，避免把旧候选当成当前角度的结果。
#[derive(Debug, Clone, Copy)]
pub struct QuadPreview {
    pub degrees: u8,
    pub counts: Option<JoinCounts>,
}

impl Default for QuadPreview {
    fn default() -> Self { Self { degrees: 15, counts: None } }
}

/// 拓扑操作与原变换共享冻结记录和一次提交；拖动期间绝不把半成品写入作者场景。
#[derive(Debug, Clone, Copy)]
pub enum TopologyOperation {
    Sculpt(SculptBrush),
    Extrude { normal: Vec3 },
    Shape(ShapeEdit),
    Inset,
    Bevel,
    LoopCut,
    Slide,
    Knife,
    Subdivide(SubdivisionOptions),
    JoinTriangles(QuadPreview),
}

impl TopologyOperation {
    pub fn label(self) -> &'static str {
        match self {
            Self::Sculpt(_) => "雕刻",
            Self::Extrude { .. } => "挤出",
            Self::Shape(edit) => edit.label(),
            Self::Inset => "内插面",
            Self::Bevel => "倒角",
            Self::LoopCut => "环切",
            Self::Slide => "边环滑移",
            Self::Knife => "切割",
            Self::Subdivide(_) => "细分",
            Self::JoinTriangles(_) => "三角面转四边面",
        }
    }
}

impl SculptBrush {
    pub fn adjust(&mut self, action: SculptAction) -> String {
        match action {
            SculptAction::Toggle => self.active = self.active.is_none().then_some(SculptTip::Raise),
            SculptAction::Exit => self.active = None,
            SculptAction::Tip(tip) => self.active = Some(tip),
            SculptAction::Mask => self.mask = !self.mask,
            SculptAction::Radius(increase) => {
                let radius = self.radius * if increase { 1.25 } else { 0.8 };
                if radius.is_finite() {
                    self.radius = radius.max(1.0);
                }
            }
            SculptAction::Strength(increase) => {
                self.strength = self
                    .strength
                    .saturating_add_signed(if increase { 5 } else { -5 })
                    .clamp(5, 100);
            }
        }
        let Some(tip) = self.active else {
            return "已退出雕刻".into();
        };
        let scope = if self.mask {
            "仅选区"
        } else {
            "可见表面"
        };
        format!(
            "{} · {scope} · 半径 {:.0} px · 力度 {}% · 拖动雕刻，Ctrl 反向，Shift 平滑",
            tip.label(),
            self.radius,
            self.strength
        )
    }

    pub fn freeze(mut self, reverse: bool, smooth: bool) -> Self {
        self.active = match self.active {
            _ if smooth => Some(SculptTip::Smooth),
            Some(SculptTip::Raise) if reverse => Some(SculptTip::Lower),
            Some(SculptTip::Lower) if reverse => Some(SculptTip::Raise),
            tip => tip,
        };
        self
    }
}

impl Proportional {
    pub fn adjust(&mut self, action: MeshEditAction) -> String {
        match action {
            MeshEditAction::ToggleProportional => self.enabled = !self.enabled,
            MeshEditAction::ToggleLinearFalloff => self.linear = !self.linear,
            MeshEditAction::ProportionalRadius(increase) => {
                let next = self.radius * if increase { 2.0 } else { 0.5 };
                if !next.is_finite() || next == 0.0 { return "半径已达可表示的精度范围".into(); }
                self.radius = next;
            }
            _ => unreachable!("只有比例编辑控件可以调整衰减"),
        }
        if !self.enabled { return "已关闭比例编辑".into(); }
        let falloff = if self.linear { "线性" } else { "平滑" };
        format!("比例编辑 · 沿相连边衰减 · 半径 {} 米 · {falloff}", self.radius)
    }

    /// 只在原手势的后台候选中调用，结果不改变用户的选择。空权重表表示只有选区受全量变换。
    pub fn influence(&self, operations: &BrushOperations, mesh: &WorldMesh, selected: &MeshSelection, cancel: &AtomicBool)
        -> Result<(MeshSelection, Vec<f32>), String> {
        if !self.enabled || selected.len() == mesh.vertices.len() { return Ok((selected.clone(), Vec::new())); }
        (operations.influence)(mesh, selected, self.radius, self.linear, cancel)
    }
}
