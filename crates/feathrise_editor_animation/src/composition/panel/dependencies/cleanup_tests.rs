//! 同一目录、同一编号、同一名字也不能替代清理前的选区。经面板输入和真实后台任务核对单笔历史。
use super::*;
use super::tests::{command, inspect_material};
use crate::{
    data::{ContentItem, tests::TemporaryDirectory},
    editor_tests::{queue, run_until_idle},
    resources::Session,
};
use bevy::gltf::gltf::binary::{Glb, Header};
use serde_json::json;

fn source(orphan_only: bool) -> Vec<u8> {
    let mut model = json!({
        "asset":{"version":"2.0"}, "meshes":[{"name":"原网格","primitives":[{"attributes":{}}]}]
    });
    if !orphan_only {
        model["scenes"] = json!([{"nodes":[0]}]);
        model["nodes"] = json!([{"mesh":0}]);
        model["meshes"][0]["primitives"][0]["material"] = json!(0);
        model["materials"] = json!([{"pbrMetallicRoughness":{"baseColorTexture":{"index":1}}}]);
        model["textures"] = json!([{"name":"同名","source":0},{"name":"同名","source":0}]);
        model["images"] = json!([{
            "uri":"data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+tmh0AAAAASUVORK5CYII="
        }]);
    }
    encode(model)
}

fn encode(model: serde_json::Value) -> Vec<u8> {
    Glb {
        header: Header { magic: *b"glTF", version: 2, length: 0 },
        json: serde_json::to_vec(&model).unwrap().into(),
        bin: None,
    }.to_vec().unwrap()
}

fn choose(app: &mut App, path: &Path, item: Option<ContentKind>) {
    app.world_mut().resource_mut::<GlbTreeSelection>().select(
        path.to_owned(), item.map(|kind| ContentItem { kind, id: 0 }), false, false, false,
    );
}

fn panel(orphan_only: bool) -> (App, TemporaryDirectory, PathBuf) {
    panel_with(source(orphan_only), (!orphan_only).then_some(ContentKind::Texture))
}

fn panel_with(bytes: Vec<u8>, item: Option<ContentKind>) -> (App, TemporaryDirectory, PathBuf) {
    let (mut app, directory, path) = inspect_material();
    // 原动画测试夹具含未知数据块。改用可完整检查的独立文件并绑定实际媒体标签。
    std::fs::write(&path, bytes).unwrap();
    app.world_mut().resource_mut::<AnimationEditorState>().sessions.insert(
        path.clone(), Session::new(AnimationDocument::load(&path).unwrap()),
    );
    app.world_mut().resource_mut::<AssetPreviewState>().selected_tab = Some(1);
    app.world_mut().resource_mut::<AssetPreviewWorkspace>().central_active = true;
    choose(&mut app, &path, item);
    app.update();
    run_until_idle(&mut app);
    assert!(app.world().resource::<State>().cleanable);
    (app, directory, path)
}

fn review(app: &App) -> &Inspection {
    app.world().resource::<State>().inspection.as_ref().expect("应保留清理报告")
}

fn start(app: &mut App) {
    command(app, Action::Cleanup);
    assert!(app.world().resource::<AnimationEditorState>().busy());
    assert!(!review(app).can(Action::ConfirmCleanup));
    run_until_idle(app);
}

fn unchanged(app: &App, path: &Path, disk: &[u8]) {
    let state = app.world().resource::<AnimationEditorState>();
    let session = &state.sessions[path];
    assert!(session.history.is_empty() && session.cursor == 0 && !session.dirty(), "{}", state.status);
    assert_eq!(session.document.source_structure().json()["textures"].as_array().unwrap().len(), 2);
    assert_eq!(std::fs::read(path).unwrap(), disk);
}

#[test]
fn cleanup_file_root_without_content_rows_still_reviews_the_only_orphan_mesh() {
    let (mut app, _dir, path) = panel(true);
    assert!(!app.world().resource::<GlbTreeSelection>().has_items());
    start(&mut app);
    let view = review(&app);
    assert!(view.can(Action::ConfirmCleanup));
    let Some(InspectionReport::Cleanup(report)) = &view.report else { panic!("缺少清理报告"); };
    assert_eq!(report.preview.removed.len(), 1);
    assert_eq!(report.preview.removed[0].id.kind, "meshes");
    command(&mut app, Action::Close);
    assert_eq!(std::fs::read(path).unwrap(), source(true));
}

#[test]
fn cleanup_preview_waits_for_scene_references_and_cancel_keeps_the_running_slot() {
    let (mut app, _dir, path) = panel(false);
    let disk = std::fs::read(&path).unwrap();
    command(&mut app, Action::Cleanup);
    let cancel = review(&app).cancel.clone();
    command(&mut app, Action::Cleanup);
    command(&mut app, Action::ConfirmCleanup);
    assert!(Arc::ptr_eq(&cancel, &review(&app).cancel));
    command(&mut app, Action::Close);
    assert!(cancel.load(Ordering::Acquire) && app.world().resource::<AnimationEditorState>().busy());
    run_until_idle(&mut app);
    assert!(app.world().resource::<State>().inspection.is_none());
    unchanged(&app, &path, &disk);

    // 挂载场景宿主时，未回执和明确发现冲突都不能放行。成功路径另走实窗原检查。
    app.init_resource::<CleanupReferences>();
    start(&mut app);
    assert!(!review(&app).can(Action::ConfirmCleanup));
    app.world_mut().resource_mut::<CleanupReferences>().result = Some(Err("其他场景仍引用旧资源".into()));
    app.update();
    assert!(matches!(review(&app).references, Some(Err(_))));
    command(&mut app, Action::ConfirmCleanup);
    run_until_idle(&mut app);
    unchanged(&app, &path, &disk);

    // 同一路径重新预览也要重新检查。即使旧报告的迟到回执为成功，仍没有确认本次报告的权限。
    let prior = app.world().resource::<CleanupReferences>().review.clone();
    command(&mut app, Action::Close);
    start(&mut app);
    assert!(!prior.ptr_eq(&app.world().resource::<CleanupReferences>().review));
    app.insert_resource(CleanupReferences { review: prior, result: Some(Ok(())) });
    app.update();
    assert!(!review(&app).can(Action::ConfirmCleanup));
    unchanged(&app, &path, &disk);
}

#[test]
fn cleanup_confirmation_drops_cancelled_stale_reopened_and_replaced_sources() {
    for cause in ["关闭", "Esc", "选区", "工程", "标签", "同路径重开", "磁盘替换"] {
        let (mut app, _dir, path) = panel(false);
        let mut disk = std::fs::read(&path).unwrap();
        start(&mut app);
        assert!(review(&app).can(Action::ConfirmCleanup));
        // 先提交确认，后改变身份或取消，最后才允许驱动系统轮询刚才的结果。
        if cause == "磁盘替换" {
            disk = source(true);
            std::fs::write(&path, &disk).unwrap();
        }
        command(&mut app, Action::ConfirmCleanup);
        assert!(!review(&app).can(Action::ConfirmCleanup));
        match cause {
            "关闭" => command(&mut app, Action::Close),
            "Esc" => app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Escape),
            "选区" => choose(&mut app, &path, Some(ContentKind::Material)),
            "工程" => app.world_mut().resource_mut::<AnimationHost>().project_identity.as_mut().unwrap().context = Some(2),
            "标签" => app.world_mut().resource_mut::<AssetPreviewState>().selected_tab = Some(2),
            "同路径重开" => {
                let reopened = Session::new(AnimationDocument::load(&path).unwrap());
                app.world_mut().resource_mut::<AnimationEditorState>().sessions.insert(path.clone(), reopened);
            }
            "磁盘替换" => {}
            _ => unreachable!(),
        }
        run_until_idle(&mut app);
        assert!(app.world().resource::<State>().inspection.is_none(), "{cause}");
        unchanged(&app, &path, &disk);
    }
}

#[test]
fn cleanup_old_report_cannot_confirm_after_edit_and_undo_at_the_same_path() {
    let (mut app, _dir, path) = panel(false);
    let disk = std::fs::read(&path).unwrap();
    start(&mut app);
    let cancel = review(&app).cancel.clone();
    assert!(review(&app).can(Action::ConfirmCleanup));
    app.world_mut().resource_mut::<AnimationEditorState>()
        .queue_structure_edit(&path, |glb| glb.rename_mesh(0, "新网格名")).unwrap();
    run_until_idle(&mut app);
    let session = app.world().resource::<AnimationEditorState>().current().unwrap();
    assert_eq!(session.document.source_structure().json()["meshes"][0]["name"], "新网格名");
    assert!(cancel.load(Ordering::Acquire) && app.world().resource::<State>().inspection.is_none());
    queue(&mut app, PendingAction::Undo);
    // 撤销回到旧游标及旧名称，同一路径的旧确认事件仍不能复活这份清单。
    app.world_mut().spawn((Button::Dependency(Action::ConfirmCleanup), EditorButtonClick::triggered()));
    run_until_idle(&mut app);
    let session = app.world().resource::<AnimationEditorState>().current().unwrap();
    assert_eq!((session.cursor, session.history.len(), session.dirty()), (0, 1, false));
    assert_eq!(session.document.source_structure().json()["meshes"][0]["name"], "原网格");
    assert_eq!(session.document.source_structure().json()["textures"].as_array().unwrap().len(), 2);
    assert_eq!(std::fs::read(path).unwrap(), disk);
}

#[test]
fn cleanup_confirmation_has_one_history_entry_and_never_retargets_identical_texture_rows() {
    let (mut app, _dir, path) = panel(false);
    let disk = std::fs::read(&path).unwrap();
    start(&mut app);
    assert!(review(&app).can(Action::ConfirmCleanup));
    // 同名纹理重排前，定位跟随清单的旧号。确认后删除项无目标，保留项只允许使用新号。
    let texture = |index| Some(GlbResourceId { kind: "textures", index });
    assert_eq!(review(&app).location(), texture(0));
    command(&mut app, Action::Next);
    assert_eq!(review(&app).location(), texture(1));
    command(&mut app, Action::Previous);
    unchanged(&app, &path, &disk);
    command(&mut app, Action::ConfirmCleanup);
    command(&mut app, Action::ConfirmCleanup);
    run_until_idle(&mut app);
    assert!(review(&app).applied && !review(&app).can(Action::ConfirmCleanup));
    assert!(!review(&app).can(Action::Locate));
    command(&mut app, Action::Next);
    assert_eq!(review(&app).location(), texture(0));
    assert_eq!(std::fs::read(&path).unwrap(), disk);
    let check = |app: &App, cursor: usize, dirty: bool| {
        let state = app.world().resource::<AnimationEditorState>();
        let session = state.current().unwrap();
        assert_eq!((session.cursor, session.history.len(), session.dirty()), (cursor, 1, dirty), "{}", state.status);
        let json = session.document.source_structure().json();
        assert_eq!(json["textures"].as_array().unwrap().len(), 2 - cursor);
        assert_eq!(json["materials"][0]["pbrMetallicRoughness"]["baseColorTexture"]["index"], 1 - cursor);
        assert!(!app.world().resource::<GlbTreeSelection>().has_items());
    };
    check(&app, 1, true);
    command(&mut app, Action::Close);
    queue(&mut app, PendingAction::Save);
    let state = app.world().resource::<AnimationEditorState>();
    assert!(state.project_save_receipt.as_ref().is_some_and(|(p, r)| p == &path && r.is_ok()), "{}", state.status);
    let reopened = AnimationDocument::load(&path).unwrap();
    assert_eq!(reopened.source_structure().json()["textures"].as_array().unwrap().len(), 1);
    for (action, cursor) in [(PendingAction::Undo, 0), (PendingAction::Redo, 1)] {
        choose(&mut app, &path, Some(ContentKind::Texture));
        queue(&mut app, action);
        check(&app, cursor, cursor == 0);
    }
    app.update(); // 面板输入在历史发布前执行，下一帧才消费重做时清除旧纹理的选区修订。
    start(&mut app);
    assert!(!review(&app).can(Action::ConfirmCleanup));
    let Some(InspectionReport::Cleanup(result)) = &review(&app).report else { panic!("缺少零项报告"); };
    assert!(result.preview.removed.is_empty() && result.preview.candidate.is_none());
}

/// 两张表同时从 1 前移到 0。旧场景仍可能指向 1，清理保存后的新摆放则会使用 0。
fn confirmed() -> (App, TemporaryDirectory, PathBuf) {
    let bytes = encode(json!({
        "asset":{"version":"2.0"}, "scenes":[{"nodes":[0]}], "nodes":[{"mesh":1}],
        "meshes":[
            {"name":"旧网格","primitives":[{"attributes":{},"material":0}]},
            {"name":"在用","primitives":[{"attributes":{},"material":1}]}
        ],
        "materials":[{"name":"旧材质"},{"name":"在用材质"}]
    }));
    let (mut app, dir, path) = panel_with(bytes, Some(ContentKind::Node));
    start(&mut app);
    command(&mut app, Action::ConfirmCleanup);
    run_until_idle(&mut app);
    assert!(review(&app).applied);
    command(&mut app, Action::Close);
    let session = app.world().resource::<AnimationEditorState>().current().unwrap();
    assert_eq!((session.cursor, session.history.len(), session.dirty()), (1, 1, true));
    assert_eq!(session.document.source_structure().json()["meshes"][0]["name"], "在用");
    (app, dir, path)
}

/// 场景交接由宿主回归走真实摆放检查。这里仅对实际发出的新请求返回冲突，不能直接写保存回执。
fn deny_scene_change(app: &mut App, action: PendingAction, conflict: &str) {
    use std::time::{Duration, Instant};
    let state = app.world().resource::<AnimationEditorState>();
    let session = state.current().unwrap();
    let before = AnimationDocumentVersion::capture(session);
    let dirty = session.dirty();
    let source = app.world().resource::<AssetPreviewState>().selected_path.clone().unwrap();
    app.init_resource::<CleanupReferences>();
    let old = app.world().resource::<CleanupReferences>().review.clone();
    app.world_mut().resource_mut::<AnimationEditorState>().pending = Some(action);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        app.update();
        let mut request = app.world_mut().resource_mut::<CleanupReferences>();
        if !old.ptr_eq(&request.review) && let Some(impact) = request.review.upgrade() {
            assert!(request.result.is_none());
            assert_eq!(impact.source, source);
            assert_eq!((impact.first_mesh, impact.first_material), (Some(0), Some(0)));
            request.result = Some(Err(conflict.to_owned()));
            break;
        }
        let state = app.world().resource::<AnimationEditorState>();
        assert!(state.busy() && Instant::now() < deadline, "未重新检查场景。{}", state.status);
        std::thread::yield_now();
    }
    run_until_idle(app);
    let state = app.world().resource::<AnimationEditorState>();
    let session = state.current().unwrap();
    assert!(before.matches(session) && session.history.len() == 1 && session.dirty() == dirty);
    assert!(state.status.contains(conflict), "{}", state.status);
}

#[test]
fn cleanup_save_and_redo_recheck_a_new_scene_referencing_the_old_primitive() {
    let (mut app, _dir, path) = confirmed();
    let original = std::fs::read(&path).unwrap();
    let conflict = "场景摆放 old-primitive 仍引用 meshes[1]";
    deny_scene_change(&mut app, PendingAction::Save, conflict);
    let state = app.world().resource::<AnimationEditorState>();
    assert!(matches!(&state.project_save_receipt, Some((p, Err(e))) if p == &path && e.contains(conflict)));
    assert_eq!(std::fs::read(&path).unwrap(), original);
    // 撤销恢复磁盘上的原编号，可以解开冲突。重做会再次改变该编号，必须重新核对。
    queue(&mut app, PendingAction::Undo);
    let session = app.world().resource::<AnimationEditorState>().current().unwrap();
    assert_eq!((session.cursor, session.dirty()), (0, false));
    assert_eq!(session.document.source_structure().json()["nodes"][0]["mesh"], 1);
    deny_scene_change(&mut app, PendingAction::Redo, conflict);
    assert_eq!(std::fs::read(path).unwrap(), original);
}

#[test]
fn cleanup_undo_after_save_rechecks_a_new_binding_to_the_current_first_mesh() {
    let (mut app, _dir, path) = confirmed();
    queue(&mut app, PendingAction::Save);
    let state = app.world().resource::<AnimationEditorState>();
    assert!(matches!(&state.project_save_receipt, Some((p, Ok(()))) if p == &path));
    assert!(!state.current().unwrap().dirty());
    let saved = std::fs::read(&path).unwrap();
    let reopened = AnimationDocument::load(&path).unwrap();
    assert_eq!(reopened.source_structure().json()["nodes"][0]["mesh"], 0);
    deny_scene_change(&mut app, PendingAction::Undo, "场景摆放 current-mesh 仍引用 meshes[0]");
    assert_eq!(std::fs::read(path).unwrap(), saved);
}
