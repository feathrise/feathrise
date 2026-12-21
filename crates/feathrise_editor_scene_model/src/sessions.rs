//! 文档打开代次、活动选择和保存回执。关闭后同名重开必须获得新身份，停放与恢复保持不变。
use feathrise_scene_content::SceneId;
use std::{collections::BTreeMap, sync::Arc};

#[derive(Default)]
pub struct SceneSessions {
    open: BTreeMap<SceneId, Arc<()>>,
    opening: Option<(SceneId, Arc<()>)>,
}

impl SceneSessions {
    /// 先于场景根分配身份，避免加载中的模型回执借用上一次打开的标签。
    pub fn begin(&mut self, scene: &SceneId) -> Arc<()> {
        if let Some(id) = self.identity(scene) {
            return id.clone();
        }
        let id = Arc::new(());
        self.opening = Some((scene.clone(), id.clone()));
        id
    }

    pub fn identity(&self, scene: &SceneId) -> Option<&Arc<()>> {
        self.open.get(scene).or_else(|| self.opening.as_ref()
            .and_then(|(opening, id)| (opening == scene).then_some(id)))
    }

    pub fn adopt(&mut self, scene: &SceneId) {
        if !self.open.contains_key(scene) {
            let id = self.opening.take_if(|(opening, _)| opening == scene)
                .map_or_else(Arc::default, |(_, id)| id);
            self.open.insert(scene.clone(), id);
        }
    }

    pub fn end(&mut self, scene: &SceneId) -> Option<Arc<()>> {
        self.opening.take_if(|(opening, _)| opening == scene);
        self.open.remove(scene)
    }

    pub fn opening(&self) -> Option<&SceneId> {
        self.opening.as_ref().map(|(id, _)| id)
    }

    pub fn cancel_opening(&mut self) {
        self.opening = None;
    }
}

/// 未保存切换场景只持有固定大小的会话身份，不复制场景草稿或撤销历史。
#[derive(Clone, Debug)]
pub struct SceneSwitchConfirmation {
    pub source_scene_id: Option<SceneId>,
    pub source_revision: u64,
    pub global_revision: u64,
    pub target_scene_id: SceneId,
    pub target_display_name: String,
    /// 保存拒绝/失败诊断留在弹框内，不被其他后台任务的底栏状态覆盖。
    pub diagnostic: Option<String>,
    pub stage: SceneSwitchStage,
}

/// 保存仍沿用现有事务；放弃授权只能在目标清单验证后的最终采用点消费一次。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SceneSwitchStage {
    Choosing,
    Saving { success_sequence_before: u64 },
    DiscardApproved,
}

impl SceneSwitchConfirmation {
    /// 切换与关闭都要求选中场景、实际草稿和两份修订共同匹配。
    pub fn source_matches(&self, selected: Option<&SceneId>, draft: Option<&SceneId>,
        revision: u64, global_revision: u64) -> bool {
        self.source_scene_id.as_ref() == selected && selected == draft
            && self.source_revision == revision && self.global_revision == global_revision
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_and_open_documents_share_one_identity_but_reopening_issues_a_new_one() {
        let mut sessions = SceneSessions::default();
        let first = SceneId::parse("MAP-first").unwrap();
        let next = SceneId::parse("MAP-next").unwrap();
        let id = sessions.begin(&first);
        sessions.adopt(&first);
        let pending = sessions.begin(&next);
        sessions.adopt(&first);
        assert!(Arc::ptr_eq(&id, &sessions.begin(&first)));
        assert!(Arc::ptr_eq(&pending, sessions.identity(&next).unwrap()));
        sessions.cancel_opening();
        assert!(sessions.identity(&next).is_none());
        assert!(Arc::ptr_eq(&id, &sessions.end(&first).unwrap()));
        assert!(!Arc::ptr_eq(&id, &sessions.begin(&first)));
    }
}
