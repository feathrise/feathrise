//! 全局预设删除共用的内存引用检查，分帧借用场景画布和可恢复的历史定义。

use crate::{
    authoring::{
        EditorAuthoringSession, EditorCommand, EditorSceneDraft, terrain_documents::TerrainCanvas,
    },
    resources::SceneEditorState,
    ui::scene_documents::SceneDocuments,
};
use bevy::{ecs::system::SystemParam, prelude::{Res, ResMut}};
use feathrise_scene_content::{SceneId, ScenePlacementRecord, SceneVegetationLayer, SceneWaterAsset, TerrainId};
use std::{ops::Bound::{Excluded, Unbounded}, sync::Arc};

/// 空来源和历史槽也占同一预算；每次只借用一层定义，不持有像素或整份草稿。
pub(super) const CHECKS_PER_FRAME: usize = 128;

#[derive(Clone, Copy)]
pub(super) enum ReferenceKind {
    Surface,
    Water,
    Vegetation,
    Building,
}

impl ReferenceKind {
    fn label(self) -> &'static str {
        match self {
            Self::Surface => "地表",
            Self::Water => "水体",
            Self::Vegetation => "植被",
            Self::Building => "建筑",
        }
    }

    pub(super) fn report_delete_error(self, editor: &mut SceneEditorState, status: &mut String, error: &str) {
        *status = format!("{}预设已写盘，但新目录采用失败，{error}。已取消尚未开始的保存和切换场景，可修复后等待重载，或关闭工程放弃现场", self.label());
        report_delete_adoption_failure(editor, status.clone());
    }

    fn active_layer(self, draft: &EditorSceneDraft, index: usize) -> Option<&str> {
        match self {
            Self::Surface => Some(&draft.surface.as_ref()?.layers.get(index)?.preset_id),
            Self::Water => water_preset(draft.water.as_ref()?, index),
            Self::Vegetation => {
                // 未落笔的绘制组只有模板，不能等生成第一张密度图后才保护引用。
                let groups = &draft.manifest.vegetation_paint_groups;
                if let Some(group) = groups.get(index) {
                    return Some(vegetation_profile(&group.template));
                }
                vegetation_preset(&draft.vegetation.as_ref()?.layers, index - groups.len())
            }
            Self::Building => Some(building_preset(draft.placements.placements.get(index)?)),
        }
    }

    fn parked_layer(self, canvas: &TerrainCanvas, index: usize) -> Option<&str> {
        match self {
            Self::Surface => Some(&canvas.surface.as_ref()?.layers.get(index)?.preset_id),
            Self::Water => water_preset(canvas.water.as_ref()?, index),
            Self::Vegetation => vegetation_preset(&canvas.vegetation.as_ref()?.layers, index),
            Self::Building => None,
        }
    }

    fn history_layer(self, command: &EditorCommand, after: bool, index: usize) -> Option<&str> {
        match (self, command.unscoped()) {
            (Self::Surface, EditorCommand::SurfaceLayerAdded { layer, .. })
                if !after && index == 0 =>
            {
                Some(&layer.preset_id)
            }
            (Self::Surface, EditorCommand::SurfaceAuthoringChanged(change)) => {
                Some(&change.reference_layers(after).get(index)?.preset_id)
            }
            (
                Self::Water,
                EditorCommand::WaterDefinitionsChanged {
                    before,
                    after: later,
                },
            ) => water_preset(if after { later } else { before }, index),
            (Self::Water, EditorCommand::WaterLayersChanged(change)) => {
                water_preset(if after { &change.after } else { &change.before }, index)
            }
            (Self::Vegetation, EditorCommand::VegetationAuthoringChanged(change)) => {
                vegetation_preset(if after { &change.after_outputs } else { &change.before_outputs }, index)
            }
            // 摆放历史已有逐条枚举前后值的入口，包含院落、整平和批量粘贴。
            (Self::Building, command) if !after => Some(building_preset(command.placement_snapshot(index)?)),
            _ => None,
        }
    }
}

/// 目录已落盘但尚未采用时仍须保留引用门。只取消门后尚未启动的意图，避免工程关闭永久等待。
pub(super) fn report_delete_adoption_failure(editor: &mut SceneEditorState, message: String) {
    editor.save_requested = false;
    editor.pending_scene_transition = None;
    editor.scene_switch_confirmation = None;
    editor.status = message;
}

// None 只表示已到来源末尾。没有预设的普通摆放或内联输出仍须消耗本帧一个检查名额。
fn building_preset(record: &ScenePlacementRecord) -> &str {
    record.building_preset_id.as_deref().unwrap_or_default()
}

fn vegetation_preset(layers: &[SceneVegetationLayer], index: usize) -> Option<&str> {
    layers.get(index).map(vegetation_profile)
}

fn vegetation_profile(layer: &SceneVegetationLayer) -> &str {
    layer.runtime_profile.as_deref().unwrap_or_default()
}

/// 新建图层和绘制组都可以通过目录别名指向正在删除的预设。
pub(super) fn check_vegetation_reference(
    deleting: Option<&str>, id: &str,
    presets: Option<&feathrise_scene_content::VegetationPresetRegistry>,
) -> Result<(), String> {
    if deleting.is_some_and(|target| {
        id == target || presets.and_then(|registry| registry.resolve(id)).is_some_and(|preset| preset.id == target)
    }) {
        return Err("植被预设正在删除，不能新增引用".into());
    }
    Ok(())
}

fn water_preset(water: &SceneWaterAsset, index: usize) -> Option<&str> {
    Some(&water.layers.get(index)?.preset_id)
}

#[derive(PartialEq, Eq)]
struct SourceIdentity {
    scene_id: Option<SceneId>,
    author_revision: u64,
    domain_revision: u64,
    terrain_revision: u64,
    active_terrain: Option<TerrainId>,
}

impl SourceIdentity {
    fn current(session: &EditorAuthoringSession, kind: ReferenceKind) -> Self {
        Self {
            scene_id: session.draft.as_ref().map(|draft| draft.scene_id.clone()),
            author_revision: session.revision,
            domain_revision: match kind {
                ReferenceKind::Surface => session.surface_revision,
                ReferenceKind::Water => session.water_revision,
                ReferenceKind::Vegetation => session.vegetation_structure_revision,
                ReferenceKind::Building => session.placement_structure_revision,
            },
            terrain_revision: session.terrain_revision,
            active_terrain: session.draft.as_ref().and_then(|draft| {
                draft
                    .terrain_documents
                    .active
                    .as_ref()
                    .map(|active| active.definition.id.clone())
            }),
        }
    }
}

#[derive(PartialEq, Eq)]
enum SourceSlot {
    Active,
    ParkedRoot,
    ParkedTerrain,
    Undo,
    Redo,
}

pub(crate) struct PresetReferenceCheck {
    pub(crate) id: String,
    kind: ReferenceKind,
    source: SourceIdentity,
    source_slot: SourceSlot,
    pub(super) layer: usize,
    terrain: Option<TerrainId>,
    history_command: usize,
    history_after: bool,
    // 跨画布替换的单条历史可以同时包含场景根（None）和多张地形，游标只记上一张。
    history_canvas: Option<Option<TerrainId>>,
    active_complete: bool,
    parked_scene: Option<SceneId>,
    parked_revision: Option<Arc<()>>,
}

impl PresetReferenceCheck {
    pub(super) fn new(session: &EditorAuthoringSession, kind: ReferenceKind, id: String) -> Self {
        Self {
            id,
            kind,
            source: SourceIdentity::current(session, kind),
            source_slot: SourceSlot::Active,
            layer: 0,
            terrain: None,
            history_command: 0,
            history_after: false,
            history_canvas: None,
            active_complete: false,
            parked_scene: None,
            parked_revision: None,
        }
    }

    /// 作者写侧保护停放来源和历史，身份变化仍拒绝任何过期的检查结果。
    pub(super) fn advance(
        &mut self,
        session: &EditorAuthoringSession,
        documents: Option<&SceneDocuments>,
        budget: usize,
        references_target: impl Fn(&str, &str) -> bool,
    ) -> Result<bool, String> {
        use SourceSlot::*;
        let label = self.kind.label();
        if self.source != SourceIdentity::current(session, self.kind) {
            return Err("删除检查期间场景已变化；未写入文件，请重新确认删除".into());
        }
        let parked_revision = documents.map(|documents| documents.parked.revision());
        // 同名标签重新停放、原地写入也会换代，数量相同不能证明已扫过的前缀仍然有效。
        if self.parked_revision.as_ref().is_some_and(|before| {
            parked_revision.is_none_or(|current| !Arc::ptr_eq(before, current))
        })
            || documents.is_some_and(|documents| {
                documents.history_task.is_some()
                    || documents.pending_history.is_some()
                    || documents.preparing_target.is_some()
                    || documents.close_requested.is_some()
                    || documents.closing.is_some()
            })
        {
            return Err(format!(
                "场景标签正在切换或关闭，未删除{label}预设；请等待完成后重试"
            ));
        }
        if self.parked_revision.is_none() {
            self.parked_revision = parked_revision.cloned();
        }
        for _ in 0..budget {
            let current = if self.active_complete {
                let Some(map) = &self.parked_scene else {
                    return Ok(true);
                };
                &documents
                    .and_then(|documents| documents.parked.get(map))
                    .ok_or_else(|| format!("停放场景已变化，未删除{label}预设"))?
                    .session
            } else {
                session
            };
            let Some(draft) = &current.draft else {
                if self.next_scene(documents) {
                    return Ok(true);
                }
                continue;
            };
            if draft.terrain_documents.loading {
                return Err(format!(
                    "作者画布正在切换，未删除{label}预设；请等待完成后重试"
                ));
            }
            let preset = match self.source_slot {
                Active => self.kind.active_layer(draft, self.layer),
                ParkedRoot => match self.kind {
                    ReferenceKind::Water => draft.terrain_documents.root_water.as_ref()
                        .and_then(|root| water_preset(root.water.as_ref()?, self.layer)),
                    ReferenceKind::Vegetation => draft.terrain_documents.root_vegetation.as_ref()
                        .and_then(|root| self.kind.parked_layer(root, self.layer)),
                    _ => None,
                },
                ParkedTerrain => {
                    if self.terrain.is_none() {
                        self.terrain = draft
                            .terrain_documents
                            .values
                            .first_key_value()
                            .map(|(id, _)| id.clone());
                    }
                    let Some(id) = &self.terrain else {
                        self.source_slot = Undo;
                        continue;
                    };
                    draft
                        .terrain_documents
                        .values
                        .get(id)
                        .and_then(|canvas| self.kind.parked_layer(canvas, self.layer))
                }
                Undo | Redo => {
                    let history = if self.source_slot == Undo {
                        &current.undo
                    } else {
                        &current.redo
                    };
                    let Some(command) = history.get(self.history_command) else {
                        self.history_command = 0;
                        self.history_after = false;
                        if self.source_slot == Undo {
                            self.source_slot = Redo;
                        } else if self.next_scene(documents) {
                            return Ok(true);
                        }
                        continue;
                    };
                    if let (ReferenceKind::Vegetation, EditorCommand::VegetationPaintChanged(change)) =
                        (self.kind, command.unscoped())
                    {
                        let groups = if self.history_after { &change.after_groups } else { &change.before_groups };
                        if let Some(group) = groups.get(self.layer) {
                            Some(vegetation_profile(&group.template))
                        } else {
                            let canvas = match &self.history_canvas {
                                None => change.canvases.first_key_value(),
                                Some(previous) => change.canvases.range((Excluded(previous), Unbounded)).next(),
                            };
                            if let Some((id, (before, after))) = canvas {
                                let values = if self.history_after { after } else { before };
                                let layer = values.definition.as_ref()
                                    .and_then(|asset| vegetation_preset(&asset.layers, self.layer - groups.len()));
                                if layer.is_none() {
                                    self.history_canvas = Some(id.clone());
                                    self.layer = groups.len(); // 下一张画布跳过已查的模板。
                                    continue;
                                }
                                layer
                            } else {
                                self.history_canvas = None;
                                None
                            }
                        }
                    } else {
                        self.kind.history_layer(command, self.history_after, self.layer)
                    }
                }
            };
            if let Some(preset) = preset {
                if !preset.is_empty() && references_target(preset, &self.id) {
                    let detail = if matches!(self.source_slot, Undo | Redo) {
                        format!(
                            "场景「{}」的撤销/重做历史仍引用该{label}预设；请保存并关闭相关场景后重试",
                            draft.manifest.display_name
                        )
                    } else if matches!(self.kind, ReferenceKind::Building) {
                        format!("场景「{}」的摆放仍引用该建筑预设；请先替换相关建筑", draft.manifest.display_name)
                    } else {
                        format!(
                            "场景「{}」的当前或停放画布仍引用该{label}预设；请先替换相关图层",
                            draft.manifest.display_name
                        )
                    };
                    return Err(detail);
                }
                self.layer += 1;
                continue;
            }
            self.layer = 0;
            match self.source_slot {
                Active => {
                    self.source_slot = match self.kind {
                        ReferenceKind::Water | ReferenceKind::Vegetation => ParkedRoot,
                        ReferenceKind::Surface => ParkedTerrain,
                        ReferenceKind::Building => Undo,
                    }
                }
                ParkedRoot => self.source_slot = ParkedTerrain,
                ParkedTerrain => {
                    let id = self.terrain.as_ref().expect("上方确认当前停放槽存在");
                    self.terrain = draft
                        .terrain_documents
                        .values
                        .range((Excluded(id), Unbounded))
                        .next()
                        .map(|(next, _)| next.clone());
                    if self.terrain.is_none() {
                        self.source_slot = Undo;
                    }
                }
                Undo | Redo if self.history_after => {
                    self.history_command += 1;
                    self.history_after = false;
                }
                Undo | Redo => self.history_after = true,
            }
        }
        Ok(false)
    }

    fn next_scene(&mut self, documents: Option<&SceneDocuments>) -> bool {
        self.source_slot = SourceSlot::Active;
        self.layer = 0;
        self.terrain = None;
        self.history_command = 0;
        self.history_after = false;
        self.history_canvas = None;
        self.parked_scene = documents
            .and_then(|documents| {
                if !self.active_complete {
                    documents.parked.first_key_value()
                } else {
                    documents
                        .parked
                        .range((Excluded(self.parked_scene.as_ref()?), Unbounded))
                        .next()
                }
            })
            .map(|(map, _)| map.clone());
        self.active_complete = true;
        self.parked_scene.is_none()
    }
}

/// 预设编辑器只持有游标。正式目录和场景发生变化时取消检查，绝不拿新目录继续旧删除。
pub(super) struct CatalogDelete {
    check: PresetReferenceCheck,
    revision: u64,
}

impl CatalogDelete {
    pub(super) fn new(session: &EditorAuthoringSession, kind: ReferenceKind, id: String, revision: u64) -> Self {
        Self { check: PresetReferenceCheck::new(session, kind, id), revision }
    }
}

#[derive(SystemParam)]
pub(super) struct DeleteSources<'w> {
    pub(super) session: ResMut<'w, EditorAuthoringSession>,
    documents: Option<Res<'w, SceneDocuments>>,
    editor: ResMut<'w, SceneEditorState>,
}

impl DeleteSources<'_> {
    /// 预检期间不占用写侧，换代会使本次检查失效。完成后同一系统冻结目标并启动原后台事务。
    pub(super) fn ready<'a, R>(
        &mut self, pending: &mut Option<CatalogDelete>, status: &mut String,
        catalog: Option<(&'a R, u64)>, references: impl Fn(&R, &str, &str) -> bool,
    ) -> Option<(&'a R, String)> {
        let mut deletion = pending.take()?;
        let label = deletion.check.kind.label();
        let result = (|| {
            if !self.editor.open || self.editor.close_requested {
                return Err(format!("已取消尚未写入的{label}预设删除检查"));
            }
            let (registry, _) = catalog.filter(|(registry, revision)| {
                *revision == deletion.revision && references(registry, &deletion.check.id, &deletion.check.id)
            }).ok_or_else(|| format!("{label}预设目录已变化，未写入文件，请重新确认删除"))?;
            if self.session.saving || self.editor.scene_transition_in_progress {
                return Err(format!("场景正在保存或切换，未删除{label}预设，请稍后重试"));
            }
            let complete = deletion.check.advance(&self.session, self.documents.as_deref(), CHECKS_PER_FRAME,
                |id, target| references(registry, id, target))?;
            Ok(complete.then_some(registry))
        })();
        match result {
            Ok(Some(registry)) => {
                *status = format!("正在后台检查全部场景的{label}引用，确认无引用后删除…");
                Some((registry, deletion.check.id))
            }
            Ok(None) => { *pending = Some(deletion); None }
            Err(error) => { self.editor.status = error.clone(); *status = error; None }
        }
    }
}
