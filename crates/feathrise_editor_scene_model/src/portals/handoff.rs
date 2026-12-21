//! 数据落盘后等待正式资产接替，场景保存与传送预览共用同一批次。
use bevy::prelude::*;
use feathrise_scene::{ScenePortalRuntimePhase, ScenePortalRuntimeStatus};
use feathrise_scene_content::SceneId;
use std::collections::BTreeMap;

/// 一次保存后等待正式传送图接替的精确预览批次。
#[derive(Debug)]
struct PendingPortalPreviewHandoff {
    scene_id: SceneId,                // 迟到的其他场景Ready不能回收当前批次。
    baseline_revision: u64,       // 保存发布前已经存在的正式修订不能冒充新结果。
    expected_portal_count: usize, // 新正式图必须完整包含保存快照中的全部传送点。
    entities: Vec<Entity>,        // 只保存本次会话实际创建的预览实体，不扫描整个World。
}

/// 保存后传送预览的单批交接状态；稳定帧只读取一个结构化运行时状态。
#[derive(Resource, Debug, Default)]
pub struct PortalPreviewHandoff {
    pending: Option<PendingPortalPreviewHandoff>, // None表示没有等待正式接替的可见预览。
}

impl PortalPreviewHandoff {
    /// 在正式资产发布前冻结旧修订，并把当前未保存预览移交给交接资源。
    pub fn begin(
        &mut self,                          // 单一资源持有至多一个传送预览批次。
        scene_id: SceneId,                      // 本次保存成功的稳定场景身份。
        baseline_revision: u64,             // 发布前正式传送图成功修订。
        expected_portal_count: usize,       // 保存快照中的完整逻辑点数。
        previews: BTreeMap<String, Entity>, // 当前会话按稳定ID登记的精确预览集合。
    ) {
        if previews.is_empty() {
            return; // 没有新预览时无需建立可见交接门，正式资产仍由调用方正常发布。
        }
        let mut entities = self
            .pending
            .take()
            .map(|pending| pending.entities)
            .unwrap_or_default(); // 连续保存时保留上一批尚未被正式图接替的可见实体。
        entities.extend(previews.into_values()); // 新批次实体只移动句柄，不遍历或复制场景层级。
        self.pending = Some(PendingPortalPreviewHandoff {
            scene_id,                // 后续只接受这一场景的运行时状态。
            baseline_revision,     // 严格大于此值才能证明保存后的新图已采用。
            expected_portal_count, // 点数不符说明仍是中间或另一份传送图。
            entities,              // 正式Ready前继续显示这些作者预览。
        });
    }

    /// 新正式图完整Ready或玩法已切到另一张Ready场景后，取得需要回收的精确实体批次。
    pub fn take_cleanup_entities(
        &mut self,                       // 成功时一次性消费pending，禁止重复回收。
        status: &ScenePortalRuntimeStatus, // 数据驱动传送运行时公开的原子采用证据。
    ) -> Option<(SceneId, Vec<Entity>, bool)> {
        let pending = self.pending.as_ref()?; // 稳定无交接帧保持常数时间返回。
        let adopted = status.phase == ScenePortalRuntimePhase::Ready
            && status.scene_id.as_ref() == Some(&pending.scene_id)
            && status.revision > pending.baseline_revision
            && status.portal_count == pending.expected_portal_count; // 同图、严格新修订和完整点数缺一不可。
        let switched_away = status.phase == ScenePortalRuntimePhase::Ready
            && status.scene_id.is_some()
            && status.scene_id.as_ref() != Some(&pending.scene_id); // 切换场景后旧预览即使已被场景清理也应释放资源身份。
        if !adopted && !switched_away {
            return None; // Waiting或Failed继续保留预览，画面不得先消失。
        }
        let pending = self
            .pending
            .take()
            .expect("刚确认存在的传送预览交接必须可消费");
        Some((pending.scene_id, pending.entities, adopted)) // 调用侧在同一命令边界精确回收实体。
    }
}
