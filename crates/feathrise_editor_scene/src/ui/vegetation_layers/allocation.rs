//! 植被作者层的空白分配、地表取形和模型样本共用唯一后台槽。

use bevy::prelude::*;
use bevy::tasks::{AsyncComputeTaskPool, Task, futures::check_ready};
use feathrise_scene_content::{SceneId, TerrainId, VegetationPresetRegistry};
use feathrise_scene::DynamicMeshProfileRequests;

use crate::authoring::EditorAuthoringSession;
use crate::resources::SceneEditorState;
use crate::types::{EditorAction, EditorTool};
use crate::ui::actions::activate_vegetation_layer;
use crate::ui::gltf_browser::TreeReveal;
use crate::ui::scene_context_menu::SceneObjectKey;

use super::layer_creation::NewLayerCanvas;
use super::operations::{
    apply_vegetation_authoring_action_with_canvas, vegetation_blank_layer_pixel_count,
    PreparedVegetationMutation, adopt_vegetation_authoring_action, prepare_vegetation_authoring_action,
};

struct PendingModelLayer {
    scene_id: SceneId,
    document: crate::authoring::placement_deletion::PlacementDeletionIdentity,
    revision: u64,
    selected: usize,
    terrain: Option<TerrainId>,
    task: Task<Result<PreparedVegetationMutation, String>>,
}

struct PendingVegetationBlankLayer {
    scene_id: SceneId,                       // 切换场景后迟到完成值不得写入另一个场景。
    session_revision: u64,               // 任何中途作者修改都会使当前完成值失效。
    selected_layer: usize,               // 用户换选作者层后不在意外位置插入新层。
    selected_preset_id: Option<String>,  // 用户换选预设后不采用旧尺寸缓冲。
    catalog_revision: u64,               // 目录热更可能改变默认分辨率或输出身份。
    surface_revision: Option<u64>,       // 地表取形完成前，原地表作者源必须保持同一代。
    task: Task<Result<NewLayerCanvas, String>>, // 全局唯一分配槽提供明确内存背压。
}

/// 编辑器内最多只有一张尚未采用的植被作者画布。
#[derive(Resource, Default)]
pub(crate) struct VegetationBlankLayerAllocation {
    pending: Option<PendingVegetationBlankLayer>,
    model_layer: Option<PendingModelLayer>, // 与空R8共用同一全局作者层槽，不增加并发任务。
    retirement: Option<Task<()>>, // 迟到大样本在后台释放，结束前仍占用单飞槽。
}

impl VegetationBlankLayerAllocation {
    /// 侧栏只观察完整身份匹配的在途画布，不把旧场景或旧预设的分配当作当前进度。
    pub(crate) fn pending_for(
        &self,
        editor: &SceneEditorState,
        session: &EditorAuthoringSession,
        registry: Option<&VegetationPresetRegistry>,
    ) -> bool {
        self.model_layer.as_ref().is_some_and(|pending| model_identity(pending, editor, session))
        || self.pending.as_ref().is_some_and(|pending| pending.current(editor, session, registry))
    }

    pub(crate) fn busy(&self) -> bool {
        self.pending.is_some() || self.model_layer.is_some() || self.retirement.is_some()
    }
}

impl PendingVegetationBlankLayer {
    fn current(
        &self, editor: &SceneEditorState, session: &EditorAuthoringSession,
        registry: Option<&VegetationPresetRegistry>,
    ) -> bool {
        editor.open && !editor.close_requested && !editor.scene_transition_in_progress && !session.saving
            && session.draft.as_ref().map(|draft| &draft.scene_id) == Some(&self.scene_id)
            && editor.selected_scene_id.as_ref() == Some(&self.scene_id)
            && session.revision == self.session_revision
            && self.surface_revision.is_none_or(|revision| revision == session.surface_revision)
            && editor.selected_vegetation_layer == self.selected_layer
            && editor.vegetation_selected_preset_id == self.selected_preset_id
            && catalog_revision(registry) == self.catalog_revision
    }
}

fn catalog_revision(registry: Option<&VegetationPresetRegistry>) -> u64 {
    registry.map_or(0, |registry| registry.revision)
}

fn model_identity(pending: &PendingModelLayer, editor: &SceneEditorState, session: &EditorAuthoringSession) -> bool {
    editor.open && session.revision == pending.revision
        && pending.document.matches(&session.placement_deletions)
        && editor.selected_vegetation_layer == pending.selected
        && session.draft.as_ref().is_some_and(|draft| draft.scene_id == pending.scene_id
            && draft.terrain_documents.active.as_ref().map(|active| &active.definition.id) == pending.terrain.as_ref())
}

/// 模型样本存在时，复制/删层先冻结完整结构；样本与描述尚未共同完成前不修改作者数据。
pub(super) fn request_model_layer(
    action: EditorAction,
    editor: &mut SceneEditorState,
    session: &EditorAuthoringSession,
    allocation: &mut VegetationBlankLayerAllocation,
) -> Result<bool, String> {
    if !matches!(action, EditorAction::VegetationDuplicateLayer | EditorAction::VegetationDeleteSelected)
        || session.draft.as_ref().and_then(|draft| draft.vegetation.as_ref())
            .is_none_or(|vegetation| vegetation.model_surfaces.is_empty()) {
        return Ok(false);
    }
    if allocation.busy() { return Err("植被作者层事务仍在后台完成，请稍候".into()); }
    let prepared = prepare_vegetation_authoring_action(action, editor, session, None, None)?;
    let source = prepared.change.as_ref().and_then(|change|
        change.before.layers.get(editor.selected_vegetation_layer.min(change.before.layers.len().saturating_sub(1))))
        .ok_or("模型作者层操作缺少原图层身份")?.id.clone();
    let draft = session.draft.as_ref().ok_or("模型作者层草稿已失效")?;
    let task = AsyncComputeTaskPool::get().spawn(async move {
        super::model_layers::prepare(prepared, action, &source)
    });
    allocation.model_layer = Some(PendingModelLayer {
        scene_id: draft.scene_id.clone(), document: session.placement_deletions.identity(),
        revision: session.revision, selected: editor.selected_vegetation_layer,
        terrain: draft.terrain_documents.active.as_ref().map(|active| active.definition.id.clone()),
        task,
    });
    editor.status = "正在后台准备植被作者层与全部模型表面样本…".into();
    Ok(true)
}

fn poll_model_layer(
    editor: &mut SceneEditorState,
    session: &mut EditorAuthoringSession,
    allocation: &mut VegetationBlankLayerAllocation,
    mesh_profile_requests: Option<&mut DynamicMeshProfileRequests>,
) {
    let Some(pending) = allocation.model_layer.as_mut() else { return; };
    let Some(result) = check_ready(&mut pending.task) else { return; };
    let pending = allocation.model_layer.take().expect("模型作者层仍占有唯一后台槽");
    let snapshots_current = match &result {
        Ok(prepared) => prepared.change.as_ref().is_none_or(|change|
            session.draft.as_ref().and_then(|draft| draft.vegetation.as_ref()).is_some_and(|vegetation|
                vegetation.layers == change.before_outputs && vegetation.authoring.as_ref() == Some(&change.before)
                    && change.model_vegetation.as_ref().is_none_or(|models|
                        std::sync::Arc::ptr_eq(&vegetation.model_surfaces, &models.before)))),
        Err(_) => true,
    };
    if !model_identity(&pending, editor, session) || session.saving || !snapshots_current {
        allocation.retirement = Some(AsyncComputeTaskPool::get().spawn(async move { drop(result); }));
        editor.status = "植被作者层后台结果的场景、画布或作者修订已变化，已丢弃迟到结果".into();
        return;
    }
    match result.and_then(|prepared| adopt_vegetation_authoring_action(prepared, editor, session)) {
        Ok(outcome) => {
            editor.tool = EditorTool::Vegetation;
            if let Some(index) = outcome.selected {
                editor.vegetation_layer_page = index / super::systems::VEGETATION_LAYER_ROW_COUNT;
                activate_vegetation_layer(editor, session, index, mesh_profile_requests);
            } else { editor.vegetation_layer_page = 0; }
            editor.status = outcome.status;
        }
        Err(error) => editor.status = error,
    }
}

/// 开始后台分配当前新建动作需要的完整零值 R8；不提前修改正式输出或作者描述。
pub(super) fn request_vegetation_blank_layer_allocation(
    editor: &mut SceneEditorState,
    session: &EditorAuthoringSession,
    registry: Option<&VegetationPresetRegistry>,
    allocation: &mut VegetationBlankLayerAllocation,
) -> Result<(), String> {
    let pixel_count = vegetation_blank_layer_pixel_count(editor, session, registry)?;
    queue_layer(editor, session, registry, allocation, None, move || {
        let mut pixels = Vec::new();
        pixels
            .try_reserve_exact(pixel_count)
            .map_err(|error| format!("无法为植被作者画布保留{pixel_count}字节：{error}"))?;
        pixels.resize(pixel_count, 0); // 容量已在后台成功保留，清零成本同样不进入输入帧。
        Ok(NewLayerCanvas::Blank(pixels))
    })?;
    editor.status = format!("正在后台创建{pixel_count}字节的植被空白作者画布…");
    Ok(())
}

pub(super) fn request_from_surface(
    editor: &mut SceneEditorState, session: &EditorAuthoringSession,
    registry: Option<&VegetationPresetRegistry>, allocation: &mut VegetationBlankLayerAllocation,
    key: &SceneObjectKey, preset_id: String,
) -> Result<(), String> {
    let SceneObjectKey::Surface { index, id, terrain, cold: None } = key else {
        return Err("请从场景树重新选择地表作者层".into());
    };
    let draft = session.draft.as_ref().ok_or("场景作者数据尚未就绪")?;
    if let Some(reason) = super::operations::vegetation_canvas_unavailable(editor, draft) {
        return Err(reason.into());
    }
    if draft.terrain_documents.active.as_ref().map(|active| &active.definition.id) != terrain.as_ref() {
        return Err("地表作者层所属画布已经切换，请从场景树重新操作".into());
    }
    let surface = draft.surface.as_ref().ok_or("地表作者画布尚未就绪")?;
    let layer = surface.layers.get(*index).filter(|layer| &layer.id == id).ok_or("地表作者层已变化")?;
    let weights = draft.surface_weights.clone().ok_or("缺少地表权重作者源")?;
    let indices = draft.surface_indices.clone().ok_or("缺少地表索引作者源")?;
    let (resolution, index, source_name) = (surface.resolution, *index, layer.label.clone());
    let status = format!("正在按“{source_name}”的形状新建植被层…");
    queue_layer(editor, session, registry, allocation, Some(session.surface_revision), move || {
        // 以源分辨率保留每个权重，弱混合边缘和同材质的其他作者层都按原始四槽区分。
        let pixels: Vec<u8> = crate::authoring::surface_layer_weights(&indices, &weights, resolution, index)?.collect();
        if pixels.iter().all(|&value| value == 0) {
            return Err(format!("地表作者层“{source_name}”没有可填充的权重"));
        }
        Ok(NewLayerCanvas::Surface { pixels, resolution, source_name, preset_id })
    })?;
    editor.status = status;
    Ok(())
}

fn queue_layer(
    editor: &SceneEditorState, session: &EditorAuthoringSession,
    registry: Option<&VegetationPresetRegistry>, allocation: &mut VegetationBlankLayerAllocation,
    surface_revision: Option<u64>, work: impl FnOnce() -> Result<NewLayerCanvas, String> + Send + 'static,
) -> Result<(), String> {
    if allocation.busy() {
        return Err("植被作者层事务仍在后台完成，请稍候".into());
    }
    let scene_id = session.draft.as_ref().ok_or("场景作者数据尚未就绪")?.scene_id.clone();
    allocation.pending = Some(PendingVegetationBlankLayer {
        scene_id,
        session_revision: session.revision,
        selected_layer: editor.selected_vegetation_layer,
        selected_preset_id: editor.vegetation_selected_preset_id.clone(),
        catalog_revision: catalog_revision(registry),
        surface_revision,
        task: AsyncComputeTaskPool::get().spawn(async move { work() }),
    });
    Ok(())
}

/// 每帧只非阻塞探测唯一分配任务，身份完整匹配后才执行原有撤销与正式输出事务。
pub(crate) fn poll_vegetation_blank_layer_allocation(
    mut editor: ResMut<SceneEditorState>,
    mut session: ResMut<EditorAuthoringSession>,
    registry: Option<Res<VegetationPresetRegistry>>,
    mut allocation: ResMut<VegetationBlankLayerAllocation>,
    mut mesh_profile_requests: Option<ResMut<DynamicMeshProfileRequests>>,
    mut tree_reveal: Option<ResMut<TreeReveal>>,
) {
    if let Some(task) = allocation.retirement.as_mut() {
        if check_ready(task).is_some() { allocation.retirement = None; }
        return;
    }
    if allocation.model_layer.is_some() {
        poll_model_layer(&mut editor, &mut session, &mut allocation, mesh_profile_requests.as_deref_mut());
        return;
    }
    let Some(pending) = allocation.pending.as_mut() else {
        return;
    };
    let Some(result) = check_ready(&mut pending.task) else {
        return;
    };
    let pending = allocation
        .pending
        .take()
        .expect("完成探测期间唯一植被画布任务仍存在");
    if !pending.current(&editor, &session, registry.as_deref()) {
        allocation.retirement = Some(AsyncComputeTaskPool::get().spawn(async move { drop(result); }));
        editor.status = "植被画布的来源或预设已变化，请重新操作".into();
        return;
    }
    let canvas = match result {
        Ok(canvas) => canvas,
        Err(error) => {
            editor.status = error;
            return;
        }
    };
    match apply_vegetation_authoring_action_with_canvas(
        &mut editor,
        &mut session,
        registry.as_deref(),
        canvas,
    ) {
        Ok(outcome) => {
            editor.tool = EditorTool::Vegetation;
            if let Some(index) = outcome.selected {
                if pending.surface_revision.is_some()
                    && let Some(reveal) = tree_reveal.as_deref_mut()
                    && let Some(draft) = session.draft.as_ref()
                    && let Some(layer) = crate::authoring::selected_vegetation_layer(draft, index)
                {
                    // 建层成功后交给原场景树展开并定位新作者行。
                    reveal.find_object(draft.scene_id.clone(), SceneObjectKey::Vegetation {
                        index, id: layer.author.id.clone(), output: false, cold: None,
                        terrain: draft.terrain_documents.active.as_ref().map(|active| active.definition.id.clone()),
                    });
                }
                editor.vegetation_layer_page = index / super::systems::VEGETATION_LAYER_ROW_COUNT;
                if activate_vegetation_layer(
                    &mut editor,
                    &session,
                    index,
                    mesh_profile_requests.as_deref_mut(),
                ) {
                    editor.status = outcome.status;
                }
            } else {
                editor.vegetation_layer_page = 0;
                editor.status = outcome.status;
            }
        }
        Err(error) => editor.status = error,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidebar_progress_requires_complete_current_allocation_identity() {
        let draft = crate::authoring::test_heightfield_draft(std::sync::Arc::new(vec![0; 121]));
        let session = EditorAuthoringSession {
            draft: Some(draft),
            revision: 12,
            ..default()
        };
        let mut editor = SceneEditorState {
            open: true,
            selected_scene_id: Some(session.draft.as_ref().unwrap().scene_id.clone()),
            selected_vegetation_layer: 2,
            vegetation_selected_preset_id: Some("hn01_ordinary_grass".into()),
            ..default()
        };
        let pool = AsyncComputeTaskPool::get_or_init(bevy::tasks::TaskPool::new);
        let mut allocation = VegetationBlankLayerAllocation {
            model_layer: None,
            retirement: None,
            pending: Some(PendingVegetationBlankLayer {
                scene_id: editor.selected_scene_id.clone().unwrap(),
                session_revision: 12,
                selected_layer: 2,
                selected_preset_id: editor.vegetation_selected_preset_id.clone(),
                catalog_revision: 0,
                surface_revision: None,
                task: pool.spawn(async { Ok(NewLayerCanvas::Blank(vec![0; 4])) }),
            }),
        };
        assert!(allocation.pending_for(&editor, &session, None));
        editor.selected_scene_id = None;
        assert!(!allocation.pending_for(&editor, &session, None));
        editor.selected_scene_id = Some(session.draft.as_ref().unwrap().scene_id.clone());
        editor.selected_vegetation_layer = 3;
        assert!(!allocation.pending_for(&editor, &session, None));
        editor.selected_vegetation_layer = 2;
        editor.vegetation_selected_preset_id = Some("hn01_rock".into());
        assert!(!allocation.pending_for(&editor, &session, None));
        editor.vegetation_selected_preset_id = Some("hn01_ordinary_grass".into());
        allocation.pending.as_mut().unwrap().session_revision = 11;
        assert!(!allocation.pending_for(&editor, &session, None));
        allocation.pending.as_mut().unwrap().session_revision = 12;
        allocation.pending.as_mut().unwrap().catalog_revision = 1;
        assert!(!allocation.pending_for(&editor, &session, None));
        allocation.pending.as_mut().unwrap().catalog_revision = 0;
        editor.open = false;
        assert!(!allocation.pending_for(&editor, &session, None));
    }
}
