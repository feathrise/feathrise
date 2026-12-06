//! 编辑元素、操作工具、固定选择位集与单次变换的冻结身份。

use super::{mesh_geometry::WorldMesh, selection::MeshSelection, topology_ops::{SubdivisionCorner, SubdivisionOptions}};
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
    #[cfg(test)]
    pub(super) fn count(self) -> usize {
        match self {
            Self::Vertex => 8,
            Self::Edge => 12,
            Self::Face => 6,
        }
    }
    #[cfg(test)]
    pub(super) fn all(self) -> MeshSelection {
        MeshSelection::all(self.count())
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
    Inset,
    Bevel,
    LoopCut,
    Knife,
    Subdivide,
    SubdivisionCutsDelta(i8),
    SubdivisionCorner(SubdivisionCorner),
    ToggleSubdivisionNgons,
    SelectAll,
    Cancel,
    Confirm,
}

pub(crate) use feathrise_editor_animation_model::gizmo::MeshEditTool;

/// 折线墙和摆放网格进入同一个点边会话，分别提交各自的作者记录。
#[derive(Debug, Clone)]
pub(super) enum EditRecord {
    Placement(ScenePlacementRecord),
    Wall(Arc<SceneBoundaryPath>),
}

impl EditRecord {
    pub fn placement(&self) -> Option<&ScenePlacementRecord> {
        match self { Self::Placement(record) => Some(record), Self::Wall(_) => None }
    }

    pub fn wall(&self) -> Option<&Arc<SceneBoundaryPath>> {
        match self { Self::Wall(path) => Some(path), Self::Placement(_) => None }
    }
}

#[derive(Debug, Clone)]
pub(super) struct EditTarget {
    pub scene_id: SceneId,
    pub index: usize,
    pub author_revision: u64,
    pub structure_revision: u64,
    pub record: EditRecord,
}

pub(crate) use feathrise_editor_animation_model::gizmo::MoveConstraint;

#[derive(Clone)]
pub(super) struct ElementMove {
    pub before: EditRecord,
    pub preview: EditRecord,
    pub selected_vertices: MeshSelection,
    pub selected_elements: MeshSelection,
    pub origin: Vec3,
    pub start_cursor: Option<Vec2>, // 从工具栏开始时，首次真实视口指针才绑定起点，防止模型跳到按钮处。
    pub camera: MoveCamera,
    pub viewport_size: Vec2,
    pub constraint: MoveConstraint,
    pub handle: Option<MoveHandle>, // 捕获的共用手柄身份，包含平面约束。
    pub tool: MeshEditTool,
    pub topology: Option<TopologyOperation>,
    /// 手柄捕获到释放时提交；G/R/S及拓扑预览采用一次点击或Enter确认的模态操作。
    pub dragging: bool,
    pub valid: bool,
    pub snapping: feathrise_editor_core::EditorSnapSettings,
    pub visual_mesh: Option<Arc<WorldMesh>>,
    pub visual_origin: Option<Vec3>,
    pub result_selection: Option<MeshSelection>,
    pub last_input: Option<(Vec2, bool, MoveConstraint)>,
    pub confirm_pending: bool,
}

impl ElementMove {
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

/// 拓扑操作与原变换共享冻结记录和一次提交；拖动期间绝不把半成品写入作者场景。
#[derive(Debug, Clone, Copy)]
pub(super) enum TopologyOperation {
    Extrude { face: usize, normal: Vec3 },
    Inset,
    Bevel,
    LoopCut,
    Knife,
    Subdivide(SubdivisionOptions),
}

impl TopologyOperation {
    pub fn label(self) -> &'static str {
        match self {
            Self::Extrude { .. } => "挤出",
            Self::Inset => "内插面",
            Self::Bevel => "倒角",
            Self::LoopCut => "环切",
            Self::Knife => "切割",
            Self::Subdivide(_) => "细分",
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
    pub camera: MoveCamera,
    pub viewport_size: Vec2, // 侧栏布局可先于渲染尺寸换代，框选也必须冻结实际节点范围。
}

/// 只缓存当前实例少量活动根；取消只恢复仍归同一记录所有的根，不扫描场景。
#[derive(Clone, Debug)]
pub(super) struct HiddenRoot {
    pub entity: Entity,
    pub visibility: Visibility,
    pub visibility_intent: Option<crate::ui::scene_objects::PlacementVisibilityIntent>, // 无资源旧夹具与生产根的显隐意图明确分开。
}
