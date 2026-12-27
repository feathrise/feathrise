//! 正式传送图采用新修订后回收预览实体。
use bevy::prelude::*;
use feathrise_editor_scene_model::portals::PortalPreviewHandoff;
use feathrise_scene::{ScenePortalRuntimePhase, ScenePortalRuntimeStatus};
use feathrise_scene_content::SceneId;

/// 等待和失败时状态里仍可能留有上次成功修订，只有正式采用且场景明确才能交接。
fn ready_graph(status: &ScenePortalRuntimeStatus) -> Option<(&SceneId, u64, usize)> {
    if status.phase != ScenePortalRuntimePhase::Ready { return None; }
    Some((status.scene_id.as_ref()?, status.revision, status.portal_count))
}

/// 正式传送图严格采用保存后的新修订后，才回收刚保存的作者预览。
pub(crate) fn cleanup_saved_portal_previews(
    mut commands: Commands,                    // 回收只通过延迟命令修改World。
    mut handoff: ResMut<PortalPreviewHandoff>, // 单批状态成功后一次性清空。
    status: Res<ScenePortalRuntimeStatus>,       // 只读正式运行时原子采用证据。
) {
    let Some((scene_id, entities, adopted)) = handoff.take_cleanup_entities(ready_graph(&status)) else {
        return; // 正式图仍Waiting或Failed时继续显示作者预览，避免保存后消失。
    };
    let entity_count = entities.len(); // 日志只记录固定批次长度，不查询World。
    for entity in entities {
        commands.entity(entity).try_despawn(); // 切换场景时实体可能已被其他生命周期清理，重复回收保持无告警。
    }
    if adopted {
        info!("场景{scene_id}正式传送图已接替并回收{entity_count}个作者预览"); // 明确记录无缝交接成功。
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn preview_handoff_waits_for_a_strictly_new_complete_ready_revision() {
        let scene_id = SceneId::parse("MAP-portal-handoff").expect("测试场景ID合法"); // 交接目标场景。
        let mut handoff = PortalPreviewHandoff::default(); // 初始没有等待批次。
        handoff.begin(
            scene_id.clone(),                                                    // 本次保存场景。
            7,                                                                 // 保存前正式修订。
            3, // 保存后应有三个逻辑传送点。
            BTreeMap::from([("portal-new".to_owned(), Entity::from_bits(1))]), // 精确新预览实体。
        );
        let mut status = ScenePortalRuntimeStatus {
            phase: ScenePortalRuntimePhase::Ready, // 旧正式图本身已经Ready。
            scene_id: Some(scene_id.clone()),        // 同一场景仍不能绕过修订门。
            revision: 7,                         // 尚未严格越过保存基线。
            portal_count: 3,                     // 即使点数相同也不能冒充新采用。
            detail: String::new(),               // 测试不依赖诊断文本。
        };
        assert!(handoff.take_cleanup_entities(ready_graph(&status)).is_none()); // 旧Ready必须继续保留预览。
        status.revision = 8; // 模拟正式运行时消费保存后的Modified事件。
        status.portal_count = 2; // 不完整点数不能回收作者可见兜底。
        assert!(handoff.take_cleanup_entities(ready_graph(&status)).is_none()); // 半套正式图不得制造消失窗口。
        status.portal_count = 3; // 同图、严格新修订且完整点数现在全部满足。
        for phase in [ScenePortalRuntimePhase::Waiting, ScenePortalRuntimePhase::Failed] {
            status.phase = phase;
            assert!(handoff.take_cleanup_entities(ready_graph(&status)).is_none());
        }
        status.phase = ScenePortalRuntimePhase::Ready;
        status.scene_id = None;
        assert!(handoff.take_cleanup_entities(ready_graph(&status)).is_none());
        status.scene_id = Some(scene_id);
        let (_, entities, adopted) = handoff
            .take_cleanup_entities(ready_graph(&status))
            .expect("完整新正式图应接替作者预览");
        assert!(adopted); // 本次清理来自正式采用而不是切换场景兜底。
        assert_eq!(entities, vec![Entity::from_bits(1)]); // 只回收冻结的精确预览实体。
        assert!(handoff.take_cleanup_entities(ready_graph(&status)).is_none());
    }

    #[test]
    fn ready_scene_switch_releases_the_previous_batch_without_adopting_it() {
        let previous = SceneId::parse("MAP-portal-previous").unwrap();
        let mut handoff = PortalPreviewHandoff::default();
        let preview = Entity::from_bits(2);
        handoff.begin(previous.clone(), 7, 3, BTreeMap::from([("p".into(), preview)]));
        let mut status = ScenePortalRuntimeStatus {
            scene_id: Some(SceneId::parse("MAP-portal-next").unwrap()),
            ..default()
        };
        assert!(handoff.take_cleanup_entities(ready_graph(&status)).is_none());
        status.phase = ScenePortalRuntimePhase::Ready;
        assert_eq!(handoff.take_cleanup_entities(ready_graph(&status)), Some((previous, vec![preview], false)));
    }
}
