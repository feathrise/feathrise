//! 场景私有的弹窗、切换请求和文件工具选区只在相应阶段采样。
use bevy::{ecs::system::SystemParam, prelude::*};
use crate::resources::*;
use feathrise_editor_core::PresetWorkspaceState;
use super::super::{AssetPreviewWorkspace, DocumentState, AssetPreviewState};
use feathrise_editor_scene_model::rigging::RigHost;
pub(super) use feathrise_editor_scene_model::rigging::Context;

#[derive(SystemParam)]
pub(super) struct EditorGate<'w> {
    editor: Res<'w, SceneEditorState>,
    settings: Option<Res<'w, SceneEditorSettingsState>>,
    browser: Option<Res<'w, SceneBrowserState>>,
    deletion: Option<Res<'w, SceneDeletionTask>>,
    conflict: Option<Res<'w, crate::authoring::TerrainExternalChangeState>>,
    scene_drag: Option<Res<'w, SceneBrowserDragState>>,
}

pub(super) fn sample(
    gate: EditorGate,
    media: Res<AssetPreviewWorkspace>,
    workspace: Res<PresetWorkspaceState>,
    preview: Res<AssetPreviewState>,
    documents: Res<DocumentState>,
    reveal: Option<Res<crate::ui::gltf_browser::TreeReveal>>,
    mut host: ResMut<RigHost>,
) {
    let editor = &gate.editor;
    let requested = reveal.as_ref().and_then(|reveal| reveal.ready_tool.as_ref()).is_some_and(|(file, tool)|
        matches!(tool, crate::ui::gltf_browser::SourceTool::RigOrWeights(_))
            && file.matches(documents.asset_root(), &media, workspace.active_tab, &preview));
    let can_input = !gate.editor.new_scene_dialog_open
        && !gate.editor.unsaved_changes_confirmation_open()
        && gate.settings.as_ref().is_none_or(|settings| !settings.open)
        && gate
            .browser
            .as_ref()
            .is_none_or(|browser| browser.dialog.is_none())
        && gate
            .deletion
            .as_ref()
            .is_none_or(|deletion| deletion.confirmation.is_none())
        && gate
            .conflict
            .as_ref()
            .is_none_or(|conflict| !conflict.modal_open())
        && gate
            .scene_drag
            .as_ref()
            .is_none_or(|drag| !drag.blocks_other_mouse() && drag.press.is_none());
    host.set_if_neq(RigHost {
        active: editor.open && !editor.close_requested && editor.pending_scene_transition.is_none(),
        selected: editor.selected_asset.as_deref() == preview.selected_path.as_deref(),
        owns_properties: super::super::gltf_tree::owns_properties(&media, workspace.active_tab, editor.selected_asset.as_deref()),
        requested,
        can_input,
    });
}
