//! 当前外部作者域的场景交互端口；普通场景只比较身份、呈现事实和转交动作，不解释游戏文档。

use bevy::prelude::*;
use std::sync::Arc;

use feathrise_editor_scene_model::EditorTool;
use feathrise_scene_content::{SceneId, ScenePlacementAssetTarget, ScenePortalTarget};
use crate::documents::SceneDomainDocument;

/// 交互凭证只需要场景与外部文档身份，不能取得场景持有的其它草稿和历史。
pub trait DomainDraft {
    fn domain_source(&self) -> (&SceneId, Option<&SceneDomainDocument>);
}

/// 明确区分同一查询槽服务的作者对象，禁止植被与静水互相采用迟到命中。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GroundCursorTarget {
    WallLine(u64), // 编辑意图换代后，迟到的地面点击不可用作下一条路线的控制点。
    TerrainSculpt(EditorTool), // 四种雕刻工具独立冻结身份，连续输入不得跨工具采用旧落点。
    VolumeSculpt(EditorTool),  // 真实三维表面命中，不受高度雕刻的单层投影限制。
    Surface {
        layer_id: String,
        preset_id: Option<String>,
    }, // 同预设独立层和预设选择都不能借用上一目标的迟到命中。
    Puddles,                   // 独立积水潜力画布，与静水层和地表权重隔离。
    Vegetation(String),        // 当前作者植被层稳定ID。
    StillWater(Option<String>), // Some为当前静水层；None只允许为首层取得真实地表初始水位。
    WaterLevel(String),        // “从光标取水位”消费后的独立用途身份。
    River(String),             // 当前河流稳定ID；异步点击不能跨特征追加控制点。
    Waterfall(String),         // 当前瀑布稳定ID；与河流共享查询槽但不共享完成值。
    PlaceAsset {
        asset_path: String,                    // 文件选择变化使旧点击立即失效。
        asset_target: ScenePlacementAssetTarget, // 子资产切换不能把旧落点交给另一primitive。
    },
    RelocatePlacement(String), // 当前普通摆放稳定ID；建筑继续使用独立五点地基流程。
    Domain(DomainGroundTarget),
    Portal(ScenePortalTarget),   // 目标场景、默认出生点或具体端点完整冻结，不在完成帧换目标。
    BoundaryPoint { path_id: String }, // 精确落点只属于放置中的墙。
    Building {
        preset_id: String,
        controls: [u32; 4],
        catalog_revision: u64,
    }, // 只解析点击种子；最终根高度由独立五点地基校验。
    RelocateBuilding {
        placement_id: String,
        duplicate: bool,
        controls: [u32; 4],
        catalog_revision: u64,
    }, // 已有建筑移动与复制仍各自冻结意图。
    Courtyard {
        mode: u8,
        preset_id: Option<String>,
        selected_id: Option<String>,
        quarter_turns: i32,
        catalogs: [u64; 2],
    }, // 模板、朝向、目标副本和两类目录热更不能跨点击混用。
}

impl GroundCursorTarget {
    /// 点击请求可在松键后完成一次；圆刷继续受按压代次约束。
    pub fn is_author_click(&self) -> bool {
        matches!(self, Self::Domain(target) if target.click_qualified) || matches!(
            self,
            Self::River(_)
                | Self::WallLine(_)
                | Self::VolumeSculpt(_)
                | Self::Waterfall(_)
                | Self::PlaceAsset { .. }
                | Self::RelocatePlacement(_)
                | Self::Portal(_)
                | Self::BoundaryPoint { .. }
                | Self::Building { .. }
                | Self::RelocateBuilding { .. }
                | Self::Courtyard { .. }
        )
    }
}

/// 外部工具只冻结自己的小型输入身份；地面查询不解释应用的点放、路线或笔刷结构。
#[derive(Clone)]
pub struct DomainGroundTarget {
    pub domain: &'static str,
    pub identity: String,
    pub continuous: bool,
    pub click_qualified: bool,
    pub payload: Arc<dyn std::any::Any + Send + Sync>,
}

impl std::fmt::Debug for DomainGroundTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DomainGroundTarget").field("domain", &self.domain)
            .field("identity", &self.identity).field("continuous", &self.continuous)
            .field("click_qualified", &self.click_qualified).finish()
    }
}
impl PartialEq for DomainGroundTarget {
    fn eq(&self, other: &Self) -> bool {
        (self.domain, &self.identity, self.continuous, self.click_qualified)
            == (other.domain, &other.identity, other.continuous, other.click_qualified)
    }
}
impl Eq for DomainGroundTarget {}

#[derive(Component, Clone, Default)]
pub struct DomainHorizontalScroll;

/// 现有统一树只需区分作者层与层内对象；具体点位/区域/角色类型由实际游戏解释。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DomainItemKind { Layer, Object }

/// 场景树先通过输入门、选择并核验目标，外部作者在同一输入帧随后取走命令。
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SceneMenuDispatch;

/// 聚焦仍由公共视口处理，作者只接收能修改自己文档的五种操作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DomainMenuAction { Rename, Copy, Delete, Visibility, Lock }

#[derive(Debug)]
pub struct DomainMenuRequest {
    pub identity: SceneInteractionIdentity,
    pub revision: u64,
    pub kind: DomainItemKind,
    pub id: String,
    pub action: DomainMenuAction,
    pub name: String,
    pub hidden: bool,
    pub locked: bool,
}

impl DomainMenuRequest {
    /// 请求取出后再核对当前文档。即使同名场景重新打开且修订相同，也不能跨代执行。
    pub fn current(&self, draft: Option<&impl DomainDraft>, revision: u64, generation: u64) -> bool {
        self.revision == revision && draft.is_some_and(|draft| self.identity.current(draft, generation))
    }
}

#[derive(Clone, Debug)]
pub struct DomainTreeRow {
    pub id: String,
    pub name: String,
    pub label: String,
    pub hidden: bool,
    pub locked: bool,
    pub actions: u8, // Focus/Rename/Copy/Delete/Visibility/Lock按现有菜单顺序各占一位。
    pub copy_locked: bool,
}

#[derive(Clone, Debug)]
pub struct DomainSelectionInfo {
    pub layer_id: Option<String>,
    pub layer_index: Option<usize>,
    pub visible: bool,
    pub status: String,
}

pub type DomainPick = Arc<dyn Fn(Ray3d, Option<Vec3>, f32) -> Vec<(String, String, f32)> + Send + Sync>;
pub type DomainRow = Arc<dyn Fn(DomainItemKind, usize) -> Option<DomainTreeRow> + Send + Sync>;
pub type DomainSelection = Arc<dyn Fn(DomainItemKind, &str) -> Option<DomainSelectionInfo> + Send + Sync>;
pub type DomainBounds = Arc<dyn Fn(DomainItemKind, &str) -> Option<(Vec3, Vec3)> + Send + Sync>;

/// 四个回调捕获同一已采用不可变文档；命中与聚焦仍只在原后台槽调用，不能帧内扫描整图。
pub struct SceneInteractionSnapshot {
    pub scene_id: feathrise_scene_content::SceneId,
    pub document_domain: &'static str,
    pub domain: &'static str,
    pub label: &'static str,
    pub hash: String,
    pub layer_label: &'static str,
    pub object_label: &'static str,
    pub layer_count: usize,
    pub object_count: usize,
    pub pick: DomainPick,
    pub row: DomainRow,
    pub selection: DomainSelection,
    pub bounds: DomainBounds,
}

#[derive(Clone, Debug)]
pub enum SceneInteractionSelection {
    Clear,
    Layer(String),
    Object(String),
}

/// 跨系统阶段的请求都冻结同一完整来源身份，防止不同场景的同名对象和同修订串用。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SceneInteractionIdentity {
    pub scene_id: feathrise_scene_content::SceneId,
    pub document_domain: &'static str,
    pub hash: String,
    pub generation: u64,
}

impl SceneInteractionIdentity {
    pub fn current(&self, draft: &impl DomainDraft, generation: u64) -> bool {
        let (id, document) = draft.domain_source();
        self.scene_id == *id && self.generation == generation
            && document.is_some_and(|domain| domain.domain == self.document_domain && domain.hash() == self.hash)
    }
}

#[derive(Clone, Debug)]
pub struct SceneInteractionRequest {
    pub identity: SceneInteractionIdentity,
    pub action: SceneInteractionSelection,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SceneInteractionClose {
    pub identity: SceneInteractionIdentity,
    pub revision: u64,
}

/// 单个当前扩展槽；未装游戏时保持空值，既不创建角色状态也不显示游戏树行或工具。
#[derive(Resource, Default)]
pub struct SceneInteractionState {
    pub enabled: bool,
    pub observed_generation: u64,
    pub snapshot: Option<Arc<SceneInteractionSnapshot>>,
    pub selected_layer: Option<String>,
    pub selected: Option<String>,
    pub hover_layer: Option<String>,
    pub suppress_layer_highlight: bool,
    pub text_input_active: bool,
    pub unfinished_shape: bool,
    pub work_pending: bool,
    pub camera_mouse_owned: bool,
    pub precise_cursor: bool,
    pub cursor_target: Option<GroundCursorTarget>,
    pub ground_cursor: Option<Vec3>,
    pub ground_cursor_on_object: bool,
    pub close_completed: Option<SceneInteractionClose>,
    pub close_request: Option<SceneInteractionClose>,
    pub status: String,
    /// 每轮菜单分派先清空旧槽；消费者使用 take，忙碌或未挂接时不跨帧补执行。
    pub menu_request: Option<DomainMenuRequest>,
    pub selection_request: Option<SceneInteractionRequest>, // 新的明确选择替换旧意图，不累积无界动作队列。
}

impl SceneInteractionState {
    fn identity(&self) -> Option<SceneInteractionIdentity> {
        let snapshot = self.snapshot.as_ref().filter(|_| self.enabled)?;
        Some(SceneInteractionIdentity {
            scene_id: snapshot.scene_id.clone(), document_domain: snapshot.document_domain,
            hash: snapshot.hash.clone(), generation: self.observed_generation,
        })
    }
    pub fn identity_for(&self, draft: &impl DomainDraft) -> Option<SceneInteractionIdentity> {
        self.snapshot_for(draft)?;
        self.identity()
    }

    pub fn close_completed_for(&self, draft: Option<&impl DomainDraft>, revision: u64) -> bool {
        draft.is_some_and(|draft| self.snapshot_for(draft).is_some()
            && self.close_completed.as_ref().is_some_and(|completed| completed.revision == revision
                && completed.identity.current(draft, self.observed_generation)))
    }
    /// 收口只接受当前草稿的完整回执；旧回执失效后重新发起当前来源请求。
    pub fn prepare_close(&mut self, draft: Option<&impl DomainDraft>, revision: u64) -> bool {
        if self.close_completed_for(draft, revision) { return true; }
        self.close_completed = None;
        self.close_request = draft.and_then(|draft| self.identity_for(draft))
            .map(|identity| SceneInteractionClose { identity, revision });
        false
    }
    pub fn snapshot_for(&self, draft: &impl DomainDraft) -> Option<&Arc<SceneInteractionSnapshot>> {
        let snapshot = self.snapshot.as_ref().filter(|_| self.enabled)?;
        let (id, document) = draft.domain_source();
        (snapshot.scene_id == *id && document.is_some_and(|domain|
            domain.domain == snapshot.document_domain && domain.hash() == snapshot.hash)).then_some(snapshot)
    }
    fn request_selection(&mut self, action: SceneInteractionSelection) {
        self.selection_request = self.identity().map(|identity| SceneInteractionRequest { identity, action });
    }
    pub fn cancel_pick(&mut self) { self.request_selection(SceneInteractionSelection::Clear); }
    pub fn domain(&self) -> &'static str { self.snapshot.as_ref().map_or("", |snapshot| snapshot.domain) }
    pub fn label(&self) -> &'static str { self.snapshot.as_ref().map_or("扩展", |snapshot| snapshot.label) }
    pub fn busy(&self) -> bool { self.enabled && self.work_pending }
    pub fn owns_mouse(&self) -> bool { self.enabled && self.camera_mouse_owned }
    pub fn select_layer(&mut self, id: &str) -> bool {
        let Some(info) = self.snapshot.as_ref().and_then(|snapshot| (snapshot.selection)(DomainItemKind::Layer, id)) else { return false; };
        if !info.visible { return false; }
        self.selected_layer = info.layer_id;
        self.selected = None;
        self.hover_layer = None;
        self.status = info.status;
        self.request_selection(SceneInteractionSelection::Layer(id.to_owned()));
        true
    }
    pub fn select_object(&mut self, id: &str) -> bool {
        let Some(info) = self.snapshot.as_ref().and_then(|snapshot| (snapshot.selection)(DomainItemKind::Object, id)) else { return false; };
        if !info.visible { return false; }
        self.selected_layer = info.layer_id;
        self.selected = Some(id.to_owned());
        self.hover_layer = None;
        self.status = info.status;
        self.request_selection(SceneInteractionSelection::Object(id.to_owned()));
        true
    }
    pub fn selection_info(&self, kind: DomainItemKind, id: &str) -> Option<DomainSelectionInfo> {
        (self.snapshot.as_ref()?.selection)(kind, id)
    }
}

/// 私有域采用作者结果/动作后重新发布事实；统一树在此之后才能继续校验候选。
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SceneInteractionAdoption;

/// 私有域的大型列表声明此标记后，悬停滚轮优先移动列表的 ScrollPosition。
#[derive(Component, Clone, Default)]
pub struct DomainScrollViewport;
