//! 从真实世界、当前草稿与已确认选择构造O(1)资格，不读取文件或解析对象几何。

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use super::EditorActionAvailability;
use super::types::PresetSaveStatus;
use crate::authoring::{
    EditorAuthoringSession, GlobalEnvironmentAuthoringState, WaterNetworkEditState,
};
use crate::resources::{
    SceneEditorNumericScrubMouseGuard,
    SceneEditorState, SceneEditorViewportState, SceneEditorWorldSession,
};
use crate::standalone::EmbeddedAuthorInput;
use crate::types::EditorTool;
use crate::ui::asset_preview::weights::WeightCommands;
use crate::ui::asset_preview::documents::DocumentCommands;
use crate::ui::gltf_browser::EditorGltfBrowserState;
use feathrise_editor_core::{PresetWorkspaceTab, PresetWorkspaceState};
use crate::viewport::{LayerCandidateState, LayerTarget};
use feathrise_editor_surface_model::{SurfacePresetEditorState, types::SurfaceDraftMode};

/// 不借用编辑器或视口资源，让输入入口可在同帧修改它们后重新判断，避免ECS读写冲突。
#[derive(SystemParam)]
pub(crate) struct EditorActionInputs<'w> {
    menu: Option<Res<'w, crate::workbench::MenuHistoryButtons>>,
    pub(super) session: Res<'w, EditorAuthoringSession>,
    global_environment: Option<Res<'w, GlobalEnvironmentAuthoringState>>,
    environment_inputs: crate::authoring::EnvironmentSaveInputs<'w>,
    world: SceneEditorWorldSession<'w>,
    vegetation: Option<Res<'w, crate::ui::vegetation_preset_editor::VegetationPresetEditorState>>,
    workspace: Option<Res<'w, PresetWorkspaceState>>,
    pub(super) weights: WeightCommands<'w>,
    pub(super) documents: DocumentCommands<'w>,
    surface: Option<Res<'w, SurfacePresetEditorState>>,
    water: Option<Res<'w, crate::ui::water_preset_editor::WaterPresetEditorState>>,
    browser: Option<Res<'w, EditorGltfBrowserState>>,
    candidates: Option<Res<'w, LayerCandidateState>>,
    modals: crate::ui::input_ownership::EditorModals<'w>,
    guard: Option<Res<'w, SceneEditorNumericScrubMouseGuard>>,
    water_edit: Option<Res<'w, WaterNetworkEditState>>,
    terrain_objects: Option<Res<'w, crate::ui::terrain_objects::TerrainObjectsEditorState>>,
    embedded_input: Option<Res<'w, EmbeddedAuthorInput>>,
}

#[derive(Default)]
pub(crate) struct MeshShortcuts {
    pub save: Option<KeyCode>,
    pub history: [Option<KeyCode>; 2],
    pub can_defer: bool,
}

impl EditorActionInputs<'_> {
    /// 网格输入可能在本帧松手或收完回执。只对原文档预判这次确认，
    /// 模态、字段、文件竞争与工作区仍使用顶栏和普通快捷键的资格。
    pub(crate) fn mesh_shortcuts(&self, editor: &SceneEditorState,
        gate: &crate::ui::input_ownership::ShortcutGate, bindings: &feathrise_editor_core::EditorKeyBindings,
        keys: &ButtonInput<KeyCode>, events: Option<&Messages<bevy::input::keyboard::KeyboardInput>>) -> MeshShortcuts {
        use feathrise_editor_core::EditorShortcutAction::{Save, Undo, Redo};
        let pressed = |action| bindings.pressed_key(action, keys, events);
        let mut result = MeshShortcuts { save: pressed(Save), history: [pressed(Undo), pressed(Redo)], can_defer: false };
        if result.save.is_none() && result.history.iter().all(Option::is_none) { return result; }
        let tab = self.workspace.as_ref().map_or(PresetWorkspaceTab::Scene, |workspace| workspace.active_tab);
        if gate.allowed(editor, tab).is_none() { return result; }
        let mut availability = self.snapshot(editor, None);
        if let Some(doc) = &mut availability.document {
            if !self.documents.glb().is_some_and(|glb| glb.mesh_owned) { return result; }
            doc.mesh_confirming = true;
        } else {
            if gate.local_owner() { return result; }
            availability.scene_mesh_committing = self.documents.mesh_edit.as_ref()
                .is_some_and(|mesh| mesh.owns_scene_command(editor));
        }
        result.can_defer = availability.confirming_mesh() && availability.reason(crate::types::EditorAction::Save).is_none();
        result
    }

    pub(in crate::ui) fn snapshot(
        &self,
        editor: &SceneEditorState,
        viewport: Option<&SceneEditorViewportState>,
    ) -> EditorActionAvailability {
        self.button_snapshot(editor, viewport, false)
    }

    pub(in crate::ui) fn in_menu(&self, entity: Entity) -> bool {
        self.menu.as_ref().is_some_and(|menu| menu.0.contains(&Some(entity)))
    }

    // 宿主已排除其他弹层、文字提交和捕获。这里只去掉菜单自身的遮罩，不给快捷键或后台按钮放行。
    pub(in crate::ui) fn button_snapshot(&self, editor: &SceneEditorState,
        viewport: Option<&SceneEditorViewportState>, menu: bool) -> EditorActionAvailability {
        let draft = self
            .session
            .draft
            .as_ref()
            .filter(|draft| editor.selected_scene_id.as_ref() == Some(&draft.scene_id));
        let environment_dragging = self.environment_inputs.dragging();
        let mouse_captured = !menu && self.guard.as_ref().is_some_and(|guard| guard.blocked());
        let mesh = self.documents.mesh_edit.as_deref();
        let mesh_captured = mouse_captured && mesh.is_some_and(|state| state.guards_other_mouse());
        let document = self.documents.button_status(menu);
        let scene_mesh_committing = mesh.is_some_and(|state| state.confirming() && state.owns_scene_command(editor));
        let current_mesh = mesh.filter(|state| !state.confirming()
            || document.map_or(scene_mesh_committing, |doc| doc.mesh_confirming));
        EditorActionAvailability {
            environment_save_only: mouse_captured && environment_dragging,
            blocked: (if menu { self.modals.blocks_help(editor) } else { self.modals.blocks_background(editor) })
                || self.documents.modal_open()
                || self.terrain_objects.as_ref().is_some_and(|state| state.busy())
                || (mouse_captured && !environment_dragging && !mesh_captured)
                || self.water_edit.as_ref().is_some_and(|edit| edit.dragging()),
            other_workspace: self
                .workspace
                .as_ref()
                .is_some_and(|workspace| workspace.active_tab != PresetWorkspaceTab::Scene),
            weights: self.weights.status(),
            document,
            preset: self.preset_save_status(),
            mesh_editing: mesh.is_some_and(|state| state.active()),
            mesh_busy: current_mesh.is_some_and(|state| mesh_captured || state.moving()),
            mesh_reloading: current_mesh.is_some_and(|state| state.reloading()),
            scene_mesh_committing,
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
            deletion_busy: self.modals.deletion_busy(),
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
                            // 与视口取景共用文件节点身份，没有网格名也能聚焦。
                            selection.valid || browser.unnamed_mesh(selection).is_some()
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
