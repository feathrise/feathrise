//! 真实临时资产检查缺失、路径边界、原文位置、草稿优先与取消身份，不写源资产。

use feathrise_editor_ui::UiInteraction;
use super::super::{
    components::*,
    constants::MAX_HITS,
    resources::AssetSearchState,
    tests::{Fixture, query_request, control_app, search},
    types::*,
};
use super::*;
use feathrise_editor_core::{EditorTextInputGuard, SceneEditorNumericScrubMouseGuard};
use feathrise_editor_documents_model::project_search::{
    CheckMissingAssets, LocateMissingAsset, MissingAssetReport, MissingAssetStatus as Status,
    SceneGlbWritten, SearchAccess, SearchIntent,
};
use feathrise_editor_documents_model::session::{DocumentContext, DocumentState};
use feathrise_editor_file_manager_model::catalog::EditorAssetCatalog;
use feathrise_editor_scene_model::sidebars::{EditorNavigatorTab, SceneEditorSidebarState};
use bevy::{
    prelude::*,
    tasks::{IoTaskPool, block_on},
    text::{EditableText, TextEdit},
};

fn request(fixture: &Fixture) -> SearchRequest {
    let mut request = query_request(fixture, "");
    request.references = true;
    request.missing_assets = true;
    request
}

fn settle(app: &mut App) {
    for _ in 0..3000 {
        app.update();
        let state = app.world().resource::<AssetSearchState>();
        if !state.reference_requested && state.task.is_none() && state.pending.is_none() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    panic!("缺失检查未完成");
}

fn diagnostic_app(fixture: &Fixture) -> App {
    let (mut app, _) = control_app(fixture);
    app.init_resource::<MissingAssetReport>()
        .add_message::<CheckMissingAssets>()
        .add_message::<LocateMissingAsset>()
        .add_message::<SceneGlbWritten>()
        .add_systems(Update, (
            crate::diagnostics::requests.before(crate::control::input),
            crate::diagnostics::publish.after(crate::tasks::drive),
        ));
    app
}

fn recheck(app: &mut App, fixture: &Fixture) {
    let context = app.world().resource::<EditorAssetCatalog>().hosted_source.as_ref().map(|source| source.0);
    app.world_mut().write_message(CheckMissingAssets { root: fixture.root.clone(), context });
    settle(app);
}

#[test]
fn diagnostic_recheck_filters_root_and_context_before_taking_the_last_click() {
    let fixture = Fixture::new();
    fixture.write_at("config/yard.json", r#"{"asset_path":"missing.glb"}"#);
    let mut app = diagnostic_app(&fixture);
    let check = |context| CheckMissingAssets { root: fixture.root.clone(), context };
    app.world_mut().resource_mut::<EditorAssetCatalog>().bind_project_source(8, Some(fixture.root.clone()));
    app.world_mut().write_message(check(Some(7)));
    app.world_mut().write_message(CheckMissingAssets { root: fixture.root.join("other"), context: Some(8) });
    app.update();
    assert_eq!(app.world().resource::<MissingAssetReport>().status, Status::Idle);
    assert_eq!(app.world().resource::<AssetSearchState>().ticket, 0);

    app.world_mut().write_message(check(Some(8)));
    app.world_mut().write_message(CheckMissingAssets { root: fixture.root.join("other"), context: Some(8) });
    app.world_mut().write_message(check(Some(7)));
    settle(&mut app);
    let report = app.world().resource::<MissingAssetReport>();
    assert_eq!((report.status, report.context, report.rows.len()), (Status::Complete, Some(8), 1));
}

#[test]
fn diagnostic_recheck_cannot_cross_a_same_root_reopen_while_waiting_for_input() {
    for context in [Some(7), None] {
        let fixture = Fixture::new();
        let mut app = diagnostic_app(&fixture);
        if let Some(id) = context {
            app.world_mut().resource_mut::<EditorAssetCatalog>().bind_project_source(id, Some(fixture.root.clone()));
        }
        app.world_mut().resource_mut::<EditorTextInputGuard>().block_shortcuts = true;
        app.world_mut().write_message(CheckMissingAssets { root: fixture.root.clone(), context });
        app.update();
        assert!(app.world().resource::<AssetSearchState>().reference_requested);
        assert_eq!(app.world().resource::<MissingAssetReport>().status, Status::Checking);

        app.world_mut().resource_mut::<EditorAssetCatalog>().bind_project_source(8, Some(fixture.root.clone()));
        app.world_mut().resource_mut::<EditorTextInputGuard>().block_shortcuts = false;
        app.update();
        let state = app.world().resource::<AssetSearchState>();
        assert!(!state.reference_requested && state.pending.is_none() && state.running.is_none() && state.task.is_none());
        let report = app.world().resource::<MissingAssetReport>();
        assert_eq!((report.status, report.context), (Status::Idle, Some(8)));

        recheck(&mut app, &fixture);
        assert_eq!(app.world().resource::<MissingAssetReport>().status, Status::Complete);
    }
}

#[test]
fn two_courtyards_share_one_cause_but_keep_each_scene_placement_and_json_version() {
    let fixture = Fixture::new();
    let path = "models/同一扇门.glb";
    for yard in ["east", "west"] {
        let source = format!("scenes/{yard}/scene.glb");
        let scene = serde_json::from_value(serde_json::json!({
            "schema_version": 2, "scene_id": format!("SCENE-{yard}"), "placements": [{
                "id":format!("gate-{yard}"), "asset_path":path, "asset_target":{"kind":"scene0"},
                "translation":[0,0,0], "yaw_degrees":0, "scale":[1,1,1]
            }]
        })).unwrap();
        fixture.write_at(&source, feathrise_scene_glb::write_scene_placements_glb(&scene, &source, None).unwrap());
    }
    fixture.write_at("config/gate.json", r#"{"asset_path":"models/同一扇门.glb#Scene0"}"#);
    let mut app = diagnostic_app(&fixture);
    app.world_mut().resource_mut::<EditorAssetCatalog>().bind_project_source(7, Some(fixture.root.clone()));
    recheck(&mut app, &fixture);
    let report = app.world().resource::<MissingAssetReport>();
    assert_eq!((report.status, report.context, report.checked_paths), (Status::Complete, Some(7), 3));
    assert_eq!(report.groups.as_ref(), &[vec![0, 1, 2]]);
    assert_eq!(report.rows[0].path, "models/同一扇门.glb#Scene0");
    assert!(report.rows.iter().all(|row| row.reason == "文件缺失" && row.physical_path() == path && !row.stale));
    for (row, yard) in report.rows[1..].iter().zip(["east", "west"]) {
        assert_eq!(row.source, format!("scenes/{yard}/scene.glb"));
        assert_eq!(row.field, "/asset_path");
        let scene = row.scene.as_ref().unwrap();
        assert_eq!(scene.node, 1);
        assert_eq!(scene.scene_id.as_ref().unwrap(), &format!("SCENE-{yard}"));
        assert_eq!(scene.placement_id.as_ref().unwrap(), &format!("gate-{yard}"));
        let bytes = std::fs::read(fixture.root.join(&row.source)).unwrap();
        let (json, _) = feathrise_editor_assets::glb_metadata::split_json(&bytes).unwrap();
        assert_eq!(row.version, MissingSourceVersion::scene_json(json));
    }
    let ticket = report.ticket;
    // 先定位文本，打开尚未完成时改点同一问题里的场景。无效行或过期票据不能挤掉本次请求。
    app.world_mut().write_message(LocateMissingAsset { ticket, row: 0 });
    app.update();
    assert!(app.world().resource::<AssetSearchState>().jump.is_some());
    app.world_mut().write_message(LocateMissingAsset { ticket, row: 1 });
    app.world_mut().write_message(LocateMissingAsset { ticket, row: usize::MAX });
    app.world_mut().write_message(LocateMissingAsset { ticket: ticket.wrapping_sub(1), row: 0 });
    app.update();
    assert!(app.world().resource::<SearchIntent>().open.is_none(), "场景不能交给文本编辑器");
    assert!(app.world().resource::<AssetSearchState>().jump.is_none());
    // 切换院落期间背景暂时禁用，工程代次没变。第二个院落仍须使用同一份已完成的检查。
    app.world_mut().resource_mut::<DocumentContext>().scene_changing = true;
    app.world_mut().resource_mut::<SearchAccess>().blocked = true;
    app.update();
    {
        let mut editor = app.world_mut().resource_mut::<DocumentContext>();
        editor.selected_scene_id = Some(feathrise_scene_content::SceneId::parse("SCENE-east").unwrap());
        editor.scene_changing = false;
    }
    app.world_mut().resource_mut::<SearchAccess>().blocked = false;
    app.update();
    let report = app.world().resource::<MissingAssetReport>();
    assert_eq!((report.status, report.ticket), (Status::Complete, ticket));
    assert_eq!(report.rows[2].scene.as_ref().unwrap().placement_id.as_deref(), Some("gate-west"));
    let previous = report.rows.clone();
    let saved = |root, source: &str| SceneGlbWritten { root, source: source.to_owned() };
    let source = "scenes/east/scene.glb";
    app.world_mut().write_message(saved(fixture.root.join("other"), source));
    app.world_mut().write_message(saved(fixture.root.clone(), "scenes/other/scene.glb"));
    app.update();
    assert_eq!(app.world().resource::<MissingAssetReport>().status, Status::Complete);

    // 同名节点与另一院落仍可查看。保存不等同于复查，旧行号立即不可用。
    app.world_mut().write_message(saved(fixture.root.clone(), source));
    app.update();
    let report = app.world().resource::<MissingAssetReport>();
    assert_eq!((report.status, report.ticket), (Status::Stale, ticket));
    assert!(Arc::ptr_eq(&previous, &report.rows));
    assert!(app.world().resource::<AssetSearchState>().current().is_none());
    app.world_mut().write_message(LocateMissingAsset { ticket, row: 0 });
    app.update();
    assert!(app.world().resource::<SearchIntent>().open.is_none());

    recheck(&mut app, &fixture);
    assert_eq!(app.world().resource::<MissingAssetReport>().status, Status::Complete);
    app.world_mut().write_message(saved(fixture.root.clone(), source));
    app.world_mut().resource_mut::<EditorAssetCatalog>().bind_project_source(8, Some(fixture.root.clone()));
    app.update();
    let report = app.world().resource::<MissingAssetReport>();
    assert!(report.status == Status::Idle && report.rows.is_empty() && report.groups.is_empty());
}

#[test]
fn scene_written_before_publication_revokes_even_a_completed_clean_worker() {
    for returned in [false, true] {
        let fixture = Fixture::new();
        let mut app = diagnostic_app(&fixture);
        let source = "scenes/yard/scene.glb";
        let write = |path: &str| {
            let scene = serde_json::from_value(serde_json::json!({
                "schema_version": 2, "scene_id": "SCENE-yard", "placements": [{
                    "id":"gate", "asset_path":path, "asset_target":{"kind":"scene0"},
                    "translation":[0,0,0], "yaw_degrees":0, "scale":[1,1,1]
                }]
            })).unwrap();
            fixture.write_at(source, feathrise_scene_glb::write_scene_placements_glb(&scene, source, None).unwrap());
        };
        write("models/old.glb");
        recheck(&mut app, &fixture);
        let old = app.world().resource::<MissingAssetReport>().clone();
        assert_eq!(old.rows.len(), 1);
        fixture.write_at("models/old.glb", "补回旧文件");
        app.world_mut().write_message(CheckMissingAssets { root: fixture.root.clone(), context: None });
        app.update();
        // 同一真实任务分别在保存前后交还槽位，复现“同帧查完但尚未发布”和“旧结果迟到”。
        let state = app.world().resource::<AssetSearchState>();
        let cancel = state.running.as_ref().unwrap().cancel.clone();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !state.task.as_ref().unwrap().is_finished() {
            assert!(std::time::Instant::now() < deadline, "旧检查尚未完成");
            std::thread::yield_now();
        }
        let delayed = (!returned).then(|| app.world_mut().resource_mut::<AssetSearchState>().task.take().unwrap());
        write("models/new.glb");
        app.world_mut().write_message(SceneGlbWritten { root: fixture.root.clone(), source: source.into() });
        app.update();
        if let Some(task) = delayed {
            assert!(cancel.load(Ordering::Relaxed));
            app.world_mut().resource_mut::<AssetSearchState>().task = Some(task);
            settle(&mut app);
        }
        let state = app.world().resource::<AssetSearchState>();
        let result = state.result.as_ref().unwrap();
        assert_eq!((result.hits, result.checked_paths, result.cancelled), (0, 1, false));
        assert!(state.current().is_none());
        let report = app.world().resource::<MissingAssetReport>();
        assert_eq!((report.status, report.ticket), (Status::Stale, old.ticket));
        assert!(Arc::ptr_eq(&report.rows, &old.rows));
        recheck(&mut app, &fixture);
        let report = app.world().resource::<MissingAssetReport>();
        assert_eq!((report.status, report.rows[0].path.as_str()), (Status::Complete, "models/new.glb"));
    }
}

#[test]
fn accepted_diagnostic_survives_panel_hover_and_release_but_cannot_open_under_a_modal_or_ime() {
    let fixture = Fixture::new();
    fixture.write_at("config/gate.json", r#"{"path":"missing.glb"}"#);
    let mut app = diagnostic_app(&fixture);
    app.world_mut().resource_mut::<SceneEditorNumericScrubMouseGuard>().floating_panel_hovered = true;
    recheck(&mut app, &fixture);
    let report = app.world().resource::<MissingAssetReport>();
    assert_eq!(report.status, Status::Complete);
    let ticket = report.ticket;
    for (modal, composing) in [(true, false), (false, true)] {
        app.world_mut().resource_mut::<SearchAccess>().blocked = modal;
        app.world_mut().resource_mut::<EditorTextInputGuard>().block_shortcuts = composing;
        app.world_mut().write_message(LocateMissingAsset { ticket, row: 0 });
        app.update();
        assert!(app.world().resource::<SearchIntent>().open.is_none());
    }
    app.world_mut().resource_mut::<EditorTextInputGuard>().block_shortcuts = false;
    {
        let mut mouse = app.world_mut().resource_mut::<SceneEditorNumericScrubMouseGuard>();
        mouse.advance(true, true, false);
        mouse.floating_panel_hovered = false;
        mouse.advance(false, false, true);
    }
    app.world_mut().write_message(LocateMissingAsset { ticket, row: 0 });
    app.update();
    let intent = app.world().resource::<SearchIntent>();
    assert_eq!(intent.open.as_ref().unwrap().0, "config/gate.json");
    assert!(app.world().resource::<AssetSearchState>().jump.is_some());
}

#[test]
fn duplicate_placement_identity_or_source_never_produces_a_jump() {
    for extras in [
        r#""feathrise_id":"a","feathrise_id":"b""#,
        r#""feathrise_placement":"{}","feathrise_placement":"{}""#,
        r#""feathrise_placement":"{\"asset_path\":\"a.glb\",\"asset_path\":\"b.glb\"}""#,
    ] {
        let json = format!(r#"{{"nodes":[{{"extras":{{{extras}}}}}]}}"#);
        let error = references::scan_scene(&json, None, MAX_HITS, &AtomicBool::new(false)).err().unwrap();
        assert!(error.contains("重复"), "{error}");
    }
}

#[test]
fn scene_identity_after_placement_does_not_leak_into_an_unidentified_node() {
    let json = r#"{"nodes":[
        {"extras":{"feathrise_placement":"{\"asset_path\":\"门.glb\"}","feathrise_id":"east"}},
        {"extras":{"feathrise_placement":"{\"asset_path\":\"门.glb\"}"}},
        {"extras":{"feathrise_scene_id":"SCENE-yard"}}
    ]}"#;
    let (rows, _) = references::scan_scene(json, None, MAX_HITS, &AtomicBool::new(false)).unwrap();
    assert_eq!(rows.len(), 2);
    let first = rows[0].scene.as_ref().unwrap();
    assert_eq!(first.scene_id.as_deref(), Some("SCENE-yard"));
    assert_eq!(first.placement_id.as_deref(), Some("east"));
    assert!(rows[1].scene.as_ref().unwrap().placement_id.is_none());
}

#[test]
fn partial_recheck_clears_only_fully_checked_sources() {
    let fixture = Fixture::new();
    fixture.write_at("config/a.json", r#"{"asset_path":"missing.glb"}"#);
    fixture.write_at("config/b.json", "{}");
    let mut app = diagnostic_app(&fixture);
    recheck(&mut app, &fixture);
    let report = app.world().resource::<MissingAssetReport>();
    assert_eq!((report.status, report.rows.len()), (Status::Complete, 1));
    assert_eq!(report.rows[0].source, "config/a.json");

    // a 的目标已补回，b 的语法错误不应把 a 的旧问题继续挂为待复查。
    fixture.write_at("missing.glb", "已补回");
    fixture.write_at("config/b.json", "{");
    recheck(&mut app, &fixture);
    let report = app.world().resource::<MissingAssetReport>();
    assert_eq!((report.status, report.skipped, report.checked_paths), (Status::Incomplete, 1, 1));
    assert!(!report.limited && report.rows.is_empty() && report.groups.is_empty());

    // 第二轮反过来损坏 a。上次已核实修复，不可从更早的版本找回旧行。
    fixture.write_at("config/a.json", "{");
    fixture.write_at("config/b.json", "{}");
    recheck(&mut app, &fixture);
    let report = app.world().resource::<MissingAssetReport>();
    assert_eq!((report.status, report.skipped), (Status::Incomplete, 1));
    assert!(report.rows.is_empty() && report.groups.is_empty());
}

#[test]
fn partial_recheck_keeps_unverified_rows_but_only_the_current_json_location_can_open() {
    let fixture = Fixture::new();
    let pointer = format!("{}_path", "x".repeat(222));
    fixture.write_at("config/a.json", serde_json::json!({(pointer.clone()):"new.glb"}).to_string());
    let mut app = diagnostic_app(&fixture);
    recheck(&mut app, &fixture);
    let report = app.world().resource::<MissingAssetReport>();
    assert_eq!(report.rows[0].field, format!("/{pointer}"));
    let old = report.ticket;

    fixture.write_at("config/a.json", "{broken");
    let body = r#"{"备注":"中文","asset_path":"new.glb#Scene0"}"#;
    fixture.write_at("config/b.json", body);
    recheck(&mut app, &fixture);
    let report = app.world().resource::<MissingAssetReport>();
    let ticket = report.ticket;
    assert_eq!((report.status, report.skipped, report.rows.len()), (Status::Incomplete, 1, 2));
    assert!(report.rows[0].stale && !report.rows[1].stale && old != ticket);
    assert_eq!(report.groups.as_ref(), &[vec![1, 0]], "同一原因的待复查行排在末尾");
    for (ticket, row) in [(old, 1), (ticket, 0)] {
        app.world_mut().write_message(LocateMissingAsset { ticket, row });
        app.update();
        assert!(app.world().resource::<SearchIntent>().open.is_none());
    }
    // 本次检查的最后一次定位有效，同帧迟到的旧检查不能吞掉这次点击。
    for (ticket, row) in [(ticket, 0), (ticket, 1), (old, 0)] {
        app.world_mut().write_message(LocateMissingAsset { ticket, row });
    }
    app.update();
    let jump = app.world().resource::<AssetSearchState>().jump.as_ref().unwrap();
    assert_eq!(jump.path, "config/b.json");
    assert_eq!(&body[jump.range.clone()], r#""new.glb#Scene0""#);
    fixture.write_at("config/a.json", "{}");
    fixture.write_at("new.glb", "只核对物理文件");
    recheck(&mut app, &fixture);
    let report = app.world().resource::<MissingAssetReport>();
    assert!(report.status == Status::Complete && report.rows.is_empty() && report.groups.is_empty());
}

#[test]
fn external_change_before_first_open_revokes_the_location_and_keeps_the_original_issue() {
    let fixture = Fixture::new();
    let path = "config/gate.json";
    fixture.write_at(path, r#"{"asset_path":"old.glb"}"#);
    let mut app = diagnostic_app(&fixture);
    recheck(&mut app, &fixture);
    let report = app.world().resource::<MissingAssetReport>().clone();
    assert_eq!(report.status, Status::Complete);
    assert!(app.world().resource::<DocumentState>().documents.is_empty());

    // 同字节数的外部改写也必须核对磁盘摘要，不能仅凭原区间仍可读就跳到新内容。
    fixture.write_at(path, r#"{"asset_path":"new.glb"}"#);
    app.world_mut().write_message(LocateMissingAsset { ticket: report.ticket, row: 0 });
    app.update();
    let (requested, center) = app.world_mut().resource_mut::<SearchIntent>().open.take().unwrap();
    assert_eq!(requested, path);
    assert!(!center);
    {
        let mut docs = app.world_mut().resource_mut::<DocumentState>();
        docs.expand(requested.clone(), &mut default()).unwrap();
        docs.documents.push(fixture.document_at(&requested));
        docs.active = Some(requested);
    }
    app.add_systems(Update, crate::jump::prepare.after(crate::tasks::drive).before(crate::diagnostics::publish));
    app.update();
    let current = app.world().resource::<MissingAssetReport>();
    assert_eq!(current.status, Status::Stale);
    assert!(Arc::ptr_eq(&report.rows, &current.rows));
    let state = app.world().resource::<AssetSearchState>();
    assert!(state.current().is_none() && state.jump.is_none());
    app.world_mut().write_message(LocateMissingAsset { ticket: report.ticket, row: 0 });
    app.update();
    assert!(app.world().resource::<SearchIntent>().open.is_none());
    recheck(&mut app, &fixture);
    let latest = app.world().resource::<MissingAssetReport>();
    assert_eq!(latest.status, Status::Complete);
    assert_eq!(latest.rows[0].path, "new.glb");
}

#[test]
fn draft_changes_and_cancel_do_not_turn_a_previous_error_into_a_clean_report() {
    let fixture = Fixture::new();
    fixture.write_at("config/draft.json", "{}");
    let mut app = diagnostic_app(&fixture);
    let mut doc = fixture.document_at("config/draft.json");
    doc.edit(r#"{"model_path":"draft.glb"}"#);
    let version = MissingSourceVersion::Draft { generation: doc.generation, revision: doc.revision };
    app.world_mut().resource_mut::<DocumentState>().documents.push(doc);
    recheck(&mut app, &fixture);
    let report = app.world().resource::<MissingAssetReport>();
    assert_eq!(report.rows[0].version, version);
    let rows = report.rows.clone();
    app.world_mut().resource_mut::<DocumentState>().documents[0].edit("{}");
    app.update();
    assert_eq!(app.world().resource::<MissingAssetReport>().status, Status::Stale);

    app.world_mut().resource_mut::<EditorTextInputGuard>().block_shortcuts = true;
    app.world_mut().write_message(CheckMissingAssets { root: fixture.root.clone(), context: None });
    app.update();
    assert_eq!(app.world().resource::<MissingAssetReport>().status, Status::Checking);
    app.world_mut().resource_mut::<EditorTextInputGuard>().block_shortcuts = false;
    app.world_mut().spawn((SearchAction::Cancel, feathrise_editor_ui::EditorButtonClick::triggered()));
    app.update();
    let report = app.world().resource::<MissingAssetReport>();
    assert!(report.status == Status::Cancelled && Arc::ptr_eq(&rows, &report.rows));
}

#[test]
fn missing_asset_root_is_a_failed_check_not_an_empty_success() {
    let fixture = Fixture::new();
    let mut app = diagnostic_app(&fixture);
    let root = fixture.root.join("absent");
    app.world_mut().resource_mut::<DocumentState>().root = root.clone();
    app.world_mut().write_message(CheckMissingAssets { root, context: None });
    settle(&mut app);
    let report = app.world().resource::<MissingAssetReport>();
    assert!(report.status == Status::Failed && !report.error.is_empty());
}

#[test]
fn late_clean_worker_cannot_clear_a_reopened_problem_before_the_new_check_returns() {
    let fixture = Fixture::new();
    fixture.write_at("config/yard.json", r#"{"asset_path":"missing.glb"}"#);
    let mut app = diagnostic_app(&fixture);
    recheck(&mut app, &fixture);
    let previous = app.world().resource::<MissingAssetReport>().rows.clone();
    assert_eq!(previous.len(), 1);

    // 真实旧任务已经查到零项，只延迟交还原槽位，不注入检查结果。
    fixture.write_at("config/yard.json", "{}");
    app.world_mut().write_message(CheckMissingAssets { root: fixture.root.clone(), context: None });
    app.update();
    let (done, completed) = std::sync::mpsc::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let old_ticket = {
        let mut state = app.world_mut().resource_mut::<AssetSearchState>();
        let task = state.task.take().unwrap();
        state.task = Some(IoTaskPool::get().spawn(async move {
            let result = task.await;
            done.send((result.hits, result.cancelled)).unwrap();
            wait.recv().unwrap();
            result
        }));
        state.ticket
    };
    assert_eq!(completed.recv_timeout(std::time::Duration::from_secs(10)).unwrap(), (0, false));
    fixture.write_at("config/yard.json", r#"{"asset_path":"new.glb"}"#);
    app.world_mut().write_message(CheckMissingAssets { root: fixture.root.clone(), context: None });
    app.update();
    let latest = app.world().resource::<AssetSearchState>().ticket;
    assert_ne!(old_ticket, latest);
    release.send(()).unwrap();
    for _ in 0..3000 {
        app.update();
        let report = app.world().resource::<MissingAssetReport>();
        assert_ne!(report.ticket, old_ticket);
        if report.ticket == latest {
            assert_eq!(report.status, Status::Complete);
            assert_eq!(report.rows[0].path, "new.glb");
            return;
        }
        assert!(report.status == Status::Checking && Arc::ptr_eq(&report.rows, &previous));
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    panic!("最新检查未返回");
}

#[test]
fn relink_only_refreshes_the_still_active_missing_query_of_its_own_project() {
    use feathrise_editor_documents_model::project_search::SearchPanel;
    let fixture = Fixture::new();
    let other = Fixture::new();
    fixture.write_at("config/物件.json", r#"{"model_path":"gltf/雪.glb"}"#);
    let (mut app, _) = control_app(&fixture);
    app.init_resource::<SearchPanel>()
        .add_systems(Update, crate::host::refresh.before(crate::control::input));
    app.world_mut().resource_mut::<AssetSearchState>().request_missing_assets(fixture.root.clone());
    settle(&mut app);
    let result = app.world().resource::<AssetSearchState>().current().unwrap();
    assert_eq!(result.hits, 1);
    let ticket = result.ticket;

    fixture.write_at("gltf/雪.glb", "已恢复");
    app.world_mut().resource_mut::<SearchPanel>().request_missing_assets(other.root.clone());
    settle(&mut app);
    assert_eq!(app.world().resource::<AssetSearchState>().current().unwrap().ticket, ticket);

    app.world_mut().resource_mut::<SearchPanel>().request_missing_assets(fixture.root.clone());
    settle(&mut app);
    let result = app.world().resource::<AssetSearchState>().current().unwrap();
    assert_ne!(result.ticket, ticket);
    assert_eq!((result.checked_paths, result.hits), (1, 0));

    app.world_mut().resource_mut::<SearchPanel>().request_missing_assets(fixture.root.clone());
    app.world_mut().resource_mut::<AssetSearchState>().text_search();
    settle(&mut app);
    assert!(!app.world().resource::<AssetSearchState>().path_query());
}

#[test]
fn missing_assets_fields_arrays_and_subassets_keep_precise_unicode_locations() {
    let fixture = Fixture::new();
    fixture.write_at("gltf/可用.glb", "物理文件存在，不解析模型内部结构");
    let body = "{\n  \"model_path\": \"gltf/雪.glb#Scene0\",\n  \"texture_paths\": [\"gltf/可用.glb#Mesh0\", \"textures/雪.png\", \"\"],\n  \"说明\": \"gltf/不存在.glb\", \"height_path\": null\n}\n";
    fixture.write_at(
        "config/雪.json",
        format!("\u{feff}{}", body.replace('\n', "\r\n")),
    );
    fixture.write_at("notes/a.json", r#"{"path":"不在范围.glb"}"#);
    let before = std::fs::read(fixture.root.join("config/雪.json")).unwrap();
    let result = search(request(&fixture));
    assert!(result.references && result.missing_assets);
    assert_eq!(
        (result.scanned, result.checked_paths, result.hits),
        (1, 3, 2)
    );
    assert_eq!(result.files[0].path, "config/雪.json");
    let hit = &result.files[0].hits[0];
    assert_eq!(hit.missing_path.as_deref(), Some("gltf/雪.glb"));
    assert_eq!((hit.line, hit.column), (2, 17));
    assert_eq!(&body[hit.range.clone()], "\"gltf/雪.glb#Scene0\"");
    assert!(
        hit.snippet
            .contains("文件缺失 · gltf/雪.glb#Scene0 · /model_path")
    );
    assert_eq!(
        std::fs::read(fixture.root.join("config/雪.json")).unwrap(),
        before
    );
    assert!(result.error.is_empty() && !result.limited && result.skipped == 0);
}

#[test]
fn missing_assets_inspect_the_complete_hash_name_and_keep_it_for_relink() {
    let fixture = Fixture::new();
    fixture.write_at("scene/Tree #1.glb", "存在");
    fixture.write_at("区#1/门.gltf", "存在");
    fixture.write_at("config/paths.json", r#"{"asset_paths":[
        "scene/Tree #1.glb", "scene/Tree #1.glb#Scene0", "区#1/门.gltf#Mesh0/Primitive0",
        "区#1/门 #2.glb#Scene0", "区#1/门 #2.glb"
    ]}"#);
    let result = search(request(&fixture));
    assert_eq!((result.checked_paths, result.hits), (5, 2));
    let hits = &result.files[0].hits;
    assert!(hits.iter().all(|hit| hit.missing_path.as_deref() == Some("区#1/门 #2.glb")));
    assert!(hits[0].snippet.contains("区#1/门 #2.glb#Scene0"));
    assert_eq!(result.groups.as_ref(), &[vec![0, 1]]);
    assert!(result.issues.iter().all(|row| row.physical_path() == "区#1/门 #2.glb"));
    assert_eq!(result.issues[0].path, "区#1/门 #2.glb#Scene0");
}

#[test]
fn missing_assets_json_escapes_use_decoded_path_and_original_string_range() {
    let fixture = Fixture::new();
    fixture.write_at("textures/雪.png", "存在");
    let body = r#"{"路径_path":"gltf/\u96ea.glb","图_paths":["textures/\u96ea.png"]}"#;
    fixture.write_at("scenes/雪.json", body);
    let result = search(request(&fixture));
    assert_eq!((result.checked_paths, result.hits), (2, 1));
    let hit = &result.files[0].hits[0];
    assert_eq!(&body[hit.range.clone()], r#""gltf/\u96ea.glb""#);
    assert!(hit.snippet.contains("gltf/雪.glb"));
    assert_eq!(hit.column, body[..hit.range.start].chars().count() + 1);
}

#[test]
fn missing_animation_assets_offer_relink_only_for_formal_bindings() {
    use feathrise_scene_content::ScenePlacementsAsset;
    use feathrise_scene_glb::write_scene_placements_glb;
    use serde_json::json;

    let fixture = Fixture::new();
    let missing_controller = "config/缺失.animation_controller.json";
    let missing_rig = "models/缺失动作.glb";
    let placement_path = "scenes/a/scene.glb";
    let legacy_path = "scenes/b/placements.scene_placements.json";
    let controller_path = "config/已有.animation_controller.json";
    fixture.write_at("models/model.glb", "模型文件存在");
    let mut placement = json!({
        "schema_version": 2, "scene_id": "SCENE-a", "placements": [{
            "id": "character", "asset_path": "models/model.glb",
            "asset_target": {"kind": "scene0", "animation_controller": missing_controller},
            "translation": [0, 0, 0], "yaw_degrees": 0, "scale": [1, 1, 1]
        }]
    });
    let formal: ScenePlacementsAsset = serde_json::from_value(placement.clone()).unwrap();
    fixture.write_at(placement_path, write_scene_placements_glb(&formal, placement_path, None).unwrap());
    placement["scene_id"] = json!("SCENE-b");
    placement["placements"][0]["notes"] = json!({"asset_target":{"animation_controller":missing_controller}});
    placement["placements"][0]["asset_target/animation_controller"] = json!(missing_controller);
    fixture.write_at(legacy_path, serde_json::to_vec(&placement).unwrap());
    fixture.write_at(controller_path, json!({
        "preview_model": missing_rig, "upper_body_root": missing_rig,
        "layers": [{"states": [{"clip": {"path": missing_rig, "name": missing_rig}}]}]
    }).to_string());

    let result = search(request(&fixture));
    assert_eq!((result.scanned, result.checked_paths, result.hits), (3, 6, 4));
    assert!(!result.limited && result.skipped == 0);
    for (path, missing, count) in [(placement_path, missing_controller, 1),
        (legacy_path, missing_controller, 1), (controller_path, missing_rig, 2)] {
        let hits = &result.files.iter().find(|file| file.path == path).unwrap().hits;
        assert_eq!(hits.len(), count);
        assert!(hits.iter().all(|hit| hit.missing_path.as_deref() == Some(missing)));
    }
}

#[test]
fn missing_assets_invalid_json_depth_or_oversized_path_never_publish_partial_diagnostics() {
    let fixture = Fixture::new();
    fixture.write_at("config/bad.json", r#"{"path":"missing.glb", broken}"#);
    fixture.write_at(
        "config/deep.json",
        format!("{}0{}", "[".repeat(140), "]".repeat(140)),
    );
    fixture.write_at(
        "config/long.json",
        serde_json::json!({"path": "a".repeat(MAX_PATH_BYTES + 1)}).to_string(),
    );
    let result = search(request(&fixture));
    assert_eq!(
        (
            result.scanned,
            result.skipped,
            result.checked_paths,
            result.hits
        ),
        (3, 3, 0, 0)
    );
    assert!(result.files.is_empty());
}

#[test]
fn missing_assets_distinguish_missing_invalid_and_non_file_targets() {
    let fixture = Fixture::new();
    fixture.write_at("folder/exists.png", "存在");
    fixture.write_at("plain.txt", "文件不是目录");
    fixture.write_at(
        "config/paths.json",
        serde_json::json!({"asset_paths": [
            "../outside.png", "C:/outside.png", "gltf\\wrong.glb", "#Scene0",
            "folder", "plain.txt/child.png", "folder/gone.png"
        ]})
        .to_string(),
    );
    let result = search(request(&fixture));
    assert_eq!((result.checked_paths, result.hits), (7, 7));
    let hits = &result.files[0].hits;
    assert!(
        hits[..4]
            .iter()
            .all(|hit| hit.snippet.starts_with("路径无效"))
    );
    assert!(hits[4].snippet.starts_with("目标不是文件"));
    assert!(hits[5].snippet.starts_with("父路径不是目录"));
    assert!(hits[6].snippet.starts_with("文件缺失"));
    assert!(hits.iter().all(|hit| hit.snippet.chars().count() <= 202));
}

#[test]
fn missing_assets_confirmed_draft_wins_without_saving_or_changing_history() {
    let fixture = Fixture::new();
    fixture.write_at("ok.glb", "存在");
    fixture.write_at("config/draft.json", r#"{"path":"ok.glb"}"#);
    let mut doc = fixture.document_at("config/draft.json");
    doc.edit(r#"{"path":"draft-only.glb"}"#);
    let (mut app, field) = control_app(&fixture);
    let source = doc.source.clone();
    app.world_mut()
        .resource_mut::<DocumentState>()
        .documents
        .push(doc);
    app.world_mut()
        .resource_mut::<AssetSearchState>()
        .request_missing_assets(fixture.root.clone());
    app.world_mut()
        .resource_mut::<EditorTextInputGuard>()
        .block_shortcuts = true;
    app.update();
    assert!(
        app.world()
            .resource::<AssetSearchState>()
            .reference_requested
    );
    app.world_mut()
        .resource_mut::<EditorTextInputGuard>()
        .block_shortcuts = false;
    app.world_mut()
        .get_mut::<EditableText>(field)
        .unwrap()
        .queue_edit(TextEdit::Insert("尚未确认".into()));
    app.update();
    assert!(
        app.world()
            .resource::<AssetSearchState>()
            .reference_requested
    );
    app.world_mut()
        .get_mut::<EditableText>(field)
        .unwrap()
        .pending_edits
        .clear();
    app.update();
    assert!(Arc::ptr_eq(
        &app.world()
            .resource::<AssetSearchState>()
            .running
            .as_ref()
            .unwrap()
            .drafts[0]
            .text,
        &source
    ));
    settle(&mut app);
    let state = app.world().resource::<AssetSearchState>();
    assert_eq!(state.current().unwrap().hits, 1);
    assert!(state.current().unwrap().files[0].dirty);
    assert!(state.hint.contains("路径问题") && !state.hint.contains("替换"));
    let docs = app.world().resource::<DocumentState>();
    assert!(Arc::ptr_eq(&docs.documents[0].source, &source) && docs.documents[0].dirty());
    assert!(docs.expanded.is_none());
    assert_eq!(
        std::fs::read_to_string(fixture.root.join("config/draft.json")).unwrap(),
        r#"{"path":"ok.glb"}"#
    );
}

#[test]
fn missing_assets_result_caps_remain_locatable_and_cancellation_is_explicit() {
    let fixture = Fixture::new();
    fixture.write_at(
        "config/many.json",
        serde_json::json!({"asset_paths": vec!["missing.glb"; MAX_HITS + 1]}).to_string(),
    );
    let result = search(request(&fixture));
    assert!(result.limited);
    assert_eq!((result.hits, result.checked_paths), (MAX_HITS, MAX_HITS));
    assert_eq!(result.issues.len(), MAX_HITS);
    assert_eq!(result.groups[0].len(), MAX_HITS);
    assert_eq!(result.rows.len(), MAX_HITS + 1);
    let request = request(&fixture);
    request.cancel.store(true, Ordering::Relaxed);
    assert!(search(request).cancelled);
}

#[test]
fn full_previous_report_never_displaces_new_hits_and_only_spare_rows_retain_history() {
    let fixture = Fixture::new();
    let mut app = diagnostic_app(&fixture);
    let write = |paths: Vec<&str>| fixture.write_at("config/many.json",
        serde_json::json!({"asset_paths": paths}).to_string());
    for path in ["old.glb", "new.glb"] {
        write(vec![path; MAX_HITS]);
        recheck(&mut app, &fixture);
        let report = app.world().resource::<MissingAssetReport>();
        assert!(report.limited && report.status == Status::Incomplete);
        assert_eq!(report.rows.len(), MAX_HITS);
        assert!(report.rows.iter().all(|row| !row.stale && row.path == path));
        assert_eq!((report.groups.len(), report.groups[0].len()), (1, MAX_HITS));
    }

    // 原来源损坏，另一份来源只剩两个空位。新命中优先，旧行只能填入余量。
    let mut paths = vec!["z.glb"; MAX_HITS - 2];
    paths[0] = "new.glb";
    fixture.write_at("config/many.json", "{");
    fixture.write_at("config/another.json", serde_json::json!({"asset_paths": paths}).to_string());
    recheck(&mut app, &fixture);
    let report = app.world().resource::<MissingAssetReport>();
    assert_eq!((report.status, report.skipped, report.rows.len()), (Status::Incomplete, 1, MAX_HITS));
    assert!(report.limited);
    assert_eq!(report.rows.iter().filter(|row| row.stale).count(), 2);
    assert_eq!(report.rows.iter().filter(|row| row.path == "z.glb" && !row.stale).count(), MAX_HITS - 3);
    let group = &report.groups[0];
    assert_eq!(group.len(), 3);
    let first = &report.rows[group[0]];
    assert!(first.path == "new.glb" && !first.stale);
    assert!(group[1..].iter().all(|&i| report.rows[i].stale && report.rows[i].source != first.source));
}

#[test]
fn missing_assets_path_collection_and_metadata_budgets_cannot_claim_complete_success() {
    let fixture = Fixture::new();
    fixture.write_at("ok.glb", "存在");
    fixture.write_at("config/many.json", r#"{"path":"unverified.glb"}"#);
    let mut next = request(&fixture);
    next.previous_issues = search(request(&fixture)).issues;
    assert_eq!(next.previous_issues.len(), 1);
    fixture.write_at(
        "config/many.json",
        serde_json::json!({"asset_paths": vec!["ok.glb"; MAX_PATHS_PER_FILE + 1]}).to_string(),
    );
    let result = search(next);
    assert!(result.limited && result.hits == 0);
    assert_eq!(result.checked_paths, MAX_PATHS_PER_FILE);
    assert_eq!(result.issues.len(), 1);
    assert!(result.issues[0].stale && result.issues[0].path == "unverified.glb");
    fixture.write_at("folder/ok.glb", "存在");
    let root = fixture.root.clone();
    let result = block_on(IoTaskPool::get().spawn(async move {
        let mut check = Check { metadata_checks: MAX_METADATA_CHECKS - 1, ..default() };
        let result = check_file(
            Arc::from(r#"{"path":"folder/ok.glb"}"#),
            &root,
            "config/test.json",
            &ContentIdentity::Disk([0; 32]),
            MAX_HITS,
            &mut check,
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .unwrap();
        (result, check.checked_paths, check.metadata_checks)
    }));
    assert!(result.0.0.is_empty() && result.0.1);
    assert_eq!((result.1, result.2), (0, MAX_METADATA_CHECKS));
}

#[test]
fn missing_assets_queued_close_and_root_change_require_an_explicit_restart() {
    for changed_root in [false, true] {
        let fixture = Fixture::new();
        let (mut app, _) = control_app(&fixture);
        app.world_mut()
            .resource_mut::<AssetSearchState>()
            .request_missing_assets(fixture.root.clone());
        if changed_root {
            app.world_mut().resource_mut::<DocumentState>().root = fixture.root.join("other");
        } else {
            app.world_mut().resource_mut::<DocumentContext>().open = false;
        }
        app.update();
        let state = app.world().resource::<AssetSearchState>();
        assert!(!state.reference_requested && state.pending.is_none() && state.task.is_none());
        app.world_mut().resource_mut::<DocumentContext>().open = true;
        app.update();
        assert!(
            app.world()
                .resource::<AssetSearchState>()
                .current()
                .is_none()
        );
    }
}

#[test]
fn missing_assets_latest_request_waits_for_cancelled_slot_and_draft_changes_invalidate() {
    let fixture = Fixture::new();
    fixture.write_at("config/a.json", r#"{"path":"gone.glb"}"#);
    let (mut app, _) = control_app(&fixture);
    let (release, receiver) = std::sync::mpsc::channel();
    let cancel = {
        let mut state = app.world_mut().resource_mut::<AssetSearchState>();
        state.ticket = 1;
        let old = query_request(&fixture, "旧文本搜索");
        let cancel = old.cancel.clone();
        state.running = Some(old);
        state.task = Some(IoTaskPool::get().spawn(async move {
            receiver.recv().unwrap();
            SearchResult {
                ticket: 1,
                ..default()
            }
        }));
        state.request_missing_assets(fixture.root.clone());
        cancel
    };
    app.update();
    assert!(cancel.load(Ordering::Relaxed));
    assert!(
        app.world().resource::<AssetSearchState>().task.is_some()
            && app.world().resource::<AssetSearchState>().pending.is_some()
    );
    release.send(()).unwrap();
    settle(&mut app);
    let ticket = app.world().resource::<AssetSearchState>().ticket;
    assert_eq!(
        app.world()
            .resource::<AssetSearchState>()
            .current()
            .unwrap()
            .hits,
        1
    );
    app.world_mut()
        .resource_mut::<EditorAssetCatalog>()
        .current_folder = "unrelated".into();
    app.update();
    assert_eq!(app.world().resource::<AssetSearchState>().ticket, ticket);
    let mut doc = fixture.document_at("config/a.json");
    doc.edit(r#"{"path":"changed.glb"}"#);
    app.world_mut()
        .resource_mut::<DocumentState>()
        .documents
        .push(doc);
    app.update();
    assert!(
        app.world()
            .resource::<AssetSearchState>()
            .current()
            .is_none()
    );
}

#[test]
fn missing_assets_header_opens_from_collapsed_and_text_shortcut_restores_preferences() {
    let fixture = Fixture::new();
    fixture.write_at("config/a.json", r#"{"path":"gone.glb"}"#);
    let (mut app, field) = control_app(&fixture);
    app.world_mut()
        .resource_mut::<SceneEditorSidebarState>()
        .navigator = EditorNavigatorTab::Assets;
    let header = app.world_mut()
        .spawn((SearchAction::MissingAssets, feathrise_editor_ui::EditorButtonClick::triggered(), UiInteraction::Pressed))
        .id();
    app.update();
    assert!(
        app.world().resource::<AssetSearchState>().open
            && app.world().resource::<AssetSearchState>().missing_assets
    );
    settle(&mut app);
    assert_eq!(
        app.world()
            .resource::<AssetSearchState>()
            .current()
            .unwrap()
            .hits,
        1
    );
    app.world_mut().entity_mut(header).insert(feathrise_editor_ui::EditorButtonClick::triggered());
    app.update();
    let state = app.world().resource::<AssetSearchState>();
    assert!(!state.open && state.current().is_none());
    app.world_mut().entity_mut(header).insert(feathrise_editor_ui::EditorButtonClick::triggered());
    app.update();
    settle(&mut app);
    assert_eq!(app.world().resource::<AssetSearchState>().current().unwrap().hits, 1);
    {
        let mut state = app.world_mut().resource_mut::<AssetSearchState>();
        state.filter = "json".into();
        state.case_sensitive = false;
        state.whole_word = true;
    }
    {
        let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        keys.press(KeyCode::ControlLeft);
        keys.press(KeyCode::ShiftLeft);
        keys.press(KeyCode::KeyF);
    }
    app.update();
    let state = app.world().resource::<AssetSearchState>();
    assert!(!state.path_query() && !state.missing_assets && state.reference_target.is_none());
    assert_eq!(state.filter, "json");
    assert!(!state.case_sensitive && state.whole_word);
    assert_eq!(
        app.world()
            .resource::<bevy::input_focus::InputFocus>()
            .get(),
        Some(field)
    );
}
