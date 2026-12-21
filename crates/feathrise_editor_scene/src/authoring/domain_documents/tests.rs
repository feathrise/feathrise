//! 真实场景线性历史。领域只能提交自己预览过的版本，不能截断其他作者工具的记录。

use super::*;

fn change(before: u32) -> DomainChange {
    DomainChange { domain: "points", before: Some(Arc::new(before)), after: Arc::new(before + 1) }
}

#[test]
fn domain_changes_preserve_other_tools_past_the_old_256_entry_limit() {
    let mut session = EditorAuthoringSession::default();
    let mut retirement = AuthoringRetirement::default();
    session.undo.push(EditorCommand::TerrainChanged(Vec::new()));
    for value in 0..257 {
        session.record_domain_change(change(value), &mut retirement);
    }
    assert!(session.preview_domain_history("other", true).is_err());
    for value in (0..257_u32).rev() {
        let (target, preview) = session.preview_domain_history("points", true).unwrap();
        assert_eq!(target.downcast_ref::<u32>(), Some(&value));
        session.commit_domain_history(&preview).unwrap();
    }
    assert!(matches!(session.undo.last(), Some(EditorCommand::TerrainChanged(_))));
    assert!(session.preview_domain_history("points", true).is_err());
    assert_eq!(session.redo.len(), 257);
    let (target, preview) = session.preview_domain_history("points", false).unwrap();
    assert_eq!(target.downcast_ref::<u32>(), Some(&1));
    session.commit_domain_history(&preview).unwrap();
    assert_eq!(session.redo.len(), 256);
    session.record_domain_change(change(1), &mut retirement);
    assert_eq!(session.undo.len(), 3);
    assert!(session.redo.is_empty());
}

#[test]
fn domain_commit_rejects_a_replaced_entry_at_the_same_depth_or_a_late_result() {
    let mut session = EditorAuthoringSession::default();
    let mut retirement = AuthoringRetirement::default();
    session.record_domain_change(change(1), &mut retirement);
    let (_, stale) = session.preview_domain_history("points", true).unwrap();
    let mut reopened = EditorAuthoringSession::default();
    reopened.record_domain_change(change(1), &mut retirement);
    assert!(!stale.current(&reopened));
    assert!(reopened.commit_domain_history(&stale).is_err());
    assert_eq!(reopened.undo.len(), 1);
    session.pop_undo();
    session.record_domain_change(change(2), &mut retirement);
    assert!(session.commit_domain_history(&stale).is_err());
    let (target, late) = session.preview_domain_history("points", true).unwrap();
    assert_eq!(target.downcast_ref::<u32>(), Some(&2));
    session.revision += 1;
    assert!(session.commit_domain_history(&late).is_err());
    assert_eq!(session.undo.len(), 1);
    assert!(session.redo.is_empty());
}
