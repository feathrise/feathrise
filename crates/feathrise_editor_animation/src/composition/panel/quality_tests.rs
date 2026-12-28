//! 左树双击、快捷键与材质槽共用同一份缩放异常草稿，检验报告版本和写入保护。
use super::*;
use crate::{
    data::{ContentItem, MaterialSlot, tests::TemporaryDirectory},
    drive, editor_tests::run_until_idle,
    quality::repair::{cancel, tests::{fixture, start_preview}},
    resources::Session,
};

pub(super) fn panel(item: ContentItem) -> (App, TemporaryDirectory, PathBuf) {
    let (mut app, directory) = fixture();
    let path = app.world().resource::<AnimationEditorState>().source().unwrap().to_owned();
    let mut selection = GlbTreeSelection::default();
    selection.select(path.clone(), Some(item), false, false, false);
    app.insert_resource(selection)
        .init_resource::<State>()
        .init_resource::<GlbObjectMenu>()
        .add_message::<GlbObjectCommand>()
        .init_resource::<GarmentClipboard>()
        .init_resource::<ButtonInput<KeyCode>>()
        .add_systems(Update, (input.before(drive::drive), sync.after(drive::drive)));
    app.world_mut().spawn((
        GlbTreeRow { path: path.clone(), item }, InheritedVisibility::VISIBLE,
        RelativeCursorPosition { cursor_over: true, normalized: Some(Vec2::ZERO) },
    ));
    // 首帧绑定模型文档，下一帧由原输入系统消费同文件的侧栏选区。
    app.update();
    app.update();
    (app, directory, path)
}

fn shortcut(app: &mut App, key: KeyCode) {
    let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
    keys.press(KeyCode::ControlLeft);
    keys.press(key);
    app.update();
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().reset_all();
    run_until_idle(app);
}

#[test]
fn open_tree_clip_waits_for_the_matching_draft_and_consumes_only_once() {
    let clip = |id| ContentItem { kind: ContentKind::Animation, id };
    let (mut app, _directory, path) = panel(clip(0));
    let current = app.world().resource::<AnimationEditorState>().document_snapshot().unwrap();
    let old = Arc::new((*current).clone());
    let mut pick = app.world_mut().resource_mut::<GlbTreeSelection>();
    pick.select(path, Some(clip(1)), false, false, true);
    pick.bind_primary(Some(Arc::downgrade(&old)));
    app.update();
    assert_eq!(app.world().resource::<AnimationEditorState>().active_clip(), 0);
    let mut pick = app.world_mut().resource_mut::<GlbTreeSelection>();
    assert!(pick.open && pick.retain_verified_primary(Some(Arc::downgrade(&current))));
    run_until_idle(&mut app);
    assert_eq!(app.world().resource::<AnimationEditorState>().active_clip(), 1);
    assert!(!app.world().resource::<GlbTreeSelection>().open);
}

#[test]
fn opening_another_clip_keeps_the_page_until_a_key_edit_or_undo() {
    use crate::{
        clip_management::quality_tests::{click, press},
        components::{AnimationAction, QualityAction},
        quality,
    };
    let (mut app, _directory, path) = panel(ContentItem { kind: ContentKind::Animation, id: 0 });
    app.add_systems(Update, crate::control::input.before(input));
    let original = app.world().resource::<AnimationEditorState>().document_snapshot().unwrap();
    start_preview(&mut app);
    // 树行双击沿用正式的只读入口。切片段撤销临时姿势，但不重查、不丢页码。
    for id in [1, 0] {
        let page = quality::current(app.world().resource()).unwrap().index;
        app.world_mut().resource_mut::<GlbTreeSelection>().select(
            path.clone(), Some(ContentItem { kind: ContentKind::Animation, id }), false, false, true,
        );
        run_until_idle(&mut app);
        let state = app.world().resource::<AnimationEditorState>();
        assert_eq!(state.active_clip(), id);
        assert!(!state.editing_animation() && quality::current(state).is_none());
        assert!(state.quality_preview.is_none() && state.current().unwrap().history.is_empty());
        press(&mut app, AnimationAction::ToggleEditing);
        let state = app.world().resource::<AnimationEditorState>();
        assert_eq!(quality::current(state).unwrap().index, page);
        assert!(state.quality_preview.is_none() && Arc::ptr_eq(&state.current().unwrap().document, &original));
        if id == 1 {
            click(&mut app, QualityAction::Next);
            assert_eq!(quality::current(app.world().resource()).unwrap().index, page + 1);
        }
    }

    // 真正插帧使原报告失效。重新检查后再撤销，两个版本的报告都不能复活。
    click(&mut app, QualityAction::Previous);
    click(&mut app, QualityAction::Locate);
    let row = app.world().resource::<AnimationEditorState>().current().unwrap().channel.unwrap();
    assert!(original.clips[0].channels[row].key_at(0.125).is_none());
    app.world_mut().resource_mut::<AnimationEditorState>().seek(0.125);
    press(&mut app, AnimationAction::InsertKey);
    let state = app.world().resource::<AnimationEditorState>();
    let session = state.current().unwrap();
    assert_eq!(session.cursor, 1, "{}", state.status);
    assert!(session.document.clips[0].channels[row].key_at(0.125).is_some());
    assert!(state.quality.is_none());
    quality::start(&mut app.world_mut().resource_mut::<AnimationEditorState>());
    run_until_idle(&mut app);
    assert!(quality::current(app.world().resource()).is_some());
    press(&mut app, AnimationAction::Undo);
    assert!(app.world().resource::<AnimationEditorState>().quality.is_none());
    press(&mut app, AnimationAction::ToggleEditing);
    press(&mut app, AnimationAction::ToggleEditing);
    let state = app.world().resource::<AnimationEditorState>();
    let session = state.current().unwrap();
    assert!(state.editing_animation() && state.quality.is_none());
    assert_eq!((session.cursor, session.history.len()), (0, 1));
    assert_eq!(session.document.clips, original.clips);
}

#[test]
fn tree_clipboard_can_only_import_the_copied_clip_after_preview_ends() {
    let (mut app, _directory, path) = panel(ContentItem { kind: ContentKind::Animation, id: 0 });
    shortcut(&mut app, KeyCode::KeyC);
    let copied = app.world().resource::<State>().copied.clone().expect("树行 Ctrl+C 应冻结真实片段");
    let disk = std::fs::read(&path).unwrap();
    start_preview(&mut app);
    shortcut(&mut app, KeyCode::KeyV);
    let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
    assert!(state.status.contains("缩放修复") && state.previewing_quality(&path));
    assert!(state.composition_ticket.is_none() && !state.can_create_clip());
    let s = state.current().unwrap();
    assert!(Arc::ptr_eq(&s.document, &copied.document) && s.history.is_empty() && !s.dirty());
    cancel(&mut state);
    shortcut(&mut app, KeyCode::KeyV);
    let state = app.world().resource::<AnimationEditorState>();
    let s = state.current().unwrap();
    assert_eq!((s.document.clips.len(), s.cursor), (3, 1), "{}", state.status);
    assert_eq!(std::fs::read(path).unwrap(), disk);
}

fn drop_slot(app: &mut App, material: usize) {
    app.world_mut().resource_scope(|world, mut panel: Mut<State>| {
        material::drop_material(&mut panel, &mut world.resource_mut::<AnimationEditorState>(), material, 0);
    });
    run_until_idle(app);
}

#[test]
fn material_slot_history_and_save_protect_only_the_preview_source() {
    let (mut app, directory, path) = panel(ContentItem { kind: ContentKind::Node, id: 1 });
    let disk = std::fs::read(&path).unwrap();
    let slot = MaterialSlot { node: 1, primitive: 0 };
    drop_slot(&mut app, 1);
    let before = app.world().resource::<AnimationEditorState>().document_snapshot().unwrap();
    assert_eq!(before.slot_material(slot), Some(Some(1)));
    start_preview(&mut app);
    drop_slot(&mut app, 0);
    for button in [Button::Undo, Button::Save] {
        app.world_mut().spawn((button, EditorButtonClick::triggered()));
        run_until_idle(&mut app);
        let state = app.world().resource::<AnimationEditorState>();
        let s = state.current().unwrap();
        assert!(state.previewing_quality(&path) && s.dirty() && s.cursor == 1);
        assert!(Arc::ptr_eq(&before, &s.document) && state.project_save_receipt.is_none());
        assert_eq!(std::fs::read(&path).unwrap(), disk);
    }

    // 直接调用保存入口也要复验来源，不能把另一个标签的同名动作一起冻结。
    let other = directory.0.join("other.glb");
    std::fs::write(&other, &disk).unwrap();
    let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
    assert!(drive::launch_save(&mut state, &path, None).unwrap_err().contains("缩放修复"));
    state.sessions.insert(other.clone(), Session::new(AnimationDocument::load(&other).unwrap()));
    drive::launch_save(&mut state, &other, None).unwrap();
    assert_eq!(state.work.as_ref().unwrap().path, other);
    run_until_idle(&mut app);
    cancel(&mut app.world_mut().resource_mut::<AnimationEditorState>());
    app.world_mut().spawn((Button::Save, EditorButtonClick::triggered()));
    run_until_idle(&mut app);
    let saved = AnimationDocument::load(&path).unwrap();
    assert_eq!(saved.slot_material(slot), Some(Some(1)));
    assert!(!app.world().resource::<AnimationEditorState>().current().unwrap().dirty());
}
