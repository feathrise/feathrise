//! 当前外部作者域的场景交互端口；普通场景只比较身份、呈现事实和转交动作，不解释游戏文档。

use bevy::prelude::*;
use std::sync::Arc;

use feathrise_scene_content::SceneId;
use crate::documents::SceneDomainDocument;

/// 交互凭证只需要场景与外部文档身份，不能取得场景持有的其它草稿和历史。
pub trait DomainDraft {
    fn domain_source(&self) -> (&SceneId, Option<&SceneDomainDocument>);
}

pub use feathrise_editor_scene_model::selection::snapping::{DomainGroundTarget, GroundCursorTarget};

#[derive(Component, Clone, Default)]
pub struct DomainHorizontalScroll;

pub use feathrise_editor_scene_model::tree::DomainItemKind;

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
