//! 网格任务完成后交给文档会话的候选，槽位与票据由共享调度维护。

use super::{mesh_geometry::WorldMesh, native_source::NativeSource, selection::{MeshSelection, SelectionTransfer},
    selection_geometry::SelectionGeometry, types::MeshDraft};
use bevy::prelude::*;
use feathrise_scene_content::ScenePlacementRecord;
use std::sync::{Arc, atomic::AtomicBool};

pub(super) use feathrise_editor_mesh_model::{IMMEDIATE_VERTICES, check_cancel, jobs::{CommitGuard, JobKind}};
pub(super) type MeshEditJobs = feathrise_editor_mesh_model::jobs::MeshJobs<Prepared>;

/// 后台已完成的同一笔修改，仅历史所属者和实例投影策略不同。
pub(super) enum DocumentCommit {
    File {
        after: Arc<feathrise_editor_animation_model::data::AnimationDocument>,
        kind: feathrise_editor_animation_model::resources::MeshCommitKind,
    },
    Scene(Box<crate::authoring::source_glbs::PreparedSceneMeshEdit>),
}

pub(super) enum Prepared {
    Checked(super::modeling::Inspection),
    Commit(Option<(DocumentCommit, super::selection::SelectionTransfer)>),
    PaintSample(Arc<NativeSource>, [u8; 3]),
    MaterialNodes(Arc<NativeSource>, super::material_nodes::NodePanel),
    Texture(Arc<[u8]>),
    NativeSource { source: Arc<NativeSource>, mesh: Arc<WorldMesh>, selection: SelectionGeometry,
        scene: Option<Arc<crate::authoring::source_glbs::surface::SurfaceDraft>> },
    AuthorSource { record: ScenePlacementRecord, source: Arc<NativeSource>, mesh: Arc<WorldMesh>, selected: MeshSelection },
    Topology {
        join: Option<super::types::JoinCounts>,
        draft: MeshDraft,
        selected: MeshSelection,
        mesh: Arc<WorldMesh>,
        visual: Option<Mesh>,
    },
    Motion {
        draft: MeshDraft,
        mesh: Arc<WorldMesh>,
        visual: Option<Mesh>,
        origin: Option<Vec3>,
        selected: Option<MeshSelection>,
    },
    SelectionGeometry(SelectionGeometry),
}

impl Prepared {
    /// 新工作网格第一帧就要绘制手柄。选区映射、去重顶点和支点在同一读取任务内完成。
    pub(super) fn native_source(source: NativeSource, mesh: Arc<WorldMesh>,
        scene: Option<Arc<crate::authoring::source_glbs::surface::SurfaceDraft>>,
        previous: SelectionTransfer, cancel: &AtomicBool) -> Result<Self, String> {
        let (kind, selected) = previous.restore(&mesh, cancel)?;
        let selection = SelectionGeometry::build(&mesh, kind, selected, false, cancel)?;
        Ok(Self::NativeSource { source: Arc::new(source), mesh, selection, scene })
    }
}
