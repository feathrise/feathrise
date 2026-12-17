//! 保存与历史共用一次实时资格判定和目标选择，具体提交仍由各编辑域执行。

use bevy::{ecs::system::SystemParam, prelude::*};
use feathrise_editor_core::PresetWorkspaceTab;
use feathrise_editor_surface_model::types::SaveSurfacePreset;

use super::EditorActionInputs;
use crate::{
    resources::SceneEditorState,
    types::EditorAction,
    ui::{
        asset_preview::{
            documents::{RequestDocumentCommand, SharedDocumentTarget},
            weights::RequestWeightCommand,
        },
        vegetation_preset_editor::SaveVegetationPreset,
        water_preset_editor::SaveWaterPreset,
    },
};

pub(in crate::ui) enum CommandOrigin<'a> {
    Button(Option<&'a SharedDocumentTarget>),
    Shortcut { local_owner: bool },
    AnimationTimeline,
    SceneTimeline(&'a feathrise_scene_content::SceneId, u64),
}

#[derive(SystemParam)]
pub(crate) struct EditorCommands<'w> {
    pub(in crate::ui) inputs: EditorActionInputs<'w>,
    documents: Option<ResMut<'w, Messages<RequestDocumentCommand>>>,
    weights: Option<ResMut<'w, Messages<RequestWeightCommand>>>,
    water: Option<ResMut<'w, Messages<SaveWaterPreset>>>,
    surface: Option<ResMut<'w, Messages<SaveSurfacePreset>>>,
    vegetation: Option<ResMut<'w, Messages<SaveVegetationPreset>>>,
}

impl EditorCommands<'_> {
    pub(in crate::ui) fn dispatch(
        &mut self,
        editor: &mut ResMut<SceneEditorState>,
        action: EditorAction,
        origin: CommandOrigin,
    ) {
        // 按下与释放之间由绑定系统取消旧手势。同帧先切页、后消费时再次核对。
        let docs = &self.inputs.documents;
        if let CommandOrigin::Button(Some(bound)) = origin
            && docs.changed_binding(bound, Some(&self.inputs.session), &self.inputs.weights).is_some()
        {
            return;
        }
        let availability = self.inputs.snapshot(editor, None);
        if availability.reason(action).is_some() {
            return;
        }

        // 时间轴只允许发给当时的动作源。命令被当前域占用后，即使无接收器也不回落。
        match origin {
            CommandOrigin::AnimationTimeline if !docs.has_glb_target() => return,
            CommandOrigin::SceneTimeline(scene, revision)
                if editor.selected_scene_id.as_ref() != Some(scene)
                    || revision != self.inputs.session.revision
                    || availability.other_workspace || availability.uses_document_context(action)
                    || availability.uses_weight_context(action) => return,
            _ => {}
        }
        if action == EditorAction::Save && let Some(tab) = availability.preset_save_tab() {
            match tab {
                PresetWorkspaceTab::Water(id) => send(&mut self.water, SaveWaterPreset(id)),
                PresetWorkspaceTab::Surface(id) => send(&mut self.surface, SaveSurfacePreset(id)),
                PresetWorkspaceTab::Vegetation(id) => send(&mut self.vegetation, SaveVegetationPreset(id)),
                _ => (),
            }
        } else if availability.uses_document_context(action) {
            if let Some(request) = docs.request(action) {
                send(&mut self.documents, request);
            }
        } else if matches!(origin, CommandOrigin::Shortcut { local_owner: true }) {
            return; // 侧栏文本和原生插件可独占快捷键，顶栏仍按中央工作区分派。
        } else if availability.uses_weight_context(action) {
            if let Some(request) = self.inputs.weights.request(action) {
                send(&mut self.weights, request);
            }
        } else {
            match action {
                EditorAction::Save => editor.save_requested = true,
                EditorAction::Undo => editor.undo_requested = true,
                EditorAction::Redo => editor.redo_requested = true,
                _ => unreachable!(),
            }
        }
    }
}

fn send<T: Message>(queue: &mut Option<ResMut<Messages<T>>>, message: T) {
    if let Some(queue) = queue {
        queue.write(message);
    }
}
