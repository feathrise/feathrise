//! 更换预设借用唯一全局目录，选择期间以原作者层身份隔离候选和新建层目标。

use bevy::prelude::*;
use feathrise_editor_ui::localization::EditorLocale;
use feathrise_scene_content::{SceneId, TerrainId, VegetationPresetDescriptor, VegetationPresetRegistry};

use crate::authoring::{EditorAuthoringSession, EditorSceneDraft, selected_vegetation_layer};
use crate::resources::SceneEditorState;

use super::operations::vegetation_canvas_unavailable;

#[derive(Debug)]
pub(crate) struct VegetationPresetChange {
    scene: SceneId,
    terrain: Option<TerrainId>,
    structure_revision: u64,
    layer: String,
    label: String,
    candidate: Option<(String, u64)>,
}

impl VegetationPresetChange {
    pub(super) fn begin(editor: &SceneEditorState, session: &EditorAuthoringSession) -> Result<Self, String> {
        let draft = session.draft.as_ref().filter(|draft| Some(&draft.scene_id) == editor.selected_scene_id.as_ref())
            .ok_or("场景作者数据尚未就绪")?;
        if let Some(error) = vegetation_canvas_unavailable(editor, draft) {
            return Err(error.into());
        }
        let selected = selected_vegetation_layer(draft, editor.selected_vegetation_layer)
            .ok_or("请先选择要更换预设的植被图层")?;
        let request = Self {
            scene: draft.scene_id.clone(),
            terrain: editor.terrain_canvas_target.clone(),
            structure_revision: session.vegetation_structure_revision,
            layer: selected.author.id.clone(),
            label: selected.author.label.clone(),
            candidate: None,
        };
        request.validate_layer(draft, selected.author.locked)?;
        Ok(request)
    }

    pub(crate) fn matches(&self, editor: &SceneEditorState, session: &EditorAuthoringSession) -> bool {
        editor.open && !editor.scene_transition_in_progress && !editor.new_scene_dialog_open
            && editor.selected_scene_id.as_ref() == Some(&self.scene)
            && editor.terrain_canvas_target == self.terrain
            && session.vegetation_structure_revision == self.structure_revision
            && session.draft.as_ref().is_some_and(|draft| {
                draft.scene_id == self.scene && vegetation_canvas_unavailable(editor, draft).is_none()
                    && draft.vegetation.as_ref().and_then(|asset| asset.authoring.as_ref())
                        .and_then(|authoring| authoring.layers.get(editor.selected_vegetation_layer))
                        .is_some_and(|layer| layer.id == self.layer)
            })
    }

    pub(super) fn validate_layer(&self, draft: &EditorSceneDraft, locked: bool) -> Result<(), String> {
        if locked {
            return Err(format!("作者图层“{}”已锁定，请先解锁", self.label));
        }
        // 跨网格成员共享冻结预设。仅改成员引用会令后续同组笔划混用不同预设。
        if let Some(terrain) = &self.terrain
            && let Some(group) = draft.manifest.vegetation_paint_groups.iter()
                .find(|group| group.members.get(terrain) == Some(&self.layer))
        {
            return Err(format!("图层属于跨网格绘制组“{}”，组内成员共用固定预设", group.label));
        }
        Ok(())
    }

    pub(in crate::ui) fn choose(&mut self, preset: &VegetationPresetDescriptor, revision: u64) {
        self.candidate = Some((preset.id.clone(), revision));
    }

    pub(in crate::ui) fn candidate<'a>(&self, registry: Option<&'a VegetationPresetRegistry>) -> Option<&'a VegetationPresetDescriptor> {
        let (id, revision) = self.candidate.as_ref()?;
        let registry = registry.filter(|registry| registry.revision == *revision)?;
        registry.resolve(id).filter(|preset| preset.id == *id)
    }
}

#[derive(Component, Clone, Copy)]
pub(in crate::ui) enum PresetChangeNode {
    Panel,
    NormalTools,
    Apply,
    Summary,
}

/// 选择阶段只展示原目录和确认信息，场景工具与全局管理按钮仍由原界面持有。
pub(in crate::ui) fn sync_preset_change_panel(
    editor: Res<SceneEditorState>,
    registry: Option<Res<VegetationPresetRegistry>>,
    locale: Option<Res<EditorLocale>>,
    mut nodes: Query<(&PresetChangeNode, &mut Node, Option<&mut Text>)>,
) {
    let request = editor.vegetation_preset_change.as_ref();
    let candidate = request.and_then(|request| request.candidate(registry.as_deref()));
    for (part, mut node, text) in &mut nodes {
        let visible = match part {
            PresetChangeNode::Panel => request.is_some(),
            PresetChangeNode::NormalTools => request.is_none(),
            PresetChangeNode::Apply => candidate.is_some(),
            PresetChangeNode::Summary => {
                if let (Some(request), Some(mut text)) = (request, text)
                    && (editor.is_changed() || text.is_added()
                        || registry.as_ref().is_some_and(|value| value.is_changed())
                        || locale.as_ref().is_some_and(|value| value.is_changed()))
                {
                    let locale = locale.as_deref().copied().unwrap_or_default();
                    let summary = if let Some(preset) = candidate {
                        locale.format("vegetation.change.candidate", &[("layer", request.label.clone()), ("preset", preset.label.clone())])
                    } else {
                        locale.format("vegetation.change.choose", &[("layer", request.label.clone())])
                    };
                    if text.as_str() != summary { **text = summary; }
                }
                continue;
            }
        };
        let display = if visible { Display::Flex } else { Display::None };
        if node.display != display { node.display = display; }
    }
}
