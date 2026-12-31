//! 真实权重后台计算与动画文档历史的交错回归；显示票据只在轻量夹具中模拟发布。

use feathrise_editor_weights_model::{capture::Bookmark, host::{WeightStage, WeightHost}};
use feathrise_editor_weights::test_support;
use super::super::{
    commands::{self, RequestWeightCommand, WeightCommands},
    preview::WeightPreview,

    resources::{Key, PoseReturn, Reason, Session, WeightEditor},
    systems,
};
use crate::{
    resources::{SceneEditorNumericScrubMouseGuard, SceneEditorState},
    types::EditorAction,
    ui::{
        asset_preview::DocumentState,
        sidebars::{EditorRightSidebarTab, SceneEditorSidebarState},
    },
};
use bevy::{ecs::system::SystemState, gltf::Gltf, prelude::*};
use feathrise_editor_animation_model::{
    data::AnimationDocument,
    host::AnimationHost,
    media::{AssetPreviewContent, AssetPreviewModelSession, AssetPreviewPhase, AssetPreviewState,
        AssetPreviewWorkspace, DisplayedModelDocument, ExpandedAssetPreview},
    resources::{AnimationEditorState, BindingState, ModelDocumentAction, ModelEditOwner, Session as AnimationSession},
    types::{BindingIdentity, ModelBank, SkeletonMapping},
};
use feathrise_editor_core::{PresetWorkspaceState, PresetWorkspaceTab};
use feathrise_editor_glb_model::weights::{Operation, WeightDocument, WeightOperations};
use std::{path::Path, sync::{Arc, atomic::AtomicBool}, time::{Duration, Instant}};

fn decode(source: &AnimationDocument, operations: WeightOperations) -> Arc<dyn WeightDocument> {
    let structure = source.inspect_structure(|structure| Ok(Arc::new(structure.clone()))).unwrap();
    bevy::tasks::block_on((operations.load_structure)(structure, 0, Arc::new(AtomicBool::new(false)))).unwrap()
}

pub(super) fn until(app: &mut App, description: &str, done: impl Fn(&World) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        app.update();
        if done(app.world()) { return; }
        assert!(Instant::now() < deadline, "{description}超时：权重 {}，动画 {}",
            app.world().resource::<WeightEditor>().notice,
            app.world().resource::<AnimationEditorState>().status);
        std::thread::yield_now(); // 只阻塞测试线程，生产系统仍非阻塞轮询。
    }
}

fn action(app: &mut App, path: &Path, owner: ModelEditOwner, action: ModelDocumentAction) {
    let mut animation = app.world_mut().resource_mut::<AnimationEditorState>();
    let source = animation.sessions[path].document.clone();
    animation.queue_model_document_action(path, &source, owner, action).unwrap();
}

fn document(app: &App, path: &Path) -> Arc<AnimationDocument> {
    app.world().resource::<AnimationEditorState>().sessions[path].document.clone()
}

fn show_and_reload(app: &mut App, path: &Path) -> Arc<AnimationDocument> {
    let source = document(app, path);
    // 此夹具仅模拟已经发布的显示票据，画面及 GPU 仍由真实窗口专项验证。
    app.world_mut().resource_mut::<AssetPreviewState>().displayed_document.as_mut().unwrap().document = source.clone();
    until(app, "权重会话重读", |world| {
        let weights = world.resource::<WeightEditor>();
        weights.session.as_ref().is_some_and(|session| Arc::ptr_eq(&session.source, &source))
            && !weights.busy() && !weights.refresh
    });
    source
}

/// 使用同一动画夹具和真实 Ready 观察器；画布及新绑定仅由轻量测试模拟。
pub(super) fn model_fixture() -> (App, std::path::PathBuf, ModelEditOwner, [Entity; 2]) {
    let folder = std::env::temp_dir().join(format!("feathrise-weights-{}", bevy::asset::uuid::Uuid::new_v4().simple()));
    std::fs::create_dir(&folder).unwrap();
    let folder = folder.canonicalize().unwrap();
    let path = folder.join("fixture.glb");
    std::fs::write(&path, include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"),
        "/../feathrise_editor_animation/tests/fixtures/animation_preview/skinned_animated_rig.glb"))).unwrap();
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, feathrise_editor_glb::GlbEditorPlugin))
        .add_message::<AssetEvent<Gltf>>()
        .add_message::<RequestWeightCommand>()
        .init_resource::<SceneEditorNumericScrubMouseGuard>()
        .init_resource::<SceneEditorState>().init_resource::<WeightPreview>().init_resource::<Assets<Mesh>>();
    feathrise_editor_animation::test_support::install_document_drive(&mut app);
    feathrise_editor_animation::test_support::install_binding_ready(&mut app);
    app.world_mut().resource_mut::<SceneEditorState>().open = true;
    app.add_systems(Update, super::super::sample.before(WeightStage::Input));
    super::super::install_command_gate(&mut app);
    test_support::install_commands(&mut app);
    app.init_resource::<WeightHost>().add_systems(PostUpdate, super::super::sample.before(WeightStage::Poll));
    test_support::install_poll(&mut app);
    let model = AnimationSession::new(AnimationDocument::load(&path).unwrap());
    let source = model.document.clone();
    let operations = *app.world().resource::<WeightOperations>();
    let doc = decode(&source, operations);
    let gltf = Handle::<Gltf>::default();
    let root = Entity::PLACEHOLDER;
    let owner = ModelEditOwner { tab: 1, root, generation: 1 };
    let key = Key { root: folder.clone(), path: "fixture.glb".into(), tab: 1 };
    let mut session = Session::new(key.clone(), gltf.clone(), doc, source.clone(), owner);
    session.joint = 1;
    session.drafts[0].selection = vec![1].into();
    let mut animation = AnimationEditorState { active: Some(path.clone()), visible: true, embedded_motion: true,
        model_generation: Some((path.clone(), 1)), ..default() };
    animation.sessions.insert(path.clone(), model);
    assert!(animation.select_current_clip());
    animation.current_mut().unwrap().select_node(1);
    assert!(animation.enter_animation_edit());
    animation.seek(1.0 / 30.0);
    let frame = animation.weight_frame(animation.position()).unwrap();
    assert!(animation.show_weight_rest(frame));
    let bookmark = Bookmark { frame, view: default() };
    let editor = WeightEditor { session: Some(session), problem: Some(bookmark),
        pose_return: Some(PoseReturn { key, bookmark, source_node: 1, model_node: 1 }), ..default() };
    let mut model = AssetPreviewModelSession::new(1, gltf.clone());
    model.scene_ready = true;
    let preview = AssetPreviewState { selected_path: Some("fixture.glb".into()), render_visible: true,
        content: AssetPreviewContent::Model { handle: default(), root, phase: AssetPreviewPhase::Ready },
        model: Some(model), displayed_document: Some(DisplayedModelDocument {
            document: source, root, generation: 1, gltf, scene: default(), valid: true, complete_root: true,
        }), ..default() };
    let media = AssetPreviewWorkspace { expanded: Some(ExpandedAssetPreview {
        id: 1, path: "fixture.glb".into(), return_tab: PresetWorkspaceTab::Scene, view: default(),
        image: default(), framed: false, target: default(), audio_position: 0.0,
    }), central_active: true, ..default() };
    let mut workspace = PresetWorkspaceState::default();
    workspace.active_tab = PresetWorkspaceTab::AssetPreview;
    let mut documents = DocumentState::default();
    documents.set_asset_root_for_tests(folder.clone());
    let mut sidebar = SceneEditorSidebarState::default();
    sidebar.right = EditorRightSidebarTab::Weights;
    let roots = std::array::from_fn(|bank| feathrise_editor_animation::test_support::spawn_bound_model(app.world_mut(), bank));
    let identity = BindingIdentity { source: path.clone(), revision: animation.source_revision(),
        request: animation.model_binding_revision, model: "fixture.glb".into(), retarget: false,
        target: None, embedded_generation: Some(1) };
    let binding = BindingState { identity: Some(identity), active: true,
        handle: Some(Handle::default()), mapping: Some(SkeletonMapping {
            names: default(), retarget: None, embedded_nodes: default(),
        }), banks: roots.map(|root| ModelBank { root: Some(root), ready: true, scanned: true, ..default() }), ..default() };
    app.insert_resource(AnimationHost { asset_root: folder, open: true, selected_asset: Some("fixture.glb".into()),
        sidebar_assets_visible: true, weights_own_viewport: true, tab: PresetWorkspaceTab::AssetPreview, ..default() })
        .insert_resource(preview).insert_resource(media).insert_resource(workspace).insert_resource(documents)
        .insert_resource(sidebar).insert_resource(editor).insert_resource(animation).insert_resource(binding);
    (app, path, owner, roots)
}

#[test]
fn open_save_plan_tracks_weight_target_in_tab_and_mounted_model_only() {
    let (mut app, path, owner, _) = model_fixture();
    let world = app.world_mut();
    let mut commands = SystemState::<WeightCommands>::new(world);
    assert_eq!(commands.get(world).unwrap().save_path().as_deref(), Some(path.as_path()));

    // 停放原文件标签后，场景内的模型工具仍写该源文件。只播放场景动画时不接管保存。
    world.resource_mut::<PresetWorkspaceState>().active_tab = PresetWorkspaceTab::Scene;
    let mut media = world.resource_mut::<AssetPreviewWorkspace>();
    media.central_active = false;
    media.scene_animation = Some(feathrise_editor_animation_model::media::SceneAnimationTarget {
        id: owner.tab, path: "fixture.glb".into(), scene: feathrise_scene_content::SceneId("scene".into()),
        asset_root: path.parent().unwrap().into(), instance: "rig".into(), index: 0, root: owner.root,
        world: Mat4::IDENTITY, layer: 0, model_tool: true,
    });
    assert_eq!(commands.get(world).unwrap().save_path().as_deref(), Some(path.as_path()));
    world.resource_mut::<AssetPreviewWorkspace>().scene_animation.as_mut().unwrap().model_tool = false;
    assert_eq!(commands.get(world).unwrap().save_path(), None);
    std::fs::remove_file(&path).unwrap();
    std::fs::remove_dir(path.parent().unwrap()).unwrap();
}

fn pose_handoff_fixture() -> (App, std::path::PathBuf, ModelEditOwner, [Entity; 2]) {
    let (mut app, path, owner, roots) = model_fixture();
    let mut editor = app.world_mut().resource_mut::<WeightEditor>();
    let locks = editor.session.as_ref().unwrap().current_locks().clone();
    systems::queue(&mut editor, Operation::Set { joint: 1, amount: 1.0, locks }, Reason::Edit);
    (app, path, owner, roots)
}

fn reordered_motion_fixture() -> Vec<u8> {
    let source = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"),
        "/../feathrise_editor_animation/tests/fixtures/animation_preview/animated_rig.glb"));
    let glb = gltf::binary::Glb::from_slice(source).unwrap();
    let mut json: serde_json::Value = serde_json::from_slice(&glb.json).unwrap();
    let swap = |value: &mut serde_json::Value| {
        if let Some(index) = value.as_u64() {
            *value = serde_json::json!(match index { 1 => 3, 3 => 1, other => other });
        }
    };
    let nodes = json["nodes"].as_array_mut().unwrap();
    nodes.swap(1, 3);
    for node in nodes {
        if let Some(children) = node.get_mut("children").and_then(serde_json::Value::as_array_mut) {
            for child in children { swap(child); }
        }
    }
    for scene in json["scenes"].as_array_mut().unwrap() {
        for node in scene["nodes"].as_array_mut().unwrap() { swap(node); }
    }
    for animation in json["animations"].as_array_mut().unwrap() {
        for channel in animation["channels"].as_array_mut().unwrap() { swap(&mut channel["target"]["node"]); }
    }
    let mut json = serde_json::to_vec(&json).unwrap();
    json.resize(json.len().next_multiple_of(4), b' ');
    let binary = glb.bin.as_ref().unwrap();
    let mut bytes = b"glTF".to_vec();
    bytes.extend(2_u32.to_le_bytes());
    bytes.extend(((28 + json.len() + binary.len()) as u32).to_le_bytes());
    bytes.extend((json.len() as u32).to_le_bytes()); bytes.extend(b"JSON"); bytes.extend(json);
    bytes.extend((binary.len() as u32).to_le_bytes()); bytes.extend(b"BIN\0"); bytes.extend(binary.as_ref());
    bytes
}

fn use_external_motion(app: &mut App, model: &Path, owner: ModelEditOwner) -> std::path::PathBuf {
    use feathrise_editor_animation_model::{request::{PreviewRigAnimation, RigPreviewRequest}, types::BindingTarget};
    let root = model.parent().unwrap();
    let path = root.join("motion.glb");
    std::fs::write(&path, reordered_motion_fixture()).unwrap();
    let motion = AnimationSession::new(AnimationDocument::load(&path).unwrap());
    assert_eq!(motion.document.nodes[3].name, "LeftUpperArm");
    let frame = {
        let mut animation = app.world_mut().resource_mut::<AnimationEditorState>();
        animation.sessions.insert(path.clone(), motion);
        animation.rig_preview = Some(RigPreviewRequest { ticket: 1, source: path.clone(), ready: true, failed: false,
            request: PreviewRigAnimation { model_path: "fixture.glb".into(), animation_path: "motion.glb".into(),
                clip_index: 0, host_path: "fixture.glb".into(), host_generation: owner.generation,
                host_tab: owner.tab, asset_root: root.to_owned(), recheck_source: false } });
        animation.embedded_motion = false;
        assert!(animation.select_current_clip());
        animation.current_mut().unwrap().select_node(3);
        assert!(animation.enter_animation_edit());
        animation.seek(1.0 / 30.0);
        let frame = animation.weight_frame(animation.position()).unwrap();
        assert!(animation.show_weight_rest(frame));
        frame
    };
    {
        let mut weights = app.world_mut().resource_mut::<WeightEditor>();
        let entry = weights.pose_return.as_mut().unwrap();
        entry.source_node = 3;
        entry.bookmark.frame = frame;
        weights.problem.as_mut().unwrap().frame = frame;
    }
    let model_document = document(app, model);
    let mut binding = app.world_mut().resource_mut::<BindingState>();
    let identity = binding.identity.as_mut().unwrap();
    identity.source = path.clone();
    identity.retarget = true;
    identity.embedded_generation = None;
    identity.target = Some(BindingTarget { root: owner.root, generation: owner.generation, scene: default(),
        document: Arc::downgrade(&model_document) });
    path
}

#[test]
fn pose_bookmark_follows_own_weight_commit_and_rejects_other_changes() {
    use bevy::world_serialization::{WorldAsset, WorldInstanceReady, WorldInstanceSpawner};

    let (mut app, path, _owner, roots) = pose_handoff_fixture();
    until(&mut app, "问题帧权重提交", |world| {
        let animation = world.resource::<AnimationEditorState>();
        animation.sessions[&path].cursor == 1 && !animation.busy() && !world.resource::<WeightEditor>().busy()
    });
    let before = app.world().resource::<AnimationEditorState>().model_binding_revision;
    assert!(app.world().resource::<WeightEditor>().pose_handoff.is_some());
    let mut spawner = WorldInstanceSpawner::default();
    let instance_id = spawner.spawn(Handle::<WorldAsset>::default());
    app.world_mut().trigger(WorldInstanceReady { entity: roots[0], instance_id });
    app.world_mut().flush();
    assert_eq!(app.world().resource::<AnimationEditorState>().model_binding_revision, before.wrapping_add(1));
    app.update();
    let weights = app.world().resource::<WeightEditor>();
    assert!(weights.pose_handoff.is_some() && weights.pose_return.is_some() && weights.problem.is_some());
    assert!(app.world().resource::<AnimationEditorState>().weight_rest_active());

    // 模拟完整新根发布；真实 Ready 仍需在对应文档、两套映射和来源复验后才解除交接。
    let next = document(&app, &path);
    let next_root = app.world_mut().spawn_empty().id();
    {
        let mut preview = app.world_mut().resource_mut::<AssetPreviewState>();
        preview.content = AssetPreviewContent::Model { handle: default(), root: next_root, phase: AssetPreviewPhase::Ready };
        let displayed = preview.displayed_document.as_mut().unwrap();
        displayed.root = next_root;
        displayed.document = next.clone();
    }
    until(&mut app, "问题帧模型重读", |world| world.resource::<WeightEditor>().session.as_ref()
        .is_some_and(|session| Arc::ptr_eq(&session.source, &next)));
    assert!(app.world().resource::<WeightEditor>().pose_handoff.as_ref().is_some_and(|handoff| handoff.verified));
    let request = app.world().resource::<AnimationEditorState>().model_binding_revision;
    let nodes = [app.world_mut().spawn_empty().id(), app.world_mut().spawn_empty().id()];
    {
        let mut binding = app.world_mut().resource_mut::<BindingState>();
        binding.failed = false;
        binding.retiring = false;
        binding.identity.as_mut().unwrap().request = request;
        for (bank, node) in binding.banks.iter_mut().zip(nodes) {
            bank.scanned = true;
            bank.nodes.insert(1, node);
        }
    }
    app.update();
    let editor = app.world().resource::<WeightEditor>();
    assert!(editor.pose_handoff.is_none());
    assert_eq!(editor.problem.unwrap().frame, editor.pose_return.as_ref().unwrap().bookmark.frame);
    {
        use feathrise_editor_animation_model::resources::{Edit, StructureOrigin};
        let animation = app.world().resource::<AnimationEditorState>();
        let history = &animation.sessions[&path].history;
        assert!(commands::weight_history(history, 1, ModelDocumentAction::Undo).is_some());
        assert!(commands::weight_history(history, 0, ModelDocumentAction::Undo).is_none());
        assert!(commands::weight_history(history, 1, ModelDocumentAction::Redo).is_none());
        assert!(commands::weight_history(history, 1, ModelDocumentAction::Save).is_none());
        let mut generic = history.clone();
        let Edit::Structure { origin, .. } = &mut generic[0] else { panic!("权重历史缺少结构条目") };
        *origin = StructureOrigin::General;
        assert!(commands::weight_history(&generic, 1, ModelDocumentAction::Undo).is_none());
    }

    // 同一条权重历史的真实顶栏撤销/重做也会换根；沿相同回执和来源流程恢复书签。
    for (action, expected_cursor) in [(EditorAction::Undo, 0), (EditorAction::Redo, 1)] {
        until(&mut app, "权重历史命令就绪", |world|
            !world.resource::<WeightEditor>().busy() && !world.resource::<AnimationEditorState>().busy());
        let mut commands = SystemState::<WeightCommands>::new(app.world_mut());
        let request = commands.get(app.world()).unwrap().request(action).expect("权重顶栏历史命令应可用");
        app.world_mut().write_message(request);
        until(&mut app, "权重历史交接", |world| {
            let animation = world.resource::<AnimationEditorState>();
            let weights = world.resource::<WeightEditor>();
            animation.sessions[&path].cursor == expected_cursor && !animation.busy()
                && weights.pose_handoff.is_some() && weights.commit.is_none()
        });
        let instance_id = spawner.spawn(Handle::<WorldAsset>::default());
        app.world_mut().trigger(WorldInstanceReady { entity: roots[0], instance_id });
        app.world_mut().flush();
        app.update();
        let next = document(&app, &path);
        let next_root = app.world_mut().spawn_empty().id();
        {
            let mut preview = app.world_mut().resource_mut::<AssetPreviewState>();
            preview.content = AssetPreviewContent::Model { handle: default(), root: next_root, phase: AssetPreviewPhase::Ready };
            let shown = preview.displayed_document.as_mut().unwrap();
            shown.root = next_root;
            shown.document = next.clone();
        }
        until(&mut app, "权重历史模型重读", |world| world.resource::<WeightEditor>().session.as_ref()
            .is_some_and(|session| Arc::ptr_eq(&session.source, &next)));
        let request = app.world().resource::<AnimationEditorState>().model_binding_revision;
        {
            let mut binding = app.world_mut().resource_mut::<BindingState>();
            binding.failed = false;
            binding.retiring = false;
            binding.identity.as_mut().unwrap().request = request;
        }
        app.update();
        let editor = app.world().resource::<WeightEditor>();
        assert!(editor.pose_handoff.is_none() && editor.pose_return.is_some() && editor.problem.is_some());
    }
    // 重读还会异步刷新旧选区。和画布输入一样，等刷新完成后才设置本轮选区。
    until(&mut app, "普通权重撤销就绪", |world| {
        let weights = world.resource::<WeightEditor>();
        !weights.busy() && !weights.refresh && !world.resource::<AnimationEditorState>().busy()
    });
    let frame = app.world().resource::<WeightEditor>().pose_return.as_ref().unwrap().bookmark.frame;
    let mut animation = app.world_mut().resource_mut::<AnimationEditorState>();
    assert!(animation.weight_rest_active());
    assert!(animation.restore_pose_weights(frame, 1));
    drop(animation);

    // 普通权重页没有问题帧书签时，撤销同一历史也须保留选区、锁和 A/B 原始对照。
    let original = {
        let mut editor = app.world_mut().resource_mut::<WeightEditor>();
        editor.pose_return = None;
        editor.problem = None;
        let session = editor.session.as_mut().unwrap();
        session.drafts[0].selection = vec![0, 1].into();
        let skin = session.doc.surface(0).skin.index;
        let mut locks = vec![false; session.doc.surface(0).skin.joints.len()];
        locks[1] = true;
        session.locks.insert(skin, Arc::new(locks));
        session.drafts[0].original.clone()
    };
    let mut commands = SystemState::<WeightCommands>::new(app.world_mut());
    // 输入开始时允许撤销，随后同帧发起关闭。拒收的消息在下一帧取消关闭后也不能重放。
    let request = commands.get(app.world()).unwrap().request(EditorAction::Undo).unwrap();
    app.world_mut().write_message(request);
    app.add_systems(Update, (|host: Res<WeightHost>, mut editor: ResMut<SceneEditorState>| {
        assert!(host.can_edit);
        editor.request_close();
    }).in_set(WeightStage::Input).run_if(run_once));
    app.update();
    assert!(app.world().resource::<SceneEditorState>().close_requested);
    assert!(app.world().resource::<WeightEditor>().commit.is_none());
    app.world_mut().resource_mut::<SceneEditorState>().cancel_close_request("取消关闭");
    app.update();
    let animation = app.world().resource::<AnimationEditorState>();
    assert!(animation.sessions[&path].cursor == 1 && !animation.busy());
    assert!(app.world().resource::<WeightEditor>().commit.is_none());

    let request = commands.get(app.world()).unwrap().request(EditorAction::Undo).unwrap();
    app.world_mut().write_message(request);
    until(&mut app, "普通权重撤销", |world| {
        let animation = world.resource::<AnimationEditorState>();
        animation.sessions[&path].cursor == 0 && !animation.busy()
            && world.resource::<WeightEditor>().commit.is_none()
    });
    show_and_reload(&mut app, &path);
    let editor = app.world().resource::<WeightEditor>();
    let session = editor.session.as_ref().unwrap();
    assert!(editor.pose_handoff.is_none());
    assert_eq!(session.drafts[0].selection.as_ref(), &[0, 1]);
    assert!(session.current_locks()[1] && Arc::ptr_eq(&session.drafts[0].original, &original));
    drop(app);
    std::fs::remove_file(&path).unwrap();
    std::fs::remove_dir(path.parent().unwrap()).unwrap();

    // 用户切换动作/中止当前预览后，即使同一权重事务刚完成也不能延续旧书签。
    let (mut app, path, _owner, _) = pose_handoff_fixture();
    until(&mut app, "动作切换前的权重提交", |world| {
        let animation = world.resource::<AnimationEditorState>();
        animation.sessions[&path].cursor == 1 && !animation.busy() && !world.resource::<WeightEditor>().busy()
    });
    app.world_mut().resource_mut::<AnimationEditorState>().reset_rig_playback();
    app.update();
    let editor = app.world().resource::<WeightEditor>();
    assert!(editor.pose_handoff.is_none() && editor.pose_return.is_none() && editor.problem.is_none());
    assert_eq!(app.world().resource::<AnimationEditorState>().sessions[&path].cursor, 1);
    drop(app);
    std::fs::remove_file(&path).unwrap();
    std::fs::remove_dir(path.parent().unwrap()).unwrap();

    // 同一来源版本在后台验证前被外部改盘时，不得保留可返回的旧书签或丢失已提交历史。
    let (mut app, path, _owner, _) = pose_handoff_fixture();
    until(&mut app, "待校验的权重提交", |world| {
        let animation = world.resource::<AnimationEditorState>();
        animation.sessions[&path].cursor == 1 && !animation.busy() && !world.resource::<WeightEditor>().busy()
    });
    let altered = AnimationDocument::load(&path).unwrap()
        .edit_structure(|structure| structure.rename_node(1, "外部骨骼" )).unwrap().encode().unwrap();
    std::fs::write(&path, &altered).unwrap();
    let next = document(&app, &path);
    app.world_mut().resource_mut::<AssetPreviewState>().displayed_document.as_mut().unwrap().document = next;
    until(&mut app, "外部来源冲突", |world| world.resource::<WeightEditor>().commit_failed);
    let editor = app.world().resource::<WeightEditor>();
    assert!(editor.pose_handoff.is_none() && editor.pose_return.is_none() && editor.problem.is_none());
    assert!(editor.notice.contains("外部修改"));
    assert_eq!(app.world().resource::<AnimationEditorState>().sessions[&path].cursor, 1);
    drop(app);
    std::fs::remove_file(&path).unwrap();
    std::fs::remove_dir(path.parent().unwrap()).unwrap();
}

#[test]
fn external_reordered_motion_bookmark_requires_both_source_files_and_node_mapping() {
    use bevy::world_serialization::{WorldAsset, WorldInstanceReady, WorldInstanceSpawner};
    use feathrise_editor_animation_model::types::BindingTarget;

    let (mut app, path, owner, roots) = pose_handoff_fixture();
    let motion_path = use_external_motion(&mut app, &path, owner);
    until(&mut app, "外部动作权重提交", |world| {
        let animation = world.resource::<AnimationEditorState>();
        animation.sessions[&path].cursor == 1 && !animation.busy() && !world.resource::<WeightEditor>().busy()
    });
    let mut spawner = WorldInstanceSpawner::default();
    let instance_id = spawner.spawn(Handle::<WorldAsset>::default());
    app.world_mut().trigger(WorldInstanceReady { entity: roots[0], instance_id });
    app.world_mut().flush();
    app.update();
    assert!(app.world().resource::<WeightEditor>().pose_handoff.is_some());
    let next = document(&app, &path);
    let next_root = app.world_mut().spawn_empty().id();
    {
        let mut preview = app.world_mut().resource_mut::<AssetPreviewState>();
        preview.content = AssetPreviewContent::Model { handle: default(), root: next_root, phase: AssetPreviewPhase::Ready };
        let shown = preview.displayed_document.as_mut().unwrap();
        shown.root = next_root;
        shown.document = next.clone();
    }
    until(&mut app, "外部动作模型重读", |world| world.resource::<WeightEditor>().session.as_ref()
        .is_some_and(|session| Arc::ptr_eq(&session.source, &next)));
    let request = app.world().resource::<AnimationEditorState>().model_binding_revision;
    let nodes = [app.world_mut().spawn_empty().id(), app.world_mut().spawn_empty().id()];
    {
        let mut binding = app.world_mut().resource_mut::<BindingState>();
        binding.failed = false;
        binding.retiring = false;
        let identity = binding.identity.as_mut().unwrap();
        identity.request = request;
        identity.target = Some(BindingTarget { root: next_root, generation: owner.generation, scene: default(),
            document: Arc::downgrade(&next) });
        for (bank, node) in binding.banks.iter_mut().zip(nodes) {
            bank.scanned = true;
            bank.nodes.insert(3, node); // 动作源节点 3 与模型节点 1 是同一根骨骼。
            bank.model_nodes.insert(1, node);
        }
    }
    app.update();
    let weights = app.world().resource::<WeightEditor>();
    assert!(weights.pose_handoff.is_none());
    let entry = weights.pose_return.as_ref().unwrap();
    assert_eq!((entry.source_node, entry.model_node), (3, 1));
    let frame = entry.bookmark.frame;
    let mut animation = app.world_mut().resource_mut::<AnimationEditorState>();
    assert!(animation.weight_rest_active() && animation.restore_pose_weights(frame, 3));
    drop(animation);
    drop(app);
    std::fs::remove_file(&motion_path).unwrap();
    std::fs::remove_file(&path).unwrap();
    std::fs::remove_dir(path.parent().unwrap()).unwrap();

    // 模型未变而外部动作文件被替换，同样不能靠模型版本认领旧帧。
    let (mut app, path, owner, _) = pose_handoff_fixture();
    let motion_path = use_external_motion(&mut app, &path, owner);
    until(&mut app, "外部动作待校验提交", |world| {
        let animation = world.resource::<AnimationEditorState>();
        animation.sessions[&path].cursor == 1 && !animation.busy() && !world.resource::<WeightEditor>().busy()
    });
    let altered = AnimationDocument::load(&motion_path).unwrap()
        .edit_structure(|structure| structure.rename_node(3, "外部动作已更新")).unwrap().encode().unwrap();
    std::fs::write(&motion_path, &altered).unwrap();
    let next = document(&app, &path);
    app.world_mut().resource_mut::<AssetPreviewState>().displayed_document.as_mut().unwrap().document = next;
    until(&mut app, "外部动作来源冲突", |world| world.resource::<WeightEditor>().commit_failed);
    let weights = app.world().resource::<WeightEditor>();
    assert!(weights.pose_handoff.is_none() && weights.pose_return.is_none() && weights.problem.is_none());
    assert_eq!(app.world().resource::<AnimationEditorState>().sessions[&path].cursor, 1);
    drop(app);
    std::fs::remove_file(&motion_path).unwrap();
    std::fs::remove_file(&path).unwrap();
    std::fs::remove_dir(path.parent().unwrap()).unwrap();
}

#[test]
fn actual_weight_history_survives_delayed_display_undo_redo_and_external_change() {
    use crate::ui::action_availability::history::History;
    use feathrise_editor_ui::localization::EditorLocale;
    let folder = std::env::temp_dir().join(format!("feathrise-weight-history-{}-{}", std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    std::fs::create_dir(&folder).unwrap();
    let folder = folder.canonicalize().unwrap();
    let path = folder.join("fixture.glb");
    let original_bytes = super::tree::fixture().unwrap();
    std::fs::write(&path, &original_bytes).unwrap();

    let mut app = App::new();
    app.add_plugins((MinimalPlugins, feathrise_editor_glb::GlbEditorPlugin))
        .add_message::<AssetEvent<Gltf>>()
        .init_resource::<SceneEditorNumericScrubMouseGuard>()
        .init_resource::<SceneEditorState>().init_resource::<WeightPreview>().init_resource::<Assets<Mesh>>();
    feathrise_editor_animation::test_support::install_document_drive(&mut app);
    app.init_resource::<WeightHost>().add_systems(PostUpdate, super::super::sample.before(WeightStage::Poll));
    test_support::install_poll(&mut app);

    let operations = *app.world().resource::<WeightOperations>();
    let model = AnimationSession::new(AnimationDocument::load(&path).unwrap());
    let original = model.document.clone();
    let weights = decode(&original, operations);
    assert_eq!(weights.surface(0).skin.joints.len(), 65);
    let gltf = Handle::<Gltf>::default();
    let root = Entity::PLACEHOLDER;
    let owner = ModelEditOwner { tab: 1, root, generation: 1 };
    let key = Key { root: folder.clone(), path: "fixture.glb".into(), tab: 1 };
    let mut session = Session::new(key, gltf.clone(), weights, original.clone(), owner);
    session.joint = 64;
    session.drafts[0].selection = vec![1].into();
    let mut editor = WeightEditor { session: Some(session), ..default() };
    let locks = editor.session.as_ref().unwrap().current_locks().clone();
    systems::queue(&mut editor, Operation::Set { joint: 64, amount: 1.0, locks }, Reason::Edit);

    let mut animation = AnimationEditorState { active: Some(path.clone()),
        model_generation: Some((path.clone(), 1)), ..default() };
    animation.sessions.insert(path.clone(), model);
    let mut model = AssetPreviewModelSession::new(1, gltf.clone());
    model.scene_ready = true;
    let preview = AssetPreviewState { selected_path: Some("fixture.glb".into()), render_visible: true,
        content: AssetPreviewContent::Model { handle: default(), root, phase: AssetPreviewPhase::Ready },
        model: Some(model), displayed_document: Some(DisplayedModelDocument {
            document: original.clone(), root, generation: 1, gltf, scene: default(), valid: true, complete_root: true,
        }), ..default() };
    let media = AssetPreviewWorkspace { expanded: Some(ExpandedAssetPreview {
        id: 1, path: "fixture.glb".into(), return_tab: PresetWorkspaceTab::Scene,
        view: default(), image: default(), framed: false, target: default(),
        audio_position: 0.0,
    }), central_active: true, ..default() };
    let mut workspace = PresetWorkspaceState::default();
    workspace.active_tab = PresetWorkspaceTab::AssetPreview;
    let mut documents = DocumentState::default();
    documents.set_asset_root_for_tests(folder.clone());
    let mut sidebar = SceneEditorSidebarState::default();
    sidebar.right = EditorRightSidebarTab::Weights;
    app.insert_resource(AnimationHost { asset_root: folder.clone(), open: true,
        selected_asset: Some("fixture.glb".into()), sidebar_assets_visible: true,
        weights_own_viewport: true, tab: PresetWorkspaceTab::AssetPreview, ..default() })
        .insert_resource(preview).insert_resource(media).insert_resource(workspace)
        .insert_resource(documents).insert_resource(sidebar).insert_resource(editor).insert_resource(animation);

    // 数值权重先经真实后台和编码器进入共同模型历史；画布保留旧版本以制造交错。
    until(&mut app, "权重提交", |world| {
        let animation = world.resource::<AnimationEditorState>();
        let weights = world.resource::<WeightEditor>();
        animation.sessions[&path].cursor == 1 && !animation.busy() && !weights.busy()
    });
    let committed = document(&app, &path);
    assert!(!Arc::ptr_eq(&committed, &original));
    assert_eq!(decode(&committed, operations).surface(0).original[1].weight(64), 1.0);
    assert_eq!(std::fs::read(&path).unwrap(), original_bytes);
    let state = app.world().resource::<WeightEditor>();
    assert!(!state.commit_failed && !state.session.as_ref().unwrap().dirty());
    assert!(Arc::ptr_eq(&state.session.as_ref().unwrap().source, &original));
    // 正常权重页不会在同版画布重载前提供撤销；下方主动交错测试共同文档系统。
    let mut commands = SystemState::<WeightCommands>::new(app.world_mut());
    assert!(commands.get(app.world()).unwrap().request(EditorAction::Undo).is_none());
    let read_history = |commands: &WeightCommands, action| {
        let (path, session) = commands.model_history().unwrap();
        let history = History::model(path, session);
        assert_eq!(history.title(), "fixture.glb");
        assert_eq!(history.next(action, EditorLocale::Chinese).as_deref(), Some("修改蒙皮权重"));
        history.saved()
    };
    assert_eq!(read_history(&commands.get(app.world()).unwrap(), EditorAction::Undo), Some(0));

    action(&mut app, &path, owner, ModelDocumentAction::Undo);
    until(&mut app, "重读前撤销", |world| {
        let animation = world.resource::<AnimationEditorState>();
        animation.sessions[&path].cursor == 0 && !animation.busy()
    });
    let undone = document(&app, &path);
    assert!(!Arc::ptr_eq(&undone, &original));
    assert_eq!(decode(&undone, operations).surface(0).original[1].weight(64), 0.0);
    assert!(systems::source_conflict(Some(app.world().resource::<AnimationEditorState>()),
        app.world().resource::<WeightEditor>().session.as_ref().unwrap()));

    action(&mut app, &path, owner, ModelDocumentAction::Redo);
    until(&mut app, "重读前重做", |world| {
        let animation = world.resource::<AnimationEditorState>();
        animation.sessions[&path].cursor == 1 && !animation.busy()
    });
    let redone = document(&app, &path);
    assert_eq!(decode(&redone, operations).surface(0).original[1].weight(64), 1.0);
    assert!(Arc::ptr_eq(&app.world().resource::<WeightEditor>().session.as_ref().unwrap().source, &original));
    show_and_reload(&mut app, &path);
    assert_eq!(app.world().resource::<WeightEditor>().session.as_ref().unwrap().drafts[0].weights[1].weight(64), 1.0);

    // 沿真实保存事务建立保存点，再撤销并核对磁盘与未保存历史各自的权重。
    action(&mut app, &path, owner, ModelDocumentAction::Save);
    until(&mut app, "权重保存", |world| {
        let animation = world.resource::<AnimationEditorState>();
        !animation.busy() && animation.project_save_receipt.as_ref().is_some_and(|(saved, result)| saved == &path && result.is_ok())
    });
    let saved_bytes = std::fs::read(&path).unwrap();
    assert_ne!(saved_bytes, original_bytes);
    assert_eq!(decode(&AnimationDocument::load(&path).unwrap(), operations).surface(0).original[1].weight(64), 1.0);
    show_and_reload(&mut app, &path);
    action(&mut app, &path, owner, ModelDocumentAction::Undo);
    until(&mut app, "撤销保存点", |world| {
        let animation = world.resource::<AnimationEditorState>();
        animation.sessions[&path].cursor == 0 && !animation.busy()
    });
    let undo_saved = show_and_reload(&mut app, &path);
    assert_eq!(read_history(&commands.get(app.world()).unwrap(), EditorAction::Redo), Some(1));
    assert_eq!(decode(&undo_saved, operations).surface(0).original[1].weight(64), 0.0);
    assert_eq!(std::fs::read(&path).unwrap(), saved_bytes);
    assert!(app.world().resource::<AnimationEditorState>().sessions[&path].dirty());

    // 作者在权重后台执行中切换侧栏，局部笔画尚未提交时外部程序改盘。
    {
        let mut editor = app.world_mut().resource_mut::<WeightEditor>();
        let session = editor.session.as_mut().unwrap();
        session.joint = 10;
        session.drafts[0].selection = vec![0].into();
        let locks = session.current_locks().clone();
        systems::queue(&mut editor, Operation::Set { joint: 10, amount: 0.75, locks }, Reason::Edit);
    }
    app.world_mut().resource_mut::<SceneEditorSidebarState>().right = EditorRightSidebarTab::Scene;
    until(&mut app, "未提交笔画", |world| !world.resource::<WeightEditor>().busy());
    let local = app.world().resource::<WeightEditor>().session.as_ref().unwrap().drafts[0].weights.clone();
    assert_eq!(local[0].weight(10), 0.75);
    assert!(app.world().resource::<WeightEditor>().session.as_ref().unwrap().dirty());
    let external = AnimationDocument::load(&path).unwrap()
        .edit_structure(|structure| structure.rename_node(0, "外部修改的关节")).unwrap().encode().unwrap();
    assert_ne!(external, saved_bytes);
    std::fs::write(&path, &external).unwrap();
    app.world_mut().resource_mut::<AssetPreviewState>().model.as_mut().unwrap().generation = 2;
    app.world_mut().resource_mut::<SceneEditorSidebarState>().right = EditorRightSidebarTab::Weights;
    until(&mut app, "外部变更复验", |world| {
        let animation = world.resource::<AnimationEditorState>();
        let model = &animation.sessions[&path];
        model.source_changed && model.external_change_confirmed && !animation.busy()
    });
    let animation = app.world().resource::<AnimationEditorState>();
    assert!(Arc::ptr_eq(&animation.sessions[&path].document, &undo_saved));
    assert_eq!(read_history(&commands.get(app.world()).unwrap(), EditorAction::Redo), None);
    assert_eq!(animation.sessions[&path].cursor, 0);
    let editor = app.world().resource::<WeightEditor>();
    let session = editor.session.as_ref().unwrap();
    assert!(session.dirty() && Arc::ptr_eq(&session.drafts[0].weights, &local));
    assert!(editor.commit_failed && editor.notice.contains("模型或骨架版本已变化"));
    assert_eq!(std::fs::read(&path).unwrap(), external);

    drop(app);
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(folder).unwrap();
}
