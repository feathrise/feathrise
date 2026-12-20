// 草稿候选的迟到依赖通知必须撤销旧扫描，并在同源内容未变时允许继续采用。
#[test]
fn candidate_late_dependency_notification_rescans_without_losing_the_draft() {
    let (mut app, document, old_root, next_root, source, candidate_scene, _) = ready_candidate_app(false);
    let original = app.world().resource::<WorldAssetVersions>().pair(source.id(), source.id()).unwrap();
    app.add_systems(Update, (prepare, adopt).chain());
    app.world_mut().write_message(AssetEvent::<WorldAsset>::LoadedWithDependencies { id: candidate_scene.id() });
    app.update(); // 严格水位阻止收口前沿用已完成扫描。
    assert_eq!(app.world().resource::<AssetPreviewState>().scene_root(), Some(old_root));
    app.update(); // 已收口的候选依赖通知撤销旧扫描，但不把同一源标记为失败。
    {
        let projection = app.world().resource::<DraftProjection>();
        let candidate = projection.candidate.as_ref().expect("候选仅需重扫");
        assert!(!candidate.reveal && candidate.rescan);
        assert!(projection.failed.is_none());
        assert_eq!(app.world().resource::<WorldAssetVersions>().pair(source.id(), source.id()), Some(original));
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        app.update();
        let projection = app.world().resource::<DraftProjection>();
        if projection.retired.is_none() && projection.candidate.as_ref().is_some_and(|candidate| !candidate.rescan) { break; }
        assert!(std::time::Instant::now() < deadline, "旧扫描未移交后台退休");
        std::thread::yield_now();
    }
    {
        // 与现有采用夹具一致，仅替代网格范围扫描；保留真实实例和资产事件。
        let mut projection = app.world_mut().resource_mut::<DraftProjection>();
        let candidate = projection.candidate.as_mut().unwrap();
        assert!(candidate.scan.is_some());
        candidate.model.scene_mesh_count = 1;
        candidate.reveal = true;
    }
    app.update();
    let preview = app.world().resource::<AssetPreviewState>();
    assert_eq!(preview.scene_root(), Some(next_root));
    assert!(preview.displayed_model_document(&document).is_some());
}

#[test]
fn source_late_dependency_notification_does_not_adopt_the_old_candidate() {
    let (mut app, document, old_root, next_root, source, _, _) = ready_candidate_app(false);
    app.add_systems(Update, (prepare, adopt).chain());
    app.world_mut().write_message(AssetEvent::<WorldAsset>::LoadedWithDependencies { id: source.id() });
    app.update();
    assert_eq!(app.world().resource::<AssetPreviewState>().scene_root(), Some(old_root));
    app.update();
    let projection = app.world().resource::<DraftProjection>();
    assert!(projection.candidate.is_none());
    assert!(projection.failed.is_none() && projection.failed_watch.is_none(), "依赖就绪不能把首载冻结为失败");
    let preview = app.world().resource::<AssetPreviewState>();
    assert_eq!(preview.scene_root(), Some(old_root));
    assert!(Arc::ptr_eq(&preview.displayed_document.as_ref().unwrap().document, &document));
    assert_eq!(app.world().get::<Visibility>(next_root), Some(&Visibility::Hidden));
    app.update();
    assert!(app.world().resource::<DraftProjection>().task.is_some(), "应从已收口的源代次重新准备");
}

#[test]
fn source_dependency_notification_cannot_hide_a_real_candidate_write() {
    let (mut app, _, old_root, _, source, candidate, _) = ready_candidate_app(false);
    app.add_systems(Update, (prepare, adopt).chain());
    app.world_mut().write_message(AssetEvent::<WorldAsset>::LoadedWithDependencies { id: source.id() });
    app.world_mut().resource_mut::<Assets<WorldAsset>>().get_mut(&candidate).unwrap().world.spawn_empty();
    app.update();
    app.update();
    let projection = app.world().resource::<DraftProjection>();
    assert!(projection.failed.is_some() && projection.failed_watch.is_some(), "真实改动必须阻止重试");
    assert_eq!(app.world().resource::<AssetPreviewState>().scene_root(), Some(old_root));
}
