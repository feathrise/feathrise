//! 更换预设借用唯一全局目录，选择期间以原作者层身份隔离候选和新建层目标。

use bevy::prelude::*;
use feathrise_editor_ui::localization::EditorLocale;
use feathrise_scene_content::{
    SceneId, SceneVegetationPaintGroup, TerrainId, VegetationPresetDescriptor, VegetationPresetRegistry,
};
use std::{collections::{BTreeMap, BTreeSet}, sync::Arc};

use crate::authoring::{EditorAuthoringSession, EditorSceneDraft, selected_vegetation_layer};
use crate::resources::SceneEditorState;

use super::operations::vegetation_canvas_unavailable;

#[path = "preset_change_batch.rs"]
mod batch;
pub(crate) use batch::PresetChangeWork;
pub(in crate::ui) use batch::poll_batch_change;

#[derive(Debug)]
pub(in crate::ui) struct PresetChangeSelection {
    pub scene: SceneId,
    pub source: String,
    pub disk_revision: u64,
    pub layers: BTreeMap<Option<TerrainId>, BTreeSet<String>>,
}

#[derive(Debug)]
enum Targets {
    Layer { id: String, label: String },
    Batch(Arc<PresetChangeSelection>),
}

#[derive(Debug)]
pub(crate) struct VegetationPresetChange {
    scene: SceneId,
    terrain: Option<TerrainId>,
    structure_revision: u64,
    targets: Targets,
    candidate: Option<(String, u64)>,
    applying: bool,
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
            targets: Targets::Layer { id: selected.author.id.clone(), label: selected.author.label.clone() },
            candidate: None,
            applying: false,
        };
        request.validate_layer(draft, selected.author.locked)?;
        Ok(request)
    }

    pub(in crate::ui) fn begin_batch(
        editor: &SceneEditorState, session: &EditorAuthoringSession, selection: PresetChangeSelection,
    ) -> Result<Self, String> {
        let request = Self {
            scene: selection.scene.clone(),
            terrain: editor.terrain_canvas_target.clone(),
            structure_revision: session.vegetation_structure_revision,
            targets: Targets::Batch(Arc::new(selection)),
            candidate: None,
            applying: false,
        };
        if !request.matches(editor, session) {
            return Err("当前场景作者图层已变化，请重新查看使用位置".into());
        }
        Ok(request)
    }

    pub(crate) fn matches(&self, editor: &SceneEditorState, session: &EditorAuthoringSession) -> bool {
        editor.open && !editor.close_requested && !editor.scene_transition_in_progress && !editor.new_scene_dialog_open
            && editor.pending_scene_transition.is_none() && !editor.unsaved_changes_confirmation_open()
            && editor.selected_scene_id.as_ref() == Some(&self.scene)
            && editor.terrain_canvas_target == self.terrain
            && session.vegetation_structure_revision == self.structure_revision
            && session.draft.as_ref().is_some_and(|draft| {
                if draft.scene_id != self.scene { return false; }
                match &self.targets {
                    Targets::Batch(_) => !draft.terrain_documents.loading
                        && crate::authoring::layer_categories::edit_error(draft, true).is_none(),
                    Targets::Layer { id, .. } => vegetation_canvas_unavailable(editor, draft).is_none()
                        && draft.vegetation.as_ref().and_then(|asset| asset.authoring.as_ref())
                        .and_then(|authoring| authoring.layers.get(editor.selected_vegetation_layer))
                        .is_some_and(|layer| layer.id == *id),
                }
            })
    }

    pub(super) fn is_batch(&self) -> bool { matches!(self.targets, Targets::Batch(_)) }

    pub(crate) fn is_applying(&self) -> bool { self.applying }

    pub(super) fn validate_layer(&self, draft: &EditorSceneDraft, locked: bool) -> Result<(), String> {
        let Targets::Layer { id, label } = &self.targets else { return Err("请使用批量更换入口".into()); };
        validate_target(&draft.manifest.vegetation_paint_groups, self.terrain.as_ref(), id, label, locked)
    }

    pub(in crate::ui) fn choose(&mut self, preset: &VegetationPresetDescriptor, revision: u64) {
        if !self.applying { self.candidate = Some((preset.id.clone(), revision)); }
    }

    pub(in crate::ui) fn candidate<'a>(&self, registry: Option<&'a VegetationPresetRegistry>) -> Option<&'a VegetationPresetDescriptor> {
        let (id, revision) = self.candidate.as_ref()?;
        let registry = registry.filter(|registry| registry.revision == *revision)?;
        registry.resolve(id).filter(|preset| preset.id == *id)
    }
}

fn validate_target(
    groups: &[SceneVegetationPaintGroup], terrain: Option<&TerrainId>, id: &str, label: &str, locked: bool,
) -> Result<(), String> {
    if locked { return Err(format!("作者图层“{label}”已锁定，请先解锁")); }
    // 跨网格成员共享冻结预设。仅改成员引用会令后续同组笔划混用不同预设。
    if let Some(terrain) = terrain
        && let Some(group) = groups.iter().find(|group| group.members.get(terrain).is_some_and(|member| member == id))
    {
        return Err(format!("图层属于跨网格绘制组“{}”，组内成员共用固定预设", group.label));
    }
    Ok(())
}

/// 旧场景根画布沿用主地形锁定，新场景的模型根画布独立于私有网格。
pub(in crate::ui) fn batch_canvas_locked(editor: &SceneEditorState, draft: &EditorSceneDraft, terrain: Option<&TerrainId>) -> bool {
    match terrain {
        Some(id) => editor.terrain_locked.contains(id),
        None => draft.manifest.terrains.is_none() && !editor.terrain_locked.is_empty()
            && editor.terrain_locked.contains(&TerrainId::legacy()),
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
            PresetChangeNode::Apply => candidate.is_some() && !request.is_some_and(|request| request.applying),
            PresetChangeNode::Summary => {
                if let (Some(request), Some(mut text)) = (request, text)
                    && (editor.is_changed() || text.is_added()
                        || registry.as_ref().is_some_and(|value| value.is_changed())
                        || locale.as_ref().is_some_and(|value| value.is_changed()))
                {
                    let locale = locale.as_deref().copied().unwrap_or_default();
                    let summary = match &request.targets {
                        Targets::Layer { label, .. } => if let Some(preset) = candidate {
                            locale.format("vegetation.change.candidate", &[("layer", label.clone()), ("preset", preset.label.clone())])
                        } else {
                            locale.format("vegetation.change.choose", &[("layer", label.clone())])
                        },
                        Targets::Batch(batch) => {
                            let count = batch.layers.values().map(BTreeSet::len).sum::<usize>().to_string();
                            if request.applying {
                                locale.format("vegetation.change.batch.pending", &[("count", count)])
                            } else if let Some(preset) = candidate {
                                locale.format("vegetation.change.batch.candidate", &[("count", count), ("preset", preset.label.clone())])
                            } else {
                                locale.format("vegetation.change.batch.choose", &[("count", count)])
                            }
                        }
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
