//! 验证投影只读原记录，切签、分支、保存回执与原生正文归属都不依赖当前选择。

use super::*;
use crate::{
    authoring::{BuildingPlacementChange, BuildingTerrainChange, CourtyardBatchChange, EditorCommand, HeightChange},
    resources::SceneEditorState,
    ui::action_availability::test_editor_app,
};
use bevy::{ecs::system::RunSystemOnce, prelude::*};
use feathrise_editor_animation_model::{data::tests::test_document, resources::Edit};
use feathrise_editor_core::{PresetWorkspaceState, PresetWorkspaceTab};
use feathrise_editor_documents_model::session::{DocumentState, history::fixture_document};
use feathrise_scene_content::{MeshLodMode, MeshLodPolicy, ScenePlacementRecord, TerrainId};
use std::sync::Arc;
use EditorLocale::{Chinese, English};

fn placement(id: &str) -> ScenePlacementRecord {
    serde_json::from_value(serde_json::json!({
        "id": id, "asset_path": "models/test.glb", "translation": [1.0, 0.0, 3.0],
        "yaw_degrees": 0.0, "scale": [1.0, 1.0, 1.0]
    })).unwrap()
}

#[test]
fn building_and_nonempty_foundation_use_one_row_and_keep_their_terrain_after_undo() {
    let mut app = test_editor_app(true);
    let mut before = placement("house07");
    Arc::make_mut(&mut before.editor).name = "东街 07 号".into();
    let mut after = before.clone();
    after.translation[0] += 2.;
    let mut change = BuildingTerrainChange {
        placement: BuildingPlacementChange::Changed { record_index: 0, before, after },
        heights: Vec::new(),
    };
    let empty = EditorCommand::BuildingTerrainChanged(Box::new(change.clone()));
    assert!(!scene::describe(&empty, Chinese).contains("地基"));
    change.heights.push(HeightChange { index: 7, before: 1., after: 2. });
    let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
    session.undo.push(EditorCommand::TerrainCanvas {
        id: TerrainId::parse("street").unwrap(),
        command: Arc::new(EditorCommand::BuildingTerrainChanged(Box::new(change))),
    });
    session.redo.push(EditorCommand::PlacementFolderAdded("later".into()));
    app.world_mut().resource_mut::<SceneEditorState>().dirty = true;
    let key = app.world_mut().run_system_once(|inputs: EditorActionInputs, editor: Res<SceneEditorState>| {
        let history = inputs.history(&inputs.snapshot(&editor, None)).unwrap();
        assert_eq!((history.cursor, history.len, history.saved()), (1, 2, None));
        let line = history.next(EditorAction::Undo, Chinese).unwrap();
        assert!(line.contains("移动") && line.contains("东街 07 号") && line.contains("整平地基") && line.contains("street"));
        assert_eq!(history.row(1, Chinese), Some(line));
        assert!(history.next(EditorAction::Redo, English).unwrap().contains("later"));
        assert!(history.row(0, Chinese).is_none() && history.row(3, Chinese).is_none());
        history.key()
    }).unwrap();
    let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
    let moved = session.pop_undo().unwrap();
    session.redo.push(moved);
    app.world_mut().run_system_once(move |inputs: EditorActionInputs, editor: Res<SceneEditorState>| {
        let history = inputs.history(&inputs.snapshot(&editor, None)).unwrap();
        assert!(!history.matches(&key));
        assert_eq!((history.cursor, history.len, history.saved()), (0, 2, None));
        assert!(history.next(EditorAction::Undo, English).is_none());
        assert!(history.next(EditorAction::Redo, English).unwrap().contains("level foundation"));
        assert!(history.row(2, Chinese).unwrap().contains("later"));
    }).unwrap();
}

#[test]
fn central_tab_and_visible_side_text_keep_separate_history_owners() {
    let mut app = test_editor_app(true);
    let mut doc = fixture_document("{}");
    doc.edit("{ }");
    app.insert_resource(DocumentState {
        active: Some(doc.path.clone()), documents: vec![doc], visible: true, ..default()
    });
    let read = |inputs: EditorActionInputs, editor: Res<SceneEditorState>| {
        let status = inputs.snapshot(&editor, None);
        let current = inputs.history(&status).map(|h| (h.title().to_owned(), h.saved(), h.len));
        let local = inputs.local_history().map(|h| h.title().to_owned());
        (current, local)
    };
    let (current, local) = app.world_mut().run_system_once(read).unwrap();
    let (title, saved, len) = current.unwrap();
    assert_ne!(title, "history.json");
    assert_eq!((saved, len), (None, 0)); // 临时夹具没有经过正式加载，不能只凭空栈断言已保存。
    assert_eq!(local.as_deref(), Some("history.json"));
    app.world_mut().resource_mut::<PresetWorkspaceState>().active_tab = PresetWorkspaceTab::Document;
    app.world_mut().resource_mut::<DocumentState>().central_active = true;
    let (current, _) = app.world_mut().run_system_once(read).unwrap();
    assert_eq!(current.unwrap(), ("history.json".to_owned(), Some(0), 1));
    app.world_mut().resource_mut::<DocumentState>().visible = false;
    assert_eq!(app.world_mut().run_system_once(read).unwrap(), (None, None));
}

#[test]
fn scene_save_point_follows_the_confirmed_prefix_only() {
    let mut app = test_editor_app(true);
    let editor = SceneEditorState::default();
    let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
    let saved = |s: &EditorAuthoringSession| History::scene(s, true).unwrap().saved();
    let operation = || EditorCommand::PlacementFolderAdded("商铺".into());
    session.confirm_history_start(&editor);
    assert_eq!(History::scene(&session, false).unwrap().saved(), Some(0));
    assert_eq!(saved(&session), None); // 有未入栈的修改时，干净的旧起点不是当前数据。
    session.push_history_branch(operation());
    let key = History::scene(&session, true).unwrap().key();
    let prior = session.pop_undo().unwrap();
    session.redo.push(prior);
    assert_eq!(saved(&session), Some(0));
    session.push_history_branch(operation());
    assert!(session.redo.is_empty());
    assert!(!History::scene(&session, true).unwrap().matches(&key));
    assert_eq!(saved(&session), Some(0));
    session.undo.retain(|_| true);
    assert_eq!(saved(&session), Some(0));
    session.undo.retain(|_| false);
    session.push_history_branch(operation());
    assert_eq!(saved(&session), None);
    session.clear_history(None);
    assert!(!session.undo.saved_start());
    session.record_successful_save(&editor);
    session.push_history_branch(operation());
    session.push_history_branch(operation());
    assert_eq!(saved(&session), Some(0));
    drop(session.undo.drain_prefix(1));
    assert_eq!(saved(&session), None);
    session.clear_history(None);
    session.confirm_history_start(&editor);
    session.undo.clear(); // 即使空栈再次清空，也必须撤销原件提供的锚点。
    assert!(!session.undo.saved_start());
}

#[test]
fn same_cursor_refreshes_when_a_file_gate_revokes_the_anchor_or_the_scene_changes() {
    let mut app = test_editor_app(true);
    let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
    session.confirm_history_start(&SceneEditorState::default());
    session.undo.push(EditorCommand::PlacementFolderAdded("一".into()));
    let key = History::scene(&session, true).unwrap().key();
    let original = session.draft.as_ref().unwrap().scene_id.clone();
    let other = SceneId::parse("MAP-other").unwrap();
    session.forget_history_start_for(&other);
    assert!(History::scene(&session, true).unwrap().matches(&key));
    session.draft.as_mut().unwrap().scene_id = other;
    assert!(!History::scene(&session, true).unwrap().matches(&key));
    session.draft.as_mut().unwrap().scene_id = original.clone();
    session.forget_history_start_for(&original);
    let history = History::scene(&session, true).unwrap();
    assert!(!history.matches(&key));
    assert_eq!((history.cursor, history.len, history.saved()), (1, 1, None));
}

#[test]
fn text_save_follows_content_through_travel_and_disappears_on_a_new_branch() {
    let mut doc = fixture_document("a");
    doc.edit("ab");
    let key = History::text(&doc).key();
    doc.saved_revision = doc.content_revision();
    assert!(!History::text(&doc).matches(&key));
    doc.edit("abc");
    assert_eq!(History::text(&doc).saved(), Some(1));
    let saved = History::text(&doc).key();
    doc.external.observed = Some(feathrise_editor_documents_model::session::external::types::ExternalIdentity::Unavailable("missing".into()));
    assert!(!History::text(&doc).matches(&saved));
    assert_eq!(History::text(&doc).saved(), None);
    doc.external.observed = None;
    doc.travel(false);
    doc.travel(false);
    let history = History::text(&doc);
    assert_eq!(history.saved(), Some(1));
    assert!(history.next(EditorAction::Redo, English).unwrap().contains("1 → 2"));
    doc.edit("new");
    assert_eq!(History::text(&doc).saved(), None);
    assert_eq!(History::text(&doc).len, 1);
}

#[test]
fn glb_uses_the_author_file_cursor_and_never_adds_a_pose_entry() {
    let mut session = Session::new(test_document());
    session.history.push(Edit::Interpolation {
        clip: 1, channel: 3, before: "STEP".into(), after: "LINEAR".into(),
    });
    session.cursor = 1;
    let key = History::model("motion.glb", &session).key();
    session.pose = Some(default());
    let history = History::model("motion.glb", &session);
    assert!(!history.matches(&key));
    assert_eq!((history.title(), history.len, history.saved()), ("motion.glb", 1, Some(0)));
    assert!(history.next(EditorAction::Undo, Chinese).unwrap().contains("临时姿势"));
    assert!(history.row(1, English).unwrap().contains("Channel 3"));
    session.pose = None;
    session.saved_cursor = Some(1);
    assert!(!History::model("motion.glb", &session).matches(&key));
    session.cursor = 0;
    let history = History::model("motion.glb", &session);
    assert_eq!(history.saved(), Some(1));
    assert_eq!(history.next(EditorAction::Redo, English), history.row(1, English));
}

#[test]
fn display_lod_batch_counts_only_the_changed_records() {
    let changes = ["box10", "box50"].into_iter().enumerate().map(|(index, id)| {
        let before = placement(id);
        let mut after = before.clone();
        after.mesh_lod = Some(MeshLodPolicy { display: MeshLodMode::Disabled, ..default() });
        (index, before, after)
    }).collect();
    let command = EditorCommand::CourtyardBatch(Arc::new(CourtyardBatchChange::new(Vec::new(), changes).unwrap()));
    assert_eq!(scene::describe(&command, Chinese), "修改显示 LOD × 2 · box10");
    assert_eq!(scene::describe(&command, English), "Change display LOD × 2 · box10");
}
