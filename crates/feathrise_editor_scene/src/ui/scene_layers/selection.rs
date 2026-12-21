//! 新增作者行与右键菜单共用同一选择桥，保留选择模式并恢复对应的下一次编辑工具。

use crate::ui::scene_context_menu::SceneObjectAccess;
use crate::{
    authoring::{EditorAuthoringSession, terrain_documents::{TerrainDocumentTask, TreeLayerAction, TreeLayerRequest}},
    game_authoring::scene_interaction::SceneInteractionState,
    resources::{EditorViewportSelectionState, SceneCursorHit, SceneEditorState},
    types::{EditorTool, VegetationPreviewMode},
    ui::scene_context_menu::{SceneObjectKey, SceneObjectTarget},
    viewport::{
        LayerCandidateState, LayerTarget, SelectedWaterViewportState, modes::ViewportModeState,
    },
};
use bevy::{ecs::system::SystemParam, prelude::*};
use super::catalog::VegetationCatalogAssets;

#[derive(SystemParam)]
pub(crate) struct LayerSelectionContext<'w> {
    cursor_hit: ResMut<'w, SceneCursorHit>,
    pub domain: Option<ResMut<'w, SceneInteractionState>>,
    pub modes: Option<ResMut<'w, ViewportModeState>>,
    water: Option<ResMut<'w, SelectedWaterViewportState>>,
    profiles: Option<ResMut<'w, feathrise_scene::DynamicMeshProfileRequests>>,
    sidebar: Option<ResMut<'w, crate::ui::sidebars::SceneEditorSidebarState>>,
    documents: Option<ResMut<'w, TerrainDocumentTask>>,
    catalog: VegetationCatalogAssets<'w>,
    source_guard: crate::ui::water_feature_list::WaterSourceSelectionGuard<'w>,
}

impl LayerSelectionContext<'_> {
    pub(crate) fn request_layer(
        &mut self, target: SceneObjectTarget, editor: &mut SceneEditorState, session: &EditorAuthoringSession,
        candidates: Option<&LayerCandidateState>, action: TreeLayerAction,
    ) {
        let Some(documents) = self.documents.as_deref_mut() else { return; };
        request_cold_layer(target, editor, session, &self.catalog, documents, candidates, action);
    }

    pub(crate) fn take_layer_selection(&mut self, candidates: Option<&LayerCandidateState>) -> Option<TreeLayerRequest> {
        self.documents.as_deref_mut()?.tree_layer_ready.take_if(|intent| intent.action.selects())
            .filter(|intent| intent.selection_ticket == candidates.map(LayerCandidateState::selection_ticket))
    }

    pub(crate) fn cancel_layer_request(&mut self, session: &mut EditorAuthoringSession) {
        if let Some(documents) = self.documents.as_deref_mut() {
            documents.cancel_tree_layer(session.draft.as_mut());
        }
    }

    /// 跨类别选择同时淘汰旧角色拾取和水域定位，避免迟到结果抢回属性或镜头。
    pub(crate) fn finish_selection(&mut self, key: &SceneObjectKey) {
        if let Some(sidebar) = self.sidebar.as_mut() {
            if matches!(key, SceneObjectKey::SourceGlbData { .. }) { sidebar.reveal_asset_properties(); }
            else { sidebar.reveal_scene_properties(); }
        } // 左树选择/右键命令只揭示属性，不重置顶部模块或左侧导航。
        let external = matches!(
            key,
            SceneObjectKey::Domain { .. }
        );
        if let Some(state) = self.domain.as_mut() {
            state.suppress_layer_highlight = !external;
            state.hover_layer = None;
            if !external { state.cancel_pick(); }
        }
        if !matches!(key, SceneObjectKey::Water { .. })
            && let Some(state) = self.water.as_mut()
        {
            state.clear_viewport_selection();
        }
    }
}

pub(in crate::ui) fn request_cold_layer(
    target: SceneObjectTarget, editor: &mut SceneEditorState, session: &EditorAuthoringSession,
    catalog: &VegetationCatalogAssets, documents: &mut TerrainDocumentTask,
    candidates: Option<&LayerCandidateState>, action: TreeLayerAction,
) {
    let label = match target.key {
        SceneObjectKey::Vegetation { cold: Some(_), .. } => "植被图层",
        SceneObjectKey::Surface { cold: Some(_), .. } => "地表作者层",
        _ => return,
    };
    let mut intent = TreeLayerRequest { target, action, selection_ticket: candidates.map(LayerCandidateState::selection_ticket) };
    if !intent.target.current(editor, session)
        || !session.draft.as_ref().is_some_and(|draft| intent.definition_current(draft, catalog))
    {
        editor.status = format!("{label}来源已变化，请重新选择当前列表项");
        return;
    }
    if session.sparse_terrain_dirty {
        editor.status = format!("当前高度作者源尚未保存，请保存后再选择该{label}");
        return;
    }
    if intent.action == TreeLayerAction::Select && documents.tree_layer.as_ref().is_some_and(|pending|
        pending.target == intent.target && pending.action == TreeLayerAction::Focus)
    {
        intent.action = TreeLayerAction::Focus;
    } // 同源连点复用唯一完整画布加载，允许把尚未执行的选择升级为聚焦。
    documents.queue_tree_layer(intent);
    editor.status = format!("正在载入所选{label}的作者画布");
}

pub(crate) fn select(
    target: &SceneObjectTarget,
    editor: &mut SceneEditorState,
    session: &mut EditorAuthoringSession,
    terrains: Option<&mut crate::ui::terrain_objects::TerrainObjectsEditorState>,
    candidates: Option<&mut LayerCandidateState>,
    mut legacy: Option<&mut EditorViewportSelectionState>,
    context: &mut LayerSelectionContext,
) -> bool {
    // 稳定行引用可能属于已停放的画布。完整恢复成功后，原属性编辑器才能使用当前作者索引。
    let previous_tool = editor.tool;
    let before_revision = session.revision;
    let result = match &target.key {
        SceneObjectKey::Water { kind, id, terrain, .. } =>
            crate::ui::water_feature_list::activate_listed_water_feature(editor, &mut context.cursor_hit, session,
                terrain.as_ref(), context.source_guard.busy(session), *kind, id, terrains, context.documents.as_deref_mut()),
        SceneObjectKey::Surface { .. } if context.source_guard.busy(session) =>
            Err("当前画布仍有编辑事务，请完成后再选择地表作者层".into()),
        SceneObjectKey::Vegetation { terrain, .. } | SceneObjectKey::Surface { terrain, .. } =>
            crate::ui::water_feature_list::focus_author_source(editor, &mut context.cursor_hit, session,
                terrain.as_ref(), context.source_guard.busy(session), terrains, context.documents.as_deref_mut()),
        _ => Ok(()),
    };
    if let Err(error) = result {
        editor.tool = previous_tool;
        editor.status = error;
        return false;
    }
    if session.revision != before_revision { context.source_guard.retarget_terrain_canvas(); }
    let Some(draft) = session.draft.as_ref() else {
        return false;
    };
    let (layer_target, index, tool) = match &target.key {
        SceneObjectKey::Water { kind, index, id, .. } => {
            if let Some(state) = context.water.as_mut() {
                state.clear_viewport_selection();
                state.confirm_viewport_feature(&draft.scene_id, *kind, id);
            }
            (
                LayerTarget::Water(*kind, id.clone()),
                Some(*index),
                editor.tool,
            )
        }
        SceneObjectKey::Vegetation { index, id, output, .. } => {
            if let Some(legacy) = legacy.as_deref_mut() { legacy.clear_vegetation_selection(); }
            if *output {
                editor.selected_vegetation_layer = *index;
                if let Some(legacy) = legacy {
                    legacy.selected_vegetation_scene_id = Some(draft.scene_id.clone());
                    legacy.selected_vegetation_output_id = Some(id.clone());
                }
            } else {
                crate::ui::actions::activate_vegetation_layer(
                    editor,
                    session,
                    *index,
                    context.profiles.as_deref_mut(),
                );
                editor.vegetation_layer_page =
                    *index / crate::ui::vegetation_layers::VEGETATION_LAYER_ROW_COUNT;
                editor.vegetation_preview_mode = VegetationPreviewMode::Source;
            }
            (
                LayerTarget::Vegetation(id.clone()),
                Some(*index),
                EditorTool::Vegetation,
            )
        }
        SceneObjectKey::Surface { index, id, .. } => {
            // 真实作者槽恢复后才同步笔刷目标，场景树选择与侧栏共用稳定预设和层索引。
            let Some(layer) = crate::ui::surface_layers::bind_layer(*index, Some(id), editor, session)
                else { return false; };
            editor.status = format!("已选择地表作者层“{}”；切到编辑模式可绘制", layer.label);
            (LayerTarget::Surface(id.clone()), Some(*index), EditorTool::Surface)
        }
        SceneObjectKey::Domain { kind, id, .. } => {
            let Some(state) = context.domain.as_mut() else { return false; };
            if state.snapshot_for(draft).is_none() { return false; }
            let valid = match kind {
                crate::game_authoring::scene_interaction::DomainItemKind::Layer => state.select_layer(id),
                crate::game_authoring::scene_interaction::DomainItemKind::Object => state.select_object(id),
            };
            if !valid { return false; }
            let info = state.selection_info(*kind, id);
            let selected = info.as_ref().and_then(|info| info.layer_id.clone()).unwrap_or_else(|| id.clone());
            (LayerTarget::Domain(selected), info.and_then(|info| info.layer_index), EditorTool::Domain(state.domain()))
        }
        _ => return false,
    };
    editor.tool = previous_tool; // 树直选只能选择，不能暗中打开笔刷或抢走左侧工具页。
    if let Some(modes) = context.modes.as_mut() {
        modes.remember_tool(tool);
    }
    let generation = context
        .domain
        .as_ref()
        .map_or(0, |state| state.observed_generation);
    let filter = context
        .modes
        .as_ref()
        .map_or_else(Default::default, |state| state.selection_filter(editor));
    if let Some(candidates) = candidates {
        candidates.confirm_tree_author(layer_target, index, session, generation, filter);
    }
    true
}
