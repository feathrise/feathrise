//! 对象画布加载仅一份在途任务；完成值冻结对象定义、场景修订与请求票据。
use feathrise_editor_scene_queries::terrain::TerrainTools;
use super::TerrainCanvas;
use bevy::{prelude::*, tasks::Task};
use feathrise_scene_content::{SceneId, SceneSurfaceAsset, SceneTerrainObject, SceneVegetationAsset, TerrainId};
use std::sync::{Arc, Weak};
use crate::ui::scene_context_menu::{FillVegetationPreset, SceneObjectKey, SceneObjectTarget};
pub(super) struct Pending {
    pub scene_id: SceneId,
    pub revision: u64,
    pub index: usize,
    pub object: Arc<SceneTerrainObject>,
    pub tree_layer: bool,
    pub cancelled: bool,
    pub parked: Option<Weak<TerrainCanvas>>,
    pub task: Task<Result<TerrainCanvas, String>>,
}
#[derive(Resource, Default)]
pub(crate) struct TerrainDocumentTask {
    pub reloads: std::collections::VecDeque<String>,
    pub requested: Option<TerrainId>,
    pub(crate) tree_layer: Option<TreeLayerRequest>,
    pub(crate) tree_layer_ready: Option<TreeLayerRequest>,
    pub(super) pending: Option<Pending>,
    /// 大画布的迟到结果在后台退役；真实释放完成前仍占用同一载入槽。
    pub(super) retirement: Option<Task<()>>,
}

/// 浏览行只有文件元数据，进入画布后才授予作者选择与编辑资格。
#[derive(Clone)]
pub(crate) struct TreeLayerRequest {
    pub target: SceneObjectTarget,
    pub action: TreeLayerAction,
    pub selection_ticket: Option<u64>,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum TreeLayerAction {
    Select,
    Focus,
    Visibility,
    Author(crate::types::EditorAction),
    FillVegetation(FillVegetationPreset),
}

impl TreeLayerAction {
    pub fn selects(&self) -> bool { matches!(self, Self::Select | Self::Focus) }
}

impl TreeLayerRequest {
    pub(super) fn source_index(&self) -> Option<usize> {
        match self.target.key {
            SceneObjectKey::Vegetation { cold, .. } => cold.map(|(index, _)| index),
            SceneObjectKey::Surface { cold, .. } => cold.map(|(index, _)| index),
            _ => None,
        }
    }

    fn same_source(&self, other: &Self) -> bool {
        self.target.scene_id == other.target.scene_id && self.target.revision == other.target.revision
            && match (&self.target.key, &other.target.key) {
                (SceneObjectKey::Surface { cold: left, .. }, SceneObjectKey::Surface { cold: right, .. }) => left == right,
                (SceneObjectKey::Vegetation { cold: left, .. }, SceneObjectKey::Vegetation { cold: right, .. }) => left == right,
                _ => false,
            }
    }

    pub(super) fn uses_source(&self, old: &SceneTerrainObject, current: &SceneTerrainObject) -> bool {
        match self.target.key {
            SceneObjectKey::Surface { .. } => old.surface_path == current.surface_path,
            _ => old.vegetation_path == current.vegetation_path,
        }
    }

    pub(crate) fn definition_current(&self, draft: &super::super::EditorSceneDraft,
        catalog: &crate::ui::scene_layers::VegetationCatalogAssets) -> bool {
        self.layer(catalog.surface_row_definition(draft, &self.target.key),
            catalog.row_definition(draft, &self.target.key)).is_some()
    }

    fn layer<'a>(&self, surface: Option<&'a SceneSurfaceAsset>,
        vegetation: Option<&'a SceneVegetationAsset>) -> Option<(&'a String, bool)> {
        match &self.target.key {
            SceneObjectKey::Surface { index, id, .. }
                if matches!(self.action, TreeLayerAction::Select | TreeLayerAction::FillVegetation(_)) => {
                let layer = surface?.layers.get(*index).filter(|layer| &layer.id == id)?;
                Some((&layer.label, false))
            }
            SceneObjectKey::Vegetation { index, id, output, .. } => {
                let asset = vegetation?;
                if *output {
                    if !self.action.selects() || asset.authoring.is_some() { return None; }
                    let layer = asset.layers.get(*index).filter(|layer| &layer.id == id)?;
                    return Some((&layer.label, false));
                }
                let layer = asset.authoring.as_ref()?.layers.get(*index).filter(|layer| &layer.id == id)?;
                if layer.locked && matches!(self.action, TreeLayerAction::Author(edit)
                    if edit != crate::types::EditorAction::VegetationToggleLocked) { return None; }
                Some((&layer.label, layer.locked))
            }
            _ => None,
        }
    }

    pub(super) fn adopt(&mut self, surface: Option<&SceneSurfaceAsset>,
        vegetation: Option<&SceneVegetationAsset>) -> bool {
        // 完整加载后按同一规则再查一次稳定层，定义改变或丢失就不交换作者槽。
        let Some((label, locked)) = self.layer(surface, vegetation)
            else { return false; };
        self.target.name.clone_from(label);
        self.target.locked = locked;
        match &mut self.target.key {
            SceneObjectKey::Vegetation { cold, .. } => *cold = None,
            SceneObjectKey::Surface { cold, .. } => *cold = None,
            _ => unreachable!(),
        }
        true
    }
}

impl TerrainDocumentTask {
    pub(crate) fn queue_tree_layer(&mut self, intent: TreeLayerRequest) {
        if !self.tree_layer.as_ref().is_some_and(|current| current.same_source(&intent)) {
            self.cancel_tree_layer(None);
        }
        self.requested = None;
        self.tree_layer_ready = None;
        self.tree_layer = Some(intent);
    }

    pub(crate) fn cancel_tree_layer(&mut self, draft: Option<&mut super::super::EditorSceneDraft>) {
        self.tree_layer = None;
        self.tree_layer_ready = None;
        // 原后台句柄仍占用单槽。即使重选相同 ID，也不能重新采用热更新或换选前的结果。
        if let Some(pending) = self.pending.as_mut().filter(|pending| pending.tree_layer) {
            pending.cancelled = true;
            if let Some(draft) = draft.filter(|draft| draft.scene_id == pending.scene_id) {
                draft.terrain_documents.loading = false;
            }
        }
    }

    /// 单槽可能仍在结束上一网格的载入；等待选择只能观察属于自己这张画布的开始/结束。
    pub(crate) fn loading_for(&self, map: &SceneId, id: &TerrainId, index: usize, revision: u64) -> bool {
        self.pending.as_ref().is_some_and(|pending| pending.scene_id == *map
            && pending.object.id == *id && pending.index == index && pending.revision == revision)
    }

    #[cfg(test)]
    pub(crate) fn pause_pending_for_tests(&mut self) -> Task<Result<TerrainCanvas, String>> {
        let pending = self.pending.as_mut().expect("先启动真实画布载入再延后采用");
        // 挂起future不占计算/IO线程；测试保留真实Task及全部来源身份，只控制它何时回到采用槽。
        std::mem::replace(&mut pending.task,
            bevy::tasks::IoTaskPool::get().spawn(std::future::pending::<Result<TerrainCanvas, String>>()))
    }

    #[cfg(test)]
    pub(crate) fn resume_pending_for_tests(&mut self, work: Task<Result<TerrainCanvas, String>>) {
        self.pending.as_mut().expect("延迟期间原画布槽必须仍在途").task = work;
    }
}

/// 完整笔划和删层必须先收口，不能在载入完成帧交换它们仍在修改的像素槽位。
#[derive(bevy::ecs::system::SystemParam)]
pub(crate) struct CanvasIdle<'w> {
    surface: Option<Res<'w, super::super::resources::SurfaceBrushStroke>>,
    vegetation: Option<Res<'w, super::super::resources::VegetationBrushStroke>>,
    vegetation_cross: Option<Res<'w, super::super::vegetation_paint_scope::VegetationPaintState>>,
    vegetation_layers: Option<Res<'w, crate::ui::vegetation_layers::VegetationBlankLayerAllocation>>,
    water: Option<Res<'w, super::super::resources::WaterBrushStroke>>,
    terrain: Option<Res<'w, super::super::resources::TerrainBrushStroke>>,
    puddles: Option<Res<'w, super::super::PuddleAuthoringState>>,
    surface_task: Option<Res<'w, super::super::surface_layer_edit::SurfaceLayerEditTask>>,
    sparse: Option<Res<'w, super::super::sparse_terrain::SparseTerrainAuthoringState>>,
}
impl CanvasIdle<'_> {
    pub fn busy(&self, session: &super::super::EditorAuthoringSession) -> bool {
        session.preset_delete_pending()
            || self.vegetation_layers.as_ref().is_some_and(|state| state.busy())
            || self.surface.as_ref().is_some_and(|stroke| stroke.active)
            || self.vegetation_cross.as_ref().is_some_and(|state| state.busy())
            || self.vegetation.as_ref().is_some_and(|stroke| stroke.active)
            || self.water.as_ref().is_some_and(|stroke| stroke.active)
            || self.terrain.as_ref().is_some_and(|stroke| stroke.active)
            || self.puddles.as_ref().is_some_and(|puddles| puddles.busy())
            || self
                .surface_task
                .as_ref()
                .is_some_and(|task| task.is_deleting())
            || self
                .sparse
                .as_ref()
                .is_some_and(|sparse| !sparse.document_can_park())
            || vegetation_compile_pending(session)
    }
}

fn vegetation_compile_pending(session: &super::super::EditorAuthoringSession) -> bool {
    // 停放前必须保存“同一修订的作者图和正式输出”。干净载入的初始化编译不阻止切换，
    // 删除末作者层仍由结构脏标记覆盖，不能因作者脏集合为空而把旧正式密度一起保存。
    session.vegetation_compiled_revision != session.vegetation_revision
        && session.draft.as_ref().is_some_and(|draft| {
            super::super::vegetation_compile::density_canvas_is_active(draft)
                && draft
                .vegetation
                .as_ref()
                .is_some_and(|vegetation| vegetation.authoring.is_some())
                && (draft.terrain_documents.active_dirty
                    || !draft.vegetation_author_dirty_layers.is_empty())
        })
}

/// 只读借用当前 App 的地形操作表。单系统夹具不装完整插件组，也运行同一后端。
#[derive(bevy::ecs::system::SystemParam)]
pub(crate) struct TerrainBackend<'w>(Option<bevy::prelude::Res<'w, TerrainTools>>);

impl TerrainBackend<'_> {
    /// 采集可以早于地形插件启动。只认当前 App 已安装的表，缺失时保留等待状态。
    pub(crate) fn ground(&self) -> Option<&'static feathrise_editor_scene_queries::terrain_ground::GroundOperations> {
        self.0.as_deref().map(|tools| tools.ground)
    }

    pub(crate) fn tools(&self) -> TerrainTools {
        #[cfg(test)]
        if self.0.is_none() {
            return feathrise_editor_terrain::TERRAIN_TOOLS;
        }
        *self.0.as_deref().expect("地形编辑需要安装 TerrainEditorPlugin")
    }
}
