//! 编辑元素、操作工具、动态选区与单次变换的冻结身份。

use super::{mesh_geometry::WorldMesh, native_source::{NativeOrigin, NativeSource}, selection::MeshSelection};
use crate::viewport::{modes::ViewportMode, placement_move::MoveCamera};
use bevy::prelude::*;
use feathrise_scene_content::{SceneBoundaryPath, SceneId, ScenePlacementRecord};
use std::sync::Arc;

pub(crate) use feathrise_editor_mesh_model::{JoinCounts, MeshElementKind, ShapeEdit};
#[cfg(any(test, feature = "validation"))]
pub(crate) use feathrise_editor_mesh_model::brush::SculptTip;

pub(crate) use feathrise_editor_mesh_model::tools::*;
pub(super) use feathrise_editor_mesh_model::gesture::{Gesture, MoveConfirmation, handle_constraint};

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

#[derive(Clone)]
pub(super) struct ElementMove {
    pub gesture: Gesture,
    pub before: MeshDraft,
    pub preview: MeshDraft,
    pub visual_mesh: Option<Arc<WorldMesh>>,
    pub visual_origin: Option<Vec3>,
    pub result_selection: Option<(MeshElementKind, MeshSelection)>,
    /// 画面回执与同一份候选一起采用。
    pub surface_ticket: u64,
    /// 仅在等待来源校验时保留最初的按键和选择。
    pub waiting_source: Option<WaitingSourceStart>,
}

impl ElementMove {
    /// 拖动和松手后的交接画面共用同一支点。拓扑预览没有变换手柄。
    pub fn display_origin(&self) -> Option<Vec3> {
        if self.gesture.topology.is_some() { return None; }
        if self.gesture.tool == MeshEditTool::Move { self.visual_origin.or(Some(self.gesture.origin)) } else { Some(self.gesture.origin) }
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
