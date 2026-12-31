//! 验收只读取底栏的实际文件清单。主场景和联动 GLB 必须来自同一文档和同次请求。
use crate::authoring::{DraftSaveTask, EditorAuthoringSession};
use bevy::prelude::World;
use feathrise_editor_domain_api::project_save::{ProjectSaveReport, SaveFile, SaveKind, SaveOperation, SaveScope, SaveState};
use serde_json::{Value, json};

pub fn file(row: &SaveFile) -> Value {
    json!({"target":row.path,"document":row.document.key,"kind":format!("{:?}",row.document.kind),
        "revision":row.document.revision,"ticket":row.document.ticket,"reason":row.reason,
        "operation":format!("{:?}",row.operation),"state":format!("{:?}",row.state),"detail":row.detail})
}

/// 保存序号可能先于采用回执推进。等到该票主文件出现再验同批各项，不能借用上一笔成功记录。
pub(crate) fn scene_save_files(world: &World, key: &str, revision: u64, ticket: u64)
    -> Result<Option<Vec<Value>>, String>
{
    let report = world.get_resource::<ProjectSaveReport>().ok_or("缺少保存清单")?;
    if world.resource::<DraftSaveTask>().ticket != ticket {
        return Err(format!("场景保存请求与本次票号 {ticket} 不符"));
    }
    let draft = world.resource::<EditorAuthoringSession>().draft().ok_or("保存后缺少场景草稿")?;
    let scene = feathrise_editor_core::workspace_asset_root().join(draft.placements_path());
    let Some(main) = report.files().find(|row| row.path == scene && row.document.ticket == ticket) else { return Ok(None); };
    let doc = &main.document;
    if report.in_queue() || report.scope() != SaveScope::Current || doc.kind != SaveKind::Scene
        || doc.key != std::path::Path::new(key) || doc.revision != revision {
        return Err(format!("清单不属于本次保存 {key} 修订 {revision}：{doc:?}"));
    }
    for row in report.files() {
        if &row.document != doc || row.operation != SaveOperation::Write {
            return Err(format!("场景夹具混入其他作者或非写入操作：{row:?}"));
        }
        if matches!(row.state, SaveState::Planned | SaveState::Running | SaveState::PendingAdoption) {
            return Ok(None);
        }
    }
    Ok(Some(report.files().map(|row| file(&row)).collect()))
}
