//! 工程关闭调用原文件“保存全部”事务，覆盖全部会话而非仅可见标签。

use super::{batch_save, resources::DocumentState};
use crate::standalone::project_close::types::{ProjectCloseSnapshot, SaveItem, SaveTarget};
use bevy::prelude::*;
use feathrise_editor_core::save_report::SaveFile;
use std::{path::Path, sync::Arc};

pub(crate) fn latest_files(world: &World) -> Option<&Arc<[SaveFile]>> {
    world.get_resource::<DocumentState>()?.save_files.as_ref()
}

pub(crate) fn latest_is_batch(world: &World) -> bool {
    world.get_resource::<DocumentState>().is_some_and(|state| state.last_save_batch)
}

pub(crate) const RULES_FORM: &str = "工程规则表单（在交互工具中保存）";

/// 包含已关闭标签的草稿；保留完整键，不能按界面显示路径合并工程源码与资产。
pub(crate) fn planned_files(world: &World, path: Option<&Path>) -> Vec<SaveFile> {
    let Some(state) = world.get_resource::<DocumentState>() else { return Vec::new(); };
    state.documents.iter()
        .filter(|doc| path.is_none_or(|key| key.as_os_str() == doc.path.as_str())
            && (doc.dirty() || doc.has_cinematic_form(&state.cinematic_forms)))
        .map(|doc| doc.planned_save(&state.cinematic_forms))
        .collect()
}

pub(crate) fn collect(
    world: &World,
    snapshot: &mut ProjectCloseSnapshot,
    items: &mut Vec<SaveItem>,
) {
    let Some(state) = world.get_resource::<DocumentState>() else {
        return;
    };
    if state.io.is_some() || state.pending_load.is_some() || state.sidebar_rules.pending.is_some()
        || state.json.exit_pending() {
        snapshot.pending("文件载入、保存或JSON格式化尚未完成");
    }
    if state.sidebar_rules.edit_pending {
        snapshot.pending("工程规则正在处理已提交的修改");
    }
    if world.get_resource::<super::ui_layout::UiLayouts>().is_some_and(super::ui_layout::UiLayouts::edit_pending) {
        snapshot.pending("界面布局正在处理已提交的修改");
    }
    if super::animation_controller::pending_edit(world) {
        snapshot.pending("动画控制器正在处理已提交的修改");
    }
    // 未提交的表单字段还不在 JSON 正文里。显式放弃仍可关闭；保存队列不能把它当作已保存。
    if state.rules_form_input.is_some() {
        snapshot.unsaved.push(RULES_FORM.into());
    }
    let mut dirty = false;
    for document in &state.documents {
        if document.has_cinematic_form(&state.cinematic_forms) {
            snapshot.unsaved.push(format!("演出表单：{}", super::source::display_path(&document.path)));
        }
        if document.dirty() {
            snapshot.unsaved.push(format!("文件：{}", super::source::display_path(&document.path)));
            dirty = true;
        }
    }
    if dirty {
        items.push(SaveItem {
            target: SaveTarget::Documents,
            label: "文件文档（含隐藏草稿）".into(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsubmitted_rules_form_requires_a_close_decision() {
        let mut world = World::new();
        let mut docs = DocumentState::default();
        docs.rules_form_input = Some(super::super::types::SourceKey {
            path: feathrise_editor_documents_model::project_rules::PATH.into(),
            generation: 1,
        });
        world.insert_resource(docs);
        let mut snapshot = ProjectCloseSnapshot::default();
        let mut items = Vec::new();
        collect(&world, &mut snapshot, &mut items);
        assert_eq!(snapshot.unsaved.len(), 1);
        assert!(items.is_empty());
        assert!(snapshot.blocked.is_none());
    }

    #[test]
    fn save_all_keeps_rejected_cinematic_request_and_unstarted_glb() {
        use feathrise_editor_animation_model::{
            data::{AnimationDocument, tests::test_document},
            resources::{AnimationEditorState, Session},
        };
        use feathrise_editor_documents_model::session::{cinematic, testing::Fixture};
        use feathrise_editor_domain_api::project_save::{SaveFilesObserved, SaveKind, SaveScope, SaveState};
        use feathrise_editor_project_save::{
            ProjectSavePlugin, ProjectSaveProgress, ProjectSaveReport, project_save_failed_request,
            project_save_progress, request_save_all,
        };

        let fixture = Fixture::new();
        let film = "opening.cinematic.json";
        let mut cut = feathrise_cinematic::Cinematic::new("opening", "开场");
        let original = serde_json::to_vec(&cut).unwrap();
        fixture.write_at(film, &original);
        let mut doc = fixture.document_at(film);
        cut.duration += 1.;
        doc.edit(&serde_json::to_string(&cut).unwrap());
        // 演出表单按完整文档版本保护刚改过的正文。没有其他可写文本时，本批不启动 IO。
        let docs = DocumentState {
            root: fixture.root.clone(),
            cinematic_forms: vec![cinematic::Identity::of(&doc)],
            documents: vec![doc],
            ..default()
        };
        let model = fixture.root.join("later.glb");
        let bytes = test_document().disk_bytes().clone();
        fixture.write_at("later.glb", &bytes);
        let mut session = Session::new(AnimationDocument::load(&model).unwrap());
        session.saved_cursor = None;
        let mut animation = AnimationEditorState::default();
        animation.sessions.insert(model.clone(), session);

        let mut app = App::new();
        crate::standalone::project_close::install(&mut app);
        app.add_plugins(ProjectSavePlugin)
            .insert_resource(feathrise_editor_documents::content_operations())
            .init_resource::<batch_save::DocumentBatchSaveState>()
            .insert_resource(docs)
            .insert_resource(animation);
        app.update(); // 完成独立 GLB 的分帧盘点。
        let mut cursor = app.world().resource::<Messages<SaveFilesObserved>>().get_cursor();
        request_save_all(app.world_mut()).unwrap();
        app.update(); // 派发文本批次，已有真实票据，未写盘。
        assert!(matches!(project_save_progress(app.world()), ProjectSaveProgress::Running { .. }));
        app.update(); // 原 refresh 先观察回执，再由 poll 传递表单错误并停止后续派发。
        let world = app.world();
        assert!(matches!(project_save_progress(world), ProjectSaveProgress::Failed { detail }
            if detail.contains(cinematic::FORM_NOTICE)));
        let messages = world.resource::<Messages<SaveFilesObserved>>();
        let mut events = cursor.read(messages);
        let observed = events.next().unwrap();
        assert!(events.next().is_none());
        assert_eq!(project_save_failed_request(world), Some(observed.request));
        let report = world.resource::<ProjectSaveReport>();
        assert_eq!((report.scope(), report.len()), (SaveScope::Project, 2));
        let blocked = report.get(0).unwrap();
        assert_eq!(blocked.as_ref(), &observed.files[0]);
        assert_ne!(blocked.document.ticket, 0);
        assert_eq!(blocked.path, fixture.root.join(film));
        assert_eq!(blocked.state, SaveState::Skipped);
        assert_eq!(blocked.detail.as_deref(), Some(cinematic::FORM_NOTICE));
        let unstarted = report.get(1).unwrap();
        assert_eq!(unstarted.document.kind, SaveKind::Animation);
        assert_eq!(unstarted.document.ticket, 0);
        assert_eq!(unstarted.state, SaveState::Skipped);
        assert_eq!(unstarted.path, model);
        let docs = world.resource::<DocumentState>();
        assert!(docs.documents[0].dirty() && docs.documents[0].has_cinematic_form(&docs.cinematic_forms));
        assert!(world.resource::<AnimationEditorState>().sessions[&model].dirty());
        assert_eq!(std::fs::read(&blocked.path).unwrap(), original);
        assert_eq!(std::fs::read(&model).unwrap(), bytes.as_ref());
    }

    #[test]
    fn busy_documents_reject_before_dispatch_without_reusing_the_previous_ticket() {
        let mut world = World::new();
        world.insert_resource(feathrise_editor_documents::content_operations());
        world.init_resource::<DocumentState>();
        world.init_resource::<batch_save::DocumentBatchSaveState>();
        request(&mut world).unwrap();
        let previous = latest_files(&world).unwrap().clone();
        world.resource_mut::<DocumentState>().request_load("busy.md".into());
        let error = request(&mut world).unwrap_err();
        assert!(error.contains("载入"));
        assert!(Arc::ptr_eq(&previous, latest_files(&world).unwrap()));
    }
}

pub(crate) fn request(world: &mut World) -> Result<(), String> {
    let content = *world.get_resource::<feathrise_editor_documents_model::DocumentContentOperations>()
        .ok_or("文档内容处理尚未初始化，草稿保持")?;
    world.resource_scope(|world, mut documents: Mut<DocumentState>| {
        let mut report = world
            .get_resource_mut::<batch_save::DocumentBatchSaveState>()
            .ok_or("原文档批量保存事务尚未初始化")?;
        let previous = documents.save_ticket;
        batch_save::request(&mut report, &mut documents, batch_save::SaveScope::All, content);
        // 全部被表单拦截时也会发票。先让工程队列关联这份回执，再由原 poll 报错并列出后续未执行项。
        if documents.save_ticket == previous { return Err(report.hint.clone()); }
        report.project_ticket = Some(report.ticket);
        Ok(())
    })
}

pub(crate) fn poll(world: &World) -> Result<bool, String> {
    let documents = world
        .get_resource::<DocumentState>()
        .ok_or("文件会话已变化")?;
    if documents.io.is_some() || documents.saved_play_pending() {
        return Ok(false);
    }
    let report = world
        .get_resource::<batch_save::DocumentBatchSaveState>()
        .ok_or("文件保存回执已丢失")?;
    if report.project_ticket != Some(documents.save_ticket) || report.ticket != documents.save_ticket {
        return Err("文件保存批次已变化，请核对后重新保存".into());
    }
    if !report.project_close_result()? { return Ok(false); }
    if let Some(document) = documents.documents.iter().find(|document| document.dirty()) {
        return Err(format!(
            "文件{}未完成保存：{}",
            super::source::display_path(&document.path), document.status
        ));
    }
    Ok(true)
}
