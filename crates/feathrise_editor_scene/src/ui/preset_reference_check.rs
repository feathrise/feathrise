//! 全局预设删除共用的内存引用检查，分帧借用场景画布和可恢复的历史定义。

use crate::{
    authoring::{
        EditorAuthoringSession, EditorCommand, EditorSceneDraft, terrain_documents::TerrainCanvas,
    },
    ui::scene_documents::SceneDocuments,
};
use feathrise_scene_content::{SceneId, SceneWaterAsset, TerrainId};
use std::ops::Bound::{Excluded, Unbounded};

/// 空来源和历史槽也占同一预算；每次只借用一层定义，不持有像素或整份草稿。
pub(super) const CHECKS_PER_FRAME: usize = 128;

#[derive(Clone, Copy)]
pub(super) enum ReferenceKind {
    Surface,
    Water,
}

impl ReferenceKind {
    fn label(self) -> &'static str {
        match self {
            Self::Surface => "地表",
            Self::Water => "水体",
        }
    }

    fn active_layer(self, draft: &EditorSceneDraft, index: usize) -> Option<&str> {
        match self {
            Self::Surface => Some(&draft.surface.as_ref()?.layers.get(index)?.preset_id),
            Self::Water => water_preset(draft.water.as_ref()?, index),
        }
    }

    fn parked_layer(self, canvas: &TerrainCanvas, index: usize) -> Option<&str> {
        match self {
            Self::Surface => Some(&canvas.surface.as_ref()?.layers.get(index)?.preset_id),
            Self::Water => water_preset(canvas.water.as_ref()?, index),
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
            _ => None,
        }
    }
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
    RootWater,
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
    active_complete: bool,
    parked_scene: Option<SceneId>,
    parked_count: Option<usize>,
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
            active_complete: false,
            parked_scene: None,
            parked_count: None,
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
        let parked_count = documents.map_or(0, |documents| documents.parked.len());
        if self
            .parked_count
            .replace(parked_count)
            .is_some_and(|before| before != parked_count)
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
                RootWater => draft
                    .terrain_documents
                    .root_water
                    .as_ref()
                    .and_then(|root| water_preset(root.water.as_ref()?, self.layer)),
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
                    self.kind
                        .history_layer(command, self.history_after, self.layer)
                }
            };
            if let Some(preset) = preset {
                if references_target(preset, &self.id) {
                    let detail = if matches!(self.source_slot, Undo | Redo) {
                        format!(
                            "场景「{}」的撤销/重做历史仍引用该{label}预设；请保存并关闭相关场景后重试",
                            draft.manifest.display_name
                        )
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
                        ReferenceKind::Water => RootWater,
                        ReferenceKind::Surface => ParkedTerrain,
                    }
                }
                RootWater => self.source_slot = ParkedTerrain,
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
