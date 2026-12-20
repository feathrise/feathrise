//! 首次登记之前的资源事件已收口，也不能证明当前网格仍属于更早的作者文档。

use super::*;
use bevy::{ecs::change_detection::DetectChanges, gltf::Gltf, mesh::{Indices, VertexAttributeValues}};
use feathrise_editor_animation_model::{
    data::{GlbStructure, PrimitivePositionEdit},
    host::{AnimationHost, AnimationProjectIdentity, SceneEditorNumericScrubMouseGuard},
    media::{AssetPreviewContent, AssetPreviewModelSession, AssetPreviewPhase, AssetPreviewSceneNode,
        AssetPreviewWorkspace, ExpandedAssetPreview},
    resources::{Edit, PendingAction, Session},
};
use feathrise_editor_core::PresetWorkspaceTab;
use serde_json::{Value, json};
use std::{path::PathBuf, time::{Duration, Instant, SystemTime, UNIX_EPOCH}};

pub(super) struct Fixture {
    pub(super) folder: PathBuf,
    pub(super) path: PathBuf,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum SceneLayout {
    #[default]
    Single,
    OtherNode,
    TwoPrimitives,
}

/// 给共享四顶点夹具提供真实法线，避免加载器按平面法线把两个三角面拆成六顶点。
fn fixture_with_normals(layout: SceneLayout) -> Vec<u8> {
    let glb = feathrise_editor_animation_model::data::tests::skin_partition_fixture::original();
    let read_len = |offset: usize| u32::from_le_bytes(glb[offset..offset + 4].try_into().unwrap()) as usize;
    let json_end = 20 + read_len(12);
    assert_eq!(&glb[16..20], b"JSON");
    assert_eq!(&glb[json_end + 4..json_end + 8], b"BIN\0");
    let mut json: Value = serde_json::from_slice(&glb[20..json_end]).unwrap();
    let mut binary = glb[json_end + 8..json_end + 8 + read_len(json_end)].to_vec();
    let offset = binary.len();
    for _ in 0..4 {
        for value in [0.0_f32, 0.0, 1.0] { binary.extend(value.to_le_bytes()); }
    }
    let views = json["bufferViews"].as_array_mut().unwrap();
    let view = views.len();
    views.push(json!({"buffer": 0, "byteOffset": offset, "byteLength": 48}));
    let accessors = json["accessors"].as_array_mut().unwrap();
    let normal = accessors.len();
    accessors.push(json!({"bufferView": view, "componentType": 5126, "count": 4, "type": "VEC3"}));
    json["meshes"][0]["primitives"][0]["attributes"]["NORMAL"] = json!(normal);
    match layout {
        SceneLayout::Single => {}
        SceneLayout::OtherNode => {
            // 另一个节点不受建模影响，也有索引为 0 的图元，不能按全场景计数或只凭图元号认领。
            let mesh = json["meshes"].as_array().unwrap().len();
            let node = json["nodes"].as_array().unwrap().len();
            let mut other = json["meshes"][0].clone();
            let attributes = other["primitives"][0]["attributes"].as_object_mut().unwrap();
            attributes.remove("JOINTS_0");
            attributes.remove("WEIGHTS_0");
            json["meshes"].as_array_mut().unwrap().push(other);
            json["nodes"].as_array_mut().unwrap().push(json!({"mesh": mesh, "name": "独立网格"}));
            json["scenes"][0]["nodes"].as_array_mut().unwrap().push(json!(node));
        }
        SceneLayout::TwoPrimitives => {
            let primitives = json["meshes"][0]["primitives"].as_array_mut().unwrap();
            primitives.push(primitives[0].clone());
        }
    }
    json["buffers"][0]["byteLength"] = json!(binary.len());
    let mut metadata = serde_json::to_vec(&json).unwrap();
    metadata.resize(metadata.len().next_multiple_of(4), b' ');
    binary.resize(binary.len().next_multiple_of(4), 0);
    let mut output = b"glTF".to_vec();
    output.extend(2_u32.to_le_bytes());
    output.extend(((28 + metadata.len() + binary.len()) as u32).to_le_bytes());
    output.extend((metadata.len() as u32).to_le_bytes());
    output.extend(b"JSON");
    output.extend(metadata);
    output.extend((binary.len() as u32).to_le_bytes());
    output.extend(b"BIN\0");
    output.extend(binary);
    output
}

impl Fixture {
    pub(super) fn new(skinned: bool) -> Self { Self::with_layout(skinned, SceneLayout::Single) }

    pub(super) fn with_layout(skinned: bool, layout: SceneLayout) -> Self {
        let folder = std::env::temp_dir().join(format!("feathrise-glb-history-before-{}-{}",
            std::process::id(), SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir(&folder).unwrap();
        let folder = folder.canonicalize().unwrap();
        let path = folder.join("fixture.glb");
        let mut glb = GlbStructure::from_bytes(&fixture_with_normals(layout)).unwrap();
        if !skinned { glb.prepare_unskinned_preview(0).unwrap(); }
        std::fs::write(&path, glb.encode().unwrap()).unwrap();
        Self { folder, path }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        // 只回收本次测试明确创建的单个文件及空目录。
        let _ = std::fs::remove_file(&self.path);
        let _ = std::fs::remove_dir(&self.folder);
    }
}

pub(super) fn positions(world: &World, mesh: &Handle<Mesh>) -> Vec<[f32; 3]> {
    match world.resource::<Assets<Mesh>>().get(mesh).unwrap().attribute(Mesh::ATTRIBUTE_POSITION).unwrap() {
        VertexAttributeValues::Float32x3(values) => values.clone(),
        _ => panic!("真实 GLB 夹具的位置格式不符"),
    }
}

/// 外部编辑器写入有效的新几何；平移保留原方向与拓扑，重新解码核对真实落盘内容。
fn translated_disk(bytes: &[u8]) -> Vec<u8> {
    let mut disk = GlbStructure::from_bytes(bytes).unwrap();
    let (old, indices) = disk.primitive_geometry(0, 0).unwrap();
    let moved = old.iter().map(|point| *point + Vec3::Z).collect::<Vec<_>>();
    let mesh = disk.node(0).unwrap().mesh.unwrap();
    disk.replace_mesh_positions(0, mesh, &[PrimitivePositionEdit { primitive: 0,
        expected_positions: &old, expected_indices: &indices, positions: &moved }]).unwrap();
    let result = disk.encode().unwrap();
    assert_ne!(result, bytes);
    assert_eq!(GlbStructure::from_bytes(&result).unwrap().primitive_geometry(0, 0).unwrap(),
        (moved, indices), "外部文件必须能以变更后的网格和原拓扑重新读取");
    result
}

/// 材质与几何都由正式文件会话接收。这里只需要目标图元，无须 Bevy 整棵场景的实例映射。
struct HistoryScene {
    app: App,
    before: Arc<AnimationDocument>,
    root: Entity,
    primitive: Entity,
    source: Handle<Mesh>,
    gltf: Handle<Gltf>,
    _assets: (MeshCandidateAsset, MeshCandidateAsset, Handle<Mesh>),
}

fn history_scene(fixture: &Fixture, static_view: bool) -> HistoryScene {
    let (mut app, _initial_asset, _initial_mesh) = super::super::test_glb::loaded_at(Some(&fixture.folder));
    // 实例与作者文档都来自同一份无蒙皮 GLB；蒙皮姿态的完整证明另有专门门禁。
    let asset = MeshCandidateAsset::register(app.world().resource::<EmbeddedAssetRegistry>(),
        app.world().resource::<AssetServer>(), std::fs::read(&fixture.path).unwrap());
    let loading_deadline = Instant::now() + Duration::from_secs(20);
    let source = loop {
        app.update();
        if let Some((1, mesh)) = asset.primitive(app.world(), 0, 0).unwrap()
            && app.world().resource::<Assets<Mesh>>().contains(mesh.id()) { break mesh; }
        assert!(Instant::now() < loading_deadline, "真实静态 GLB 图元未加载");
        std::thread::yield_now();
    };
    feathrise_editor_animation::test_support::install_document_drive(&mut app);
    app.init_resource::<SceneEditorNumericScrubMouseGuard>();

    let session = Session::new(AnimationDocument::load(&fixture.path).unwrap());
    let before = session.document.clone();
    let root = app.world_mut().spawn((Transform::IDENTITY, GlobalTransform::IDENTITY,
        Visibility::Inherited)).id();
    let primitive = app.world_mut().spawn((Mesh3d(source.clone()), MeshMaterial3d::<StandardMaterial>::default(),
        Transform::IDENTITY, Visibility::Inherited,
        EmbeddedPrimitive { index: 0, material: None, inverted: false }, ChildOf(root))).id();
    if static_view {
        let joint = app.world_mut().spawn((Transform::IDENTITY, GlobalTransform::IDENTITY, ChildOf(root))).id();
        app.world_mut().entity_mut(primitive).insert(SkinnedMesh { joints: vec![joint], ..default() });
    }
    let gltf = asset.gltf().expect("初始目录来自完整夹具").clone();
    let mut model = AssetPreviewModelSession::new(1, gltf.clone());
    model.scene_ready = true;
    model.scene_nodes.insert(0, AssetPreviewSceneNode { entity: root, local_bounds: None });
    let preview = AssetPreviewState { selected_path: Some("fixture.glb".into()), selected_tab: Some(1), render_visible: true,
        content: AssetPreviewContent::Model { handle: default(), root, phase: AssetPreviewPhase::Ready },
        displayed_document: Some(DisplayedModelDocument { document: before.clone(), root, generation: 1,
            gltf: gltf.clone(), scene: default(), valid: true, complete_root: true }), model: Some(model), ..default() };
    let media = AssetPreviewWorkspace { expanded: Some(ExpandedAssetPreview { id: 1, path: "fixture.glb".into(),
        return_tab: PresetWorkspaceTab::Scene, view: default(), image: default(),
        framed: false, target: default(), audio_position: 0.0 }),
        central_active: true, ..default() };
    let mut animation = AnimationEditorState { active: Some(fixture.path.clone()),
        model_generation: Some((fixture.path.clone(), 1)), ..default() };
    animation.sessions.insert(fixture.path.clone(), session);
    app.insert_resource(AnimationHost { asset_root: fixture.folder.clone(),
        project_identity: Some(AnimationProjectIdentity { asset_root: fixture.folder.clone(), context: Some(1) }), open: true,
        selected_asset: Some("fixture.glb".into()), sidebar_assets_visible: true,
        tab: PresetWorkspaceTab::AssetPreview, ..default() })
        .insert_resource(preview).insert_resource(media).insert_resource(animation);
    HistoryScene { app, before, root, primitive, source, gltf, _assets: (asset, _initial_asset, _initial_mesh) }
}

/// 真实改盘后由顶栏分派到作者历史。重做恢复脏位时仍不得开放保存。
fn conflicted_header_history(app: &mut App, fixture: &Fixture, disk: &[u8], deadline: Instant) {
    use crate::{components::SceneEditorActionButton, resources::SceneEditorState, types::EditorAction,
        ui::asset_preview::documents::{self, DocumentState}};
    use feathrise_editor_ui::{EditorButtonClick, UiInteraction};

    let mut docs = DocumentState::default();
    docs.set_asset_root_for_tests(fixture.folder.clone());
    app.insert_resource(docs).insert_resource(SceneEditorState { open: true, ..default() });
    documents::install_test_controls(app);
    app.world_mut().resource_mut::<feathrise_editor_core::PresetWorkspaceState>().active_tab = PresetWorkspaceTab::AssetPreview;
    let header = |action| (SceneEditorActionButton(action), EditorButtonClick::default(),
        UiInteraction::Hovered, BackgroundColor::default());
    let save = app.world_mut().spawn(header(EditorAction::Save)).id();
    for (action, cursor) in [(EditorAction::Redo, 1), (EditorAction::Undo, 0)] {
        let button = app.world_mut().spawn(header(action)).id();
        app.update(); // 按下前先让公共绑定系统取得原文件与当前历史游标。
        assert!(app.world().get::<bevy::ui::InteractionDisabled>(button).is_none());
        assert!(app.world().get::<bevy::ui::InteractionDisabled>(save).is_some());
        app.world_mut().entity_mut(button).insert(EditorButtonClick::triggered());
        loop {
            app.update();
            let editor = app.world().resource::<AnimationEditorState>();
            if !editor.busy() {
                let session = &editor.sessions[&fixture.path];
                assert_eq!(session.cursor, cursor, "{}", editor.status);
                assert!(session.source_changed && session.mesh_visual_conflict);
                break;
            }
            assert!(Instant::now() < deadline, "冲突中的几何历史未完成");
            std::thread::yield_now();
        }
        assert_eq!(std::fs::read(&fixture.path).unwrap(), disk);
    }
}

fn run_history(external_change: bool, promote: bool, change_while_waiting: bool, static_view: bool, delayed: u8, recover_undo: bool) {
    let fixture = Fixture::new(static_view);
    let disk_before = std::fs::read(&fixture.path).unwrap();
    let HistoryScene { mut app, before, root, primitive, source, gltf, _assets } = history_scene(&fixture, static_view);
    let (author_positions, author_indices) = before.inspect_structure(|structure| structure.primitive_geometry(0, 0)).unwrap();
    let original_positions = positions(app.world(), &source);
    assert_eq!(original_positions, author_positions.iter().map(|point| point.to_array()).collect::<Vec<_>>(),
        "真实加载图元必须先与冻结作者文档同版");
    let meshes = app.world().resource::<Assets<Mesh>>();
    let loaded_indices = match meshes.get(&source).unwrap().try_indices_option().unwrap().unwrap() {
        Indices::U16(values) => values.iter().map(|&value| u32::from(value)).collect::<Vec<_>>(),
        Indices::U32(values) => values.clone(),
    };
    assert_eq!(loaded_indices, author_indices, "真实加载图元的索引也必须与冻结作者文档一致");

    if delayed == 5 {
        // 先完成原文件真实加载并建立生产监听，确保后续事件发生在工作槽占用期间。
        super::super::draft_projection::install_source_watch_for_tests(&mut app);
        let file: Handle<Gltf> = app.world().resource::<AssetServer>().load("fixture.glb");
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            app.update();
            let editor = app.world().resource::<AnimationEditorState>();
            if app.world().resource::<AssetServer>().is_loaded_with_dependencies(file.id())
                && !editor.busy() && !editor.sessions[&fixture.path].source_changed { break; }
            assert!(Instant::now() < deadline, "原文件监听未完成首次加载");
            std::thread::yield_now();
        }
    }

    // 真正排入共同的 GLB 文档历史：向旧文档的全部顶点做一次平移。
    let (started, wait_started) = std::sync::mpsc::sync_channel(1);
    let (resume, wait_resume) = std::sync::mpsc::sync_channel(1);
    let project = app.world().resource::<AnimationHost>().project_identity.clone().unwrap();
    let after = crate::ui::asset_preview::structure_edits::translated_candidate(&before);
    let owner = feathrise_editor_animation_model::resources::MeshGeometryTarget { tab: 1, entity: root, root, generation: 1 };
    app.world_mut().resource_mut::<AnimationEditorState>()
        .queue_prepared_mesh_edit(&fixture.path, &before, 0,
            feathrise_editor_animation_model::resources::MeshCommitKind::Geometry, owner, &project, after, move || {
            if delayed != 0 { started.send(()).unwrap(); wait_resume.recv().unwrap(); }
            Ok(())
        }).unwrap();
    let mut changed_disk = None;
    if delayed != 0 {
        wait_started.recv_timeout(Duration::from_secs(5)).expect("真实几何任务未启动");
        if delayed == 1 { app.world_mut().resource_mut::<AnimationHost>().closing = true; }
        if delayed == 2 { app.world_mut().resource_mut::<AssetPreviewWorkspace>().expanded.as_mut().unwrap().id = 2; }
        if delayed == 3 || delayed == 4 {
            app.world_mut().resource_mut::<AnimationEditorState>().rig_preview = Some(
                feathrise_editor_animation_model::request::RigPreviewRequest {
                    ticket: 1, source: fixture.folder.join("external.glb"), ready: delayed == 4, failed: false,
                    request: feathrise_editor_animation_model::request::PreviewRigAnimation {
                        model_path: "fixture.glb".into(), animation_path: "external.glb".into(), clip_index: 0,
                        host_path: "fixture.glb".into(), host_generation: 1, host_tab: 1,
                        asset_root: fixture.folder.clone(), recheck_source: false },
                });
        }
        if delayed == 5 {
            let bytes = translated_disk(&disk_before);
            std::fs::write(&fixture.path, &bytes).unwrap();
            app.world().resource::<AssetServer>().reload("fixture.glb");
            let deadline = Instant::now() + Duration::from_secs(20);
            loop {
                app.update();
                if app.world().resource::<AnimationEditorState>().sessions[&fixture.path].source_changed { break; }
                assert!(Instant::now() < deadline, "后台任务期间未收到真实磁盘换代事件");
                std::thread::yield_now();
            }
            assert!(!app.world().resource::<AssetPreviewState>().displayed_document.as_ref().unwrap().valid);
            changed_disk = Some(bytes);
        }
        if delayed == 6 {
            let mut replacement = Session::new((*before).clone());
            replacement.document = before.clone(); // 同 Arc 的新会话也不能接受旧会话结果。
            app.world_mut().resource_mut::<AnimationEditorState>().sessions.insert(fixture.path.clone(), replacement);
        }
        if delayed == 7 {
            app.world_mut().resource_mut::<AnimationHost>().project_identity.as_mut().unwrap().context = Some(2);
        }
        app.world_mut().resource_mut::<AssetPreviewState>().render_visible = false;
        app.update();
        assert!(app.world().resource::<AnimationEditorState>().mesh_geometry_work.is_some());
        assert!(Arc::ptr_eq(&app.world().resource::<AnimationEditorState>().sessions[&fixture.path].document, &before));
        resume.send(()).unwrap();
    }

    if delayed == 6 || delayed == 7 {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            app.update();
            if !app.world().resource::<AnimationEditorState>().busy() { break; }
            assert!(Instant::now() < deadline, "旧工程或旧会话的任务未退休");
            std::thread::yield_now();
        }
        let editor = app.world().resource::<AnimationEditorState>();
        assert_eq!(editor.sessions[&fixture.path].cursor, 0);
        assert!(Arc::ptr_eq(&editor.sessions[&fixture.path].document, &before));
        assert!(editor.mesh_geometry_transition.is_none());
        return;
    }

    // 修改发生在首次监听前；对照组同样产生 Modified，但保持内容不变。
    let mut actual = original_positions.clone();
    if external_change { actual[0][0] += 10.0; }
    app.world_mut().increment_change_tick();
    app.world_mut().resource_mut::<Assets<Mesh>>().get_mut(&source).unwrap()
        .insert_attribute(Mesh::ATTRIBUTE_POSITION, actual.clone());
    assert!(app.world().resource::<mesh_asset_versions::MeshAssetVersions>()
        .pair(source.id(), source.id()).is_none(), "首次登记前不能已有监听");
    app.update(); // 实际 PostUpdate 的 AssetEventSystems 发布此前的 Modified。
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let meshes = app.world().get_resource_ref::<Assets<Mesh>>().unwrap();
        let versions = app.world().resource::<mesh_asset_versions::MeshAssetVersions>();
        if versions.caught_up(meshes.last_changed()) { break; }
        assert!(Instant::now() < deadline, "外部修改的真实事件未收口");
        app.update();
    }
    assert_eq!(positions(app.world(), &source), actual);
    assert!(app.world().resource::<mesh_asset_versions::MeshAssetVersions>()
        .pair(source.id(), source.id()).is_none(), "排空旧消息不能冒充来源监听");

    while app.world().resource::<AnimationEditorState>().sessions[&fixture.path].cursor == 0 {
        assert!(Instant::now() < deadline, "真实几何历史未生成：{}",
            app.world().resource::<AnimationEditorState>().status);
        app.update();
        std::thread::yield_now();
    }
    let animation = app.world().resource::<AnimationEditorState>();
    if delayed == 5 {
        let session = &animation.sessions[&fixture.path];
        assert!(session.source_changed && session.mesh_visual_revalidation.is_some());
        assert!(!session.mesh_visual_conflict, "文件变化本身不能冒称已发现真实网格冲突");
        assert_eq!((session.cursor, session.history.len()), (1, 1));
        assert!(animation.mesh_geometry_transition.is_none(), "未经重新证明不得发布旧画面");
        let (actual, _) = session.document.inspect_structure(|structure| structure.primitive_geometry(0, 0)).unwrap();
        assert_eq!(actual, author_positions.iter().map(|point| *point + Vec3::Y).collect::<Vec<_>>(),
            "真实磁盘换代不能吞掉用户已确认的几何结果");
        assert_eq!(std::fs::read(&fixture.path).unwrap(), changed_disk.unwrap(), "作者历史不能覆盖外部文件");
        assert!(!app.world().resource::<AssetPreviewState>().displayed_document.as_ref().unwrap().valid);
        let after = session.document.clone();
        let disk = std::fs::read(&fixture.path).unwrap();
        loop {
            app.update();
            let editor = app.world().resource::<AnimationEditorState>();
            if editor.sessions[&fixture.path].external_change_confirmed && !editor.busy() { break; }
            assert!(Instant::now() < deadline, "已确认编辑后的磁盘冲突未完成复验：{}", editor.status);
            std::thread::yield_now();
        }
        app.world_mut().resource_mut::<AnimationEditorState>().pending = Some(PendingAction::Save);
        loop {
            app.update();
            let editor = app.world().resource::<AnimationEditorState>();
            if !editor.busy() { break; }
            assert!(Instant::now() < deadline, "冲突保存未沿原事务结束：{}", editor.status);
            std::thread::yield_now();
        }
        let editor = app.world().resource::<AnimationEditorState>();
        assert!(editor.status.contains("保存失败"), "冲突保存必须说明失败：{}", editor.status);
        assert!(Arc::ptr_eq(&editor.sessions[&fixture.path].document, &after));
        assert!(editor.sessions[&fixture.path].dirty());
        assert_eq!(std::fs::read(&fixture.path).unwrap(), disk, "保存冲突不能覆盖外部文件");
        return;
    }
    if delayed == 2 {
        assert!(animation.mesh_geometry_transition.is_none(), "同路径新标签不能接管旧实例候选");
        assert_eq!(animation.sessions[&fixture.path].cursor, 1, "确认的编辑仍属于原文件会话");
        assert_eq!(app.world().resource::<AssetPreviewState>().selected_tab, Some(1));
        return;
    }
    let transition = animation.mesh_geometry_transition.as_ref().unwrap();
    assert!(Arc::ptr_eq(&transition.before, &before));
    assert_eq!((transition.tab, transition.entity, transition.root, transition.generation),
        (Some(1), Some(root), Some(root), Some(1)));
    let session = &animation.sessions[&fixture.path];
    assert!(Arc::ptr_eq(&transition.after, &session.document));
    assert_eq!(session.cursor, 1);
    assert!(matches!(session.history.first(), Some(Edit::MeshGeometry { node: 0, .. })));
    let after = session.document.clone();
    assert!(!Arc::ptr_eq(&after, &before));
    if delayed != 0 {
        if delayed == 1 { assert!(app.world().resource::<AnimationHost>().closing); }
        let mut surface = SurfaceProjection::default();
        assert!(prepare(app.world_mut(), &mut surface));
        assert!(app.world().resource::<AnimationEditorState>().mesh_geometry_transition.is_some());
        return; // 关闭等待时只先认领作者历史，画面仍由既有交接另行核验。
    }

    let mut surface = SurfaceProjection::default();
    if static_view {
        surface.identity = Some(Identity { document: before.clone(), node: 0, entity: root,
            world: Mat4::IDENTITY, ticket: 0, root, generation: 1, tab: 1 });
    }
    let mut waiting_change_done = false;
    let mut candidate_removed = false;
    loop {
        // 历史准备与采用都走正式公共系统，而不是直接伪造交接完成状态。
        app.update();
        assert!(prepare(app.world_mut(), &mut surface));
        adopt(app.world_mut(), &mut surface);
        if recover_undo && !external_change && !candidate_removed {
            let candidate = surface.history.as_ref().and_then(|history| history.full.as_ref())
                .and_then(|asset| asset.primitive(app.world(), 0, 0).unwrap());
            if let Some((_, mesh)) = candidate {
                assert_ne!(mesh, source);
                app.world_mut().resource_mut::<Assets<Mesh>>().remove(mesh.id()).expect("真实移除内存候选");
                candidate_removed = true;
            }
        }
        if change_while_waiting && !waiting_change_done
            && surface.history.as_ref().is_some_and(|history| history.instance.revealed()) {
            waiting_change_done = true;
            app.world_mut().resource_mut::<AssetPreviewState>().render_visible = false;
            actual[0][0] += 10.0;
            app.world_mut().resource_mut::<Assets<Mesh>>().get_mut(&source).unwrap()
                .insert_attribute(Mesh::ATTRIBUTE_POSITION, actual.clone());
            assert!(prepare(app.world_mut(), &mut surface));
            assert!(surface.history.as_ref().is_some_and(|history| !history.failed),
                "事件尚未收口时应保留当前画面而不是猜测冲突");
            app.update(); // 真正的 PostUpdate 资产事件收口位于 prepare 与 adopt 之间。
            adopt(app.world_mut(), &mut surface);
            assert!(surface.history.as_ref().is_some_and(|history| history.failed),
                "已收口的真实来源修改必须在 PostUpdate 拒绝历史候选");
        }
        let failed = surface.history.as_ref().is_some_and(|history| history.failed)
            || surface.history.is_none() && surface.failed_document.is_some();
        if external_change && surface.history.as_ref().is_some_and(|history| history.instance.revealed()) {
            let history = surface.history.as_ref().unwrap();
            let group = history.instance.group().unwrap();
            assert_eq!(app.world().get::<Visibility>(group), Some(&Visibility::Hidden),
                "更早的作者文档不能覆盖已真实修改并收口的同句柄来源");
        }
        if failed {
            assert!(external_change || change_while_waiting || recover_undo && candidate_removed,
                "一致来源不能误报历史冲突：{}", app.world().resource::<AssetPreviewState>().status);
            let status = &app.world().resource::<AssetPreviewState>().status;
            assert!(status.contains("来源") || status.contains("网格") || status.contains("图元") || status.contains("几何"),
                "必须明确报告来源冲突：{status}");
            assert_eq!(app.world().get::<Mesh3d>(primitive).unwrap().0, source);
            assert_eq!(positions(app.world(), &source), actual, "冲突回滚不能覆盖外部修改");
            let session = &app.world().resource::<AnimationEditorState>().sessions[&fixture.path];
            assert_eq!(session.cursor, 1, "已确认的草稿和撤销历史必须保留");
            assert!(Arc::ptr_eq(&session.document, &after));
            if recover_undo {
                assert_eq!(app.world().resource::<AssetPreviewState>().displayed_document.as_ref().unwrap().valid, !external_change,
                    "只有真实原网格冲突才撤销旧画面凭据");
                assert_eq!(session.mesh_visual_conflict, external_change);
                app.insert_resource(surface)
                    .add_systems(Update, super::super::prepare)
                    .add_systems(PostUpdate, super::super::adopt.after(mesh_asset_versions::collect));
                if external_change {
                    // 正式文件监听仍以真实文件加载和 AssetServer 热更驱动。
                    super::super::draft_projection::install_source_watch_for_tests(&mut app);
                    let file: Handle<Gltf> = app.world().resource::<AssetServer>().load("fixture.glb");
                    loop {
                        app.update();
                        let editor = app.world().resource::<AnimationEditorState>();
                        if app.world().resource::<AssetServer>().is_loaded_with_dependencies(file.id())
                            && !editor.busy() && !editor.sessions[&fixture.path].source_changed { break; }
                        assert!(Instant::now() < deadline, "原文件监听未完成首次加载");
                        std::thread::yield_now();
                    }
                }
                loop {
                    app.update();
                    let surface = app.world().resource::<SurfaceProjection>();
                    let editor = app.world().resource::<AnimationEditorState>();
                    if surface.quiescent() && surface.retired.is_none() && !editor.busy() { break; }
                    assert!(Instant::now() < deadline, "失败候选未完成正式退休");
                    std::thread::yield_now();
                }
                if external_change {
                    app.world_mut().resource_mut::<AnimationEditorState>().pending = Some(PendingAction::Undo);
                    app.update(); // 后台 Undo 已入唯一工作槽，此时关闭旧标签并以同路径重开。
                    assert!(app.world().resource::<AnimationEditorState>().work.is_some());
                    app.world_mut().resource_mut::<AssetPreviewWorkspace>().expanded.as_mut().unwrap().id = 2;
                    loop {
                        app.update();
                        if !app.world().resource::<AnimationEditorState>().busy() { break; }
                        assert!(Instant::now() < deadline, "过期的作者历史任务未退休");
                        std::thread::yield_now();
                    }
                    let session = &app.world().resource::<AnimationEditorState>().sessions[&fixture.path];
                    assert_eq!(session.cursor, 1, "同路径新标签不能认领旧标签的撤销");
                    assert!(Arc::ptr_eq(&session.document, &after));
                    app.world_mut().resource_mut::<AssetPreviewWorkspace>().expanded.as_mut().unwrap().id = 1;
                }
                app.world_mut().resource_mut::<AnimationEditorState>().pending = Some(PendingAction::Undo);
                if external_change {
                    app.update(); // 确认后的历史工作必须允许 F12 关闭等待其入栈。
                    assert!(app.world().resource::<AnimationEditorState>().work.is_some());
                    app.world_mut().resource_mut::<AnimationHost>().closing = true;
                }
                loop {
                    app.update();
                    let editor = app.world().resource::<AnimationEditorState>();
                    let session = &editor.sessions[&fixture.path];
                    let shown = app.world().resource::<AssetPreviewState>().displayed_document.as_ref().unwrap();
                    if session.cursor == 0 && (external_change || Arc::ptr_eq(&shown.document, &session.document))
                        && !editor.busy()
                        && editor.mesh_geometry_transition.is_none() { break; }
                    assert!(Instant::now() < deadline, "确认历史后的撤销未恢复画面：{}", editor.status);
                    std::thread::yield_now();
                }
                if external_change { app.world_mut().resource_mut::<AnimationHost>().closing = false; }
                let visible_source = app.world().get::<Mesh3d>(primitive).unwrap().0.clone();
                assert_eq!(positions(app.world(), &visible_source), if external_change { actual.clone() } else { original_positions.clone() },
                    "冲突撤销不能覆盖外部网格；正常撤销须恢复历史目标");
                if external_change {
                    let session = &app.world().resource::<AnimationEditorState>().sessions[&fixture.path];
                    assert_eq!((session.cursor, session.saved_cursor, session.history.len()), (0, Some(0), 1));
                    assert!(session.mesh_visual_conflict && !session.dirty());
                    let (restored, _) = session.document.inspect_structure(|structure| structure.primitive_geometry(0, 0)).unwrap();
                    assert_eq!(restored, author_positions, "撤销必须真正恢复作者网格，而不只是改变游标");
                    assert!(!app.world().resource::<AssetPreviewState>().displayed_document.as_ref().unwrap().valid);

                    // 在已回到保存游标后真实改盘并重载，自动复验不得把 redo 当成干净会话丢掉。
                    let external_disk = translated_disk(&disk_before);
                    std::fs::write(&fixture.path, &external_disk).unwrap();
                    app.world().resource::<AssetServer>().reload("fixture.glb");
                    loop {
                        app.update();
                        let editor = app.world().resource::<AnimationEditorState>();
                        let session = &editor.sessions[&fixture.path];
                        if session.source_changed && session.external_change_confirmed && !editor.busy() { break; }
                        assert!(Instant::now() < deadline, "真实外部文件更新未完成冲突复验：{}", editor.status);
                        std::thread::yield_now();
                    }
                    for _ in 0..8 { app.update(); }
                    let session = &app.world().resource::<AnimationEditorState>().sessions[&fixture.path];
                    assert_eq!((session.cursor, session.saved_cursor, session.history.len()), (0, Some(0), 1),
                        "冲突已确认后自动重载不能替换会话或清除 redo");
                    assert!(session.mesh_visual_conflict && session.source_changed && session.external_change_confirmed);
                    assert!(session.conflicted_mesh_history(&PendingAction::Redo));
                    assert_eq!(std::fs::read(&fixture.path).unwrap(), external_disk, "自动复验不能覆盖外部文件");
                    conflicted_header_history(&mut app, &fixture, &external_disk, deadline);
                    // 测试中的外部工具恢复原文件后，既有磁盘冲突门解除；Mesh 冲突仍独立存在。
                    std::fs::write(&fixture.path, &disk_before).unwrap();
                    app.world().resource::<AssetServer>().reload("fixture.glb");
                    loop {
                        app.update();
                        let editor = app.world().resource::<AnimationEditorState>();
                        if !editor.sessions[&fixture.path].source_changed && !editor.busy() { break; }
                        assert!(Instant::now() < deadline, "磁盘恢复后未重新核验：{}", editor.status);
                        std::thread::yield_now();
                    }
                    app.world_mut().resource_mut::<AnimationEditorState>().pending = Some(PendingAction::Redo);
                    loop {
                        app.update();
                        let editor = app.world().resource::<AnimationEditorState>();
                        if editor.sessions[&fixture.path].cursor == 1 && !editor.busy() { break; }
                        assert!(Instant::now() < deadline, "冲突中的真实重做未进入原作者历史：{}", editor.status);
                        std::thread::yield_now();
                    }
                    let editor = app.world().resource::<AnimationEditorState>();
                    let session = &editor.sessions[&fixture.path];
                    assert!(session.mesh_visual_conflict && !session.source_changed);
                    assert!(editor.mesh_geometry_transition.is_none(), "无画面证明不能伪造表面交接");
                    let (redone, _) = session.document.inspect_structure(|structure| structure.primitive_geometry(0, 0)).unwrap();
                    let (expected, _) = after.inspect_structure(|structure| structure.primitive_geometry(0, 0)).unwrap();
                    assert_eq!(redone, expected, "重做必须真正恢复作者网格");
                    assert!(!app.world().resource::<AssetPreviewState>().displayed_document.as_ref().unwrap().valid);
                    assert_eq!(positions(app.world(), &visible_source), actual, "重做不能覆盖外部 Mesh");
                    assert_eq!(std::fs::read(&fixture.path).unwrap(), disk_before, "历史操作不能改写磁盘文件");
                } else {
                    assert_eq!(std::fs::read(&fixture.path).unwrap(), disk_before, "撤销草稿不能修改磁盘来源");
                }
                return;
            }
            break;
        }
        if surface.history.as_ref().is_some_and(|history| history.published) {
            assert!(!external_change, "作者 before 早于当前实际网格时不能授信旧候选");
            let preview = app.world().resource::<AssetPreviewState>();
            let displayed = preview.displayed_document.as_ref().unwrap();
            assert!(Arc::ptr_eq(&displayed.document, &after));
            assert_eq!(displayed.gltf, gltf, "局部采用不能替换真实来源目录");
            assert!(!displayed.complete_root);
            assert_eq!(preview.model.as_ref().unwrap().catalog.gltf, gltf);
            assert!(surface.history_asset.as_ref().unwrap().gltf().is_none(), "节点历史应直接采用内存网格");
            assert!(surface.history.as_ref().unwrap().before_asset.as_ref().unwrap().gltf().is_none(),
                "普通历史的校验基线也不应重新加载 GLB");
            if static_view {
                // 历史自己的监听归还后，可见静态组仍独立守护实际新原网格和候选。
                assert!(surface.history.as_mut().unwrap().instance.retire_assets(app.world_mut(), BUDGET));
                assert!(surface.baseline.as_ref().unwrap().watched_assets_ready(app.world(),
                    super::super::group_watch::Check::Authorize).unwrap());
                let current = app.world().get::<Mesh3d>(primitive).unwrap().0.clone();
                app.world_mut().resource_mut::<Assets<Mesh>>().get_mut(&current).unwrap()
                    .insert_attribute(Mesh::ATTRIBUTE_POSITION, actual.clone());
                app.update();
                assert!(surface.baseline.as_ref().unwrap().watched_assets_ready(app.world(),
                    super::super::group_watch::Check::Authorize).is_err(),
                    "历史监听已退休后，原网格真实 Modified 仍须撤销可见候选证明");
                return;
            }
            if promote {
                assert!(!app.world().resource::<AssetPreviewState>().displayed_document.as_ref().unwrap().complete_root);
                // 局部历史夹具原本手工提供图元；通过 Bevy 正式 spawner 增加可校验的 Scene0 实例。
                use bevy::{asset::{AssetApp, AssetEventSystems}, world_serialization::{DynamicWorld, WorldAsset, WorldAssetRoot,
                    WorldInstance, WorldInstanceSpawner, world_instance_spawner, world_instance_spawner_system}};
                use feathrise_scene_core::mesh_asset_versions::{WorldAssetVersions, world_before_flush, world_collect};
                app.init_asset::<DynamicWorld>().init_resource::<WorldInstanceSpawner>()
                    .init_resource::<WorldAssetVersions>()
                    .add_systems(bevy::app::SpawnScene, (world_instance_spawner, world_instance_spawner_system).chain())
                    .add_systems(PostUpdate, world_before_flush.before(AssetEventSystems))
                    .add_systems(PostUpdate, world_collect.after(AssetEventSystems));
                let scene = app.world_mut().resource_mut::<Assets<WorldAsset>>().add(WorldAsset::new(World::new()));
                app.world_mut().entity_mut(root).insert(WorldAssetRoot(scene.clone()));
                {
                    let mut preview = app.world_mut().resource_mut::<AssetPreviewState>();
                    preview.content = AssetPreviewContent::Model { handle: scene.clone(), root, phase: AssetPreviewPhase::Ready };
                    preview.displayed_document.as_mut().unwrap().scene = scene;
                }
                app.update();
                app.update();
                assert!(app.world().get::<WorldInstance>(root).is_some());
                app.insert_resource(surface)
                    .init_resource::<super::super::super::draft_projection::DraftProjection>()
                    .add_systems(Update, (super::super::prepare,
                        super::super::super::draft_projection::prepare).chain())
                    .add_systems(PostUpdate, super::super::adopt.after(mesh_asset_versions::collect));
                use super::super::super::draft_projection::DraftProjection;
                // 退出建模后，撤销和重做仍在同一节点交接，不能因空闲一帧自动编码整根。
                for (action, cursor) in [(None, 1), (Some(PendingAction::Undo), 0), (Some(PendingAction::Redo), 1)] {
                    if let Some(action) = action {
                        app.world_mut().resource_mut::<AnimationEditorState>().pending = Some(action);
                    }
                    loop {
                        app.update();
                        let editor = app.world().resource::<AnimationEditorState>();
                        let session = &editor.sessions[&fixture.path];
                        let preview = app.world().resource::<AssetPreviewState>();
                        assert_eq!(preview.scene_root(), Some(root));
                        assert!(!app.world().resource::<DraftProjection>().preparing_document(&session.document));
                        if session.cursor == cursor && !editor.busy() && editor.mesh_geometry_transition.is_none()
                            && app.world().resource::<SurfaceProjection>().quiescent() {
                            let displayed = preview.modeling_base_document(&session.document).expect("网格画面必须与历史同版");
                            assert!(!displayed.complete_root);
                            let mesh = &app.world().get::<Mesh3d>(primitive).unwrap().0;
                            let expected = session.document.inspect_structure(|structure| structure.primitive_geometry(0, 0)).unwrap().0;
                            assert_eq!(positions(app.world(), mesh), expected.iter().map(|point| point.to_array()).collect::<Vec<_>>());
                            break;
                        }
                        assert!(Instant::now() < deadline, "网格历史未完成：{}，{}", editor.status, preview.status);
                        std::thread::yield_now();
                    }
                }
                assert_eq!(std::fs::read(&fixture.path).unwrap(), disk_before);
                app.world_mut().resource_mut::<AnimationHost>().weights_own_viewport = true;
                loop {
                    app.update();
                    let editor = app.world().resource::<AnimationEditorState>();
                    let document = &editor.sessions[&fixture.path].document;
                    if app.world().resource::<DraftProjection>().preparing_document(document) {
                        let preview = app.world().resource::<AssetPreviewState>();
                        assert_eq!(preview.scene_root(), Some(root), "等待调权所需的完整根时仍保留局部画面");
                        assert!(preview.modeling_base_document(document).is_some());
                        return;
                    }
                    assert!(Instant::now() < deadline, "调权请求未启动完整草稿根");
                    std::thread::yield_now();
                }
            }
            break;
        }
        assert!(Instant::now() < deadline, "真实网格历史未完成或明确拒绝：{}",
            app.world().resource::<AssetPreviewState>().status);
        std::thread::yield_now();
    }
}

#[test]
fn confirmed_surface_is_recorded_when_the_file_canvas_closes() {
    use feathrise_editor_animation_model::{data::MeshSurfaceEdit, resources::{MeshCommitKind, MeshGeometryTarget}};
    let fixture = Fixture::new(false);
    let HistoryScene { mut app, before, root, _assets, .. } = history_scene(&fixture, false);
    let owner = MeshGeometryTarget { tab: 1, entity: root, root, generation: 1 };
    let project = app.world().resource::<AnimationHost>().project_identity.clone().unwrap();
    let after = Arc::new(before.edit_surface_if_changed(0, |draft| draft.edit_mesh_surface(0, 0,
        &[(0, 0)], MeshSurfaceEdit::Create { color: [1., 0., 0., 1.], image: None })).unwrap().unwrap());
    app.world_mut().resource_mut::<AnimationEditorState>().queue_prepared_mesh_edit(
        &fixture.path, &before, 0, MeshCommitKind::Surface, owner, &project, after.clone(), || Ok(())).unwrap();
    // 执行真正的文档驱动时旧画布已不存在，不得把关闭误认为用户取消修改。
    app.world_mut().resource_mut::<AnimationHost>().closing = true;
    app.world_mut().resource_mut::<AssetPreviewState>().selected_path = None;
    let deadline = Instant::now() + Duration::from_secs(5);
    while app.world().resource::<AnimationEditorState>().busy() {
        assert!(Instant::now() < deadline, "材质修改未完成");
        app.update();
        std::thread::yield_now();
    }
    let editor = app.world().resource::<AnimationEditorState>();
    let session = &editor.sessions[&fixture.path];
    assert!(session.adopted_mesh_edit(&after), "{}", editor.status);
    assert_eq!(session.document.material_count(), before.material_count() + 1);
    assert!(matches!(session.history.as_slice(), [Edit::Structure { .. }]));
    assert!(editor.mesh_geometry_transition.is_none(), "材质修改应发布整份文档");
}

#[test]
fn settled_source_changed_before_first_watch_cannot_adopt_older_glb_history() {
    run_history(false, false, false, false, 0, false); // 同内容 Modified 必须仍能正常提交，证明测试真正走到发布。
    run_history(true, false, false, false, 0, false); // 作者文档较早，外部不同内容不得被覆盖。
}

#[test]
fn confirmed_mesh_history_keeps_local_undo_redo_until_weights_need_a_complete_root() {
    run_history(false, true, false, false, 0, false);
}

#[test]
fn revealed_history_detects_real_source_flush_while_display_proof_waits() {
    run_history(false, false, true, false, 0, false);
}

#[test]
fn static_history_transfers_source_watch_to_visible_candidate() {
    run_history(false, false, false, true, 0, false);
}

#[test]
fn confirmed_geometry_enters_history_while_close_and_canvas_wait_for_worker() {
    run_history(false, false, false, false, 1, false);
}

#[test]
fn confirmed_geometry_cannot_publish_into_reopened_same_path_tab() {
    run_history(false, false, false, false, 2, false);
}

#[test]
fn confirmed_geometry_survives_external_motion_loading_and_ready() {
    run_history(false, false, false, false, 3, false);
    run_history(false, false, false, false, 4, false);
}

#[test]
fn confirmed_geometry_survives_real_disk_reload_before_worker_finishes() {
    run_history(false, false, false, false, 5, false);
}

#[test]
fn confirmed_geometry_rejects_late_results_for_new_session_or_project() {
    run_history(false, false, false, false, 6, false);
    run_history(false, false, false, false, 7, false);
}

#[test]
fn undo_after_candidate_mesh_removal_restores_exact_visible_history_target() {
    run_history(false, false, false, false, 0, true);
}

#[test]
fn real_mesh_conflict_keeps_author_undo_redo_and_external_disk() {
    run_history(true, false, false, false, 0, true);
}

#[test]
fn disabled_original_after_reveal_releases_history_and_retires_only_the_candidate() {
    use bevy::ecs::entity_disabling::Disabled;
    use feathrise_editor_animation_model::resources::{MeshCommitKind, MeshGeometryTarget};
    let fixture = Fixture::new(false);
    let HistoryScene { mut app, before, root, primitive, source, _assets, .. } = history_scene(&fixture, false);
    let project = app.world().resource::<AnimationHost>().project_identity.clone().unwrap();
    let owner = MeshGeometryTarget { tab: 1, entity: root, root, generation: 1 };
    let after = crate::ui::asset_preview::structure_edits::translated_candidate(&before);
    app.world_mut().resource_mut::<AnimationEditorState>().queue_prepared_mesh_edit(
        &fixture.path, &before, 0, MeshCommitKind::Geometry, owner, &project, after.clone(), || Ok(())).unwrap();
    app.init_resource::<SurfaceProjection>()
        .add_systems(Update, super::super::prepare)
        .add_systems(PostUpdate, super::super::adopt.after(mesh_asset_versions::collect));
    let deadline = Instant::now() + Duration::from_secs(20);
    let group = loop {
        app.update();
        let surface = app.world().resource::<SurfaceProjection>();
        if let Some(history) = surface.history.as_ref().filter(|history| history.instance.revealed()) {
            assert!(!history.instance.patched());
            break history.instance.group().unwrap();
        }
        assert!(Instant::now() < deadline, "历史候选未显示");
        std::thread::yield_now();
    };
    // 真实历史已经入栈。显示切换和隐藏原件写回之间，其他系统仍可能禁用原图元。
    app.world_mut().entity_mut(primitive).insert(Disabled);
    loop {
        app.update();
        let surface = app.world().resource::<SurfaceProjection>();
        if surface.quiescent() && surface.retired.is_none() && !app.world().resource::<AnimationEditorState>().busy() { break; }
        assert!(Instant::now() < deadline, "失效的候选仍占用历史或回收槽");
        std::thread::yield_now();
    }
    let world = app.world();
    let editor = world.resource::<AnimationEditorState>();
    let session = &editor.sessions[&fixture.path];
    assert!(editor.mesh_geometry_transition.is_none() && session.mesh_visual_conflict);
    assert!(session.adopted_mesh_edit(&after) && session.cursor == 1);
    assert!(!world.resource::<AssetPreviewState>().displayed_document.as_ref().unwrap().valid);
    assert!(world.get_entity(group).is_err());
    assert_eq!(world.get::<ChildOf>(primitive).unwrap().parent(), root);
    assert!(world.get::<Disabled>(primitive).is_some());
    assert_eq!(world.get::<Mesh3d>(primitive).unwrap().0, source);
    assert!(world.resource::<mesh_asset_versions::MeshAssetVersions>().pair(source.id(), source.id()).is_none());
}

#[test]
fn skinned_file_waits_for_mesh_events_without_a_geometry_gesture_and_reauthorizes_the_same_group() {
    use bevy::ecs::system::RunSystemOnce;
    use crate::ui::mesh_display::{MeshDisplay, Projection};

    let fixture = Fixture::new(true);
    let HistoryScene { mut app, before, root, source, _assets, .. } = history_scene(&fixture, true);
    let mut edit = MeshEditState::default();
    edit.set_model_target_for_test(before.clone(), root, 0, root, Mat4::IDENTITY);
    app.insert_resource(edit).init_resource::<SurfaceProjection>()
        .add_systems(Update, super::super::prepare)
        .add_systems(PostUpdate, super::super::adopt.after(mesh_asset_versions::collect));
    let projection = |world: &World| {
        let preview = world.resource::<AssetPreviewState>();
        Projection::surface(Some(preview), &before, 0, root, Mat4::IDENTITY,
            preview.modeling_base_document(&before).is_some(), true)
    };
    let deadline = Instant::now() + Duration::from_secs(20);
    while projection(app.world()) != Projection::Ready {
        app.update();
        assert!(Instant::now() < deadline, "静置基准未就绪 {}", app.world().resource::<AssetPreviewState>().status);
        std::thread::yield_now();
    }
    let baseline = |world: &World| world.resource::<SurfaceProjection>().baseline.as_ref().and_then(Visible::group);
    let group = baseline(app.world()).unwrap();
    let rejects = |display: MeshDisplay, state: Res<MeshEditState>| display.rejects_overlay(&state);
    // UV 和笔触松手均不创建几何候选。真实写入先于输入，事件在 PostUpdate 才收口。
    assert!(app.world().resource::<MeshEditState>().native_surface_candidate().is_none());
    let _other = app.world_mut().resource_mut::<Assets<Mesh>>().add(Mesh::from(Cuboid::default()));
    super::super::verify_visible(app.world_mut());
    assert_eq!(projection(app.world()), Projection::Assets);
    assert_eq!(app.world().get::<Visibility>(group), Some(&Visibility::Inherited));
    assert!(!app.world_mut().run_system_once(rejects).unwrap());
    app.update();
    assert_eq!(projection(app.world()), Projection::Ready);
    assert_eq!(baseline(app.world()), Some(group));

    let mut actual = positions(app.world(), &source);
    actual[0][0] += 0.25;
    app.world_mut().resource_mut::<Assets<Mesh>>().get_mut(&source).unwrap()
        .insert_attribute(Mesh::ATTRIBUTE_POSITION, actual);
    super::super::verify_visible(app.world_mut());
    assert_eq!(projection(app.world()), Projection::Assets);
    app.update();
    assert!(matches!(projection(app.world()), Projection::Failed(_)));
    assert_eq!(app.world().get::<Visibility>(group), Some(&Visibility::Hidden));
    assert!(app.world_mut().run_system_once(rejects).unwrap(), "本帧采用失败后绘制必须立即停止");
}
