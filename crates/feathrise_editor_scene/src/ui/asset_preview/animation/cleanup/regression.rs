//! 清理后的保存、撤销和重做必须按各自发起时的场景重新检查。用实际场景游标检查回执。
use super::*;
use crate::{
    authoring::{EditorCommand, test_heightfield_draft},
    resources::SceneEditorState,
    ui::scene_documents::SceneDocumentSnapshot,
    viewport::placement_move::interaction_tests::record,
};
use feathrise_editor_preset_workspace::references::CHECKS_PER_FRAME;

fn host(session: EditorAuthoringSession) -> App {
    let mut app = App::new();
    app.init_resource::<SceneDocuments>().insert_resource(session).add_systems(Update, check);
    app
}

fn request(app: &mut App) -> Arc<CleanupImpact> {
    // 删除原 0 号网格和材质，原 1 号前移到 0。重排前后的两个编号都不能沿用旧许可。
    let impact = Arc::new(CleanupImpact {
        source: record().asset_path, first_mesh: Some(0), first_material: Some(0),
    });
    app.insert_resource(CleanupReferences { review: Arc::downgrade(&impact), ..default() });
    app.update();
    impact
}

fn result(app: &App) -> &Option<Result<(), String>> {
    &app.world().resource::<CleanupReferences>().result
}

fn blocked(app: &App, expected: &[&str]) {
    let error = result(app).as_ref().expect("检查尚未结束").as_ref().unwrap_err();
    for part in expected { assert!(error.contains(part), "{error}"); }
}

#[test]
fn cleanup_save_checks_the_newly_opened_scene_for_a_pre_cleanup_primitive() {
    let mut app = host(EditorAuthoringSession::default());
    let _confirmation = request(&mut app);
    assert_eq!(result(&app), &Some(Ok(())));

    // 新场景修订号和旧会话相同，只有场景身份及实际摆放不同。
    let mut draft = test_heightfield_draft(vec![0; 121].into());
    let mut usage = record();
    usage.id = "old-primitive".into();
    usage.asset_target = ScenePlacementAssetTarget::Primitive {
        mesh: 1, primitive: 0, material: Some(1), collision: false,
    };
    draft.placements.placements.push(usage);
    app.insert_resource(EditorAuthoringSession { draft: Some(draft), ..default() });
    app.update();
    blocked(&app, &["场景"]);
    let _save = request(&mut app);
    blocked(&app, &["old-primitive", "meshes[1]"]);
}

#[test]
fn cleanup_history_checks_a_new_mesh_binding_and_its_parked_redo_record() {
    let draft = test_heightfield_draft(vec![0; 121].into());
    let scene = draft.scene_id.clone();
    let mut app = host(EditorAuthoringSession { draft: Some(draft), ..default() });
    let _save = request(&mut app);
    assert_eq!(result(&app), &Some(Ok(())));

    let mut usage = record();
    usage.id = "current-mesh".into();
    usage.asset_target = ScenePlacementAssetTarget::Mesh {
        mesh: 0, materials: vec![Some(0)].into(), collision: false,
    };
    let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
    session.draft.as_mut().unwrap().placements.placements.push(usage);
    session.mark_placement_structure_changed(&mut SceneEditorState::default());
    app.update();
    blocked(&app, &["场景"]);
    let _undo = request(&mut app);
    blocked(&app, &["current-mesh", "meshes[0]"]);

    // 摆放本身已经撤销，但停放标签仍可重做。用整帧的安全前缀验证不能先放行。
    let mut parked = app.world_mut().remove_resource::<EditorAuthoringSession>().unwrap();
    let placements = &mut parked.draft.as_mut().unwrap().placements.placements;
    let removed = placements.pop().unwrap();
    for index in 0..CHECKS_PER_FRAME {
        let mut safe = record();
        safe.id = format!("scene-root-{index}");
        safe.asset_target = ScenePlacementAssetTarget::Scene0;
        placements.push(safe);
    }
    parked.redo.push(EditorCommand::PlacementAdded(removed));
    app.world_mut().resource_mut::<SceneDocuments>().parked.insert(
        scene, SceneDocumentSnapshot::with_test_session(parked),
    );
    app.init_resource::<EditorAuthoringSession>();
    let _redo = request(&mut app);
    assert!(result(&app).is_none());
    app.update();
    blocked(&app, &["历史", "current-mesh", "meshes[0]"]);
}

#[test]
fn ctrl_s_checks_parked_glb_edits_before_publishing_the_active_transfer() {
    check_active_transfer("models/actor.glb");
}

#[cfg(windows)]
#[test]
fn ctrl_s_checks_parked_glb_edits_through_a_windows_case_alias() {
    check_active_transfer("MODELS/ACTOR.GLB");
}

fn check_active_transfer(relative: &str) {
    use crate::{
        authoring::source_glbs::{edit, SourceGlbOperation, SourceGlbTarget},
        ui::{action_availability::test_editor_app, asset_preview::documents::install_document_commands,
            sidebars::{EditorRightSidebarTab, SceneEditorSidebarState}},
    };
    use feathrise_editor_animation_model::{
        assembly::AnimationSystems,
        data::{AnimationDocument, ContentItem, ContentKind, tests::{TemporaryDirectory, copied_objects::weapons}},
        host::AnimationHost,
        media::{AssetPreviewContent, AssetPreviewPhase, AssetPreviewState, AssetPreviewWorkspace, ExpandedAssetPreview},
        resources::{AnimationEditorState, Edit, PendingAction, Session, StructureOrigin},
    };
    use feathrise_editor_core::{PresetWorkspaceState, PresetWorkspaceTab};
    use std::{fs, time::{Duration, Instant}};

    let dir = TemporaryDirectory::new();
    let root = dir.0.canonicalize().unwrap();
    let actual = "models/actor.glb";
    let target = root.join(actual);
    let path = root.join(relative);
    assert_eq!(path_key(&path), path_key(&target));
    let other = root.join("actor.glb");
    let original = weapons();
    fs::create_dir(root.join("models")).unwrap();
    for file in [&other, &target] { fs::write(file, &original).unwrap(); }
    // 真实文件和场景作者索引使用小写，动画标签可以用另一个大小写拼写请求保存。
    let before = AnimationDocument::load(&target).unwrap();
    let library = AnimationDocument::load(&other).unwrap().structure_snapshot().unwrap();
    let item = ContentItem { kind: ContentKind::Material, id: 0 };
    let after = before.edit_structure(|doc| doc.copy_resource_from(&library, item, &root, &default()).map(drop)).unwrap();
    let mut session = Session::new(after);
    let draft = session.document.clone();
    let import = Edit::Structure { before: before.into(), after: draft.clone(), origin: StructureOrigin::MaterialImport };
    session.record_transfer(&PendingAction::Edit(import.clone()));
    session.history.push(import);
    session.cursor = 1;
    let mut animation = AnimationEditorState { active: Some(path.clone()), ..default() };
    animation.sessions.insert(path.clone(), session);

    // 冲突在一帧预算之后。停放的场景还编辑了同名异目录文件，解除冲突时保留那份草稿。
    let mut scenes = SceneDocuments::default();
    for i in 0..CHECKS_PER_FRAME {
        scenes.parked.insert(SceneId::parse(format!("MAP-a-{i}")).unwrap(),
            SceneDocumentSnapshot::with_test_session(default()));
    }
    let mut parked = test_heightfield_draft(vec![0; 121].into());
    let scene = SceneId::parse("MAP-z").unwrap();
    parked.scene_id = scene.clone();
    for name in ["actor.glb", actual] {
        let target = SourceGlbTarget { path: name.into(), node: None, world: Mat4::IDENTITY };
        parked.source_glb_edits = edit(&root, &parked.source_glb_edits, target,
            SourceGlbOperation::Folder("场景编辑".into())).unwrap().unwrap().0;
    }
    scenes.parked.insert(scene.clone(), SceneDocumentSnapshot::with_test_session(
        EditorAuthoringSession { draft: Some(parked), ..default() }));

    let mut app = test_editor_app(true);
    let mut documents = super::super::DocumentState::default();
    documents.set_asset_root_for_tests(root);
    app.add_plugins(MinimalPlugins)
        .insert_resource(documents).insert_resource(scenes).insert_resource(animation)
        .init_resource::<AnimationHost>().init_resource::<CleanupReferences>()
        .init_resource::<SceneEditorSidebarState>()
        .insert_resource(AssetPreviewWorkspace { central_active: true, expanded: Some(ExpandedAssetPreview {
            id: 7, path: relative.into(), return_tab: PresetWorkspaceTab::Scene, view: default(),
            image: default(), framed: false, target: default(), audio_position: 0.0,
        }), ..default() })
        .insert_resource(AssetPreviewState { selected_path: Some(relative.into()), selected_tab: Some(7),
            content: AssetPreviewContent::Model { handle: default(), root: Entity::PLACEHOLDER,
                phase: AssetPreviewPhase::Ready }, ..default() })
        .add_systems(Update, (super::super::publish_host, check).chain()
            .after(crate::SceneEditorSystemSet::Input).before(AnimationSystems::Drive));
    app.world_mut().resource_mut::<SceneEditorState>().selected_asset = Some(relative.into());
    app.world_mut().resource_mut::<SceneEditorSidebarState>().right = EditorRightSidebarTab::Assets;
    app.world_mut().resource_mut::<PresetWorkspaceState>().active_tab = PresetWorkspaceTab::AssetPreview;
    install_document_commands(&mut app);
    feathrise_editor_animation::test_support::install_document_drive(&mut app);
    app.update();

    // 未安装场景门禁时，工程入口仍要自己保护停放文档。安装后同一请求应进入分帧检查。
    let checks = app.world_mut().remove_resource::<CleanupReferences>().unwrap();
    let mut probe = feathrise_editor_animation::test_support::operations();
    probe.save = |_, _, _| Err("未经场景核对就发起了写入".into());
    app.insert_resource(probe);
    let blocked = super::super::project_close::request(app.world_mut(), &path).unwrap_err();
    assert!(blocked.contains("源 GLB"), "{blocked}");
    assert!(!app.world().resource::<AnimationEditorState>().busy());
    app.insert_resource(checks).insert_resource(feathrise_editor_animation::test_support::operations());

    for cause in ["同源", "工程", "取消", "换代", "活动场景", "回执替换", "解除"] {
        if cause == "解除" {
            // 无活动场景时也要检查停放文档，不应要求用户先打开一张地图才能保存。
            app.world_mut().resource_mut::<EditorAuthoringSession>().draft = None;
            app.world_mut().resource_mut::<SceneEditorState>().selected_scene_id = None;
        }
        if cause == "工程" {
            super::super::project_close::request(app.world_mut(), &path).unwrap();
        } else {
            let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
            keys.press(KeyCode::ControlLeft);
            keys.press(KeyCode::KeyS);
            app.update();
            app.world_mut().resource_mut::<ButtonInput<KeyCode>>().reset_all();
        }
        assert_eq!(app.world().resource::<AnimationEditorState>().saving_source(), Some(path.as_path()));
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut waited = false;
        while app.world().resource::<AnimationEditorState>().busy() {
            let scanning = app.world().resource::<CleanupReferences>().review.strong_count() > 0;
            app.update();
            if scanning && !waited && result(&app).is_none() {
                waited = true;
                assert_eq!(fs::read(&target).unwrap(), original);
                if cause == "取消" {
                    // 下一帧同时到达场景检查结果和 Esc。撤销许可后不得转为普通保存。
                    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Escape);
                    app.update();
                    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().reset_all();
                } else if cause == "换代" {
                    // 前缀已核对。中途解除同源占用也不能让原凭据通过，须按新版本重试。
                    let mut docs = app.world_mut().resource_mut::<SceneDocuments>();
                    let parked = docs.parked.get_mut(&scene).unwrap();
                    let edits = &mut parked.session.draft.as_mut().unwrap().source_glb_edits;
                    *edits = edits.only_path("actor.glb").unwrap();
                } else if cause == "活动场景" {
                    // 停放身份、活动修订号不变，只有场景 ID 改变。先前的检查不能授权新场景。
                    let mut active = app.world_mut().resource_mut::<EditorAuthoringSession>();
                    active.draft.as_mut().unwrap().scene_id = SceneId::parse("MAP-switched").unwrap();
                } else if cause == "回执替换" {
                    // 等待最后一个预算批次时撤下原核查。旧请求不能接受另一次核查的状态。
                    app.insert_resource(CleanupReferences::default());
                }
            }
            assert!(Instant::now() < deadline, "等待 Ctrl+S 回执超时");
            std::thread::yield_now();
        }
        let state = app.world().resource::<AnimationEditorState>();
        assert!(state.transfer_save.is_none() && state.cleanup_gate.is_none() && state.saving_source().is_none());
        let (saved, receipt) = state.project_save_receipt.as_ref().expect("命令必须走原保存入口");
        assert_eq!(saved, &path);
        let session = &state.sessions[&path];
        assert_eq!((session.history.len(), session.cursor), (1, 1));
        if cause == "解除" {
            assert_eq!(receipt, &Ok(()));
            assert!(!session.dirty() && !session.transfer_dirty());
            // 后续 Ctrl+S 真实写入并采用了同名 GLB，但不能补签先前被拒绝的工程请求。
            assert!(super::super::project_close::poll(app.world(), &path)
                .unwrap_err().contains("动画保存请求或会话已变化"));
            let disk = AnimationDocument::load(&path).unwrap();
            assert_eq!(disk.source_structure().json()["materials"].as_array().unwrap().len(), 2);
        } else {
            let error = receipt.as_ref().unwrap_err();
            let expected = match cause {
                "取消" => "已取消",
                "换代" | "活动场景" | "回执替换" => "场景草稿已变化",
                _ => "源 GLB",
            };
            assert!(error.contains(expected), "{cause} {error}");
            assert!(session.dirty() && session.transfer_dirty() && Arc::ptr_eq(&draft, &session.document));
            assert_eq!(fs::read(&target).unwrap(), original);
        }
        assert!(waited, "一次检查不能同步扫完超过一帧预算的场景");
        assert_eq!(fs::read(&other).unwrap(), original);
        // 大小写对照只验证两条入口的拒绝，不依赖临时目录所在卷是否区分大小写。
        if relative != actual && cause == "工程" { return; }
    }
}
