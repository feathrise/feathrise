//! 不同作者有独立的写入和采用时序，迟到结果必须仍属于原请求。
use super::*;
use crate::project_save::{SaveOwner, SaveDocument};

fn receipt(owner: u64, ticket: u64, state: SaveState) -> Arc<[SaveFile]> {
    let mut file = SaveFile::planned(SaveDocument {
        kind: SaveKind::Animation, key: "same.glb".into(), owner: SaveOwner::Generation(owner),
        revision: 3, ticket,
    }, "assets/same.glb".into(), "独立 GLB");
    file.state = state;
    Arc::from([file])
}

#[test]
fn pending_adoption_updates_its_own_row_after_another_writer() {
    let mut report = ProjectSaveReport::default();
    let (mut a, mut b) = (SaveWatch::default(), SaveWatch::default());
    report.begin_project();
    report.observe(&mut a, SaveScope::Current, &receipt(1, 1, SaveState::PendingAdoption));
    report.observe(&mut b, SaveScope::Documents, &receipt(2, 1, SaveState::Conflict));
    let adopted = receipt(1, 1, SaveState::Written);
    report.observe(&mut a, SaveScope::Current, &adopted);
    let revision = report.revision();
    report.observe(&mut a, SaveScope::Current, &adopted);
    assert_eq!(revision, report.revision());
    assert_eq!(report.scope(), SaveScope::Project);
    assert_eq!(report.files().map(|row| row.state).collect::<Vec<_>>(),
        [SaveState::Written, SaveState::Conflict]);
}

#[test]
fn reopening_and_resaving_never_accept_the_previous_adoption() {
    for (owner, ticket) in [(2, 1), (1, 2)] {
        let mut report = ProjectSaveReport::default();
        let (mut a, mut b) = (SaveWatch::default(), SaveWatch::default());
        report.observe(&mut a, SaveScope::Current, &receipt(1, 1, SaveState::PendingAdoption));
        report.begin_project();
        report.observe(&mut b, SaveScope::Documents, &receipt(owner, ticket, SaveState::Written));
        report.finish_project();
        let revision = report.revision();
        report.observe(&mut a, SaveScope::Current, &receipt(1, 1, SaveState::Failed));
        assert_eq!(report.revision(), revision);
        assert_eq!(report.files().count(), 1);
        assert_eq!(report.files().next().unwrap().document.ticket, ticket);
        report.observe(&mut b, SaveScope::Current, &receipt(owner, ticket+1, SaveState::Unchanged));
        assert_eq!(report.scope(), SaveScope::Current);
        assert_eq!(report.files().count(), 1);
        assert_eq!(report.files().next().unwrap().state, SaveState::Unchanged);
    }
}

#[test]
fn cancellation_keeps_the_written_prefix_and_skips_only_the_unstarted_tail() {
    let mut report = ProjectSaveReport::default();
    let mut watch = SaveWatch::default();
    report.begin_project();
    let files = (0..4).map(|i| receipt(i, 0, SaveState::Planned)[0].clone()).collect();
    let mut drafts = AnimationCloseDrafts::default();
    drafts.files = files;
    let drafts = Arc::new(drafts);
    report.observe(&mut watch, SaveScope::Current, &receipt(0, 1, SaveState::Written));
    report.skip_remaining(vec![], Some((drafts.clone(), 1)));
    report.finish_project();
    assert_eq!(report.files().map(|row| row.state).collect::<Vec<_>>(),
        [SaveState::Written, SaveState::Skipped, SaveState::Skipped, SaveState::Skipped]);
    assert!(drafts.files.iter().all(|file| file.state == SaveState::Planned));
}

#[test]
fn changed_scene_cannot_shift_the_shared_global_into_the_next_group() {
    let planned = |kind, key: &str, revision| SaveFile::planned(
        SaveDocument {
            kind, key: key.into(), owner: SaveOwner::Project, revision, ticket: 0,
        },
        key.into(),
        "场景关联文档",
    );
    let global = planned(SaveKind::Global, "global", 3);
    let scene_a = planned(SaveKind::Scene, "a", 4);
    let scene_b = planned(SaveKind::Scene, "b", 5);
    let mut seen = false;
    let mut a = SaveTargets::new(Arc::from([global.clone(), scene_a.clone()]), &mut seen);
    let mut b = SaveTargets::new(Arc::from([global.clone(), scene_b.clone()]), &mut seen);
    let independent = SaveTargets::new(Arc::from([global.clone()]), &mut seen);
    assert!(!a.complete_scene(Arc::from([global.clone(), planned(SaveKind::Scene, "a", 6)])));
    assert!(!a.complete_scene(Arc::from([planned(SaveKind::Global, "global", 4), scene_a])));
    let mut linked = scene_b.clone();
    linked.path = "b/model.glb".into();
    assert!(b.complete_scene(Arc::from([global, scene_b, linked])));
    let mut report = ProjectSaveReport::default();
    report.begin_project();
    report.skip_remaining([a, b, independent], None);
    report.finish_project();
    assert_eq!(report.files().map(|file| {
        assert_eq!(file.state, SaveState::Skipped);
        (file.path.clone(), file.document.revision)
    }).collect::<Vec<_>>(), [
        ("global".into(), 3), ("a".into(), 4), ("b".into(), 5), ("b/model.glb".into(), 5),
    ]);
}

#[test]
fn messages_preserve_first_issue_across_independent_tickets_and_late_adoption() {
    let mut report = ProjectSaveReport::default();
    let (mut linked, mut separate) = (SaveWatch::default(), SaveWatch::default());
    let global = |ticket, state| {
        let mut file = receipt(0, ticket, state)[0].clone();
        file.document.kind = SaveKind::Global;
        file.document.owner = SaveOwner::Project;
        Arc::from([file])
    };
    let pending = global(7, SaveState::PendingAdoption);
    let a = report.observe(&mut linked, SaveScope::Current, &pending).unwrap();
    assert!(Arc::ptr_eq(&a.files, &pending));
    assert!(report.observe(&mut linked, SaveScope::Current, &pending).is_none());
    let b = report.observe(&mut separate, SaveScope::Current, &global(1, SaveState::Conflict)).unwrap();
    let last_revision = report.revision();
    let late = report.observe(&mut linked, SaveScope::Current, &global(7, SaveState::Written)).unwrap();
    assert!(a.request < b.request && b.observation < late.observation);
    assert_eq!(a.request, late.request);
    assert_eq!(last_revision, report.revision());
    assert_eq!(report.get(0).unwrap().state, SaveState::Conflict);
    let failed = report.observe(&mut linked, SaveScope::Current, &global(8, SaveState::Failed)).unwrap();
    let next = report.observe(&mut separate, SaveScope::Current, &global(2, SaveState::Written)).unwrap();
    assert!(next.request > failed.request);
    assert_eq!(failed.files[0].state, SaveState::Failed);
}

#[test]
fn scene_generation_extends_a_zero_ticket_rejection_without_merging_the_next_one() {
    let mut report = ProjectSaveReport::default();
    let mut watch = SaveWatch::default();
    let mut row = receipt(1, 0, SaveState::Skipped)[0].clone();
    row.document.kind = SaveKind::Scene;
    let mut source = row.clone();
    source.path = "assets/source.glb".into();
    source.detail = Some("该模型仍被引用".into());
    report.begin_project();
    watch.bind_generation(40);
    let first = report.observe(&mut watch, SaveScope::Current, &Arc::from([row.clone()])).unwrap();
    watch.bind_generation(40);
    let expanded = report.observe(&mut watch, SaveScope::Current, &Arc::from([row.clone(), source])).unwrap();
    assert_eq!(first.request, expanded.request);
    assert_eq!(report.len(), 2);
    watch.bind_generation(41);
    let retry = report.observe(&mut watch, SaveScope::Current, &Arc::from([row])).unwrap();
    assert_ne!(retry.request, first.request);
    assert_eq!(report.len(), 3);
}

#[test]
fn rejections_without_io_and_new_sessions_have_distinct_requests() {
    let mut report = ProjectSaveReport::default();
    let mut watch = SaveWatch::default();
    let reject = || {
        let mut file = receipt(1, 0, SaveState::Skipped)[0].clone();
        file.detail = Some("确认前来源变化".into());
        Arc::from([file])
    };
    let first = report.observe(&mut watch, SaveScope::Current, &reject()).unwrap();
    let retry = report.observe(&mut watch, SaveScope::Current, &reject()).unwrap();
    assert!(first.request < retry.request);
    assert!(retry.files[0].detail.is_some());
    let a = report.observe(&mut watch, SaveScope::Current, &receipt(1, 1, SaveState::Running)).unwrap();
    let b = report.observe(&mut watch, SaveScope::Current, &receipt(2, 1, SaveState::Running)).unwrap();
    assert!(a.request < b.request);
    let done = report.observe(&mut watch, SaveScope::Current, &receipt(2, 1, SaveState::Written)).unwrap();
    assert_eq!(b.request, done.request);
    assert!(b.observation < done.observation);
}
