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
pub(crate) fn scene_save_files(world: &World, key: &str, revision: u64, ticket: u64, height_ticket: Option<u64>)
    -> Result<Option<Vec<Value>>, String>
{
    let report = world.get_resource::<ProjectSaveReport>().ok_or("缺少保存清单")?;
    if world.resource::<DraftSaveTask>().ticket != ticket {
        return Err(format!("场景保存请求与本次票号 {ticket} 不符"));
    }
    let draft = world.resource::<EditorAuthoringSession>().draft().ok_or("保存后缺少场景草稿")?;
    let root = feathrise_editor_core::workspace_asset_root();
    let scene = root.join(draft.placements_path());
    let Some(main) = report.files().find(|row| row.path == scene && row.document.ticket == ticket) else { return Ok(None); };
    let doc = &main.document;
    if report.scope() != SaveScope::Current || doc.kind != SaveKind::Scene
        || doc.key != std::path::Path::new(key) || doc.revision != revision {
        return Err(format!("清单不属于本次保存 {key} 修订 {revision}：{doc:?}"));
    }
    // 整平地基先写稀疏高度清单，再续接场景保存。必须等整批终态，失败行交给故障宿主核对。
    if report.in_queue() || report.files().any(|row|
        matches!(row.state, SaveState::Planned | SaveState::Running | SaveState::PendingAdoption))
    {
        return Ok(None);
    }
    let height = draft.terrain_manifest().terrain.height_path.as_ref().map(|path| root.join(path));
    let mut seen = std::collections::BTreeSet::new();
    let mut ground = false;
    for row in report.files() {
        if !seen.insert(feathrise_scene_content::authoring_io::asset_path_collision_key(&row.path)) { return Err(format!("重复的场景保存目标：{}", row.path.display())); }
        let valid = if Some(&row.path) == height.as_ref() {
            let expected = height_ticket.ok_or("本次保存不应写入稀疏高度清单")?;
            ground = true;
            // 两笔请求的票号可以不同，但地基和场景必须来自同一作者会话。
            row.document.owner == doc.owner && row.document.kind == doc.kind
                && row.document.key == doc.key && row.document.revision == revision
                && row.document.ticket == expected && row.state == SaveState::Written
        } else { &row.document == doc };
        if !valid || row.operation != SaveOperation::Write {
            return Err(format!("保存目标的文档、操作或高度回执不符：{row:?}"));
        }
    }
    if height_ticket.is_some() && !ground { return Err("最终清单未列出本轮整平地基的高度文件".into()); }
    Ok(Some(report.files().map(|row| file(&row)).collect()))
}
