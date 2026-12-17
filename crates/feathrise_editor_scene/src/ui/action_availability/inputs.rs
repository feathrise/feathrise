//! 从真实世界、当前草稿与已确认选择构造O(1)资格，不读取文件或解析对象几何。

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use super::EditorActionAvailability;
use super::types::PresetSaveStatus;
use crate::authoring::{
    EditorAuthoringSession, GlobalEnvironmentAuthoringState, TerrainExternalChangeState, WaterNetworkEditState,
};
use crate::resources::{
    SceneBrowserState, SceneDeletionTask, SceneEditorNumericScrubMouseGuard, SceneEditorSettingsState,
    SceneEditorState, SceneEditorViewportState, SceneEditorWorldSession,
};
use crate::standalone::EmbeddedAuthorInput;
use crate::types::{EditorAction, EditorTool};
use crate::ui::asset_preview::weights::{RequestWeightCommand, WeightCommands};
use crate::ui::asset_preview::documents::{DocumentCommands, RequestDocumentCommand};
use crate::ui::gltf_browser::EditorGltfBrowserState;
use feathrise_editor_core::{PresetWorkspaceTab, PresetWorkspaceState};
use crate::viewport::{LayerCandidateState, LayerTarget};
use feathrise_editor_surface_model::{SurfacePresetEditorState, types::SurfaceDraftMode};

/// 不借用编辑器或视口资源，让输入入口可在同帧修改它们后重新判断，避免ECS读写冲突。
#[derive(SystemParam)]
pub(crate) struct EditorActionInputs<'w> {
    session: Res<'w, EditorAuthoringSession>,
    global_environment: Option<Res<'w, GlobalEnvironmentAuthoringState>>,
    environment_inputs: crate::authoring::EnvironmentSaveInputs<'w>,
    world: SceneEditorWorldSession<'w>,
    vegetation: Option<Res<'w, crate::ui::vegetation_preset_editor::VegetationPresetEditorState>>,
    workspace: Option<Res<'w, PresetWorkspaceState>>,
    weights: WeightCommands<'w>,
    documents: DocumentCommands<'w>,
    surface: Option<Res<'w, SurfacePresetEditorState>>,
    water: Option<Res<'w, crate::ui::water_preset_editor::WaterPresetEditorState>>,
    browser: Option<Res<'w, EditorGltfBrowserState>>,
    candidates: Option<Res<'w, LayerCandidateState>>,
    deletion: Option<Res<'w, SceneDeletionTask>>,
    guard: Option<Res<'w, SceneEditorNumericScrubMouseGuard>>,
    water_edit: Option<Res<'w, WaterNetworkEditState>>,
    settings_modal: Option<Res<'w, SceneEditorSettingsState>>,
    folders: Option<Res<'w, SceneBrowserState>>,
    conflict: Option<Res<'w, TerrainExternalChangeState>>,
    terrain_objects: Option<Res<'w, crate::ui::terrain_objects::TerrainObjectsEditorState>>,
    mesh_edit: Option<Res<'w, crate::authoring::mesh_edit::MeshEditState>>,
    embedded_input: Option<Res<'w, EmbeddedAuthorInput>>,
}

impl EditorActionInputs<'_> {
    pub(in crate::ui) fn snapshot(
        &self,
        editor: &SceneEditorState,
        viewport: Option<&SceneEditorViewportState>,
    ) -> EditorActionAvailability {
        let draft = self
            .session
            .draft
            .as_ref()
            .filter(|draft| editor.selected_scene_id.as_ref() == Some(&draft.scene_id));
        let environment_dragging = self.environment_inputs.dragging();
        let mouse_captured = self.guard.as_ref().is_some_and(|guard| guard.blocked());
        EditorActionAvailability {
            environment_save_only: mouse_captured && environment_dragging,
            blocked: !editor.open
                || self.documents.modal_open()
                || self.mesh_edit.as_ref().is_some_and(|state| state.moving())
                || self.terrain_objects.as_ref().is_some_and(|state| state.busy())
                || editor.close_requested
                || editor.new_scene_dialog_open
                || editor.scene_transition_in_progress
                || editor.pending_scene_transition.is_some()
                || editor.unsaved_changes_confirmation_open()
                || (mouse_captured && !environment_dragging)
                || self.water_edit.as_ref().is_some_and(|edit| edit.dragging())
                || self
                    .settings_modal
                    .as_ref()
                    .is_some_and(|state| state.open || state.owns_mouse_this_frame)
                || self
                    .folders
                    .as_ref()
                    .is_some_and(|state| state.dialog.is_some())
                || self
                    .conflict
                    .as_ref()
                    .is_some_and(|state| state.modal_open()),
            other_workspace: self
                .workspace
                .as_ref()
                .is_some_and(|workspace| workspace.active_tab != PresetWorkspaceTab::Scene),
            weights: self.weights.status(),
            document: self.documents.status(),
            preset: self.preset_save_status(),
            mesh_editing: self.mesh_edit.as_ref().is_some_and(|state| state.active()),
            current_scene: self.world.ready() && draft.is_some(),
            // 和场景保存入口读取同一组脏位。摆放和名称等普通编辑只推进编辑器脏位。
            scene_dirty: environment_dragging || editor.dirty || self.session.has_scene_data_changes()
                || self.global_environment.as_ref().is_some_and(|global| global.dirty),
            viewport_ready: viewport.is_some_and(|viewport| {
                draft.is_some_and(|draft| viewport.framed_scene_id.as_ref() == Some(&draft.scene_id))
            }),
            wind_preview_unavailable: self.embedded_input.as_ref()
                .is_some_and(|input| input.wind_preview_supported == Some(false)),
            saving: self.session.saving,
            undo_empty: self.session.undo.is_empty(),
            redo_empty: self.session.redo.is_empty(),
            deletion_busy: self.deletion.as_ref().is_some_and(|state| state.busy()),
            focus_available: self.focus_available(editor),
        }
    }

    /// 公共保存只读取当前预设文档，其他标签的脏位不参与。
    fn preset_save_status(&self) -> Option<PresetSaveStatus> {
        let workspace = self.workspace.as_deref()?;
        let tab = workspace.active_tab;
        let (dirty, busy_reason, saving) = match tab {
            PresetWorkspaceTab::Surface(_) => {
                let state = self.surface.as_deref()?;
                let draft = state.active_draft(tab)?;
                (
                    draft.dirty() || matches!(draft.mode, SurfaceDraftMode::Create),
                    state.busy().then_some("地表预设正在保存或等待采用"),
                    // 保存动效跟随当前地表草稿的写盘与采用状态。
                    state.saving_preset(&draft.descriptor.id),
                )
            }
            PresetWorkspaceTab::Water(_) => self.water.as_deref()?.save_status(tab)?,
            PresetWorkspaceTab::Vegetation(_) => (
                self.vegetation.as_ref()?.active_preset_needs_save(tab)?,
                self.vegetation.as_ref()?.busy().then_some("植被预设正在处理资源、保存或等待采用"),
                false,
            ),
            _ => return None,
        };
        Some(PresetSaveStatus { tab, busy_reason, dirty, saving })
    }

    /// 只投递当前 GLB 会话的命令，保留中央标签切换后的接收端身份校验。
    pub(in crate::ui) fn send_weight_command(
        &self,
        action: EditorAction,
        requests: Option<&mut Messages<RequestWeightCommand>>,
    ) {
        if let Some(requests) = requests
            && let Some(request) = self.weights.request(action)
        {
            requests.write(request);
        }
    }

    pub(in crate::ui) fn send_document_command(
        &self, action: EditorAction, requests: Option<&mut Messages<RequestDocumentCommand>>,
    ) {
        if let Some(requests) = requests && let Some(request) = self.documents.request(action) {
            requests.write(request);
        }
    }

    /// 复用取景入口的选择分支：只看已确认对象与O(1)层下标，悬停候选不算选择。
    fn focus_available(&self, editor: &SceneEditorState) -> bool {
        if self.browser.as_ref().is_some_and(|browser| browser.selected_group.is_some()) {
            return true; // 与树的双击和右键共用整组取景。
        }
        if self.candidates.as_ref().is_some_and(|candidates|matches!(candidates.selected,Some(LayerTarget::TerrainObject(_))))
            && self.terrain_objects.as_ref().is_some_and(|state|crate::ui::terrain_objects::selected(&self.session,state).is_some()) { return true; }
        // 场景树按稳定ID确认整份引用，没有视口候选列表；与正式取景分派一样先认领该选择，不能借hover启用。
        if self.candidates.as_ref().is_some_and(|candidates|matches!(candidates.selected,Some(LayerTarget::Subscene(_)))) {
            return true;
        }
        if editor.tool == EditorTool::Inspect
            && let Some(candidates) = &self.candidates
            && candidates.has_viewport_selection()
        {
            return matches!(
                candidates.selected,
                Some(LayerTarget::Placement(_))
                    | Some(LayerTarget::Water(..))
                    | Some(LayerTarget::Portal(_))
            );
        }
        match editor.tool {
            EditorTool::Inspect | EditorTool::PlaceAsset => {
                self.browser.as_ref().is_some_and(|browser| {
                    browser
                        .selection
                        .as_ref()
                        .map_or(browser.selected_placement_id.is_some(), |selection| {
                            // 与视口取景共用文件节点身份。没有网格名也能聚焦，水体写入仍须完整绑定。
                            !selection.orphaned_water_binding && (selection.valid || browser.visual_node(selection).is_some())
                        })
                })
            }
            EditorTool::Portal => editor.selected_current_portal_id.is_some(),
            EditorTool::Water | EditorTool::RiverSpline | EditorTool::Waterfall => self
                .session
                .draft
                .as_ref()
                .and_then(|draft| draft.water.as_ref())
                .is_some_and(|water| match editor.tool {
                    EditorTool::Water => water.layers.get(editor.selected_water_layer).is_some(),
                    EditorTool::RiverSpline => {
                        water.rivers.get(editor.selected_water_river).is_some()
                    }
                    EditorTool::Waterfall => {
                        water.waterfalls.get(editor.selected_waterfall).is_some()
                    }
                    _ => false,
                }),
            _ => false,
        }
    }
}
