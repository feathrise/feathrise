//! 四类全局预设共用同一分帧删除检查，记录检查身份和游标，不持有场景草稿。
use feathrise_scene_content::{
    SceneId, ScenePlacementRecord, SceneVegetationLayer, SceneWaterAsset, TerrainId,
};
use std::sync::Arc;

/// 空来源和历史槽也占同一预算；每次只借用一层定义，不持有像素或整份草稿。
pub const CHECKS_PER_FRAME: usize = 128;

#[derive(Clone, Copy)]
pub enum ReferenceKind {
    Surface,
    Water,
    Vegetation,
    Building,
}

impl ReferenceKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Surface => "地表",
            Self::Water => "水体",
            Self::Vegetation => "植被",
            Self::Building => "建筑",
        }
    }
}

// None 只表示已到来源末尾。没有预设的普通摆放或内联输出仍须消耗本帧一个检查名额。
pub fn building_preset(record: &ScenePlacementRecord) -> &str {
    record.building_preset_id.as_deref().unwrap_or_default()
}

pub fn vegetation_preset(layers: &[SceneVegetationLayer], index: usize) -> Option<&str> {
    layers.get(index).map(vegetation_profile)
}

pub fn vegetation_profile(layer: &SceneVegetationLayer) -> &str {
    layer.runtime_profile.as_deref().unwrap_or_default()
}

/// 新建图层和绘制组都可以通过目录别名指向正在删除的预设。
pub fn check_vegetation_reference(
    deleting: Option<&str>,
    id: &str,
    presets: Option<&feathrise_scene_content::VegetationPresetRegistry>,
) -> Result<(), String> {
    if deleting.is_some_and(|target| {
        id == target
            || presets
                .and_then(|registry| registry.resolve(id))
                .is_some_and(|preset| preset.id == target)
    }) {
        return Err("植被预设正在删除，不能新增引用".into());
    }
    Ok(())
}

pub fn water_preset(water: &SceneWaterAsset, index: usize) -> Option<&str> {
    Some(&water.layers.get(index)?.preset_id)
}

#[derive(PartialEq, Eq)]
pub struct SourceIdentity {
    pub scene_id: Option<SceneId>,
    pub author_revision: u64,
    pub domain_revision: u64,
    pub terrain_revision: u64,
    pub active_terrain: Option<TerrainId>,
}

/// 只借用本次检查的一层。历史中单条植被命令可横跨多张画布，空画布也必须消耗预算。
pub struct HistoryPosition<'a> {
    pub undo: bool,
    pub command: usize,
    pub after: bool,
    pub previous_canvas: Option<&'a Option<TerrainId>>,
    pub layer: usize,
}

pub enum HistoryLayer<'a> {
    End,
    NextCanvas(Option<TerrainId>, usize),
    Definition(Option<&'a str>),
}

/// 读取作者私有的场景与历史，无需为预设删除复制草稿、地形或历史栈。
/// 每步只借一条摆放。空历史命令也前进一步，保证扫描不跨越帧预算。
#[derive(Clone, Copy)]
pub enum PlacementStep<'a> {
    Draft(&'a ScenePlacementRecord),
    History(&'a ScenePlacementRecord),
    NextCommand,
    End,
}

pub trait ReferenceSession {
    fn next_glb_draft(&self, after: Option<&String>) -> Option<String>;
    fn placement(&self, index: usize, snapshot: usize, history: bool) -> PlacementStep<'_>;
    fn identity(&self, kind: ReferenceKind) -> SourceIdentity;
    fn scene(&self) -> Option<(&str, bool)>;
    fn active_layer(&self, kind: ReferenceKind, index: usize) -> Option<&str>;
    fn parked_root(&self, kind: ReferenceKind, index: usize) -> Option<&str>;
    fn next_terrain(&self, previous: Option<&TerrainId>) -> Option<TerrainId>;
    fn terrain_layer(&self, kind: ReferenceKind, id: &TerrainId, index: usize) -> Option<&str>;
    fn history_layer(&self, kind: ReferenceKind, position: HistoryPosition<'_>)
    -> HistoryLayer<'_>;
}

pub trait ReferenceDocuments {
    fn revision(&self) -> &Arc<()>;
    fn changing(&self) -> bool;
    fn next_scene(&self, previous: Option<&SceneId>) -> Option<SceneId>;
    fn session(&self, id: &SceneId) -> Option<&dyn ReferenceSession>;
}

/// 碰撞层和 GLB 共用打开场景、停放标签和可恢复历史的分帧遍历。
/// 回调返回 false 时原地让出一个预算单位，下一步继续核对该摆放的下一处材质槽。
#[derive(Default)]
pub struct PlacementCursor {
    parked: Option<SceneId>,
    index: usize,
    snapshot: usize,
}

impl PlacementCursor {
    pub fn advance(&mut self, active: &dyn ReferenceSession, docs: &dyn ReferenceDocuments,
        include_parked: bool, history: bool,
        mut visit: impl FnMut(&dyn ReferenceSession, PlacementStep<'_>) -> Result<bool, String>,
    ) -> Result<bool, String> {
        for _ in 0..CHECKS_PER_FRAME {
            let session = match &self.parked {
                None => active,
                Some(id) => docs.session(id).ok_or("场景标签已变化，请重新检查引用")?,
            };
            let step = session.placement(self.index, self.snapshot, history);
            if !visit(session, step)? { continue; }
            match step {
                PlacementStep::History(_) => self.snapshot += 1,
                PlacementStep::Draft(_) | PlacementStep::NextCommand => {
                    self.index += 1;
                    self.snapshot = 0;
                }
                PlacementStep::End => {
                    if !include_parked { return Ok(true); }
                    self.parked = docs.next_scene(self.parked.as_ref());
                    if self.parked.is_none() { return Ok(true); }
                    self.index = 0;
                    self.snapshot = 0;
                }
            }
        }
        Ok(false)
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

pub struct PresetReferenceCheck {
    pub id: String,
    pub kind: ReferenceKind,
    source: SourceIdentity,
    source_slot: SourceSlot,
    pub layer: usize,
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
    pub fn new(session: &dyn ReferenceSession, kind: ReferenceKind, id: String) -> Self {
        Self {
            id,
            kind,
            source: session.identity(kind),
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
    pub fn advance(
        &mut self,
        session: &dyn ReferenceSession,
        documents: Option<&impl ReferenceDocuments>,
        budget: usize,
        references_target: impl Fn(&str, &str) -> bool,
    ) -> Result<bool, String> {
        use SourceSlot::*;
        let label = self.kind.label();
        if self.source != session.identity(self.kind) {
            return Err("删除检查期间场景已变化；未写入文件，请重新确认删除".into());
        }
        let parked_revision = documents.map(ReferenceDocuments::revision);
        // 同名标签重新停放、原地写入也会换代，数量相同不能证明已扫过的前缀仍然有效。
        if self.parked_revision.as_ref().is_some_and(|before| {
            parked_revision.is_none_or(|current| !Arc::ptr_eq(before, current))
        }) || documents.is_some_and(ReferenceDocuments::changing)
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
                documents
                    .and_then(|documents| documents.session(map))
                    .ok_or_else(|| format!("停放场景已变化，未删除{label}预设"))?
            } else {
                session
            };
            let Some((scene_name, loading)) = current.scene() else {
                if self.next_scene(documents) {
                    return Ok(true);
                }
                continue;
            };
            if loading {
                return Err(format!(
                    "作者画布正在切换，未删除{label}预设；请等待完成后重试"
                ));
            }
            let preset = match self.source_slot {
                Active => current.active_layer(self.kind, self.layer),
                ParkedRoot => current.parked_root(self.kind, self.layer),
                ParkedTerrain => {
                    if self.terrain.is_none() {
                        self.terrain = current.next_terrain(None);
                    }
                    let Some(id) = &self.terrain else {
                        self.source_slot = Undo;
                        continue;
                    };
                    current.terrain_layer(self.kind, id, self.layer)
                }
                Undo | Redo => {
                    match current.history_layer(
                        self.kind,
                        HistoryPosition {
                            undo: self.source_slot == Undo,
                            command: self.history_command,
                            after: self.history_after,
                            previous_canvas: self.history_canvas.as_ref(),
                            layer: self.layer,
                        },
                    ) {
                        HistoryLayer::End => {
                            self.history_command = 0;
                            self.history_after = false;
                            if self.source_slot == Undo {
                                self.source_slot = Redo;
                            } else if self.next_scene(documents) {
                                return Ok(true);
                            }
                            continue;
                        }
                        HistoryLayer::NextCanvas(id, groups) => {
                            self.history_canvas = Some(id);
                            self.layer = groups;
                            continue;
                        }
                        HistoryLayer::Definition(value) => {
                            if value.is_none() {
                                self.history_canvas = None;
                            }
                            value
                        }
                    }
                }
            };
            if let Some(preset) = preset {
                if !preset.is_empty() && references_target(preset, &self.id) {
                    let detail = if matches!(self.source_slot, Undo | Redo) {
                        format!(
                            "场景「{}」的撤销/重做历史仍引用该{label}预设；请保存并关闭相关场景后重试",
                            scene_name
                        )
                    } else if matches!(self.kind, ReferenceKind::Building) {
                        format!(
                            "场景「{}」的摆放仍引用该建筑预设；请先替换相关建筑",
                            scene_name
                        )
                    } else {
                        format!(
                            "场景「{}」的当前或停放画布仍引用该{label}预设；请先替换相关图层",
                            scene_name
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
                    self.terrain = current.next_terrain(Some(id));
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

    fn next_scene(&mut self, documents: Option<&impl ReferenceDocuments>) -> bool {
        self.source_slot = SourceSlot::Active;
        self.layer = 0;
        self.terrain = None;
        self.history_command = 0;
        self.history_after = false;
        self.history_canvas = None;
        self.parked_scene = documents.and_then(|docs| docs.next_scene(self.parked_scene.as_ref()));
        self.active_complete = true;
        self.parked_scene.is_none()
    }
}
