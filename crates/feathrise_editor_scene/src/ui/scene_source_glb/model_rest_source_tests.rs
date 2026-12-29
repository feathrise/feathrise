//! 真实场景的原姿态、取消、来源换代与草稿保护。显示提交由独立原生像素回归取证。

use super::super::model_rest_write::ModelRestBatch;
use super::*;
use crate::authoring::{
    EditorAuthoringSession,
    source_glbs::{
        self, SourceGlbEdits, NativeChange, SourceGlbTarget, SourceNodeAddress, surface::{MeshCommitKind, open_node_fixture},
        SourcePrimitivePositionEdit,
    },
};
use avian3d::{prelude::Physics, schedule::PhysicsTime};
use bevy::transform::instance_pose::{
    InstancePoseHold, InstancePoseId, InstancePoseMember, InstancePosePass,
};
use bevy::{
    animation::{AnimationPlugin, AnimationTargetId},
    asset::{AssetApp, AssetPlugin, io::embedded::EmbeddedAssetRegistry},
    camera::visibility::VisibilityClass,
    ecs::system::RunSystemOnce,
    gltf::{GltfAssetLabel, GltfPlugin},
    mesh::{
        MeshPlugin,
        morph::MeshMorphWeights,
        skinning::{SkinnedMesh, SkinnedMeshInverseBindposes},
    },
    time::TimeUpdateStrategy,
    transform::{TransformPlugin, components::TransformTreeChanged},
    world_serialization::WorldSerializationPlugin,
};
use feathrise_editor_animation_model::data::GlbStructure;
use feathrise_runtime::game_plugins::WorldInteractionPlugin;
use feathrise_scene_facade::character_animation::{
    ActionWindow, AnimationControllerPlugin, ControllerAction, ControllerAsset, ControllerBinding,
    ControllerDefinition, controller_playback_stopped, stop_controller_playback,
};
use feathrise_scene_core::{
    input::{EditorInputState, in_game_mode, world_active},
    state::ScenePhase,
};
use serde_json::json;
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const ASSET_FILE: &str = "embedded://instance-rest/model.glb";

#[path = "model_rest_physics_tests.rs"]
mod physics;

fn scene_bytes() -> Vec<u8> {
    // 节点形态 0.25 覆盖 mesh 默认 0.625。片段把形态改成 0.875，并驱动模型根与关节。
    let mut binary = Vec::new();
    let mut views = Vec::new();
    let mut append = |bytes: Vec<u8>| {
        let index = views.len();
        views.push(json!({"buffer": 0, "byteOffset": binary.len(), "byteLength": bytes.len()}));
        binary.extend(bytes);
        index
    };
    let floats = |values: &[f32]| values.iter().copied().flat_map(f32::to_le_bytes).collect();
    let position = append(floats(&[0., 0., 0., 1., 0., 0., 0., 1., 0.]));
    let shape = append(floats(&[0., 0.125, 0., 0., 0.125, 0., 0., 0.125, 0.]));
    let time = append(floats(&[0., 1.]));
    let animated_root = append(floats(&[6., 3., 0., 6., 3., 0.]));
    let animated_shape = append(floats(&[0.875, 0.875]));
    let joints = append(vec![0; 12]);
    let weights = append(floats(&[1., 0., 0., 0., 1., 0., 0., 0., 1., 0., 0., 0.]));
    // 故意保留不相消的逆绑定，确保恢复静置关节不能等同去皮画面。
    let inverse = append(floats(
        &Mat4::from_translation(Vec3::new(0.125, -0.375, 0.)).to_cols_array(),
    ));
    let animated_joint = append(floats(&[0.75, 1.75, 0., 0.75, 1.75, 0.]));
    let document = json!({
        "asset": {"version": "2.0"}, "scene": 0, "scenes": [{"nodes": [0]}],
        "nodes": [{"name": "Actor", "translation": [2, 1, 0], "mesh": 0,
            "skin": 0, "weights": [0.25], "children": [1]},
            {"name": "Joint", "translation": [0.5, 0.75, 0], "children": [2]},
            {"name": "Attachment", "translation": [0, -0.5, 0], "mesh": 1}],
        "meshes": [{"weights": [0.625], "primitives": [{
            "attributes": {"POSITION": 0, "JOINTS_0": 5, "WEIGHTS_0": 6},
            "targets": [{"POSITION": 1}]}]},
            {"primitives": [{"attributes": {"POSITION": 0}}]}],
        "skins": [{"skeleton": 1, "joints": [1], "inverseBindMatrices": 7}],
        "buffers": [{"byteLength": binary.len()}],
        "bufferViews": views,
        "accessors": [{"bufferView": position, "componentType": 5126, "count": 3, "type": "VEC3",
            "min": [0, 0, 0], "max": [1, 1, 0]},
            {"bufferView": shape, "componentType": 5126, "count": 3, "type": "VEC3",
                "min": [0, 0.125, 0], "max": [0, 0.125, 0]},
            {"bufferView": time, "componentType": 5126, "count": 2, "type": "SCALAR",
                "min": [0], "max": [1]},
            {"bufferView": animated_root, "componentType": 5126, "count": 2, "type": "VEC3"},
            {"bufferView": animated_shape, "componentType": 5126, "count": 2, "type": "SCALAR"},
            {"bufferView": joints, "componentType": 5121, "count": 3, "type": "VEC4"},
            {"bufferView": weights, "componentType": 5126, "count": 3, "type": "VEC4"},
            {"bufferView": inverse, "componentType": 5126, "count": 1, "type": "MAT4"},
            {"bufferView": animated_joint, "componentType": 5126, "count": 2, "type": "VEC3"}],
        "animations": [{"samplers": [{"input": 2, "output": 3}, {"input": 2, "output": 4}, {"input": 2, "output": 8}],
            "channels": [{"sampler": 0, "target": {"node": 0, "path": "translation"}},
                {"sampler": 1, "target": {"node": 0, "path": "weights"}},
                {"sampler": 2, "target": {"node": 1, "path": "translation"}}]}]
    });
    gltf::binary::Glb {
        header: gltf::binary::Header {
            magic: *b"glTF",
            version: 2,
            length: 0,
        },
        json: serde_json::to_vec(&document).unwrap().into(),
        bin: Some(binary.into()),
    }
    .to_vec()
    .unwrap()
}

fn install_scene_bytes(app: &App, bytes: Vec<u8>) {
    let path = PathBuf::from("instance-rest/model.glb");
    app.world()
        .resource::<EmbeddedAssetRegistry>()
        .insert_asset(path.clone(), &path, bytes);
}

fn scene_fixture(bytes: Vec<u8>) -> App {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin::default(),
        WorldSerializationPlugin,
        TransformPlugin,
        MeshPlugin,
        GltfPlugin::default(),
        AnimationPlugin,
        AnimationControllerPlugin,
        WorldInteractionPlugin,
    ))
    .init_resource::<Time<Physics>>()
    .insert_resource(State::new(ScenePhase::Active))
    .init_asset::<Image>()
    .init_asset::<StandardMaterial>()
    .init_asset::<SkinnedMeshInverseBindposes>()
    .register_type::<Transform>()
    .register_type::<TransformTreeChanged>()
    .register_type::<GlobalTransform>()
    .register_type::<MorphWeights>()
    .register_type::<MeshMorphWeights>()
    .register_type::<Visibility>()
    .register_type::<InheritedVisibility>()
    .register_type::<ViewVisibility>()
    .register_type::<VisibilityClass>()
    .register_type::<AnimationTargetId>()
    .register_type::<AnimatedBy>()
    .register_type::<AnimationPlayer>()
    .register_type::<Mesh3d>()
    .register_type::<SkinnedMesh>()
    .register_type::<MeshMaterial3d<StandardMaterial>>()
    .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
        16,
    )));
    feathrise_scene_content::gltf_source::install_gltf_source_identity(&mut app);
    feathrise_scene_core::mesh_asset_versions::install_world_assets(&mut app);
    install_scene_bytes(&app, bytes);
    app.finish();
    app.cleanup();
    app
}

fn loaded_node(world: &World, root: Entity, index: usize) -> Option<Entity> {
    let mut pending = vec![root];
    while let Some(entity) = pending.pop() {
        if world
            .get::<EmbeddedNodeIndex>(entity)
            .is_some_and(|node| node.0 == index)
        {
            return Some(entity);
        }
        if let Some(children) = world.get::<Children>(entity) {
            pending.extend(children.iter());
        }
    }
    None
}

/// 实际网格编辑生成的同一份未保存来源，恢复姿态只能借用它的身份。
struct DraftFixture {
    disk: PathBuf,
    original: Vec<u8>,
    edits: SourceGlbEdits,
}

impl DraftFixture {
    fn install(app: &mut App, original: Vec<u8>) -> Self {
        let folder = std::env::temp_dir().canonicalize().unwrap();
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let name = format!("feathrise-model-rest-{}-{nonce}.glb", std::process::id());
        let disk = folder.join(&name);
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&disk)
            .unwrap();
        let mut fixture = Self {
            disk,
            original,
            edits: SourceGlbEdits::default(),
        };
        file.write_all(&fixture.original).unwrap();
        drop(file);
        let structure = GlbStructure::from_bytes(&fixture.original).unwrap();
        let target = SourceGlbTarget {
            path: name.clone(),
            world: Mat4::IDENTITY,
            node: Some(SourceNodeAddress {
                scene: 0,
                index: 0,
                mesh: Some(0),
                path: structure.node_path_in_scene(0, 0).unwrap().into(),
            }),
        };
        let (mesh, primitives, _) =
            source_glbs::read_mesh(&folder, &target, &fixture.edits).unwrap();
        let (positions, indices) = &primitives[0];
        let mut moved = positions.clone();
        moved[0] += Vec3::X * 0.125;
        let change = NativeChange::Positions(vec![SourcePrimitivePositionEdit {
            primitive: 0,
            expected_positions: positions.clone().into(),
            expected_indices: indices.clone().into(),
            positions: moved.clone().into(),
            local_linear: Mat3::IDENTITY,
            affected: vec![0].into(), mirrored: Default::default(), weighted: Default::default(),
        }].into());
        let scene = open_node_fixture(&folder, &fixture.edits, &target).unwrap();
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let next = change.edit_document(&scene.document, scene.node, mesh, &cancel).unwrap().unwrap();
        fixture.edits = bevy::tasks::block_on(feathrise_editor_scene_glb::surface::commit_document(&scene, &folder, &cancel, next, MeshCommitKind::Geometry)).unwrap().after;
        let edited = fixture.edits.version(&name).unwrap();
        assert_eq!(
            edited
                .structure()
                .unwrap()
                .primitive_geometry(0, 0)
                .unwrap()
                .0,
            moved
        );
        assert!(edited.has_deferred_geometry());
        let mut draft = crate::authoring::test_heightfield_draft(Arc::new(vec![0; 121]));
        draft.source_glb_edits = fixture.edits.clone();
        app.insert_resource(EditorAuthoringSession {
            draft: Some(draft),
            revision: 3,
            ..default()
        });
        fixture
    }

    fn assert_current(&self, world: &World) {
        let session = world.resource::<EditorAuthoringSession>();
        assert_eq!(session.revision, 3);
        assert_eq!(session.successful_save_sequence, 0);
        let current = &session.draft.as_ref().unwrap().source_glb_edits;
        current.verify_current(&self.edits).unwrap();
        let current = current
            .version(self.disk.file_name().unwrap().to_str().unwrap())
            .unwrap();
        assert!(current.same_revision(self.edits.version(self.disk.file_name().unwrap().to_str().unwrap()).unwrap()));
        assert_eq!(fs::read(&self.disk).unwrap(), self.original);
    }
}

impl Drop for DraftFixture {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.disk);
    }
}

fn palette_point(world: &World, mesh: Entity, morph: Entity) -> Vec3 {
    let binding = world.get::<SkinnedMesh>(mesh).unwrap();
    let inverse = world
        .resource::<Assets<SkinnedMeshInverseBindposes>>()
        .get(&binding.inverse_bindposes)
        .unwrap()[0];
    let joint = world
        .get::<GlobalTransform>(binding.joints[0])
        .unwrap()
        .to_matrix();
    let weight = world.get::<MorphWeights>(morph).unwrap().weights()[0];
    (joint * inverse).transform_point3(Vec3::Y * weight * 0.125)
}

fn recover(
    app: &mut App,
    id: InstancePoseId,
    batch: &mut ModelRestBatch,
    count: usize,
) -> InstancePosePass {
    let recovery = InstancePosePass::begin_recovery(app.world_mut(), id).unwrap();
    batch.restart_recovery();
    for index in 0..count {
        assert_eq!(
            batch.rollback_step(&recovery, app.world_mut(), 1).unwrap(),
            index + 1 == count
        );
        app.update();
    }
    assert!(recovery.current(app.world()));
    recovery
}

#[test]
fn real_scene_restores_skeleton_morph_and_attachments_without_losing_draft() {
    let bytes = scene_bytes();
    let mut app = scene_fixture(bytes.clone());
    let draft = DraftFixture::install(&mut app, bytes);
    let assets = app.world().resource::<AssetServer>();
    let scene: Handle<WorldAsset> = assets.load(GltfAssetLabel::Scene(0).from_asset(ASSET_FILE));
    let clip: Handle<AnimationClip> =
        assets.load(GltfAssetLabel::Animation(0).from_asset(ASSET_FILE));
    let root = app.world_mut().spawn(WorldAssetRoot(scene.clone())).id();
    let other = app.world_mut().spawn(WorldAssetRoot(scene.clone())).id();
    let limit = Instant::now() + Duration::from_secs(10);
    let wait = || {
        assert!(Instant::now() < limit, "真实场景未完成加载或播放");
        std::thread::yield_now();
    };
    let (node, other_node) = loop {
        app.update();
        if let (Some(node), Some(other_node)) = (
            loaded_node(app.world(), root, 0),
            loaded_node(app.world(), other, 0),
        ) {
            break (node, other_node);
        }
        wait();
    };
    let joint = loaded_node(app.world(), root, 1).unwrap();
    let rigid = loaded_node(app.world(), root, 2).unwrap();
    let other_joint = loaded_node(app.world(), other, 1).unwrap();
    let skinned = app
        .world()
        .get::<Children>(node)
        .unwrap()
        .iter()
        .find(|entity| app.world().get::<SkinnedMesh>(*entity).is_some())
        .unwrap();
    let binding = app.world().get::<SkinnedMesh>(skinned).unwrap().clone();
    assert_eq!(binding.joints, vec![joint]);
    let mesh = app.world().get::<Mesh3d>(skinned).unwrap().0.clone();
    let player = app.world().get::<AnimatedBy>(node).unwrap().0;
    let expected = *app.world().get::<Transform>(node).unwrap();
    let untouched = *app.world().get::<GlobalTransform>(other_joint).unwrap();
    assert_eq!(expected.translation, Vec3::new(2., 1., 0.));
    assert_eq!(
        app.world().get::<MorphWeights>(node).unwrap().weights(),
        &[0.25]
    );
    let world = app.world_mut();
    let (graph, clip_node) = AnimationGraph::from_clip(clip);
    let graph = world.resource_mut::<Assets<AnimationGraph>>().add(graph);
    world
        .entity_mut(player)
        .insert(AnimationGraphHandle(graph.clone()));
    let controller = ControllerAsset::new(ControllerDefinition::humanoid_template()).unwrap();
    let controller = world
        .resource_mut::<Assets<ControllerAsset>>()
        .add(controller);
    world.entity_mut(root).insert((
        ControllerBinding::new(controller, player).with_base_graph(graph),
        ControllerAction {
            window: Some(ActionWindow {
                id: 1,
                node: clip_node,
                seconds: 0.5,
                upper_body_only: false,
                blend_in: 0.,
                blend_out: 0.,
            }),
            ..default()
        },
    ));
    while app.world().get::<MorphWeights>(node).unwrap().weights() != &[0.875]
        || app.world().get::<Transform>(joint).unwrap().translation != Vec3::new(0.75, 1.75, 0.)
    {
        app.update();
        wait();
    }
    let animated = palette_point(app.world(), skinned, node);
    assert_eq!(animated, Vec3::new(6.875, 4.484375, 0.));
    assert!(app.world_mut().run_system_once(in_game_mode).unwrap());
    app.world_mut()
        .resource_mut::<EditorInputState>()
        .scene_editor_open = true;
    stop_controller_playback(app.world_mut(), root, player).unwrap();
    app.update();
    assert!(!app.world_mut().run_system_once(world_active).unwrap());
    assert!(app.world().resource::<Time<Virtual>>().is_paused());
    assert!(app.world().resource::<Time<Physics>>().is_paused());
    let source = loop {
        if let Some(source) = ModelRestSource::capture(app.world_mut(), root).unwrap() {
            break source;
        }
        app.update();
        wait();
    };
    let frame = source.frame(app.world()).unwrap().unwrap();
    let changed = frame.node(node, player).unwrap().unwrap();
    assert_eq!(
        (changed.entity, changed.player, changed.index),
        (node, player, 0)
    );
    assert_eq!(
        changed.transform,
        Some((Transform::from_xyz(6., 3., 0.), expected))
    );
    assert_eq!(changed.morph, Some((vec![0.875], vec![0.25])));
    assert_eq!(
        frame
            .node(joint, player)
            .unwrap()
            .unwrap()
            .transform
            .unwrap()
            .1
            .translation,
        Vec3::new(0.5, 0.75, 0.)
    );
    assert!(frame.node(other_node, player).unwrap().is_none());
    assert!(controller_playback_stopped(app.world(), root, player));
    assert_eq!(
        app.world()
            .get::<MorphWeights>(other_node)
            .unwrap()
            .weights(),
        &[0.25]
    );

    // 在真实已加载实例上验证原生局部、全局和附件姿态。显示门另由真实渲染测试取证。
    let world = app.world_mut();
    let offset = Transform::from_xyz(0., 0., 0.5);
    let attachment = world.spawn((ChildOf(joint), offset)).id();
    let id = world
        .resource_mut::<InstancePoseHold>()
        .reserve(root)
        .unwrap();
    // 测试树很小。正式路径沿现有实例扫描逐项登记，不能使用此测试的一次性遍历。
    let mut members = Vec::new();
    let mut pending = world
        .get::<Children>(root)
        .unwrap()
        .iter()
        .map(|child| (child, root))
        .collect::<Vec<_>>();
    while let Some((entity, parent)) = pending.pop() {
        if let Some(children) = world.get::<Children>(entity) {
            pending.extend(children.iter().rev().map(|child| (child, entity)));
        }
        let animated_node = world.get::<EmbeddedNodeIndex>(entity).is_some();
        world.entity_mut(entity).insert(InstancePoseMember::new(id));
        members.push((entity, parent, animated_node.then_some(player)));
    }
    let count = members.len();
    let batch = || {
        let mut batch = ModelRestBatch::default();
        for &(entity, parent, player) in &members {
            batch.enroll(entity, parent, player);
        }
        batch
    };
    app.update();
    let attachment_before = *app.world().get::<GlobalTransform>(attachment).unwrap();
    assert!(app.world_mut().resource_mut::<InstancePoseHold>().hide(id));
    let cancelled = InstancePosePass::begin(app.world_mut(), id).unwrap();
    let mut partial = batch();
    for _ in 0..count {
        assert!(
            !partial
                .apply_step(&source, &cancelled, app.world_mut(), 1)
                .unwrap()
        );
        app.update();
        if app.world().get::<MorphWeights>(node).unwrap().weights() == &[0.25] {
            break;
        }
    }
    assert_eq!(
        app.world().get::<MorphWeights>(node).unwrap().weights(),
        &[0.25]
    );
    assert_eq!(
        app.world().get::<Transform>(joint).unwrap().translation,
        Vec3::new(0.75, 1.75, 0.)
    );
    assert_eq!(
        app.world().get::<GlobalTransform>(attachment),
        Some(&attachment_before)
    );
    recover(&mut app, id, &mut partial, count);
    assert_eq!(palette_point(app.world(), skinned, node), animated);
    assert_eq!(
        app.world().get::<GlobalTransform>(attachment),
        Some(&attachment_before)
    );
    draft.assert_current(app.world());

    // 重试需要新父链代次；已撤销的局部计划不能继续写入这次恢复。
    let pass = InstancePosePass::begin(app.world_mut(), id).unwrap();
    assert!(!cancelled.current(app.world()));
    let mut batch = batch();
    for index in 0..count {
        let finished = batch
            .apply_step(&source, &pass, app.world_mut(), 1)
            .unwrap();
        assert_eq!(finished, index + 1 == count);
        app.update();
        if app.world().get::<Transform>(joint).unwrap().translation == Vec3::new(0.75, 1.75, 0.) {
            assert_eq!(
                app.world().get::<GlobalTransform>(attachment),
                Some(&attachment_before)
            );
        }
        assert!(pass.current(app.world()));
    }
    let world = app.world_mut();
    assert_eq!(world.get::<Transform>(node), Some(&expected));
    assert_eq!(world.get::<MorphWeights>(node).unwrap().weights(), &[0.25]);
    assert_eq!(world.get::<Transform>(attachment), Some(&offset));
    assert_eq!(
        world
            .get::<GlobalTransform>(attachment)
            .unwrap()
            .translation(),
        Vec3::new(2.5, 1.75, 0.5)
    );
    assert_eq!(
        world.get::<GlobalTransform>(rigid).unwrap().translation(),
        Vec3::new(2.5, 1.25, 0.)
    );
    assert_eq!(world.get::<GlobalTransform>(other_joint), Some(&untouched));
    assert_eq!(world.get::<Mesh3d>(skinned).unwrap().0, mesh);
    assert_eq!(
        world.get::<SkinnedMesh>(skinned).unwrap().inverse_bindposes,
        binding.inverse_bindposes
    );
    assert_eq!(
        palette_point(world, skinned, node),
        Vec3::new(2.625, 1.40625, 0.)
    );
    draft.assert_current(world);

    world.get_mut::<MorphWeights>(node).unwrap().weights_mut()[0] = 0.375;
    app.update();
    // 原生变换票据只证明层级和 Transform。形态单独被改时依然需要独立同帧凭据。
    assert!(pass.current(app.world()));
    let revised_rotation = Quat::from_rotation_y(0.5);
    app.world_mut().get_mut::<Transform>(node).unwrap().rotation = revised_rotation;
    app.update();
    assert!(!pass.current(app.world()));
    let recovery = recover(&mut app, id, &mut batch, count);
    let world = app.world_mut();
    assert!(recovery.current(world));
    assert!(world.resource_mut::<InstancePoseHold>().release(id));
    let live = world.get::<Transform>(node).unwrap();
    assert_eq!(live.translation, Vec3::new(6., 3., 0.));
    assert_eq!(live.rotation, revised_rotation, "不得覆盖外部写入的旋转");
    assert_eq!(world.get::<MorphWeights>(node).unwrap().weights(), &[0.375]);
    assert_eq!(world.get::<Transform>(attachment), Some(&offset));
    assert!(controller_playback_stopped(world, root, player));
    assert_eq!(
        world.get::<Transform>(joint).unwrap().translation,
        Vec3::new(0.75, 1.75, 0.)
    );
    assert_eq!(world.get::<GlobalTransform>(other_joint), Some(&untouched));
    draft.assert_current(world);

    // 关闭作者占用正常归还玩法时间，显式停止仍由播放器所有权控制，不能从旧动作自动续播。
    world.resource_mut::<EditorInputState>().scene_editor_open = false;
    for _ in 0..3 {
        app.update();
    }
    assert!(app.world_mut().run_system_once(in_game_mode).unwrap());
    assert!(!app.world().resource::<Time<Physics>>().is_paused());
    assert!(controller_playback_stopped(app.world(), root, player));
    assert_eq!(
        app.world().get::<MorphWeights>(node).unwrap().weights(),
        &[0.375]
    );

    // 同句柄原位修改先让证据等待，资产事件收口后明确判定原来源失效。
    app.world_mut()
        .resource_mut::<Assets<WorldAsset>>()
        .get_mut(&scene)
        .unwrap()
        .world
        .spawn_empty();
    assert!(source.frame(app.world()).unwrap().is_none());
    loop {
        app.update();
        match source.frame(app.world()) {
            Err(_) => break,
            Ok(None) => wait(),
            Ok(Some(_)) => panic!("换代的 WorldAsset 不能继续提供旧姿态票据"),
        }
    }
    draft.assert_current(app.world());
    source.release(app.world_mut());
}
