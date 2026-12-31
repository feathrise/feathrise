//! 引用字段、真实原文范围、子资源、JSON失败及有限后台扫描回归。

use feathrise_editor_assets::json_fields::AuthoredJsonDocument;
use feathrise_editor_ui::UiInteraction;
use feathrise_editor_documents_model::session::DocumentState;
use super::super::{
    components::SearchAction,
    resources::AssetSearchState,
    tests::{Fixture, query_request, control_app, search},
    types::*,
};
use super::*;
use feathrise_editor_core::EditorTextInputGuard;
use feathrise_editor_documents_model::{project_search::SearchIntent, session::DocumentContext};
use bevy::{
    input_focus::InputFocus,
    prelude::*,
    tasks::IoTaskPool,
    text::{EditableText, TextEdit},
};
use std::sync::{Arc, atomic::AtomicBool};

fn hits(source: &str, path: &str) -> Vec<Hit> {
    match_json(
        source,
        path,
        AuthoredJsonDocument::Generic,
        1024,
        &AtomicBool::new(false),
    )
    .unwrap()
}

#[test]
fn references_exact_fields_subassets_and_json_pointer() {
    let source = r#"{"presets":[{"asset_path":"gltf/巨剑.glb","runtime":{"mesh_path":"gltf/巨剑.glb#Mesh0/Primitive0"},"label":"gltf/巨剑.glb","model_path":"gltf/巨剑.glb.bak","paths":["gltf/巨剑.glb"]}],"texture_paths":["gltf/巨剑.glb",null],"a/~_path":"gltf/巨剑.glb","number":3.14,"bool":false}"#;
    let result = hits(source, "gltf/巨剑.glb");
    assert_eq!(result.len(), 4);
    assert_eq!(result[0].snippet, "/presets/0/asset_path");
    assert_eq!(result[1].snippet, "/presets/0/runtime/mesh_path");
    assert_eq!(result[2].snippet, "/texture_paths/0");
    assert_eq!(result[3].snippet, "/a~1~0_path");
    for hit in result {
        let raw = &source[hit.range.clone()];
        let value: String = serde_json::from_str(raw).unwrap();
        assert_eq!(value.split('#').next(), Some("gltf/巨剑.glb"));
        assert_eq!(hit.line, 1);
        assert_eq!(hit.column, source[..hit.range.start].chars().count() + 1);
    }
}

#[test]
fn references_escapes_duplicates_unicode_and_real_lines() {
    let source = "{\n  \"中文\": 1, \"pa\\u0074h\": \"gltf\\/\\u5de8\\u5251.glb\",\n  \"path\" :\t\"gltf/巨剑.glb\", \"emoji_path\":\"gltf/\\ud83d\\ude00.glb\"\n}";
    let result = hits(source, "gltf/巨剑.glb");
    assert_eq!(result.len(), 2);
    assert_eq!(result[0].line, 2);
    assert_eq!(result[0].column, 25);
    assert_eq!(
        &source[result[0].range.clone()],
        r#""gltf\/\u5de8\u5251.glb""#
    );
    assert_eq!((result[1].line, result[1].column), (3, 12));
    let emoji = hits(source, "gltf/😀.glb");
    assert_eq!(emoji.len(), 1);
    assert_eq!(emoji[0].snippet, "/emoji_path");
    assert!(hits(source, "gltf/巨剑.gl").is_empty());
    assert!(hits(source, "GLTF/巨剑.glb").is_empty());
}

#[test]
fn references_invalid_json_is_atomic_and_cancellable() {
    let document = AuthoredJsonDocument::Generic;
    let cancel = AtomicBool::new(false);
    for source in [
        r#"{"path":"a.glb","bad":}"#,
        r#"{"path":"a.glb"} trailing"#,
        r#"{"path":"a.glb","path":"\ud800"}"#,
    ] {
        assert!(match_json(source, "a.glb", document, 1, &cancel).is_err());
    }
    let deep = format!("{}0{}", "[".repeat(150), "]".repeat(150));
    assert!(match_json(&deep, "a.glb", document, 1, &cancel).is_err());
    let long = format!("{{\"{}_path\":\"a.glb\"}}", "x".repeat(1024));
    assert!(match_json(&long, "a.glb", document, 1, &cancel).is_err());
    let source = r#"{"path":"a.glb","path":"a.glb"}"#;
    assert_eq!(
        match_json(source, "a.glb", document, 1, &cancel).unwrap().len(),
        1,
    );
    assert!(match_json(source, "a.glb", document, 1, &AtomicBool::new(true)).is_err());
    let large = format!("{}{{\"path\":\"a.glb\"}}", " ".repeat(256 * 1024));
    assert!(match_json(&large, "a.glb", document, 1, &cancel).is_err());
}

#[test]
fn references_worker_scans_config_scenes_only_and_drafts_win() {
    let fixture = Fixture::new();
    fixture.write_at(
        "config/equipment.json",
        "\u{feff}{\r\n  \"model_path\": \"gltf/巨剑.glb\"\r\n}",
    );
    fixture.write_at(
        "scenes/HN-01/map.manifest.json",
        r#"{"terrain":{"glb_path":"gltf/巨剑.glb#Scene0"}}"#,
    );
    fixture.write_at("config/draft.json", r#"{"asset_path":"other.glb"}"#);
    fixture.write_at("config/invalid.json", r#"{"path":"gltf/巨剑.glb",bad}"#);
    fixture.write_at("config/data.txt", r#"{"path":"gltf/巨剑.glb"}"#);
    fixture.write_at("config-other/data.json", r#"{"path":"gltf/巨剑.glb"}"#);
    fixture.write_at("gltf/data.json", r#"{"path":"gltf/巨剑.glb"}"#);
    let doc = fixture.document_at("config/draft.json");
    let mut request = query_request(&fixture, "gltf/巨剑.glb");
    request.references = true;
    request.drafts.push(Draft {
        stamp: DraftStamp {
            key: doc.source_key(),
            revision: 3,
        },
        text: Arc::from(r#"{"asset_path":"gltf/巨剑.glb"}"#),
        dirty: true,
    });
    let result = search(request);
    assert!(result.references);
    assert_eq!((result.scanned, result.skipped, result.hits), (4, 1, 3));
    assert_eq!(result.files.len(), 3);
    assert!(result.files[0].dirty);
    assert_eq!(result.files[1].hits[0].line, 2);
    assert_eq!(
        std::fs::read_to_string(fixture.root.join("config/draft.json")).unwrap(),
        r#"{"asset_path":"other.glb"}"#
    );
}

#[test]
fn references_worker_finds_formal_animation_paths_with_original_locations() {
    let fixture = Fixture::new();
    let placements_path = "scenes/a/placements.scene_placements.json";
    let controller_path = "actors/角色.animation_controller.json";
    let model_path = "models/动作.glb";
    let placements = r#"{
  "schema_version":2, "scene_id":"SCENE-a", "placements":[{
    "id":"角色", "asset_path":"models/角色.glb",
    "asset_target":{"kind":"scene0","animation_controller":"actors/\u89d2\u8272.animation_controller.json"},
    "translation":[0,0,0], "yaw_degrees":0, "scale":[1,1,1],
    "notes":{"asset_target":{"animation_controller":"actors/角色.animation_controller.json"}},
    "asset_target/animation_controller":"actors/角色.animation_controller.json"
  }]
}"#;
    let controller = r#"{
  "schema_version":1, "preview_model":"models/动作.glb", "upper_body_root":"models/动作.glb",
  "parameters":[], "layers":[{"kind":"base","initial":"turn","transitions":[],"states":[
    {"id":"turn","name":"转身","clip":{"path":"models/动作.glb","name":"models/动作.glb"},"looping":true,"position":[0,0],"mask":"full_body"}
  ]}]
}"#;
    let generic_path = "config/普通.json";
    let generic = r#"{"asset_target":{"animation_controller":"actors/角色.animation_controller.json"},"preview_model":"models/动作.glb","custom_path":"models/动作.glb#Animation1"}"#;
    fixture.write_at(placements_path, placements);
    fixture.write_at(controller_path, controller);
    fixture.write_at(generic_path, generic);
    fixture.write_at(model_path, "只读查询不解析动作文件");
    fixture.write_at("notes/other.json", generic);
    let scene_path = "scenes/b/scene.glb";
    let formal: feathrise_scene_content::ScenePlacementsAsset = serde_json::from_value(serde_json::json!({
        "schema_version": 2, "scene_id": "SCENE-b", "placements": [{
            "id": "fixture-actor", "asset_path": model_path,
            "asset_target": {"kind": "scene0", "animation_controller": controller_path},
            "translation": [0, 0, 0], "yaw_degrees": 0, "scale": [1, 1, 1]
        }]
    })).unwrap();
    fixture.write_at(scene_path, feathrise_scene_glb::write_scene_placements_glb(&formal, scene_path, None).unwrap());

    let query = |target| {
        let mut request = query_request(&fixture, target);
        request.references = true;
        let result = search(request);
        assert!(result.references && result.error.is_empty() && !result.limited && result.skipped == 0);
        result
    };
    let controller_uses = query(controller_path);
    let model_uses = query(model_path);
    assert_eq!((controller_uses.hits, model_uses.hits), (2, 4));
    assert_eq!(query("models/没有引用.glb").hits, 0);
    for (result, field) in [(&controller_uses, "asset_target/animation_controller"), (&model_uses, "asset_path")] {
        let scene = result.files.iter().find(|file| file.path == scene_path).unwrap();
        assert!(scene.identity == ContentIdentity::SceneGlb);
        assert_eq!(scene.hits.len(), 1);
        let hit = &scene.hits[0];
        assert_eq!((hit.line, hit.column), (0, 0));
        assert!(hit.snippet.contains("fixture-actor"));
        assert!(hit.snippet.starts_with("节点 ") && hit.snippet.ends_with(&format!(" · {field}")));
    }

    // 查找引用仍包含普通 JSON 的路径字段；同名文字和带斜杠的单个键不会冒充正式引用。
    for (result, path, text, target, pointers) in [
        (
            &controller_uses,
            placements_path,
            placements,
            controller_path,
            &["/placements/0/asset_target/animation_controller"][..],
        ),
        (
            &model_uses,
            controller_path,
            controller,
            model_path,
            &["/preview_model", "/layers/0/states/0/clip/path"][..],
        ),
        (&model_uses, generic_path, generic, model_path, &["/custom_path"][..]),
    ] {
        let file = result.files.iter().find(|file| file.path == path).unwrap();
        assert_eq!(file.hits.len(), pointers.len());
        for (hit, pointer) in file.hits.iter().zip(pointers) {
            assert_eq!(hit.snippet, *pointer);
            let value: String = serde_json::from_str(&text[hit.range.clone()]).unwrap();
            assert_eq!(value.split('#').next(), Some(target));
            let prefix = &text[..hit.range.start];
            assert_eq!(hit.line, prefix.bytes().filter(|&byte| byte == b'\n').count() + 1);
            assert_eq!(hit.column, prefix.rsplit('\n').next().unwrap().chars().count() + 1);
        }
        assert_eq!(std::fs::read(fixture.root.join(path)).unwrap(), text.as_bytes());
    }
}

#[test]
fn references_worker_preserves_hash_names_in_scene_json_and_rust() {
    let fixture = Fixture::new();
    let model = "scene/Tree #1.glb";
    let controller = "actors/tree.animation_controller.json";
    let scene = "scenes/a/scene.glb";
    let formal: feathrise_scene_content::ScenePlacementsAsset = serde_json::from_value(serde_json::json!({
        "schema_version": 2, "scene_id": "SCENE-a", "placements": [{
            "id": "tree", "asset_path": model,
            "asset_target": {"kind": "scene0", "animation_controller": controller},
            "translation": [0, 0, 0], "yaw_degrees": 0, "scale": [1, 1, 1]
        }]
    })).unwrap();
    fixture.write_at("Cargo.toml", "[workspace]\n");
    fixture.write_at(&format!("assets/{scene}"), feathrise_scene_glb::write_scene_placements_glb(&formal, scene, None).unwrap());
    fixture.write_at("assets/config/preset.json",
        r#"{"model_paths":["scene/Tree #1.glb#Scene0","scene/Tree #11.glb","scene/Tree.glb#副本.glb"]}"#);
    fixture.write_at("src/main.rs", r#"const MODEL: &str = "scene/Tree #1.glb#Mesh0/Primitive0";"#);

    let query = |target| {
        let mut request = query_request(&fixture, target);
        request.root = fixture.root.join("assets");
        request.references = true;
        let result = search(request);
        assert!(result.error.is_empty() && !result.limited && result.skipped == 0);
        result
    };
    // 正式摆放只把源模型记在 asset_path，控制器另有独立命中，不能拿井号前缀冒充文件。
    let result = query(model);
    assert_eq!((result.files.len(), result.hits), (3, 3));
    let placement = result.files.iter().find(|file| file.path == scene).unwrap();
    assert!(placement.hits[0].snippet.ends_with(" · asset_path"));
    let result = query(controller);
    assert_eq!(result.hits, 1);
    assert!(result.files[0].hits[0].snippet.ends_with(" · asset_target/animation_controller"));
    assert_eq!(query("scene/Tree.glb").hits, 0);
    assert_eq!(query("scene/Tree.glb#副本.glb").hits, 1);
}

#[test]
fn references_targets_are_physical_asset_paths() {
    for path in ["gltf/中文.glb", "scenes/MAP-1/terrain/height.png"] {
        assert!(valid_target(path));
    }
    for path in [
        "",
        "../a.glb",
        "/a.glb",
        "C:/a.glb",
        "gltf\\a.glb",
        "gltf/a.glb#Scene0",
    ] {
        assert!(!valid_target(path));
    }
    let mut state = AssetSearchState::default();
    state.request_references("models/a.glb".into(), "assets".into());
    state.request_references("models/a#1.glb".into(), "assets".into());
    assert!(state.open && state.reference_requested);
    assert_eq!(state.reference_target.as_deref(), Some("models/a#1.glb"));
    let hint = state.request_references("models/a#1.glb#Scene0".into(), "assets".into());
    assert!(hint.contains("无法作为资产引用"));
    assert!(state.open && !state.reference_requested);
    assert_eq!(state.reference_target.as_deref(), Some("models/a#1.glb#Scene0"));
}

fn settle(app: &mut App) {
    for _ in 0..2000 {
        app.update();
        let state = app.world().resource::<AssetSearchState>();
        if !state.reference_requested && state.task.is_none() && state.pending.is_none() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    panic!("引用扫描未结束");
}

#[test]
fn references_request_waits_for_confirmed_input_and_keeps_document_and_disk() {
    let fixture = Fixture::new();
    fixture.write_at("config/草稿.json", r#"{"asset_path":"old.glb"}"#);
    let (mut app, field) = control_app(&fixture);
    let mut doc = fixture.document_at("config/草稿.json");
    doc.edit(r#"{"asset_path":"gltf/剑.glb"}"#);
    let source = doc.source.clone();
    app.world_mut()
        .resource_mut::<DocumentState>()
        .documents
        .push(doc);
    app.world_mut()
        .resource_mut::<AssetSearchState>()
        .request_references("gltf/剑.glb".into(), fixture.root.clone());
    app.world_mut()
        .resource_mut::<EditorTextInputGuard>()
        .block_shortcuts = true;
    app.update();
    assert!(
        app.world()
            .resource::<AssetSearchState>()
            .reference_requested
    );
    assert!(app.world().resource::<AssetSearchState>().task.is_none());
    app.world_mut()
        .resource_mut::<EditorTextInputGuard>()
        .block_shortcuts = false;
    app.world_mut()
        .get_mut::<EditableText>(field)
        .unwrap()
        .queue_edit(TextEdit::Insert("候选尚待采用".into()));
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
    let state = app.world().resource::<AssetSearchState>();
    assert!(Arc::ptr_eq(
        &state.running.as_ref().unwrap().drafts[0].text,
        &source
    ));
    settle(&mut app);
    let state = app.world().resource::<AssetSearchState>();
    assert_eq!(state.current().unwrap().hits, 1);
    assert!(state.current().unwrap().files[0].dirty);
    assert!(state.hint.contains("直接引用") && !state.hint.contains("替换"));
    let docs = app.world().resource::<DocumentState>();
    assert!(docs.documents[0].dirty());
    assert!(Arc::ptr_eq(&docs.documents[0].source, &source));
    assert!(docs.expanded.is_none());
    assert!(docs.saving.is_none() && docs.saving_batch.is_empty() && docs.io.is_none());
    assert_eq!(
        std::fs::read_to_string(fixture.root.join("config/草稿.json")).unwrap(),
        r#"{"asset_path":"old.glb"}"#
    );
}

#[test]
fn references_queued_close_or_changed_root_cancels_without_automatic_resume() {
    for changed_root in [false, true] {
        let fixture = Fixture::new();
        let (mut app, _) = control_app(&fixture);
        app.world_mut()
            .resource_mut::<AssetSearchState>()
            .request_references("a.glb".into(), fixture.root.clone());
        if changed_root {
            app.world_mut().resource_mut::<DocumentState>().root = fixture.root.join("other");
        } else {
            app.world_mut().resource_mut::<DocumentContext>().open = false;
        }
        app.update();
        let state = app.world().resource::<AssetSearchState>();
        assert!(!state.reference_requested && state.task.is_none() && state.pending.is_none());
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
fn references_ctrl_shift_f_restores_text_search_and_preserves_user_options() {
    let fixture = Fixture::new();
    let (mut app, field) = control_app(&fixture);
    {
        let mut state = app.world_mut().resource_mut::<AssetSearchState>();
        state.query = "长剑".into();
        state.filter = "json,rs".into();
        state.current_folder = true;
        state.whole_word = true;
        state.case_sensitive = false;
        state.request_references("gltf/剑.glb".into(), fixture.root.clone());
    }
    {
        let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        keys.press(KeyCode::ControlLeft);
        keys.press(KeyCode::ShiftLeft);
        keys.press(KeyCode::KeyF);
    }
    app.update();
    let state = app.world().resource::<AssetSearchState>();
    assert!(
        state.reference_target.is_none() && !state.reference_requested && state.pending.is_none()
    );
    assert_eq!(
        (&state.query, &state.filter),
        (&"长剑".to_string(), &"json,rs".to_string())
    );
    assert!(state.current_folder && state.whole_word && !state.case_sensitive);
    assert_eq!(app.world().resource::<InputFocus>().get(), Some(field));
}

#[test]
fn references_latest_target_waits_for_the_cancelled_slot_and_folder_changes_do_not_invalidate() {
    let fixture = Fixture::new();
    fixture.write_at("config/data.json", r#"{"asset_path":"b.glb"}"#);
    let (mut app, _) = control_app(&fixture);
    let (release, receiver) = std::sync::mpsc::channel();
    let old = query_request(&fixture, "旧搜索");
    let cancel = old.cancel.clone();
    {
        let mut state = app.world_mut().resource_mut::<AssetSearchState>();
        state.open = true;
        state.ticket = 1;
        state.current_folder = true;
        state.running = Some(old);
        state.task = Some(IoTaskPool::get().spawn(async move {
            receiver.recv().unwrap();
            SearchResult {
                ticket: 1,
                ..default()
            }
        }));
        state.request_references("a.glb".into(), fixture.root.clone());
        state.request_references("b.glb".into(), fixture.root.clone());
    }
    app.update();
    assert!(cancel.load(std::sync::atomic::Ordering::Relaxed));
    let state = app.world().resource::<AssetSearchState>();
    assert!(state.task.is_some());
    assert_eq!(state.pending.as_ref().unwrap().query, "b.glb");
    release.send(()).unwrap();
    settle(&mut app);
    app.world_mut()
        .resource_mut::<feathrise_editor_file_manager_model::catalog::EditorAssetCatalog>()
        .current_folder = "gltf".into();
    app.update();
    assert_eq!(
        app.world()
            .resource::<AssetSearchState>()
            .current()
            .unwrap()
            .hits,
        1
    );
}

#[test]
fn references_external_location_uses_available_ide_and_exact_position_without_internal_jump() {
    use feathrise_editor_scene_model::external_files::{ExternalEditor, ExternalEditors, OpenExternalFile};
    let fixture = Fixture::new();
    fixture.write_at(
        "config/中文配置.json",
        "{\n  \"备注\":\"中文\",\n  \"model_path\": \"gltf/剑.glb\"\n}",
    );
    for (ide, in_project) in ExternalEditor::ALL.into_iter().flat_map(|ide| [false, true].map(|in_project| (ide, in_project))) {
        let mut request = query_request(&fixture, "gltf/剑.glb");
        request.references = true;
        let result = search(request);
        assert_eq!(
            (result.files[0].hits[0].line, result.files[0].hits[0].column),
            (3, 17)
        );
        let (mut app, _) = control_app(&fixture);
        app.insert_resource(ExternalEditors::for_tests(&[ide]));
        {
            let mut state = app.world_mut().resource_mut::<AssetSearchState>();
            state.open = true;
            state.ticket = 1;
            state.reference_target = Some("gltf/剑.glb".into());
            state.result = Some(Arc::new(result));
        }
        let button = app
            .world_mut()
            .spawn((
                SearchAction::External {
                    ticket: 1,
                    index: 1,
                    editor: ide,
                    in_project,
                },
                feathrise_editor_ui::EditorButtonClick::triggered(), UiInteraction::Pressed,
            ))
            .id();
        app.update();
        let requests: Vec<_> = app
            .world_mut()
            .resource_mut::<Messages<OpenExternalFile>>()
            .drain()
            .collect();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].path, "config/中文配置.json");
        assert_eq!(requests[0].action.editor(), Some(ide));
        assert_eq!(requests[0].action.in_project(), in_project);
        assert_eq!(requests[0].action.location(), Some((3, 17)));
        assert!(app.world().resource::<DocumentState>().expanded.is_none());
        assert!(
            app.world()
                .resource::<SearchIntent>()
                .open
                .is_none()
        );
        *app.world_mut().get_mut::<UiInteraction>(button).unwrap() = UiInteraction::None;
        app.update();
        app.insert_resource(ExternalEditors::default());
        *app.world_mut().get_mut::<UiInteraction>(button).unwrap() = UiInteraction::Pressed;
        app.world_mut().entity_mut(button).insert(feathrise_editor_ui::EditorButtonClick::triggered());
        app.update();
        assert!(
            app.world()
                .resource::<Messages<OpenExternalFile>>()
                .is_empty()
        );
    }
}

#[test]
fn references_results_are_limited_locatable_and_invalidated_when_the_draft_changes() {
    let fixture = Fixture::new();
    fixture.write_at(
        "config/large.json",
        format!(
            "{{\"asset_paths\":[{}]}}",
            vec!["\"a.glb\""; 1030].join(",")
        ),
    );
    let (mut app, _) = control_app(&fixture);
    app.world_mut()
        .resource_mut::<DocumentState>()
        .documents
        .push(fixture.document_at("config/large.json"));
    app.world_mut()
        .resource_mut::<AssetSearchState>()
        .request_references("a.glb".into(), fixture.root.clone());
    settle(&mut app);
    let state = app.world().resource::<AssetSearchState>();
    assert_eq!(state.current().unwrap().hits, 1024);
    assert!(state.current().unwrap().limited);
    assert!(state.hint.contains("仍可定位") && !state.hint.contains("替换"));
    app.world_mut().resource_mut::<DocumentState>().documents[0].edit(r#"{"asset_path":"b.glb"}"#);
    app.update();
    assert!(
        app.world()
            .resource::<AssetSearchState>()
            .current()
            .is_none()
    );
    assert!(app.world().resource::<DocumentState>().documents[0].dirty());
}
