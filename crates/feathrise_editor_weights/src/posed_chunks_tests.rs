//! 验证真实姿态采集的分块、同一工作槽及迟到结果回收。

use super::*;
use super::super::{resources::{PreparedSession, WorkPhase}, systems::{PendingOperation, queue_pose}};
use bevy::{asset::RenderAssetUsages, ecs::{system::{RunSystemOnce, SystemState}, world::World},
    mesh::PrimitiveTopology, tasks::{AsyncComputeTaskPool, futures::check_ready}};
use feathrise_editor_glb_model::weights::{EditRequest, Prepared, SurfaceInfo, Tool, VertexWeights, WeightDocument};
use std::{sync::{atomic::{AtomicBool, AtomicUsize, Ordering}, mpsc}, time::{Duration, Instant}};

#[test]
fn pose_capture_freezes_many_visible_parts_in_budgeted_order() {
    let (mut world, session, motion, binding, mut capture, skin) = super::tests::large_capture();
    let mut parts = vec![(skin, Geometry::Skin(0))];
    for index in 0..513 {
        let entity = world.spawn((GlobalTransform::from(Transform::from_xyz(index as f32, 0.0, 0.0)),
            InheritedVisibility::VISIBLE)).id();
        parts.push((entity, Geometry::Rigid(index)));
    }
    let mut readback = SystemState::<Readback>::new(&mut world);
    let mut finished = false;
    for _ in 0..8 {
        let before = capture.geometry.len();
        finished = readback.get(&world).unwrap().advance(&mut capture, &parts, &session, &motion, &binding).unwrap();
        assert!(capture.geometry.len() - before <= MATRICES_PER_FRAME);
        if finished { break; }
    }
    assert!(finished);
    assert_eq!(capture.geometry.len(), 514);
    let mut samples = capture.geometry.iter();
    assert!(matches!(samples.next(), Some(PoseSample::FrozenSkin { surface: 0, .. })));
    for index in 0..513 {
        assert!(matches!(samples.next(), Some(PoseSample::Rigid(actual, world))
            if *actual == index && world.transform_point3(Vec3::ZERO).x == index as f32));
    }
    assert!(samples.next().is_none());
}

struct RecordingDocument {
    info: SurfaceInfo,
    reply: mpsc::Sender<(std::thread::ThreadId, bool, Vec<usize>)>,
}

impl WeightDocument for RecordingDocument {
    fn surface_count(&self) -> usize { 1 }
    fn surface(&self, _: usize) -> &SurfaceInfo { &self.info }
    fn rigid_count(&self) -> usize { 513 }
    fn rigid_primitive(&self, index: usize) -> (usize, usize) { (0, index) }
    fn rest_positions(&self, _: usize) -> &[Vec3] { &[] }
    fn rest_visible(&self, _: Ray3d, _: Vec3, _: f32) -> bool { false }
    fn prepare(&self, request: EditRequest, _: &AtomicBool) -> Result<Prepared, String> {
        let EditRequest { surface, before, selection, joint, operation, .. } = request;
        let (paint, pose) = match operation {
            feathrise_editor_glb_model::weights::Operation::Select(_, Some(pose)) => (false, pose),
            feathrise_editor_glb_model::weights::Operation::Paint { pose: Some(pose), .. } => (true, pose),
            _ => return Err("没有收到姿态编辑操作".into()),
        };
        let ids = pose.into_iter().map(|sample| match sample {
            PoseSample::Rigid(index, _) => index,
            _ => panic!("测试样本身份不符"),
        }).collect();
        self.reply.send((std::thread::current().id(), paint, ids)).unwrap();
        Ok(Prepared { surface, joint, weights: before, selection, picked_vertex: None, shaded: None,
            heat: Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::MAIN_WORLD),
            peer_heat: Vec::new(), changed: 0 })
    }
    fn encode_bytes(&self, _: &[Arc<[VertexWeights]>], _: &AtomicBool) -> Result<Arc<Vec<u8>>, String> {
        unreachable!()
    }
}

#[test]
fn pose_chunks_enter_existing_worker_for_both_point_and_brush() {
    AsyncComputeTaskPool::get_or_init(Default::default);
    let main_thread = std::thread::current().id();
    for paint in [false, true] {
        let (_world, session, _motion, _binding, capture, _) = super::tests::large_capture();
        let selection = match capture.action { Captured::Problem(selection) => selection, _ => unreachable!() };
        let original = session.doc.surface(0);
        let info = SurfaceInfo { node: original.node, mesh: original.mesh, primitive: original.primitive,
            name: original.name.clone(), skin: original.skin.clone(), original: original.original.clone() };
        let (sender, receiver) = mpsc::channel();
        let document: Arc<dyn WeightDocument> = Arc::new(RecordingDocument { info, reply: sender });
        let prepared = PreparedSession::new(document, &AtomicBool::new(false)).unwrap();
        let next = Session::with_prepared(session.key, session.gltf, prepared, session.source, session.owner);
        let mut state = WeightEditor { session: Some(next), ..default() };
        let mut geometry = SurfaceChunks::default();
        for index in 0..513 { geometry.push(PoseSample::Rigid(index, Mat4::IDENTITY), MATRICES_PER_FRAME); }
        let action = if paint {
            Captured::Paint { view: selection.view, dabs: vec![Vec2::ZERO],
                brush: Brush { tool: Tool::Add, joint: 0, radius: 1.0, strength: 0.5, visible_only: true,
                    mirror: false, restrict_selection: false, locks: Arc::new(vec![false; 300]) } }
        } else { Captured::Problem(selection) };
        let reason = if paint { Reason::PosedStroke(capture.gesture, 0) } else { Reason::Problem(capture.gesture, 0) };
        assert!(queue_pose(&mut state, action, geometry, reason, None));
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let work = state.work.as_mut().expect("应占用原有权重工作槽");
            let WorkPhase::Compute(task) = &mut work.phase else { panic!("意外创建其他工作流") };
            if let Some(result) = check_ready(task) { assert!(result.is_ok()); break; }
            assert!(Instant::now() < deadline, "原有后台工作槽未完成");
            std::thread::yield_now();
        }
        let (worker, actual_paint, ids) = receiver.try_recv().unwrap();
        assert_ne!(worker, main_thread, "姿态拼接及编辑必须运行在后台工作槽");
        assert_eq!(actual_paint, paint);
        assert_eq!(ids, (0..513).collect::<Vec<_>>());
    }
}

fn samples_with_last_owner() -> (SurfaceChunks<PoseSample>, std::sync::Weak<[VertexWeights]>) {
    let weights: Arc<[VertexWeights]> = vec![VertexWeights { joints: [0; 4], weights: [1.0, 0.0, 0.0, 0.0] }].into();
    let weak = Arc::downgrade(&weights);
    let matrices = Arc::new(vec![Mat4::IDENTITY]);
    let mut geometry = SurfaceChunks::default();
    for _ in 0..513 {
        geometry.push(PoseSample::Skin { surface: 0, matrices: matrices.clone(), weights: weights.clone() }, MATRICES_PER_FRAME);
    }
    (geometry, weak)
}

fn wait_for_retirement(world: &mut World, weak: &std::sync::Weak<[VertexWeights]>) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while weak.strong_count() != 0 {
        world.run_system_once(feathrise_editor_core::retirement::poll).unwrap();
        assert!(Instant::now() < deadline, "后台退休器没有释放姿态样本");
        std::thread::yield_now();
    }
}

#[test]
fn failed_or_rejected_pose_capture_retires_the_last_weights_in_background() {
    use feathrise_editor_core::PresetWorkspaceState;
    use feathrise_editor_animation_model::media::{AssetPreviewState, AssetPreviewWorkspace};
    use feathrise_editor_documents_model::session::DocumentState;

    AsyncComputeTaskPool::get_or_init(Default::default);
    let (mut world, _session, _motion, _binding, mut capture, _) = super::tests::large_capture();
    let (geometry, weak) = samples_with_last_owner();
    capture.geometry = geometry;
    world.insert_resource(AssetPreviewState::default());
    world.insert_resource(AssetPreviewWorkspace::default());
    world.insert_resource(DocumentState::default());
    world.insert_resource(PresetWorkspaceState::default());
    world.insert_resource(SceneEditorSidebarState::default());
    world.insert_resource(WeightPreview::default());
    world.insert_resource(WeightEditor { capture: Some(super::Sampling::Motion(capture)), ..default() });
    world.init_resource::<feathrise_editor_core::retirement::AuthoringRetirement>();
    world.run_system_once(super::capture).unwrap(); // 实际来源关闭，采样被拒绝。
    assert!(world.resource::<WeightEditor>().capture.is_none());
    assert_eq!(weak.strong_count(), 513, "交互帧不能析构过期姿态");
    wait_for_retirement(&mut world, &weak);

    let (_other, _session, _motion, _binding, capture, _) = super::tests::large_capture();
    let (geometry, weak) = samples_with_last_owner();
    let reason = Reason::Problem(capture.gesture, 0);
    let mut state = WeightEditor::default(); // 无会话，实际排队必须拒绝。
    {
        let mut retirement = world.resource_mut::<feathrise_editor_core::retirement::AuthoringRetirement>();
        assert!(!queue_pose(&mut state, capture.action, geometry, reason, Some(&mut retirement)));
    }
    assert_eq!(weak.strong_count(), 513);
    wait_for_retirement(&mut world, &weak);
}

#[test]
fn cancelled_pose_chunks_do_not_become_an_edit_operation() {
    let (_world, _session, _motion, _binding, capture, _) = super::tests::large_capture();
    let (geometry, _) = samples_with_last_owner();
    let cancelled = AtomicBool::new(true);
    let result = PendingOperation::Posed { action: capture.action, geometry }.prepare(&cancelled);
    assert!(result.is_err());
}

#[test]
fn pose_worker_cancels_after_first_real_chunk_and_releases_all_samples() {
    AsyncComputeTaskPool::get_or_init(Default::default);
    let (_world, _session, _motion, _binding, capture, _) = super::tests::large_capture();
    let (geometry, weak) = samples_with_last_owner();
    let token = Arc::new(AtomicBool::new(false));
    let worker_token = token.clone();
    let completed = Arc::new(AtomicUsize::new(0));
    let worker_completed = completed.clone();
    let (reached_tx, reached_rx) = mpsc::sync_channel(1);
    let (resume_tx, resume_rx) = mpsc::sync_channel(1);
    let mut task = AsyncComputeTaskPool::get().spawn(async move {
        PendingOperation::Posed { action: capture.action, geometry }.prepare_observed(&worker_token, || {
            if worker_completed.fetch_add(1, Ordering::SeqCst) == 0 {
                reached_tx.send(()).unwrap();
                resume_rx.recv_timeout(Duration::from_secs(10)).unwrap();
            }
        })
    });
    reached_rx.recv_timeout(Duration::from_secs(10)).expect("后台尚未处理第一个真实分块");
    assert_eq!(weak.strong_count(), 513);
    token.store(true, Ordering::Release);
    resume_tx.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(result) = check_ready(&mut task) { assert!(result.is_err()); break; }
        assert!(Instant::now() < deadline, "后台取消未返回");
        std::thread::yield_now();
    }
    assert_eq!(completed.load(Ordering::SeqCst), 1, "取消后不得继续合并其他分块");
    assert_eq!(weak.strong_count(), 0, "已合并和未处理的样本均须由后台释放");
}
