//! 编辑元素、操作工具、动态选区与单次变换的冻结身份。

use super::{mesh_geometry::WorldMesh, native_source::{NativeOrigin, NativeSource}, selection::MeshSelection, topology_ops::{SubdivisionCorner, SubdivisionOptions}};
use crate::viewport::{modes::ViewportMode, placement_move::{MoveCamera, MoveHandle}};
use bevy::prelude::*;
use feathrise_scene_content::{SceneBoundaryPath, SceneId, ScenePlacementRecord};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum MeshElementKind {
    #[default]
    Vertex,
    Edge,
    Face,
}

impl MeshElementKind {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Vertex => "点",
            Self::Edge => "边",
            Self::Face => "面",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MeshEditAction {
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
pub(crate) enum UvMode {
    #[default]
    Island,
    Face,
    Edge,
    Move,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UvAction {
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
pub(crate) enum MeshSurfaceAction {
    Uv(UvAction),
    Check(UvCheck),
    Nodes(super::NodeAction),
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
pub(crate) enum UvCheck {
    Toggle,
    Overlap,
    Stretch,
    Collapsed,
    Missing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum PaintAction {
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

pub(crate) use feathrise_editor_animation_model::gizmo::MeshEditTool;

/// 只保留用户明确选择的来源。场景需要实例身份，文件加载中可能尚未生成显示实体。
pub(super) enum EntrySource {
    // 实例未生成时先冻结作者选择。发现实体后立即升级到完整场景身份。
    Choice {
        scene: SceneId, revision: u64, structure: u64,
        key: crate::ui::scene_context_menu::SceneObjectKey,
        root: Option<Entity>,
        publication: Option<crate::ui::scene_source_glb::SourcePublication>,
        edits: crate::authoring::source_glbs::SourceGlbEdits,
    },
    Scene(super::native_source::SceneNativeEntry),
    File(FileSelection),
}

#[derive(Clone)]
pub(super) struct FileSelection {
    pub binding: crate::ui::asset_preview::gltf_tree::TreeItemBinding,
    pub node: usize,
    pub document: Option<Arc<feathrise_editor_animation_model::data::AnimationDocument>>,
}

/// 一个状态机持有不同来源的冻结身份，读取及提交由各自作者事务处理。
#[derive(Clone)]
pub(super) enum EditTarget {
    Scene(SceneTarget),
    Native(NativeTarget),
}

impl EditTarget {
    /// 参数只用于生成初始几何。进入建模后，三种入口冻结完全相同的浮点图元和面角。
    pub fn draft(&self) -> MeshDraft {
        let source = match self {
            Self::Scene(target) => &target.source,
            Self::Native(target) => &target.source,
        };
        MeshDraft::new(source.as_ref().expect("活动网格已就绪").clone(), None)
    }

    pub fn scene(&self) -> Option<&SceneTarget> {
        match self { Self::Scene(target) => Some(target), Self::Native(_) => None }
    }
    pub fn scene_mut(&mut self) -> Option<&mut SceneTarget> {
        match self { Self::Scene(target) => Some(target), Self::Native(_) => None }
    }
}

/// 直接摆放没有独立的 glTF 子实体，根本身就是节点。姿态取自本帧的实际显示实例。
#[derive(Clone, Copy, PartialEq)]
pub(super) struct DirectInstance {
    pub root: Entity,
    pub world: Mat4,
}

/// 空气墙直接编辑作者记录。内置配方等真实实例出现后才按其世界姿态读取。
#[derive(Clone)]
pub(super) enum SceneBinding {
    Boundary(Arc<SceneBoundaryPath>),
    Builtin(Option<DirectInstance>),
}

#[derive(Clone)]
pub(super) struct SceneTarget {
    pub scene_id: SceneId,
    pub index: usize,
    pub author_revision: u64,
    pub structure_revision: u64,
    pub record: ScenePlacementRecord,
    pub binding: SceneBinding,
    pub source: Option<Arc<NativeSource>>,
}

impl SceneTarget {
    pub fn boundary(&self) -> Option<&Arc<SceneBoundaryPath>> {
        match &self.binding { SceneBinding::Boundary(path) => Some(path), _ => None }
    }
}

#[derive(Clone)]
pub(super) struct NativeTarget {
    pub origin: NativeOrigin,
    /// 节点属于哪个已认领的可见实例；同源多实例不能共用手势票据。
    pub root: Entity,
    pub node: usize,
    pub entity: Entity,
    pub world: Mat4,
    pub source: Option<Arc<NativeSource>>,
    pub pending_commit: Option<PendingCommit>,
}

/// 松手后只保留已显示的元素位置与选区，不能拿它替代待历史确认的工作网格。
pub(super) struct ConfirmedOverlay {
    pub mesh: Arc<WorldMesh>,
    pub selection: Option<(MeshElementKind, MeshSelection)>,
    pub origin: Option<Vec3>,
}

/// 选区和此次提交一起生效。只有历史确实采用该候选，才能向下一版网格迁移。
#[derive(Clone)]
pub(super) struct PendingCommit {
    pub receipt: CommitReceipt,
    pub selection: super::selection::SelectionTransfer,
}

#[derive(Clone)]
pub(super) enum CommitReceipt {
    /// 主场景就地提交，外链网格还需要等到对应的请求回执。
    Scene { request: Option<u64>, expected: crate::authoring::source_glbs::SourceGlbEdits },
    /// 文件任务完成后保留实际采用的工作文档，避免把迟到的选区套到下一笔修改上。
    PendingFile(Arc<feathrise_editor_animation_model::data::AnimationDocument>),
    File(Arc<feathrise_editor_animation_model::data::AnimationDocument>),
}

/// 全部手势只维护一种图元变更。空气墙确认时需要把浮点结果交给边界文档。
#[derive(Clone)]
pub(super) struct MeshDraft {
    pub source: Arc<NativeSource>,
    pub change: Option<NativeChange>,
    pub boundary: Option<Arc<NativeSource>>,
}

pub(super) use crate::authoring::source_glbs::NativeChange;

impl MeshDraft {
    pub fn new(source: Arc<NativeSource>, change: Option<NativeChange>) -> Self {
        Self { source, change, boundary: None }
    }

    pub fn scene(&self) -> Result<&ScenePlacementRecord, String> {
        match &self.boundary.as_ref().unwrap_or(&self.source).origin {
            NativeOrigin::Boundary(record) => Ok(record),
            _ => Err("当前不是边界网格".into()),
        }
    }
}

pub(crate) use feathrise_editor_animation_model::gizmo::MoveConstraint;

/// 资源短暂未收口时冻结启动手势所需的选区和网格；不发布任何临时几何。
#[derive(Clone)]
pub(super) struct WaitingSourceStart {
    pub pick: Option<Arc<WaitingSourcePick>>,
    pub kind: MeshElementKind,
    pub tool: ViewportMode,
    pub mesh: Arc<WorldMesh>,
}

/// 资源事件收口前只冻结选择意图；完整来源复验后才公布结果。
pub(super) struct WaitingSourcePick {
    pub mesh: Arc<WorldMesh>,
    pub original: MeshSelection,
    pub proposed: MeshSelection,
    pub kind: MeshElementKind,
    pub tool: ViewportMode,
    pub camera: MoveCamera,
    #[cfg(feature = "validation")]
    pub serial: u64,
}

#[derive(Clone, Copy)]
pub(super) struct MoveConfirmation {
    pub cursor: Option<Vec2>,
    pub control: bool,
}

#[derive(Clone)]
pub(super) struct ElementMove {
    pub before: MeshDraft,
    pub preview: MeshDraft,
    pub selected_vertices: MeshSelection,
    pub selected_elements: MeshSelection,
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
    pub visual_mesh: Option<Arc<WorldMesh>>,
    pub visual_origin: Option<Vec3>,
    pub result_selection: Option<(MeshElementKind, MeshSelection)>,
    /// 仅在后台候选被采用时更新，旧画面可稳定显示到下一份候选完成。
    pub surface_ticket: u64,
    pub last_input: Option<(Vec2, bool, MoveConstraint)>,
    pub confirm_pending: bool,
    /// 快速拖动或等待来源校验时，先保存释放落点，下一次计算仍使用该位置与吸附状态。
    pub confirmation: Option<MoveConfirmation>,
    /// 仅等待来源事件的初始按键使用；已有手势的常规等待仍沿用原确认流程。
    pub waiting_source: Option<WaitingSourceStart>,
}

impl ElementMove {
    /// 拖动和松手后的交接画面共用同一支点。拓扑预览没有变换手柄。
    pub fn display_origin(&self) -> Option<Vec3> {
        if self.topology.is_some() { return None; }
        if self.tool == MeshEditTool::Move { self.visual_origin.or(Some(self.origin)) } else { Some(self.origin) }
    }

    pub fn active_handle(&self) -> Option<MoveHandle> {
        self.handle.filter(|handle| handle_constraint(*handle) == self.constraint)
    }
}

pub(super) fn handle_constraint(handle: MoveHandle) -> MoveConstraint {
    match handle {
        MoveHandle::Axis(axis) | MoveHandle::AxisScale(axis) =>
            [MoveConstraint::X, MoveConstraint::Y, MoveConstraint::Z][axis.index()],
        MoveHandle::AnimationRotation(constraint) => constraint,
        _ => MoveConstraint::View,
    }
}

/// 比例编辑按相连边的世界距离衰减，每次手势启动时冻结本次参数。
#[derive(Clone, Copy)]
pub(crate) struct Proportional {
    pub enabled: bool,
    pub radius: f32,
    pub linear: bool,
}

impl Default for Proportional {
    fn default() -> Self { Self { enabled: false, radius: 1.0, linear: false } }
}

/// 增减细分级数和镜像开关都以原始控制网格为基准，只有显式应用才固化几何。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ModifierAction { Mirror, Subdivision(i8), ToggleBase, Apply, Remove }

/// 点、边、面的增删和接合统一从当前选择生成候选，选择模式决定删除范围。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ShapeEdit {
    Mirror,
    Delete,
    Merge,
    MergeByDistance,
    Fill,
    Bridge,
    SubdivisionSurface,
    ShadeSmooth,
    RecalculateNormals,
    FlipNormals,
    Retopologize,
    RotateEdge,
}

impl ShapeEdit {
    /// 菜单、快捷键和后台计算共用前置条件，环是否完整由后台按真实拓扑检查。
    pub(crate) fn unavailable(self, kind: MeshElementKind, count: usize) -> Option<&'static str> {
        use MeshElementKind::*;
        match self {
            Self::FlipNormals if kind != Face || count == 0 => Some("请在面模式选择要翻转法线的面"),
            Self::Retopologize if kind != Face || count == 0 => Some("请在面模式选择要重新布线的区域"),
            Self::RotateEdge if kind != Edge || count == 0 => Some("请在边模式选择相邻三角形之间的共边"),
            Self::Delete if count == 0 => Some("请先选择要删除的点、边或面"),
            Self::Mirror if kind != Face || count == 0 => Some("请在面模式选择要镜像的一侧"),
            Self::Merge | Self::MergeByDistance if kind != Vertex || count < 2 =>
                Some("请在点模式选择至少两个顶点"),
            Self::Fill if kind == Face || count < 3 => Some("请选择开口边界上的一圈边或顶点"),
            Self::Bridge if kind == Face || count < 6 => Some("请选择两个开口边环的边或顶点"),
            _ => None,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Mirror => "镜像复制 X",
            Self::Delete => "删除所选",
            Self::Merge => "合并到中心",
            Self::MergeByDistance => "按距离合并",
            Self::Fill => "填充面",
            Self::Bridge => "桥接边环",
            Self::SubdivisionSurface => "细分曲面",
            Self::ShadeSmooth => "平滑着色",
            Self::RecalculateNormals => "重算法线",
            Self::FlipNormals => "翻转法线",
            Self::Retopologize => "重拓扑",
            Self::RotateEdge => "翻转共边",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SculptTip { Raise, Lower, Smooth, Flatten, Grab }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SculptAction {
    Toggle, Exit, Tip(SculptTip), Radius(bool), Strength(bool), Mask,
}

/// 半径统一使用逻辑像素，强度以百分比显示。手势中冻结按下时的工具、修饰键和遮罩。
#[derive(Clone, Copy, Debug)]
pub(crate) struct SculptBrush {
    pub active: Option<SculptTip>,
    pub radius: f32,
    pub strength: u8,
    pub mask: bool,
}

impl Default for SculptBrush {
    fn default() -> Self { Self { active: None, radius: 64.0, strength: 25, mask: false } }
}

/// 预览统计由后台针对冻结选区生成。滑块换代时清空旧计数，避免把旧候选当成当前角度的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct JoinCounts {
    pub triangles: usize,
    pub quads: usize,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct QuadPreview {
    pub degrees: u8,
    pub counts: Option<JoinCounts>,
}

impl Default for QuadPreview {
    fn default() -> Self { Self { degrees: 15, counts: None } }
}

/// 拓扑操作与原变换共享冻结记录和一次提交；拖动期间绝不把半成品写入作者场景。
#[derive(Debug, Clone, Copy)]
pub(super) enum TopologyOperation {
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

/// B先武装框选，再由一次左键拖动冻结起止；只改选择，不写历史。
#[derive(Debug)]
pub(super) struct BoxSelection {
    pub start: Option<Vec2>,
    pub current: Option<Vec2>,
    pub before: MeshSelection,
    pub add: bool,
    pub subtract: bool,
    pub camera: MoveCamera, // 同时冻结画布尺寸和 DPI，侧栏布局可先于渲染相机改变。
}
