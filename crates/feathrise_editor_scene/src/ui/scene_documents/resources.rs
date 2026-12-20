//! 多场景作者文档所有权；完整三维运行时由场景域驻留，文档保存各自作者源和历史。

use super::history::SceneHistoryOrder;
use super::types::{SceneDocumentTab, SceneDocumentUi};
use crate::authoring::{EditorAuthoringSession, HistoryStack, SparseTerrainAuthoringState};
use crate::resources::EditorViewportSelectionState;
use bevy::{prelude::*, tasks::Task};
use feathrise_scene_content::{
    SceneAuthorPreviewHandles, SceneBoundariesAsset, SceneId, ScenePlacementsAsset, ScenePortalsAsset,
    SparseHeightLiveOverride,
};
use std::{collections::BTreeMap, ops::Deref, sync::Arc};

pub(crate) struct SceneDocumentSnapshot {
    pub(crate) session: EditorAuthoringSession,
    pub(crate) sparse: SparseTerrainAuthoringState,
    pub(crate) heights: SparseHeightLiveOverride,
    pub(crate) selection: EditorViewportSelectionState,
    pub(crate) ui: SceneDocumentUi,
    pub(crate) dirty: bool,
    pub(crate) history_order: Arc<SceneHistoryOrder>,
}

#[cfg(test)]
impl SceneDocumentSnapshot {
    /// 水体全局引用回归复用真实停放槽，不为测试暴露私有历史排序细节。
    pub(crate) fn with_test_session(session: EditorAuthoringSession) -> Self {
        Self {
            session,
            sparse: Default::default(), heights: Default::default(), selection: Default::default(),
            ui: SceneDocumentUi::capture(&crate::resources::SceneEditorState::default(),
                &crate::ui::gltf_browser::EditorGltfBrowserState::default()),
            dirty: true, history_order: Default::default(),
        }
    }
}

pub(crate) struct SceneHistoryTransfer {
    pub(crate) source: Option<SceneId>,
    pub(crate) target: SceneId,
    pub(crate) source_undo: HistoryStack,
    pub(crate) source_redo: HistoryStack,
    pub(crate) target_undo: HistoryStack,
    pub(crate) target_redo: HistoryStack,
    pub(crate) target_document: Option<SceneDocumentSnapshot>,
    pub(crate) preview: Option<SceneDocumentPreview>,
    pub(super) source_order: Arc<SceneHistoryOrder>,
    pub(super) source_dirty: bool,
}

pub(crate) struct SceneDocumentPreview {
    pub(crate) placements: ScenePlacementsAsset,
    pub(crate) portals: ScenePortalsAsset,
    pub(crate) boundaries: Option<SceneBoundariesAsset>,
}

#[derive(Clone)]
pub(crate) struct SceneDocumentSceneTarget {
    pub(crate) scene_id: SceneId,
    pub(crate) scene: feathrise_scene_core::state::ScenePhase,
    pub(crate) name: String,
}

/// 停放快照只在文档移交或显式写入时换代，分帧引用检查据此保护已扫描的文档。
#[derive(Default)]
pub(crate) struct ParkedSceneDocuments {
    snapshots: BTreeMap<SceneId, SceneDocumentSnapshot>,
    revision: Arc<()>,
}

impl Deref for ParkedSceneDocuments {
    type Target = BTreeMap<SceneId, SceneDocumentSnapshot>;

    fn deref(&self) -> &Self::Target { &self.snapshots }
}

impl ParkedSceneDocuments {
    pub(crate) fn revision(&self) -> &Arc<()> { &self.revision }

    pub(crate) fn insert(&mut self, scene: SceneId, snapshot: SceneDocumentSnapshot) -> Option<SceneDocumentSnapshot> {
        self.revision = Arc::new(());
        self.snapshots.insert(scene, snapshot)
    }

    pub(crate) fn remove(&mut self, scene: &SceneId) -> Option<SceneDocumentSnapshot> {
        let snapshot = self.snapshots.remove(scene)?;
        self.revision = Arc::new(());
        Some(snapshot)
    }

    pub(crate) fn get_mut(&mut self, scene: &SceneId) -> Option<&mut SceneDocumentSnapshot> {
        let snapshot = self.snapshots.get_mut(scene)?;
        self.revision = Arc::new(());
        Some(snapshot)
    }

    pub(crate) fn values_mut(&mut self) -> impl Iterator<Item = &mut SceneDocumentSnapshot> {
        self.revision = Arc::new(());
        self.snapshots.values_mut()
    }
}

/// 全部大对象只移动所有权；一份历史交接任务限制切换场景期间的CPU及快照并发。
#[derive(Resource, Default)]
pub(crate) struct SceneDocuments {
    pub(crate) tabs: Vec<SceneDocumentTab>,
    pub(crate) parked: ParkedSceneDocuments,
    pub(crate) history_task: Option<Task<SceneHistoryTransfer>>,
    pub(crate) cleanup_history: Option<Task<(HistoryStack, HistoryStack)>>,
    pub(crate) pending_history: Option<SceneHistoryTransfer>,
    pub(crate) preparing_target: Option<SceneDocumentSceneTarget>,
    pub(crate) preview_storage: Option<SceneAuthorPreviewHandles>, // 在Assets移出大快照前保持强引用，避免主线程自动析构。
    pub(crate) parked_preview_storage: BTreeMap<SceneId, SceneAuthorPreviewHandles>, // 后台场景继续持有原预览资产，切回不换句柄。
    pub(crate) retiring_preview_storage: BTreeMap<SceneId, SceneAuthorPreviewHandles>, // 实体回收完毕才从Assets移出大预览源。
    pub(crate) pending_selection: Option<(SceneId, SceneDocumentUi)>,
    pub(crate) close_requested: Option<SceneId>,
    pub(super) mesh_tab: Option<super::types::PendingMeshTab>,
    pub(crate) closing: Option<SceneId>,
    pub(crate) close_ready: bool,
    pub(crate) active_metadata: Option<(SceneId, String, bool)>, // 鼠标游标逐帧变化不触发标签线性查找。
    // 文档会话独立于驻留根；旧关闭回执不能认领同 SceneId 新打开的文档。
    sessions: BTreeMap<SceneId, Arc<()>>,
    opening: Option<(SceneId, Arc<()>)>, // 根或新标签尚未建立时也已有明确会话身份。
}

impl SceneDocuments {
    /// 只消费本次等待中的标签动作；失败提示可以保留，不能据此拦截用户后来重新发起的关闭。
    pub(crate) fn cancel_mesh_tab(&mut self) -> bool {
        let Some(waiting) = self.mesh_tab.take() else { return false; };
        if self.close_requested.as_ref() == Some(&waiting.target) && self.closing.is_none() {
            self.close_requested = None;
        }
        true
    }

    /// 冷打开请求首次进入准备时分配身份；切回仍打开的标签继续使用原身份。
    pub(crate) fn begin_open_session(&mut self, scene: &SceneId) -> Arc<()> {
        if let Some(identity) = self.sessions.get(scene) { return identity.clone(); }
        if let Some((opening, identity)) = &self.opening && opening == scene { return identity.clone(); }
        let identity = Arc::new(());
        self.opening = Some((scene.clone(), identity.clone()));
        identity
    }

    pub(crate) fn session_identity(&self, scene: &SceneId) -> Option<&Arc<()>> {
        self.sessions.get(scene).or_else(|| self.opening.as_ref()
            .and_then(|(opening, identity)| (opening == scene).then_some(identity)))
    }

    /// 只有明确关闭标签才撤销已打开文档；其他标签切换保留身份与草稿。
    pub(crate) fn end_session(&mut self, scene: &SceneId) -> Option<Arc<()>> {
        if self.mesh_tab.as_ref().is_some_and(|waiting| waiting.source.as_ref() == Some(scene) || &waiting.target == scene) {
            self.cancel_mesh_tab(); // 同名标签重开后不能认领旧动作。
        }
        if self.opening.as_ref().is_some_and(|(opening, _)| opening == scene) { self.opening = None; }
        self.sessions.remove(scene)
    }

    /// 请求取消后释放尚未采用的身份；已打开标签不受影响。
    pub(crate) fn open_session_is_stale(&self, pending: Option<&SceneId>, selected: Option<&SceneId>) -> bool {
        self.opening.as_ref().is_some_and(|(scene, _)| Some(scene) != pending && Some(scene) != selected
            && self.preparing_target.as_ref().is_none_or(|target| &target.scene_id != scene))
    }

    pub(crate) fn prune_open_session(&mut self) {
        self.opening = None;
    }

    /// 原生窗口低频退出检查使用原标签/停放快照脏位，不遍历场景实体或历史正文。
    pub(crate) fn exit_blocker(&self, active: Option<&SceneId>, unedited_active_migration: bool) -> Option<&'static str> {
        if self.history_task.is_some() || self.pending_history.is_some() || self.preparing_target.is_some()
            || self.closing.is_some() || self.close_requested.is_some() {
            return Some("场景文档切换、关闭或历史交接尚未完成");
        }
        if self.parked.values().any(|document| document.session.saving) {
            return Some("正在等待后台场景保存完成");
        }
        let unedited_parked = |map: &SceneId| self.parked.get(map)
            .is_some_and(|document| document.session.is_unedited_load_migration_for(map));
        (self.tabs.iter().any(|tab| tab.dirty && !(unedited_active_migration && active == Some(&tab.scene_id)) && !unedited_parked(&tab.scene_id))
            || self.parked.iter().any(|(map, document)| !unedited_parked(map) && (document.dirty || document.session.has_scene_data_changes())))
            .then_some("存在未保存的场景文档，请先逐张保存或使用原场景文档关闭确认丢弃")
    }

    pub(crate) fn contains(&self, map: &SceneId) -> bool {
        self.tabs.iter().any(|tab| &tab.scene_id == map)
    }

    pub(crate) fn upsert(&mut self, map: SceneId, name: String, dirty: bool) -> bool {
        if !self.sessions.contains_key(&map) {
            let identity = if self.opening.as_ref().is_some_and(|(opening, _)| opening == &map) {
                self.opening.take().unwrap().1
            } else { Arc::new(()) };
            self.sessions.insert(map.clone(), identity);
        }
        if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.scene_id == map) {
            if tab.name == name && tab.dirty == dirty {
                return false;
            }
            tab.name = name;
            tab.dirty = dirty;
        } else {
            self.tabs.push(SceneDocumentTab {
                scene_id: map,
                name,
                dirty,
            });
        }
        true
    }
}
