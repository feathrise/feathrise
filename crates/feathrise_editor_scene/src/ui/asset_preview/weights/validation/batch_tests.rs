//! 源 GLB 调权分批冻结及取消。与场景入口共用真实模型文档和权重任务槽。

use feathrise_editor_weights::test_support::{self, BoneTargets};
use feathrise_editor_weights_model::host::WeightStage;
use super::super::{
    resources::{Reason, Session, Stroke, WeightEditor, Work, WorkPhase}, systems,
};
use bevy::prelude::*;
use feathrise_editor_animation_model::resources::AnimationEditorState;
use feathrise_editor_glb_model::weights::{EditRequest, Operation, Prepared, SurfaceInfo, Tool, VertexWeights, WeightDocument};
use std::{path::PathBuf, sync::{Arc, atomic::{AtomicBool, AtomicUsize, Ordering}}};

/// 每个测试使用独有目录，只移除本次夹具生成的文件。
struct Fixture(PathBuf);

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
        let _ = std::fs::remove_dir(self.0.parent().unwrap());
    }
}

fn fixture() -> (Fixture, App) {
    let (mut app, path, _, _) = super::transaction_tests::model_fixture();
    app.init_resource::<crate::authoring::AuthoringRetirement>();
    (Fixture(path), app)
}

struct PeerSurfaces {
    info: SurfaceInfo,
    calls: Arc<AtomicUsize>,
    peers: Arc<AtomicUsize>,
    encodes: Arc<AtomicUsize>,
}

impl WeightDocument for PeerSurfaces {
    fn surface_count(&self) -> usize { 513 }
    fn surface(&self, _: usize) -> &SurfaceInfo { &self.info }
    fn rigid_count(&self) -> usize { 0 }
    fn rigid_primitive(&self, _: usize) -> (usize, usize) { unreachable!() }
    fn rest_positions(&self, _: usize) -> &[Vec3] { &[] }
    fn rest_visible(&self, _: Ray3d, _: Vec3, _: f32) -> bool { false }
    fn prepare(&self, request: EditRequest, _: &AtomicBool) -> Result<Prepared, String> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.peers.store(request.heat_peers.len(), Ordering::SeqCst);
        let mesh = || Mesh::new(bevy::mesh::PrimitiveTopology::TriangleList, bevy::asset::RenderAssetUsages::MAIN_WORLD);
        Ok(Prepared { surface: request.surface, joint: request.joint, weights: request.before,
            selection: request.selection, picked_vertex: None, shaded: None, heat: mesh(),
            peer_heat: request.heat_peers.into_iter().map(|(index, _)| (index, mesh())).collect(), changed: 0 })
    }
    fn encode_bytes(&self, _: &[Arc<[VertexWeights]>], _: &AtomicBool) -> Result<Arc<Vec<u8>>, String> {
        self.encodes.fetch_add(1, Ordering::SeqCst);
        Err("本测试不应运行编码".into())
    }
}

fn batch_fixture() -> (Fixture, App, Arc<AtomicUsize>, Arc<AtomicUsize>, Arc<AtomicUsize>) {
    let (root, mut app) = fixture();
    let encodes = Arc::new(AtomicUsize::new(0));
    let calls = Arc::new(AtomicUsize::new(0));
    let peers = Arc::new(AtomicUsize::new(0));
    {
        let mut weights = app.world_mut().resource_mut::<WeightEditor>();
        let old = weights.session.take().unwrap();
        let source = old.doc.surface(0);
        let info = SurfaceInfo { node: source.node, mesh: source.mesh, primitive: source.primitive,
            name: source.name.clone(), skin: source.skin.clone(), original: old.drafts[0].weights.clone() };
        let doc = Arc::new(PeerSurfaces { info, calls: calls.clone(), peers: peers.clone(), encodes: encodes.clone() });
        weights.session = Some(Session::new(old.key, old.gltf, doc, old.source, old.owner));
    }
    (root, app, calls, peers, encodes)
}

fn peer_fixture() -> (Fixture, App, Arc<AtomicUsize>, Arc<AtomicUsize>) {
    let (root, mut app, calls, peers, _) = batch_fixture();
    systems::queue(&mut app.world_mut().resource_mut::<WeightEditor>(), Operation::Refresh, Reason::Edit);
    (root, app, calls, peers)
}

#[test]
fn heat_peers_are_frozen_and_registered_with_frame_budgets() {
    let (_root, mut app, calls, peers) = peer_fixture();
    let shared = app.world().resource::<WeightEditor>().session.as_ref().unwrap().drafts[1].weights.clone();
    let before = Arc::strong_count(&shared);
    app.update();
    assert!(matches!(app.world().resource::<WeightEditor>().work.as_ref().map(|work| &work.phase),
        Some(WorkPhase::SnapshotPeers(Some(_)))));
    assert_eq!(Arc::strong_count(&shared), before + 255, "第一帧只冻结前 256 项并跳过当前图元");
    app.update();
    assert_eq!(Arc::strong_count(&shared), before + 511, "第二帧只追加 256 项");
    let mut previous = app.world().resource::<Assets<Mesh>>().len();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while app.world().resource::<WeightEditor>().work.is_some() {
        app.update();
        let current = app.world().resource::<Assets<Mesh>>().len();
        assert!(current <= previous + 1, "每帧最多登记一个关联热图或当前热图");
        previous = current;
        assert!(std::time::Instant::now() < deadline, "分帧热图未完成");
        std::thread::yield_now();
    }
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(peers.load(Ordering::SeqCst), 512);
    let weights = app.world().resource::<WeightEditor>();
    let map = weights.session.as_ref().unwrap().heatmap.as_ref().expect("完整热图应一次采用");
    assert_eq!(map.meshes.len(), 513);
    assert!(!weights.dirty() && !weights.commit_failed);
}

#[test]
fn heat_peers_discard_partial_snapshot_after_weight_revision_changes() {
    let (_root, mut app, calls, _) = peer_fixture();
    app.update(); // 首批权重引用已冻结，后台计算尚未开始。
    let newer = {
        let mut weights = app.world_mut().resource_mut::<WeightEditor>();
        let session = weights.session.as_mut().unwrap();
        let newer: Arc<[VertexWeights]> = session.drafts[0].weights.to_vec().into();
        let _ = session.set_weights(0, newer.clone());
        newer
    };
    app.update();
    let weights = app.world().resource::<WeightEditor>();
    assert!(weights.commit_failed && weights.dirty() && weights.work.is_none());
    assert!(Arc::ptr_eq(&weights.session.as_ref().unwrap().drafts[0].weights, &newer));
    assert_eq!(calls.load(Ordering::SeqCst), 0, "过期快照不得启动后台计算");
}

#[test]
fn heat_registration_retires_old_results_after_weight_changes() {
    let (_root, mut app, calls, _) = peer_fixture();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !matches!(app.world().resource::<WeightEditor>().work.as_ref().map(|work| &work.phase),
        Some(WorkPhase::RegisterHeat { .. }))
    {
        app.update();
        assert!(std::time::Instant::now() < deadline, "关联热图未进入逐帧登记");
        std::thread::yield_now();
    }
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let (old, newer) = {
        let mut weights = app.world_mut().resource_mut::<WeightEditor>();
        let session = weights.session.as_mut().unwrap();
        let old = session.drafts[0].weights.clone();
        let newer: Arc<[VertexWeights]> = old.to_vec().into();
        let _ = session.set_weights(0, newer.clone());
        (old, newer)
    };
    let references = Arc::strong_count(&old);
    let registered = app.world().resource::<Assets<Mesh>>().len();
    app.update(); // 身份不再匹配，剩余 Mesh 和已登记句柄交给既有后台回收槽。
    let weights = app.world().resource::<WeightEditor>();
    assert!(weights.commit_failed && weights.work.is_none() && weights.dirty());
    assert!(Arc::ptr_eq(&weights.session.as_ref().unwrap().drafts[0].weights, &newer));
    assert!(weights.session.as_ref().unwrap().heatmap.is_none());
    assert_eq!(Arc::strong_count(&old), references, "整份过期结果应留在后台回收槽");
    assert_eq!(app.world().resource::<Assets<Mesh>>().len(), registered, "换代后不能继续登记旧热图");
}

#[test]
fn encoding_discards_partial_snapshot_after_weight_revision_changes() {
    let (root, mut app, _, _, encodes) = batch_fixture();
    let original = std::fs::read(&root.0).unwrap();
    {
        let mut weights = app.world_mut().resource_mut::<WeightEditor>();
        let session = weights.session.as_mut().unwrap();
        let changed: Arc<[VertexWeights]> = session.drafts[0].weights.to_vec().into();
        let _ = session.set_weights(0, changed);
    }

    app.update(); // 接受保存意图，建立共同工作槽但不一次克隆全部图元。
    assert!(matches!(app.world().resource::<WeightEditor>().work.as_ref().map(|work| &work.phase),
        Some(WorkPhase::SnapshotCommit(Some(_)))));
    let shared = app.world().resource::<WeightEditor>().session.as_ref().unwrap().drafts[1].weights.clone();
    let before = Arc::strong_count(&shared);
    app.update(); // 正式系统只冻结前 256 项，其中一项是修改后的独立 Arc。
    assert_eq!(Arc::strong_count(&shared), before + 255);
    let newer = {
        let mut weights = app.world_mut().resource_mut::<WeightEditor>();
        let session = weights.session.as_mut().unwrap();
        let newer: Arc<[VertexWeights]> = session.drafts[0].weights.to_vec().into();
        let _ = session.set_weights(0, newer.clone());
        newer
    };
    app.update(); // 修订改变即撤销旧批次；不能启动后台编码或清理新草稿。
    let weights = app.world().resource::<WeightEditor>();
    assert!(weights.commit_failed && weights.dirty() && weights.work.is_none());
    assert!(Arc::ptr_eq(&weights.session.as_ref().unwrap().drafts[0].weights, &newer));
    assert_eq!(encodes.load(Ordering::SeqCst), 0);
    assert_eq!(Arc::strong_count(&shared), before + 255, "取消快照应交后台回收槽，而非本帧析构");
    assert!(app.world().resource::<AnimationEditorState>().sessions[&root.0].history.is_empty());
    assert_eq!(std::fs::read(&root.0).unwrap(), original);
}

#[test]
fn fast_weight_brush_keeps_both_ends_and_interrupted_brush_discards_queued_dabs() {
    use bevy::ecs::system::RunSystemOnce;
    use crate::{authoring::test_support::{asset_pointer_canvas, quick_drag}, ui::asset_preview::AssetPreviewNavigation};

    for interrupted in [false, true] {
        let (_root, mut app) = fixture();
        app.init_resource::<AssetPreviewNavigation>().init_resource::<BoneTargets>();
        asset_pointer_canvas(&mut app, Vec3::ZERO);
        let world = app.world_mut();
        world.resource_mut::<WeightEditor>().session.as_mut().unwrap().set_tool(Tool::Add);
        let (from, to) = (Vec2::new(-0.1, 0.), Vec2::new(0.15, 0.));
        if interrupted {
            world.resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
            world.run_system_once(super::super::sample).unwrap();
            test_support::run_input(world);
            *world.resource_mut::<ButtonInput<MouseButton>>() = default();
        } else {
            quick_drag(&mut app, from, to);
        }
        let world = app.world_mut();
        world.run_system_once(super::super::sample).unwrap();
        test_support::run_input(world);
        let stroke = world.resource::<WeightEditor>().stroke.as_ref().expect("真实画笔应捕获笔画");
        if interrupted {
            assert!(stroke.cancelled && stroke.dabs.is_empty());
        } else {
            assert!(stroke.released && !stroke.cancelled);
            assert!(stroke.dabs.front().unwrap().abs_diff_eq(from, 1e-6));
            assert!(stroke.dabs.back().unwrap().abs_diff_eq(to, 1e-6));
        }
    }
}

#[test]
fn escaped_weight_task_reports_weight_cancellation_and_restores_previous_draft() {
    let (root, mut app) = fixture();
    let original = std::fs::read(&root.0).unwrap();
    app.init_resource::<crate::ui::asset_preview::AssetPreviewNavigation>()
        .init_resource::<ButtonInput<MouseButton>>().init_resource::<ButtonInput<KeyCode>>()
        .init_resource::<BoneTargets>().add_systems(Update, super::super::sample.before(WeightStage::Input));
    test_support::install_input(&mut app);
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Escape);
    let (release, waiting) = std::sync::mpsc::sync_channel::<()>(1);
    let cancel = Arc::new(AtomicBool::new(false));
    let before = {
        let mut state = app.world_mut().resource_mut::<WeightEditor>();
        let session = state.session.as_mut().unwrap();
        let key = session.key.clone();
        session.set_tool(Tool::Add);
        let before = session.drafts[0].weights.clone();
        let changed = session.doc.prepare(EditRequest { surface: 0, before: before.clone(),
            selection: session.drafts[0].selection.clone(), joint: 1, heat_peers: Vec::new(),
            operation: Operation::Set { joint: 1, amount: 1.0, locks: session.current_locks().clone() } }, &cancel).unwrap();
        let _ = session.set_weights(0, changed.weights);
        assert!(session.dirty());
        let view = feathrise_editor_core::view_projection::ViewProjection::from_view(
            Projection::default(), Mat4::IDENTITY, Vec2::splat(100.), 1.).unwrap();
        state.stroke = Some(Stroke { surface: 0, document: Arc::downgrade(&session.doc), before: before.clone(),
            brush: session.brush(), view, latest: Vec2::ZERO, last_queued: Vec2::ZERO, dabs: default(),
            extend: false, released: false, cancelled: false, cancelled_by_user: false, problem: None });
        // 先前批次已改变顶点，模拟下一批后台计算晚于 Escape 才交回取消结果。
        let worker_cancel = cancel.clone();
        let task = bevy::tasks::AsyncComputeTaskPool::get().spawn(async move {
            waiting.recv().unwrap();
            if worker_cancel.load(Ordering::Acquire) { Err("已取消人形绑骨任务".into()) }
            else { Err("测试没有收到取消".into()) }
        });
        state.work = Some(Work { key, cancel: cancel.clone(), phase: WorkPhase::Compute(task), reload: None });
        before
    };
    app.update(); // 实际权重输入系统消费 Escape，而非直接改写取消状态。
    assert!(!app.world().resource::<ButtonInput<KeyCode>>().just_pressed(KeyCode::Escape));
    assert!(cancel.load(Ordering::Acquire));
    assert!(app.world().resource::<WeightEditor>().stroke.as_ref().unwrap().cancelled_by_user);
    assert_eq!(app.world().resource::<WeightEditor>().stroke_error("真实读取失败".into()), "真实读取失败",
        "用户取消不能掩盖同时发生的实际错误");
    release.send(()).unwrap();
    super::transaction_tests::until(&mut app, "Escape 取消笔画", |world| !world.resource::<WeightEditor>().busy());
    let state = app.world().resource::<WeightEditor>();
    assert!(!state.dirty() && !state.commit_failed);
    assert!(Arc::ptr_eq(&state.session.as_ref().unwrap().drafts[0].weights, &before));
    assert!(state.notice.contains("本笔已取消"), "{}", state.notice);
    assert!(!state.notice.contains("人形绑骨"));
    assert_eq!(std::fs::read(&root.0).unwrap(), original);
}
