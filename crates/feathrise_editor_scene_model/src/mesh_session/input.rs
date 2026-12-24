//! 已通过文档身份、焦点和资源核验的单帧输入。交互只产出本次意图，作者文档仍独占提交。
use super::{MeshEditState, types::*, jobs::{JobKind, Prepared}, mesh_geometry::WorldMesh, uv_input::Pointer};
use bevy::prelude::*;
use feathrise_editor_animation_model::gizmo::handles::MoveCamera;
use feathrise_editor_mesh_model::{MeshOperations, gesture::Intent};
use feathrise_editor_ui::CanvasPointer;
use feathrise_scene_content::ScenePlacementRecord;
use std::sync::Arc;

#[derive(Resource, Clone, Copy)]
pub struct MeshSessionOps {
    pub sync_uv: fn(Mut<MeshEditState>, super::uv_preview::Canvas),
    pub dispatch: fn(Interaction, &CanvasPointer, &Pointer, Intent, Ready),
    pub interrupt: fn(&mut MeshEditState, PreviewWorld, Interruption) -> Option<&'static str>,
    pub resume_pick: fn(&mut MeshEditState, PickSource, Option<MoveCamera>, Intent, bool, &mut ButtonInput<KeyCode>) -> Option<&'static str>,
}

#[derive(Clone, Copy)]
pub enum Interruption { Tool, Focus, Instance }

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PickSource { Changed, Busy, Waiting, Ready }

/// 几何和表面操作都在已核验的同一份文档上执行。面号分配在后台写回，成功排队后才切换面板。
pub type SurfaceEdit = Box<dyn FnOnce(&mut feathrise_editor_animation_model::data::GlbStructure,
    &std::sync::atomic::AtomicBool, &super::selection::AssignedFaces) -> Result<bool, String> + Send + Sync>;

pub enum SurfaceCommit {
    Modifier,
    Paint,
    Faces { material: Option<usize> },
}

impl SurfaceCommit {
    pub fn submitted(self, state: &mut MeshEditState) {
        match self {
            Self::Modifier => {
                state.jobs.guard_commit(Some(super::jobs::CommitGuard::Modifier));
                state.sculpt.active = None;
            }
            Self::Paint => {}
            Self::Faces { material } => {
                if let Some(index) = material { state.surface.material = index; }
                state.surface.picker = None;
            }
        }
    }
}

#[derive(Default)]
pub enum DocumentAction {
    #[default]
    None,
    Surface(SurfaceEdit, SurfaceCommit),
    Object(ObjectAction),
    SetOrigin(Vec3),
    PickTexture(super::surface::TexturePick),
    Confirm { keep_preview: bool },
}

pub type Ready = Option<(JobKind, Result<Prepared, String>)>;

pub struct Interaction<'a, 'w, 's> {
    pub ops: MeshOperations,
    pub state: &'a mut MeshEditState,
    pub world: PreviewWorld<'a, 'w, 's>,
    pub status: &'a mut String,
    pub action: &'a mut DocumentAction,
    pub matches_frame: bool,
    pub waiting: bool,
    pub keyboard: &'a mut ButtonInput<KeyCode>,
    pub mesh: Arc<WorldMesh>,
    pub camera: MoveCamera,
    pub cursor: Option<Vec2>,
    pub press_cursor: Option<Vec2>,
    pub pointer_over_viewport: bool,
    pub release_was_captured: bool,
    pub modified: bool,
    pub snapping: feathrise_editor_core::EditorSnapSettings,
    pub request: Option<MeshEditAction>,
    pub starting_while_waiting: bool,
    pub pointer_while_waiting: bool,
    #[cfg(feature = "validation")]
    pub validation_pick_press: bool,
    #[cfg(feature = "validation")]
    pub validation_move_key: bool,
}

/// 手势只能发布当前边界预览或移交废弃候选，不能读取或回写作者文档。
pub struct PreviewWorld<'a, 'w, 's> {
    pub commands: &'a mut Commands<'w, 's>,
    pub meshes: Option<&'a mut ResMut<'w, Assets<Mesh>>>,
    pub bounds: Option<Rect>,
}

impl PreviewWorld<'_, '_, '_> {
    /// 预览、选区和草稿可能持有最后一份邻接表。沿用作者版本的后台批次统一析构。
    pub fn retire(&mut self, old: impl Send + Sync + 'static) {
        self.commands.queue(move |world: &mut World|
            world.get_resource_or_init::<feathrise_editor_core::retirement::AuthoringRetirement>().push(old));
    }

    /// 只有空气墙没有常驻模型。把当前候选交给边界绘制池，实体、材质、描边及回收仍由该池负责。
    pub fn show_prepared(
        &mut self,
        state: &mut MeshEditState,
        record: &ScenePlacementRecord,
        mesh: Mesh,
    ) -> Result<(), String> {
        let target = state.target.as_ref().and_then(|target| target.scene()).ok_or("场景编辑目标失效")?;
        if target.boundary().is_none() { return Err("只有空气墙使用边界预览".into()); }
        let bounds = self.bounds
            .ok_or("场景世界范围无效")?;
        let transform = record.validated_transform(&target.scene_id, bounds)?;
        let meshes = self.meshes.as_deref_mut().ok_or("空气墙网格资源不可用")?;
        if let Some((handle, pose)) = &mut state.wall_preview {
            meshes.insert(handle.id(), mesh).map_err(|error| error.to_string())?;
            *pose = transform;
        } else {
            state.wall_preview = Some((meshes.add(mesh), transform));
        }
        Ok(())
    }

    pub fn restore(&mut self, state: &mut MeshEditState) {
        state.wall_preview = None;
    }

    pub fn cancel_move(&mut self, state: &mut MeshEditState) {
        self.restore(state);
        state.jobs.cancel();
        if let Some(movement) = state.movement.take() { self.retire(movement); }
        state.release_capture = true;
    }
}

impl ElementMove {
    /// 网格、变更和结果选区常由同一候选独占，换代时一起移出输入帧。
    pub fn replace_preview(&mut self, world: &mut PreviewWorld, draft: MeshDraft, mesh: Option<Arc<WorldMesh>>) {
        let old = std::mem::replace(&mut self.preview, draft);
        let previous = std::mem::replace(&mut self.visual_mesh, mesh);
        if previous.is_some() || old.change.is_some() {
            world.retire((old, previous, self.result_selection.take()));
        }
    }
}
