//! 一笔命令只改变当前场景的源点。先验证下标和稳定 ID，再把预览动作交回当前视口。
use feathrise_editor_scene_model::history::{PortalChange, PortalUpdate};
use feathrise_scene_content::ScenePortalRecord;

pub(super) fn apply<'a>(
    records: &'a mut Vec<ScenePortalRecord>,
    change: &'a PortalChange,
    undoing: bool,
) -> Result<PortalUpdate<'a>, String> {
    match change {
        PortalChange::Added(record) if undoing => {
            if records.last().is_none_or(|item| item.id != record.id) {
                return Err("新增传送点已不在数组末尾，拒绝撤销到错误记录".into());
            }
            records.pop();
            Ok(PortalUpdate::Removed {
                id: &record.id,
                preview: true,
            })
        }
        PortalChange::Added(record) => {
            records.push(record.clone());
            Ok(PortalUpdate::Restored {
                record,
                preview: true,
            })
        }
        PortalChange::Removed {
            index,
            record,
            had_author_preview,
        } => {
            let preview = *had_author_preview;
            if undoing {
                if *index > records.len() || records.iter().any(|item| item.id == record.id) {
                    return Err("被删传送点原下标或稳定ID已失效，拒绝错误恢复".into());
                }
                records.insert(*index, record.clone());
                Ok(PortalUpdate::Restored { record, preview })
            } else {
                if records.get(*index).is_none_or(|item| item.id != record.id) {
                    return Err("待重做删除的传送点下标或稳定ID已失效，拒绝串删".into());
                }
                records.remove(*index);
                Ok(PortalUpdate::Removed {
                    id: &record.id,
                    preview,
                })
            }
        }
        PortalChange::LabelChanged {
            portal_id,
            before_label,
            before_customized,
            after_label,
            after_customized,
        } => {
            let record = records
                .iter_mut()
                .find(|item| item.id == *portal_id)
                .ok_or("改名传送点稳定ID已失效，拒绝串写")?;
            let (label, customized) = if undoing {
                (before_label, before_customized)
            } else {
                (after_label, after_customized)
            };
            record.label.clone_from(label);
            record.label_customized = *customized;
            Ok(PortalUpdate::Renamed(record))
        }
    }
}
