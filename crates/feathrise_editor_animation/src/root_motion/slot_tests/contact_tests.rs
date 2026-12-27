//! 使用 P11 的真实空目标和单槽。拒绝沿用同路径重开的武器或盘上被替换的输入。
use super::*;
use crate::{kinematics::contact::tests::sword, resources::AnimationDocumentVersion};
use feathrise_editor_animation_model::retarget::contact::ContactRequest;

fn start_comparison() -> (App, TemporaryDirectory, PathBuf) {
    let (mut app, dir, source) = setup();
    let path = dir.0.join("试剑.glb");
    fs::write(&path, sword(Some(3.)).encode().unwrap()).unwrap();
    {
        let mut editor = app.world_mut().resource_mut::<AnimationEditorState>();
        let session = Session::new(AnimationDocument::load(&path).unwrap());
        let request = ContactRequest::Sword {
            path: path.clone(),
            grip_node: 1,
            document: session.document.clone(),
            version: AnimationDocumentVersion::capture(&session),
        };
        editor.sessions.insert(path.clone(), session);
        let snapshot = editor.sessions[&source].document.clone();
        slot::preview_trial(&mut editor, &source, &snapshot, 0, true, Some(request)).unwrap();
    }
    (app, dir, path)
}

#[test]
fn repair_on_parked_weapon_blocks_the_same_frame_comparison() {
    use crate::quality::repair;
    let (mut app, dir) = repair::tests::fixture();
    let weapon = {
        let editor = state(&app);
        let path = editor.active.clone().unwrap();
        let session = &editor.sessions[&path];
        ContactRequest::Sword {
            path,
            grip_node: 1,
            version: AnimationDocumentVersion::capture(session),
            document: session.document.clone(),
        }
    };
    repair::tests::start_preview(&mut app);
    let mut editor = app.world_mut().resource_mut::<AnimationEditorState>();
    let path = dir.0.join("接触目标.glb");
    let model = Session::new(translation_only());
    let clip = model.document.clone();
    editor.sessions.insert(path.clone(), model);
    editor.active = Some(path.clone());
    let error =
        slot::preview_trial(&mut editor, &path, &clip, 0, true, Some(weapon.clone())).unwrap_err();
    assert!(error.contains("缩放修复预览"), "{error}");
    assert!(editor.pending.is_none() && editor.mix.is_none() && repair::active(&editor));
    assert_eq!(editor.sessions[&path].cursor, 0);
    repair::cancel(&mut editor);
    editor.check_contact_input(&weapon).unwrap();
}

#[test]
fn switch_and_locate_preserve_the_trial_and_append_only_the_selected_version() {
    let (mut app, dir, weapon) = start_comparison();
    run_until_idle(&mut app);
    let selected = {
        let mut editor = app.world_mut().resource_mut::<AnimationEditorState>();
        assert!(editor.mix_preview().is_some(), "{}", editor.status);
        let after = editor.mix_preview().unwrap().clip.clone();
        editor.seek(0.375);
        slot::select(&mut editor, false).unwrap();
        assert_eq!(editor.position(), 0.375);
        assert!(!Arc::ptr_eq(&after, &editor.mix_preview().unwrap().clip));
        slot::locate_miss(&mut editor).unwrap();
        assert!(!editor.playing);
        let time = editor.position();
        let trial = editor.trial_draft().unwrap().preview.as_ref().unwrap();
        let view = trial.motion.as_ref().unwrap().comparison.as_ref().unwrap();
        assert!(view.report.misses.iter().any(|m| m.time == time));
        slot::select(&mut editor, true).unwrap();
        assert_eq!(editor.position(), time);
        assert!(Arc::ptr_eq(&after, &editor.mix_preview().unwrap().clip));
        slot::confirm(&mut editor).unwrap();
        after
    };
    run_until_idle(&mut app);
    let editor = state(&app);
    let current = editor.current().unwrap();
    assert_eq!(current.cursor, 1, "{}", editor.status);
    assert_eq!(current.document.clips[0], *selected);
    assert_eq!(editor.sessions[&weapon].cursor, 0);
    assert!(
        AnimationDocument::load(&dir.0.join(FILE))
            .unwrap()
            .clips
            .is_empty()
    );
}

#[test]
fn stale_weapon_session_or_disk_replacement_blocks_publish_and_commit() {
    for before_commit in [false, true] {
        let (mut app, _dir, path) = start_comparison();
        if before_commit {
            run_until_idle(&mut app);
            fs::write(&path, sword(None).encode().unwrap()).unwrap();
            slot::confirm(&mut app.world_mut().resource_mut::<AnimationEditorState>()).unwrap();
        } else {
            app.update();
            let mut editor = app.world_mut().resource_mut::<AnimationEditorState>();
            assert!(editor.rig_bake.is_some());
            // 即使文档 Arc 相同，作者会话身份换代也应撤销迟到结果。
            let mut replacement = Session::new(AnimationDocument::load(&path).unwrap());
            replacement.document = editor.sessions[&path].document.clone();
            editor.sessions.insert(path, replacement);
        }
        run_until_idle(&mut app);
        let editor = state(&app);
        assert!(editor.mix_preview().is_none());
        assert!(editor.current().unwrap().document.clips.is_empty());
        assert_eq!(editor.current().unwrap().cursor, 0);
        if before_commit {
            assert!(editor.status.contains("磁盘"), "{}", editor.status);
        }
    }
}
