//! 全局预设删除共用的内存引用检查，分帧借用场景画布和可恢复的历史定义。

use crate::{
    authoring::{EditorAuthoringSession, EditorCommand, terrain_documents::TerrainCanvas},
    resources::SceneEditorState,
    ui::scene_documents::SceneDocuments,
};
use bevy::{
    ecs::system::SystemParam,
    prelude::{Res, ResMut},
};
use feathrise_scene_content::{SceneId, TerrainId};
use std::{
    ops::Bound::{Excluded, Unbounded},
    sync::Arc,
};

pub(crate) use feathrise_editor_preset_workspace::references::{
    CHECKS_PER_FRAME, PresetReferenceCheck, ReferenceKind, check_vegetation_reference,
};
use feathrise_editor_preset_workspace::references::{
    HistoryLayer, HistoryPosition, ReferenceDocuments, ReferenceSession, SourceIdentity,
    building_preset, vegetation_preset, vegetation_profile, water_preset,
};

pub(super) fn report_delete_error(
    kind: ReferenceKind,
    editor: &mut SceneEditorState,
    status: &mut String,
    error: &str,
) {
    *status = format!(
        "{}预设已写盘，但新目录采用失败，{error}。已取消尚未开始的保存和切换场景，可修复后等待重载，或关闭工程放弃现场",
        kind.label()
    );
    report_delete_adoption_failure(editor, status.clone());
}

/// 目录已落盘但尚未采用时仍须保留引用门。只取消门后尚未启动的意图，避免工程关闭永久等待。
pub(super) fn report_delete_adoption_failure(editor: &mut SceneEditorState, message: String) {
    editor.save_requested = false;
    editor.pending_scene_transition = None;
    editor.scene_switch_confirmation = None;
    editor.status = message;
}

fn parked_layer(kind: ReferenceKind, canvas: &TerrainCanvas, index: usize) -> Option<&str> {
    match kind {
        ReferenceKind::Surface => Some(&canvas.surface.as_ref()?.layers.get(index)?.preset_id),
        ReferenceKind::Water => water_preset(canvas.water.as_ref()?, index),
        ReferenceKind::Vegetation => vegetation_preset(&canvas.vegetation.as_ref()?.layers, index),
        ReferenceKind::Building => None,
    }
}

fn command_layer(
    kind: ReferenceKind,
    command: &EditorCommand,
    after: bool,
    index: usize,
) -> Option<&str> {
    match (kind, command.unscoped()) {
        (ReferenceKind::Surface, EditorCommand::SurfaceLayerAdded { layer, .. })
            if !after && index == 0 =>
        {
            Some(&layer.preset_id)
        }
        (ReferenceKind::Surface, EditorCommand::SurfaceAuthoringChanged(change)) => {
            Some(&change.reference_layers(after).get(index)?.preset_id)
        }
        (
            ReferenceKind::Water,
            EditorCommand::WaterDefinitionsChanged {
                before,
                after: later,
            },
        ) => water_preset(if after { later } else { before }, index),
        (ReferenceKind::Water, EditorCommand::WaterLayersChanged(change)) => {
            water_preset(if after { &change.after } else { &change.before }, index)
        }
        (ReferenceKind::Vegetation, EditorCommand::VegetationAuthoringChanged(change)) => {
            vegetation_preset(
                if after {
                    &change.after_outputs
                } else {
                    &change.before_outputs
                },
                index,
            )
        }
        // 摆放历史已有逐条枚举前后值的入口，包含院落、整平和批量粘贴。
        (ReferenceKind::Building, command) if !after => {
            Some(building_preset(command.placement_snapshot(index)?))
        }
        _ => None,
    }
}

impl ReferenceSession for EditorAuthoringSession {
    fn next_glb_draft(&self, after: Option<&String>) -> Option<String> {
        let draft = self.draft.as_ref()?;
        // 将主文件按原键顺序插入草稿游标，比较时统一由宿主计算平台路径键。
        let next = draft.source_glb_edits.next_path(after);
        if draft.placement_glb_hash.is_some() {
            let main = draft.placements_path();
            if after.is_none_or(|path| path < &main) && next.is_none_or(|path| &main < path) {
                return Some(main);
            }
        }
        next.cloned()
    }

    fn placement(&self, index: usize, snapshot: usize, history: bool) -> feathrise_editor_preset_workspace::references::PlacementStep<'_> {
        use feathrise_editor_preset_workspace::references::PlacementStep;
        let Some(draft) = &self.draft else { return PlacementStep::End };
        let records = &draft.placements.placements;
        if let Some(record) = records.get(index) {
            return PlacementStep::Draft(record);
        }
        if !history {
            return PlacementStep::End;
        }
        let index = index - records.len();
        let command = if index < self.undo.len() {
            self.undo.get(index)
        } else {
            self.redo.get(index - self.undo.len())
        };
        let Some(command) = command else { return PlacementStep::End };
        command.placement_snapshot(snapshot)
            .map_or(PlacementStep::NextCommand, PlacementStep::History)
    }

    fn identity(&self, kind: ReferenceKind) -> SourceIdentity {
        SourceIdentity {
            scene_id: self.draft.as_ref().map(|draft| draft.scene_id.clone()),
            author_revision: self.revision,
            domain_revision: match kind {
                ReferenceKind::Surface => self.surface_revision,
                ReferenceKind::Water => self.water_revision,
                ReferenceKind::Vegetation => self.vegetation_structure_revision,
                ReferenceKind::Building => self.placement_structure_revision,
            },
            terrain_revision: self.terrain_revision,
            active_terrain: self.draft.as_ref().and_then(|draft| {
                draft
                    .terrain_documents
                    .active
                    .as_ref()
                    .map(|active| active.definition.id.clone())
            }),
        }
    }

    fn active_layer(&self, kind: ReferenceKind, index: usize) -> Option<&str> {
        let draft = self.draft.as_ref()?;
        match kind {
            ReferenceKind::Surface => Some(&draft.surface.as_ref()?.layers.get(index)?.preset_id),
            ReferenceKind::Water => water_preset(draft.water.as_ref()?, index),
            ReferenceKind::Vegetation => {
                // 未落笔的绘制组只有模板，不能等生成第一张密度图后才保护引用。
                let groups = &draft.manifest.vegetation_paint_groups;
                if let Some(group) = groups.get(index) {
                    return Some(vegetation_profile(&group.template));
                }
                vegetation_preset(&draft.vegetation.as_ref()?.layers, index - groups.len())
            }
            ReferenceKind::Building => {
                Some(building_preset(draft.placements.placements.get(index)?))
            }
        }
    }

    fn scene(&self) -> Option<(&str, bool)> {
        let draft = self.draft.as_ref()?;
        Some((
            &draft.manifest.display_name,
            draft.terrain_documents.loading,
        ))
    }

    fn parked_root(&self, kind: ReferenceKind, index: usize) -> Option<&str> {
        let docs = &self.draft.as_ref()?.terrain_documents;
        match kind {
            ReferenceKind::Water => water_preset(docs.root_water.as_ref()?.water.as_ref()?, index),
            ReferenceKind::Vegetation => parked_layer(kind, docs.root_vegetation.as_ref()?, index),
            _ => None,
        }
    }

    fn next_terrain(&self, previous: Option<&TerrainId>) -> Option<TerrainId> {
        let values = &self.draft.as_ref()?.terrain_documents.values;
        match previous {
            None => values.first_key_value(),
            Some(id) => values.range((Excluded(id), Unbounded)).next(),
        }
        .map(|(id, _)| id.clone())
    }

    fn terrain_layer(&self, kind: ReferenceKind, id: &TerrainId, index: usize) -> Option<&str> {
        parked_layer(
            kind,
            self.draft.as_ref()?.terrain_documents.values.get(id)?,
            index,
        )
    }

    fn history_layer(&self, kind: ReferenceKind, pos: HistoryPosition<'_>) -> HistoryLayer<'_> {
        let history = if pos.undo { &self.undo } else { &self.redo };
        let Some(command) = history.get(pos.command) else {
            return HistoryLayer::End;
        };
        let (ReferenceKind::Vegetation, EditorCommand::VegetationPaintChanged(change)) =
            (kind, command.unscoped())
        else {
            return HistoryLayer::Definition(command_layer(kind, command, pos.after, pos.layer));
        };
        let groups = if pos.after {
            &change.after_groups
        } else {
            &change.before_groups
        };
        if let Some(group) = groups.get(pos.layer) {
            return HistoryLayer::Definition(Some(vegetation_profile(&group.template)));
        }
        let canvas = match pos.previous_canvas {
            None => change.canvases.first_key_value(),
            Some(id) => change.canvases.range((Excluded(id), Unbounded)).next(),
        };
        let Some((id, (before, after))) = canvas else {
            return HistoryLayer::Definition(None);
        };
        let values = if pos.after { after } else { before };
        match values
            .definition
            .as_ref()
            .and_then(|asset| vegetation_preset(&asset.layers, pos.layer - groups.len()))
        {
            Some(layer) => HistoryLayer::Definition(Some(layer)),
            None => HistoryLayer::NextCanvas(id.clone(), groups.len()),
        }
    }
}

impl ReferenceDocuments for SceneDocuments {
    fn revision(&self) -> &Arc<()> {
        self.parked.revision()
    }

    fn changing(&self) -> bool {
        self.history_task.is_some()
            || self.pending_history.is_some()
            || self.preparing_target.is_some()
            || self.close_requested.is_some()
            || self.closing.is_some()
    }

    fn next_scene(&self, previous: Option<&SceneId>) -> Option<SceneId> {
        match previous {
            None => self.parked.first_key_value(),
            Some(id) => self.parked.range((Excluded(id), Unbounded)).next(),
        }
        .map(|(id, _)| id.clone())
    }

    fn session(&self, id: &SceneId) -> Option<&dyn ReferenceSession> {
        Some(&self.parked.get(id)?.session)
    }
}

/// 预设编辑器只持有游标。正式目录和场景发生变化时取消检查，绝不拿新目录继续旧删除。
pub(super) struct CatalogDelete {
    check: PresetReferenceCheck,
    revision: u64,
}

impl CatalogDelete {
    pub(super) fn new(
        session: &EditorAuthoringSession,
        kind: ReferenceKind,
        id: String,
        revision: u64,
    ) -> Self {
        Self {
            check: PresetReferenceCheck::new(session, kind, id),
            revision,
        }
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
        &mut self,
        pending: &mut Option<CatalogDelete>,
        status: &mut String,
        catalog: Option<(&'a R, u64)>,
        references: impl Fn(&R, &str, &str) -> bool,
    ) -> Option<(&'a R, String)> {
        let mut deletion = pending.take()?;
        let label = deletion.check.kind.label();
        let result = (|| {
            if !self.editor.open || self.editor.close_requested {
                return Err(format!("已取消尚未写入的{label}预设删除检查"));
            }
            let (registry, _) = catalog
                .filter(|(registry, revision)| {
                    *revision == deletion.revision
                        && references(registry, &deletion.check.id, &deletion.check.id)
                })
                .ok_or_else(|| format!("{label}预设目录已变化，未写入文件，请重新确认删除"))?;
            if self.session.saving || self.editor.scene_transition_in_progress {
                return Err(format!("场景正在保存或切换，未删除{label}预设，请稍后重试"));
            }
            let complete = deletion.check.advance(
                &*self.session,
                self.documents.as_deref(),
                CHECKS_PER_FRAME,
                |id, target| references(registry, id, target),
            )?;
            Ok(complete.then_some(registry))
        })();
        match result {
            Ok(Some(registry)) => {
                *status = format!("正在后台检查全部场景的{label}引用，确认无引用后删除…");
                Some((registry, deletion.check.id))
            }
            Ok(None) => {
                *pending = Some(deletion);
                None
            }
            Err(error) => {
                self.editor.status = error.clone();
                *status = error;
                None
            }
        }
    }
}
