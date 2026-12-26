//! 在唯一后台槽解析、校验和提交修改。只将匹配的文档回执发布给实时预览。

use super::{DocumentState, Studio, edit, types::*};
use bevy::{prelude::*, tasks::{AsyncComputeTaskPool, futures::check_ready}};
use feathrise_editor_documents_model::session::{
    DocumentContext, animation_controller::{ControllerActivity, ControllerTask, active_document, owns_document}, io,
};
use feathrise_character::character_animation::{Condition, ControllerAsset, ControllerDefinition, LayerKind};
use std::sync::Arc;

pub(super) fn state_conditions(definition: &ControllerDefinition) -> impl Iterator<Item = (LayerKind, &str)> {
    definition.layers.iter().flat_map(|layer| &layer.transitions)
        .flat_map(|rule| &rule.conditions)
        .filter_map(|condition| match condition {
            Condition::State { layer, state, .. } => Some((*layer, state.as_str())),
            Condition::Parameter { .. } => None,
        })
}

pub(super) fn active(documents: &DocumentState) -> Option<Identity> {
    let doc = active_document(documents)?;
    Some(Identity { path: doc.path.clone(), tab: documents.active_tab_id(),
        generation: doc.generation, revision: doc.revision })
}

pub(super) fn start(studio: &mut Studio, documents: &DocumentState, edit: Option<edit::Edit>) -> Result<(), String> {
    let key = active(documents).ok_or("动画控制器标签已切换")?;
    let document = documents.current().ok_or("等待动画控制器载入")?;
    if studio.job.is_some() {
        return Err("正在处理上一笔动画控制器修改".into());
    }
    if edit.is_some() && (studio.key.as_ref() != Some(&key)
        || documents.file_change_pending(&key.path) || documents.is_loading(&key.path))
    {
        return Err("文件正在变更，待当前修订载入后再编辑".into());
    }
    let source = document.source.clone();
    let crlf = document.disk.crlf;
    let editing = edit.is_some();
    let result = AsyncComputeTaskPool::get().spawn(async move {
        let original = source;
        let mut definition: ControllerDefinition = serde_json::from_str(&original).map_err(|error| error.to_string())?;
        let text = if let Some(edit) = edit {
            edit.apply(&mut definition)?;
            let mut source = serde_json::to_string_pretty(&definition).map_err(|error| error.to_string())?;
            source.push('\n');
            if source.as_str() == original.as_ref() { None } else {
                let disk = if crlf { source.replace('\n', "\r\n") } else { source.clone() };
                Some((Arc::from(source), io::source_pages(&disk)))
            }
        } else {
            None
        };
        let asset = ControllerAsset::new_for_preview(definition.clone())?;
        Ok(Prepared { definition: Arc::new(definition), asset, text })
    });
    studio.job = Some(Job { key, editing, result });
    Ok(())
}

pub(super) fn sync(
    mut studio: ResMut<Studio>,
    mut documents: ResMut<DocumentState>,
    editor: Res<DocumentContext>,
    mut assets: ResMut<Assets<ControllerAsset>>,
) {
    if let Some(job) = studio.job.as_mut()
        && let Some(reply) = check_ready(&mut job.result)
    {
        let current = editor.open.then(|| active(&documents)).flatten();
        let job = studio.job.take().unwrap();
        // 关闭弹框和更新选择只属于本次确认；过期结果也要消费对应标记。
        let close_dialog = std::mem::take(&mut studio.close_dialog_after_commit);
        let next_selection = studio.selection_after_commit.take();
        // 已确认的后台编辑可以回到停放标签。关闭后重开同一路径、文件整理和重载均撤销旧授权。
        if job.key.tab.is_none_or(|id| documents.tabs().any(|tab| tab.id == id && tab.path == job.key.path))
            && !documents.file_change_pending(&job.key.path) && !documents.is_loading(&job.key.path)
            && let Some(document) = documents.documents.iter_mut().find(|doc| {
                doc.path == job.key.path && doc.generation == job.key.generation && doc.revision == job.key.revision
                    && owns_document(&doc.path, doc.mode)
            })
        {
            match reply {
                Ok(mut prepared) => {
                    // 切走标签时仍提交已确认的编辑，只把当前修订的预览交给共享播放器。
                    if let Some((source, pages)) = prepared.text.take() {
                        document.replace_content(source, pages, default());
                    }
                    if current.as_ref() == Some(&job.key) {
                        studio.key = Some(Identity { revision: document.revision, ..job.key });
                        studio.values.retain(|id, value| prepared.definition.parameters.iter()
                            .any(|parameter| &parameter.id == id
                                && std::mem::discriminant(&parameter.default) == std::mem::discriminant(value)));
                        studio.parameters_revision = studio.parameters_revision.wrapping_add(1);
                        studio.activities.retain(|(layer, id), _| state_conditions(&prepared.definition)
                            .any(|(kind, state)| kind == *layer && state == id.as_str()));
                        studio.definition = Some(prepared.definition);
                        studio.asset = assets.add(prepared.asset);
                        if job.editing {
                            if let Some((kind, selected)) = next_selection {
                                studio.layer = kind;
                                studio.select(selected);
                            }
                            if close_dialog {
                                studio.dialog = None;
                                studio.dialog_key = None;
                            }
                        } else if studio.dialog_key.as_ref().is_some_and(|key| Some(key) != studio.key.as_ref()) {
                            // 外部修订替换文件后不把旧草稿提交到新定义，重新打开可取得新身份。
                            studio.dialog = None;
                            studio.dialog_key = None;
                            studio.clip_target = None;
                        }
                        if studio.layer().is_none() {
                            studio.layer = studio.definition.as_ref().and_then(|definition| definition.layers.first())
                                .map_or(LayerKind::Base, |layer| layer.kind);
                            studio.source = None;
                            studio.selected = None;
                        }
                        studio.reconcile_selection();
                        studio.notice.clear();
                    }
                }
                Err(error) if current.as_ref() == Some(&job.key) => {
                    studio.notice = error;
                    if !job.editing {
                        // 外部文件或源码的坏修订可修复，原有效预览继续留在同文件会话。
                        studio.key = Some(job.key);
                    }
                }
                Err(_) => {}
            }
            studio.redraw();
        }
    }
    let current = editor.open.then(|| active(&documents)).flatten();
    let switched = current.as_ref().zip(studio.key.as_ref())
        .is_none_or(|(now, old)| now.path != old.path || now.generation != old.generation || now.tab != old.tab);
    if switched && studio.key.is_some() {
        // 旧任务真正完成前仍占用唯一后台槽，换页只清理已展示的播放和作者状态。
        *studio = Studio {
            job: studio.job.take(),
            visual_revision: studio.visual_revision.wrapping_add(1),
            parameters_revision: studio.parameters_revision.wrapping_add(1),
            ..default()
        };
    }
    if current != studio.key && studio.job.is_none()
        && current.as_ref().is_some_and(|key| !documents.file_change_pending(&key.path) && !documents.is_loading(&key.path))
    {
        let _ = start(&mut studio, &documents, None);
    }
}

/// 输入和后台任务都可能改变按钮资格，须在各自阶段结束前发布给工作台。
pub(super) fn publish(studio: Res<Studio>, mut activity: ResMut<ControllerActivity>) {
    activity.set_if_neq(ControllerActivity {
        modal_open: studio.modal_open(),
        task: studio.job.as_ref().map(|job| if job.editing { ControllerTask::Editing } else { ControllerTask::Parsing }),
    });
}
