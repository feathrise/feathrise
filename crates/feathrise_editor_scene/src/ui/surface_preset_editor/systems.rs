//! 地表作者的薄宿主：原阶段、唯一工作区、消息游标和延迟命令仍由场景调度拥有。
use crate::{
    authoring::{EditorAuthoringSession, SurfaceBrushStroke, SurfaceLayerEditTask, volume_sculpt::VolumeAuthoringState},
    resources::{SceneBrowserState, SceneEditorState},
    ui::{
        preset_reference_check::{CHECKS_PER_FRAME, PresetReferenceCheck, ReferenceKind},
        scene_documents::SceneDocuments,
        scene_inspector::SelectedSurfacePreset,
        sidebars::{EditorRightSidebarTab, SceneEditorSidebarState},
        terrain_objects::TerrainObjectsEditorState,
        vegetation_preset_editor::{VegetationPresetEditorState, edit_shared_workspace},
    },
    viewport::LayerCandidateState,
};
use bevy::prelude::*;
use feathrise_editor_core::{
    EditorStatusKind, EditorStatusOperation, EditorStatusTarget, PresetWorkspaceTab,
};
use feathrise_editor_surface_model::{SurfaceEditorExtension, SurfaceEditorHost, system_params::*, types::SurfacePresetAction};
use feathrise_scene_content::{SurfacePresetDescriptor, SurfacePresetRegistry};

struct Host<'w, 's> {
    editor: ResMut<'w, SceneEditorState>,
    session: Option<ResMut<'w, EditorAuthoringSession>>,
    documents: Option<&'s SceneDocuments>,
    surface_busy: bool,
    terrain_write_pending: bool,
    fallback: PresetWorkspaceTab,
}
// 读宿主事实不标记 Changed；只有原本写状态或选择的动作才解引用写入。
impl SurfaceEditorHost for Host<'_, '_> {
    fn is_open(&self) -> bool {
        self.editor.open
    }
    fn surface_busy(&self) -> bool {
        self.surface_busy
    }
    fn fallback_tab(&self) -> PresetWorkspaceTab {
        self.fallback
    }
    fn selected_asset(&self) -> Option<&str> {
        self.editor.selected_asset.as_deref()
    }
    fn selected_preset(&self) -> Option<&str> {
        self.editor.surface_selected_preset_id.as_deref()
    }
    fn set_selected_preset(&mut self, value: Option<String>) {
        self.editor.surface_selected_preset_id = value;
    }
    fn set_status(&mut self, value: String) {
        self.editor.status = value;
    }
    fn select_preset(
        &mut self,
        preset: &SurfacePresetDescriptor,
        registry: &SurfacePresetRegistry,
    ) -> Result<String, String> {
        let session = self
            .session
            .as_deref()
            .ok_or_else(|| "场景作者会话尚未就绪".to_owned())?;
        super::selection::select_preset(&mut self.editor, session, preset, registry)
    }
    fn start_delete_check(&mut self, id: String) -> Result<(), String> {
        let session = self.session.as_deref_mut().ok_or("场景作者会话尚未就绪")?;
        // 已受理的三维刷印应先完成采用，避免检查结束后才发布一个新引用根。
        if self.surface_busy || self.terrain_write_pending || session.saving || self.editor.close_requested
            || self.editor.scene_transition_in_progress
            || session.draft.as_ref().is_some_and(|draft| draft.terrain_documents.loading)
        {
            return Err("场景保存、切换或地表操作尚未完成，请稍候删除地表预设".into());
        }
        session.surface_preset_delete = Some(PresetReferenceCheck::new(session, ReferenceKind::Surface, id));
        Ok(())
    }
    fn poll_delete_check(&mut self, registry: &SurfacePresetRegistry) -> Result<Option<String>, String> {
        if !self.editor.open || self.editor.close_requested {
            return Err("已取消尚未写入的地表预设删除检查".into());
        }
        let session = self.session.as_deref_mut().ok_or("场景作者会话已失效")?;
        let mut check = session.surface_preset_delete.take().ok_or("地表预设删除检查已失效")?;
        let result = check.advance(session, self.documents, CHECKS_PER_FRAME, |preset, target| {
            registry.resolve(preset).is_some_and(|resolved| resolved.id == target)
        });
        let result = result.map(|complete| complete.then(|| check.id.clone()));
        // IO 扫描与正式目录采用期间仍保留目标门，避免旧目录再次写入该引用。
        session.surface_preset_delete = Some(check);
        result
    }
    fn finish_delete(&mut self) {
        if let Some(session) = self.session.as_deref_mut() {
            session.surface_preset_delete = None;
        }
    }
    fn report_delete_adoption_failure(&mut self, message: String) {
        // 落盘后的旧目录仍可见；取消被引用门拦下的保存与切换，允许处理失败后的工程关闭。
        self.editor.save_requested = false;
        self.editor.pending_scene_transition = None;
        self.editor.scene_switch_confirmation = None;
        self.editor.status = message;
    }
    fn record_operation_result(
        &mut self,
        operation: EditorStatusOperation,
        target: &EditorStatusTarget,
        kind: EditorStatusKind,
    ) {
        self.editor.record_operation_result(operation, target, kind);
    }
    fn record_operation_feedback(
        &mut self,
        operation: EditorStatusOperation,
        target: &EditorStatusTarget,
        kind: EditorStatusKind,
        detail: std::sync::Arc<str>,
    ) {
        self.editor
            .record_operation_feedback(operation, target, kind, detail);
    }
}

pub(super) fn handle_buttons(
    extension: Option<Res<SurfaceEditorExtension>>,
    editor: ResMut<SceneEditorState>,
    mut workspace: ResMut<VegetationPresetEditorState>,
    session: ResMut<EditorAuthoringSession>,
    surface_work: (Res<SurfaceBrushStroke>, Res<SurfaceLayerEditTask>),
    terrain_work: (Option<Res<VolumeAuthoringState>>, Option<Res<TerrainObjectsEditorState>>),
    property_context: (
        Option<Res<SceneEditorSidebarState>>,
        Option<Res<LayerCandidateState>>,
        Query<(&SelectedSurfacePreset, &Node, &Children)>,
    ),
    params: ButtonsParams,
) {
    let Some(extension) = extension else {
        return;
    };
    let fallback = workspace
        .tabs
        .last()
        .map_or(PresetWorkspaceTab::Scene, |tab| {
            PresetWorkspaceTab::Vegetation(tab.id)
        });
    let layer_preset = (|| {
        if workspace.active_tab != PresetWorkspaceTab::Scene
            || property_context.0.as_deref()?.right != EditorRightSidebarTab::Scene
        {
            return None;
        }
        let (binding, node, children) = property_context.2.single().ok()?;
        if node.display == Display::None {
            return None;
        }
        let entity = children.iter().find_map(|child| {
            let (entity, click, button) = params.buttons.get(child).ok()?;
            (click.is_clicked() && button.0 == SurfacePresetAction::EditLayerPreset).then_some(entity)
        })?;
        let id = binding.verified_id(&editor, &session, property_context.1.as_deref()?, params.registry.as_deref()?)?;
        Some((entity, id))
    })();
    let mut host = Host {
        editor,
        session: Some(session),
        documents: None,
        surface_busy: surface_work.0.active || surface_work.1.is_pending(),
        terrain_write_pending: terrain_work.0.as_deref().is_some_and(VolumeAuthoringState::surface_paint_busy)
            || terrain_work.1.as_deref().is_some_and(TerrainObjectsEditorState::preparing),
        fallback,
    };
    edit_shared_workspace(&mut workspace, |workspace| {
        (extension.buttons)(&mut host, workspace, layer_preset, params)
    });
}
pub(super) fn handle_text_input(
    extension: Option<Res<SurfaceEditorExtension>>,
    editor: Res<SceneEditorState>,
    browser: Option<Res<SceneBrowserState>>,
    mut workspace: ResMut<VegetationPresetEditorState>,
    params: TextParams,
) {
    let Some(extension) = extension else {
        return;
    };
    let modal = editor.new_scene_dialog_open || browser.as_ref().is_some_and(|b| b.dialog.is_some());
    edit_shared_workspace(&mut workspace, |workspace| {
        (extension.text)(editor.open, modal, workspace, params)
    });
}
pub(super) fn poll_catalog_write(
    extension: Option<Res<SurfaceEditorExtension>>,
    editor: ResMut<SceneEditorState>,
    mut workspace: ResMut<VegetationPresetEditorState>,
    session: Option<ResMut<EditorAuthoringSession>>,
    documents: Option<Res<SceneDocuments>>,
    params: PersistenceParams,
) {
    let Some(extension) = extension else {
        return;
    };
    let mut host = Host {
        editor,
        session,
        documents: documents.as_deref(),
        surface_busy: false,
        terrain_write_pending: false,
        fallback: PresetWorkspaceTab::Scene,
    };
    edit_shared_workspace(&mut workspace, |workspace| {
        (extension.persistence)(&mut host, workspace, params)
    });
}
pub(super) fn sync_panel(
    extension: Option<Res<SurfaceEditorExtension>>,
    editor: Res<SceneEditorState>,
    params: PanelParams,
) {
    if let Some(extension) = extension {
        (extension.panel)(editor.surface_selected_preset_id.as_deref(), params);
    }
}
pub(super) fn sync_button_styles(
    extension: Option<Res<SurfaceEditorExtension>>,
    editor: Res<SceneEditorState>,
    workspace: Res<VegetationPresetEditorState>,
    params: StylesParams,
) {
    if let Some(extension) = extension {
        (extension.styles)(
            editor.surface_selected_preset_id.as_deref(),
            &workspace.workspace,
            params,
        );
    }
}
pub(super) fn sync_document_badge(
    extension: Option<Res<SurfaceEditorExtension>>,
    workspace: Res<VegetationPresetEditorState>,
    params: BadgeParams,
) {
    if let Some(extension) = extension {
        (extension.badge)(&workspace.workspace, params);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::system::SystemState;

    #[test]
    fn host_reads_preserve_change_detection_and_writes_keep_the_original_resource() {
        let mut world = World::new();
        world.init_resource::<SceneEditorState>();
        let mut system = SystemState::<ResMut<SceneEditorState>>::new(&mut world);
        world.clear_trackers();
        {
            let host = Host {
                editor: system.get_mut(&mut world).unwrap(),
                session: None,
                documents: None,
                surface_busy: false,
                terrain_write_pending: false,
                fallback: PresetWorkspaceTab::Scene,
            };
            assert!(!host.is_open());
            assert!(host.selected_asset().is_none());
            assert!(host.selected_preset().is_none());
            assert!(!host.surface_busy());
        }
        assert!(
            !world
                .get_resource_ref::<SceneEditorState>()
                .unwrap()
                .is_changed()
        );
        {
            let mut host = Host {
                editor: system.get_mut(&mut world).unwrap(),
                session: None,
                documents: None,
                surface_busy: false,
                terrain_write_pending: false,
                fallback: PresetWorkspaceTab::Scene,
            };
            host.set_status("地表宿主回执".into());
        }
        let editor = world.get_resource_ref::<SceneEditorState>().unwrap();
        assert!(editor.is_changed());
        assert_eq!(editor.status, "地表宿主回执");
    }
}
