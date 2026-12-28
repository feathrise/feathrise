//! 骨架层级和旋转边界回归；曲线插值由作者数据模块的共享测试覆盖。

use bevy::camera::visibility::RenderLayers;
use feathrise_editor_core::constants::render_layers::SCENE_EDITOR_ASSET_PREVIEW_LAYER;
use feathrise_editor_ui::UiInteraction;
use super::*;

fn node(parent: Option<usize>) -> Node {
    Node {
        name: "骨骼".into(),
        parent,
        translation: [0.0, 0.0, 0.0],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0; 3],
    }
}

#[test]
fn framing_comparison_includes_the_travelling_pair_without_changing_the_pose() {
    use crate::{data::tests::test_scene, kinematics::contact::fixture, root_motion};
    use feathrise_editor_animation_model::{gizmo::GizmoCamera, motion::MotionKind, retarget::contact::ContactRequest};
    use feathrise_editor_core::viewport::ViewportView;
    let mut source = test_scene(&fixture::character(false, false));
    fixture::gait(&mut source, MotionKind::Run, true).unwrap();
    let source = Arc::new(source);
    let target = Arc::new(test_scene(&fixture::character(true, false)));
    let pair = root_motion::prepare_trial(&source, &target, 0, 60., Some(&ContactRequest::Feet),
        &std::sync::atomic::AtomicBool::new(false)).unwrap();
    let comparison = pair.comparison.as_ref().unwrap();
    let clip = &comparison.corrected;
    let mut pose = prepare_placed_pose(target.clone(), 0, clip.duration(), None, Mat4::IDENTITY, None, Some(&Trial { clip: clip.clone(), solve: false }));
    attach_reference(&mut pose, source.clone(), comparison);
    let model = AssetPreviewModelBounds { minimum: Vec3::new(-0.5, 0.5, -0.2), maximum: Vec3::new(0.5, 1.5, 0.2) };
    let size = UVec2::new(1120, 420);
    let camera = |view: ViewportView| {
        let (mut transform, mut projection) = (Transform::default(), Projection::default());
        view.apply(size.x as f32 / size.y as f32, &mut transform, &mut projection);
        GizmoCamera::from_projection(&projection, &transform.into(), size.as_vec2(), 1.).unwrap()
    };
    for orthographic in [false, true] {
        let mut view = ViewportView { orthographic, ..default() };
        view.set_bounds(Vec3::Y, (model.maximum - model.minimum) * 0.5);
        view.frame(view.scene_center, view.scene_half_extents, size);
        let bounds = pose.framing_bounds(model, camera(view));
        let right = view.rotation() * Vec3::X;
        view.frame(bounds.minimum.midpoint(bounds.maximum), (bounds.maximum - bounds.minimum) * 0.5, size);
        let lens = camera(view);
        let (reference, shift) = pose.reference_layer(lens).unwrap();
        assert!(shift.abs_diff_eq(-right * comparison.spacing, 1e-4));
        let mut spans = [Rect::EMPTY; 2];
        for (i, (rig, offset)) in [(reference, shift), (&pose, Vec3::ZERO)].into_iter().enumerate() {
            for joint in &*rig.skeleton {
                let p = lens.project(rig.world[joint.node].w_axis.truncate() + offset).unwrap();
                assert!(p.abs().max_element() < 0.5);
                spans[i] = spans[i].union_point(p);
            }
        }
        assert!(spans[0].max.x < spans[1].min.x, "{spans:?}");
        assert!((pose.world[pair.target_node].w_axis.z - 1.90 * (0.94 / 0.84)).abs() < 2e-4);
    }
}

#[test]
fn unordered_parent_chain_preserves_animated_translation_and_scale() {
    let nodes = vec![node(Some(2)), node(None), node(Some(1))];
    let local = vec![
        Transform::from_xyz(0.0, 1.0, 0.0),
        Transform::from_xyz(5.0, 0.0, 0.0).with_scale(Vec3::splat(2.0)),
        Transform::from_xyz(0.0, 2.0, 0.0),
    ];
    let world = world_matrices(&nodes, &local);
    assert_eq!(
        world[0].transform_point3(Vec3::ZERO),
        Vec3::new(5.0, 6.0, 0.0)
    );
}

#[test]
fn invalid_parent_and_cycles_finish_with_finite_transforms() {
    let nodes = vec![node(Some(1)), node(Some(0)), node(Some(99))];
    let local = vec![Transform::from_xyz(0.0, 1.0, 0.0); 3];
    assert!(
        world_matrices(&nodes, &local)
            .iter()
            .all(|matrix| matrix.is_finite())
    );
}

#[test]
fn sampled_base_rotation_is_normalized_and_zero_is_safe() {
    let mut nodes = vec![node(None), node(None)];
    nodes[0].rotation = [0.0, 0.0, 2.0, 2.0];
    nodes[1].rotation = [0.0; 4];
    let sampled = sampled_local(&nodes, &[], 0.0);
    assert!((sampled[0].rotation.length() - 1.0).abs() < 1e-6);
    assert_eq!(sampled[1].rotation, Quat::IDENTITY);
}

#[test]
fn document_channels_drive_world_joint_positions() {
    let mut document = super::super::data::tests::test_document();
    let rotation = &mut document.clips[0].channels[0];
    rotation.path = "rotation".into();
    rotation.keys[0].value = vec![0.0, 0.0, 0.0, 1.0];
    rotation.keys[1].value = vec![0.0, 1.0, 0.0, 0.0];
    let pose = prepare_pose(Arc::new(document), 0, 1.0);
    let parent = pose.world[0].transform_point3(Vec3::ZERO);
    let child = pose.world[1].transform_point3(Vec3::ZERO);
    assert!(parent.abs_diff_eq(Vec3::Y, 1e-5));
    assert!(
        child.abs_diff_eq(Vec3::new(1.0, 1.0, 0.0), 1e-5)
    );
}

#[test]
fn manual_draft_applies_parent_and_child_together_before_hierarchy() {
    use crate::types::PoseProperty;

    let document = super::super::data::tests::test_document();
    let mut draft = PoseDraft::default();
    draft.set(0, Transform::from_xyz(4.0, 0.0, 0.0), PoseProperty::Translation);
    draft.set(1, Transform::from_xyz(0.0, 3.0, 0.0), PoseProperty::Translation);
    let pose = prepare_pose_draft(Arc::new(document), 0, 0.5, Some(draft));
    assert_eq!(pose.world[0].transform_point3(Vec3::ZERO), Vec3::new(4.0, 0.0, 0.0));
    assert_eq!(pose.world[1].transform_point3(Vec3::ZERO), Vec3::new(4.0, 3.0, 0.0));
}

#[test]
fn embedded_morph_preview_applies_weights_to_the_candidate_bank_only() {
    use bevy::ecs::system::RunSystemOnce;
    use crate::types::{BindingIdentity, ModelBank, SkeletonMapping};

    let mut world = World::new();
    let (front, back) = {
        let weight = || MorphWeights::new(vec![0.0, 0.25], None).unwrap();
        (world.spawn((Transform::IDENTITY, weight())).id(),
            world.spawn((Transform::IDENTITY, weight())).id())
    };
    let document = Arc::new(super::super::data::tests::test_document());
    let mut pose = prepare_pose(document, 0, 0.5);
    // 新增的第三个目标尚在草稿里，旧模型仍可即时接收前两个权重。
    pose.morph_weights.insert(0, vec![0.8, 0.4, 0.6]);
    world.insert_resource(PreviewRuntime { pose: Some(Arc::new(pose)), applying: true, ..default() });
    world.insert_resource(BindingState {
        identity: Some(BindingIdentity {
            source: PathBuf::from("fixture.glb"), revision: 1, request: 1,
            model: "fixture.glb".into(), retarget: false, target: None, embedded_generation: Some(1),
        }),
        mapping: Some(SkeletonMapping { names: Default::default(), retarget: None, embedded_nodes: [0].into() }),
        banks: [front, back].map(|entity| ModelBank { nodes: [(0, entity)].into(), ..default() }),
        ..default()
    });
    world.run_system_once(|mut runtime: ResMut<PreviewRuntime>, binding: Res<BindingState>,
        mut nodes: Query<(&mut Transform, Option<&mut MorphWeights>)>| {
        assert!(apply_model_candidate(&mut runtime, &binding, &mut nodes, true));
    }).unwrap();
    assert_eq!(world.get::<MorphWeights>(front).unwrap().weights(), &[0.0, 0.25]);
    assert_eq!(world.get::<MorphWeights>(back).unwrap().weights(), &[0.8, 0.4]);
    assert_eq!(world.resource::<PreviewRuntime>().front, 1);
}

#[test]
fn embedded_material_frames_are_private_to_the_hidden_bank_and_restore_each_primitive() {
    use bevy::ecs::system::RunSystemOnce;
    use crate::types::{BindingIdentity, ModelBank};
    let mut doc = super::super::data::tests::test_document();
    let channels = &mut doc.clips[0].channels;
    channels[0].path = "baseColorFactor".into();
    channels[0].keys[0].value = vec![1.0, 0.25, 0.0];
    channels[0].keys[1].value = vec![0.0, 0.25, 1.0];
    channels[1].node = 0;
    channels[1].path = "roughnessFactor".into();
    channels[1].keys.clear();
    let mut world = World::new();
    let mut assets = Assets::<StandardMaterial>::default();
    let originals = [0.2, 0.8].map(|roughness| assets.add(StandardMaterial {
        base_color: Color::srgba(0.1, 0.3, 0.7, 0.6), perceptual_roughness: roughness, ..default()
    }));
    let [front, back] = std::array::from_fn(|_| originals.clone().map(|h| world.spawn(MeshMaterial3d(h)).id()));
    world.insert_resource(assets);
    world.insert_resource(BindingState {
        identity: Some(BindingIdentity {
            source: PathBuf::from("fixture.glb"), revision: 1, request: 1,
            model: "fixture.glb".into(), retarget: false, target: None, embedded_generation: Some(1),
        }),
        banks: [front, back].map(|[a, b]| ModelBank { primitives: [((0, 0), a), ((0, 1), b)].into(), ..default() }),
        ..default()
    });
    let apply = |world: &mut World, doc: &AnimationDocument, clip| {
        let pose = Arc::new(prepare_pose(Arc::new(doc.clone()), clip, 1.0));
        world.run_system_once(move |mut materials: material::MaterialStage, mut binding: ResMut<BindingState>, mut commands: Commands| {
            assert!(materials.stage(&mut binding, 1, &pose, &mut commands));
        }).unwrap();
    };
    let handle = |world: &World, e| world.get::<MeshMaterial3d<StandardMaterial>>(e).unwrap().0.clone();
    apply(&mut world, &doc, 0);
    let private = back.map(|e| handle(&world, e));
    assert_eq!(front.map(|e| handle(&world, e)), originals);
    for (i, h) in private.iter().enumerate() {
        let assets = world.resource::<Assets<StandardMaterial>>();
        let base = assets.get(&originals[i]).unwrap();
        let frame = assets.get(h).unwrap();
        assert_eq!(base.base_color, Color::srgba(0.1, 0.3, 0.7, 0.6));
        assert_eq!(frame.base_color, Color::srgba(0.5, 0.25, 0.5, 0.6));
        assert_eq!(frame.perceptual_roughness, base.perceptual_roughness);
    }
    // 沿用同一容器时，无键颜色立即恢复当前材质槽，单独的粗糙度通道仍生效。
    doc.clips[0].channels[0].keys.clear();
    doc.clips[0].channels[1].insert_key(0.0, vec![0.4]).unwrap();
    apply(&mut world, &doc, 0);
    assert_eq!(back.map(|e| handle(&world, e)), private);
    for h in &private {
        let frame = world.resource::<Assets<StandardMaterial>>().get(h).unwrap();
        assert_eq!(frame.base_color, Color::srgba(0.1, 0.3, 0.7, 0.6));
        assert_eq!(frame.perceptual_roughness, 0.4);
    }
    apply(&mut world, &doc, 1);
    assert_eq!(back.map(|e| handle(&world, e)), originals);
    assert!(back.into_iter().all(|e| world.get::<material::Animated>(e).is_none()));
}

#[test]
fn geometry_tool_suspends_the_pose_but_closing_the_timeline_releases_it() {
    use bevy::gltf::Gltf;
    use crate::{resources::Session, types::{BindingIdentity, ModelBank, SkeletonMapping}};

    for embedded in [true, false] {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::asset::AssetPlugin::default()))
            .init_asset::<Gltf>()
            .init_resource::<AnimationHost>()
            .add_systems(Update, drive);
        // 注册空目录只为走 AssetServer 的已加载门槛；姿态实体由此用例直接提供。
        let catalog = app.world().resource::<AssetServer>().add(Gltf {
            scenes: Vec::new(), named_scenes: default(), default_scene: None,
            meshes: Vec::new(), named_meshes: default(),
            materials: Vec::new(), named_materials: default(),
            nodes: Vec::new(), named_nodes: default(),
            skins: Vec::new(), named_skins: default(),
            animations: Vec::new(), named_animations: default(),
            source: None,
        });
        let scene = app.world_mut().spawn(if embedded { Visibility::Hidden } else { Visibility::Inherited }).id();
        let motion = app.world_mut().spawn(Visibility::Inherited).id();
        let source = PathBuf::from("fixture.glb");
        let mut editor = AnimationEditorState { active: Some(source.clone()), visible: true, ..default() };
        editor.sessions.insert(source.clone(), Session::new(crate::data::tests::test_document()));
        editor.current_mut().unwrap().timeline_open = true;
        let pose = Arc::new(prepare_pose(editor.document_snapshot().unwrap(), 0, 0.0));
        let request = (editor.revision(), editor.active_clip(), pose_request_time(&editor));
        let identity = SourceIdentity { path: source.clone(), revision: editor.source_revision(), scene };
        let mut model = AssetPreviewModelSession::new(1, catalog);
        model.scene_mesh_count = 1;
        app.insert_resource(editor)
            .insert_resource(AssetPreviewState {
                model: Some(model), render_visible: true, selected_tab: Some(1),
                content: AssetPreviewContent::Model {
                    handle: Handle::default(), root: scene, phase: AssetPreviewPhase::Ready,
                },
                ..default()
            })
            .insert_resource(BindingState {
                identity: Some(BindingIdentity {
                    source, revision: 1, request: 1, model: "fixture.glb".into(),
                    retarget: false, target: None, embedded_generation: embedded.then_some(1),
                }),
                active: true,
                mapping: Some(SkeletonMapping { names: Default::default(), retarget: None, embedded_nodes: [0].into() }),
                banks: [Some(motion), None].map(|root| ModelBank { root, scanned: true, ..default() }),
                ..default()
            })
            .insert_resource(PreviewRuntime {
                identity: Some(identity),
                in_place_hidden_scene: embedded.then_some(scene),
                applied: Some(request),
                pose: Some(pose.clone()), published_pose: Some(pose.clone()),
                published_bounds: Some(pose.bounds), complete: true,
                ..default()
            });
        app.update();
        assert_eq!(app.world().get::<Visibility>(scene), Some(&Visibility::Hidden));

        app.world_mut().resource_mut::<AnimationHost>().geometry_owns_viewport = true;
        app.update();
        assert_eq!(app.world().get::<Visibility>(scene), Some(&Visibility::Inherited));
        assert_eq!(app.world().get::<Visibility>(motion), Some(&Visibility::Hidden));
        let binding = app.world().resource::<BindingState>();
        assert!(binding.ready() && !binding.active);

        app.world_mut().resource_mut::<AnimationHost>().geometry_owns_viewport = false;
        if embedded {
            // 交还动画写权限也会推进界面修订；同帧同草稿应立即重新显示已发布的容器。
            app.world_mut().resource_mut::<AnimationEditorState>().changed();
        }
        app.update();
        assert_eq!(app.world().get::<Visibility>(scene), Some(&Visibility::Hidden));
        assert_eq!(app.world().get::<Visibility>(motion), Some(&Visibility::Inherited));
        assert!(app.world().resource::<BindingState>().active);
        let runtime = app.world().resource::<PreviewRuntime>();
        assert!(Arc::ptr_eq(runtime.published_pose.as_ref().unwrap(), &pose));

        // 暂停的第 0 帧也会改变关节。关闭时间轴后，模型和拾取都必须回到原始场景。
        assert!(app.world_mut().resource_mut::<AnimationEditorState>().close_animation_timeline());
        for _ in 0..3 {
            app.update();
            let world = app.world();
            assert_eq!(world.get::<Visibility>(scene), Some(&Visibility::Inherited));
            assert_eq!(world.get::<Visibility>(motion), Some(&Visibility::Hidden));
            assert!(!world.resource::<BindingState>().active);
            assert!(!world.resource::<AnimationEditorState>().weight_motion_active());
            let runtime = world.resource::<PreviewRuntime>();
            assert!(runtime.published_pose.is_none() && !runtime.applying && runtime.identity.is_none());
        }
    }
}

#[test]
fn paused_seek_withdraws_the_old_candidate_before_publication() {
    use crate::resources::Session;
    use crate::types::PoseProperty;

    for (playing, draft) in [(false, false), (true, false), (false, true)] {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::asset::AssetPlugin::default()))
            .add_systems(Update, drive);
        let source = PathBuf::from("fixture.glb");
        let scene = app.world_mut().spawn_empty().id();
        let mut editor = AnimationEditorState {
            active: Some(source.clone()),
            visible: true,
            ..default()
        };
        editor.sessions.insert(source.clone(), Session::new(crate::data::tests::test_document()));
        let published = Arc::new(prepare_pose(editor.document_snapshot().unwrap(), 0, 0.0));
        let request = (editor.revision(), editor.active_clip(), pose_request_time(&editor));
        let identity = SourceIdentity { path: source, revision: editor.source_revision(), scene };
        app.insert_resource(PreviewRuntime {
            identity: Some(identity),
            applied: Some(request),
            pose: Some(published.clone()),
            published_pose: Some(published.clone()),
            applying: true,
            cursor: NODES_PER_FRAME,
            complete: true,
            ..default()
        });

        editor.seek(1.0);
        editor.playing = playing;
        if draft {
            editor.current_mut().unwrap().set_pose(0, Transform::IDENTITY, PoseProperty::Translation);
        }
        assert_eq!(editor.revision(), request.0);
        app.insert_resource(editor).insert_resource(AssetPreviewState {
            render_visible: true,
            selected_path: Some("fixture.glb".into()),
            content: AssetPreviewContent::Model {
                handle: Handle::default(), root: scene, phase: AssetPreviewPhase::Ready,
            },
            ..default()
        });
        app.update();

        // 暂停定位会撤下未完成的旧候选，仍保留上一份完整画面等候新帧。
        let keep_candidate = playing || draft;
        let runtime = app.world().resource::<PreviewRuntime>();
        assert_eq!(runtime.applied, keep_candidate.then_some(request));
        assert_eq!(runtime.applying, keep_candidate);
        assert_eq!(runtime.cursor, if keep_candidate { NODES_PER_FRAME } else { 0 });
        assert!(Arc::ptr_eq(runtime.published_pose.as_ref().unwrap(), &published));
    }
}

#[test]
fn pose_budget_counts_mapped_joints_and_publishes_the_complete_model() {
    use crate::{data::Keyframe, retarget::{mapping, tests::test_rig}, types::ModelBank};
    use serde_json::json;

    fn tick(
        mut commands: Commands,
        mut runtime: ResMut<PreviewRuntime>,
        mut binding: ResMut<BindingState>,
        preview: Res<AssetPreviewState>,
        mut transforms: Query<(&mut Transform, Option<&mut bevy::mesh::morph::MorphWeights>)>,
    ) {
        if runtime.applying
            && apply_model_candidate(&mut runtime, &binding, &mut transforms, true)
        {
            publish_bound_scene(&mut runtime, &mut binding, &preview, true, &mut commands);
        }
    }

    // 保留完整人形父链，分别用稀疏关节编号和超出一次写入预算的连续编号检查双缓冲。
    let sparse: Vec<usize> = (1..=15).chain(23..39).chain(47..65).collect();
    assert_eq!(sparse.len(), 49);
    for mapped in [sparse, (1..=65).collect()] {
        let mut app = App::new();
        let scene = app.world_mut().spawn(Visibility::Inherited).id();
        let banks: [ModelBank; 2] = std::array::from_fn(|_| {
            let root = app.world_mut().spawn(Visibility::Hidden).id();
            let nodes = mapped.iter().map(|&index| {
                let entity = app.world_mut().spawn((Transform::IDENTITY, ChildOf(root))).id();
                (index, entity)
            }).collect();
            ModelBank { root: Some(root), nodes, scanned: true, ..default() }
        });
        let target = banks[1].root.unwrap();
        let last_joint = banks[1].nodes[mapped.last().unwrap()];
        let mut json = test_rig(1., 0., 0.).source_structure().json().clone();
        let nodes = json["nodes"].as_array_mut().unwrap();
        let body = nodes.pop().unwrap();
        for i in 16..=65 {
            nodes.push(json!({"name": format!("附件{i}"), "translation": [1., 0., 0.]}));
        }
        nodes.push(body);
        json["nodes"][1]["children"].as_array_mut().unwrap().extend((16..=65).map(|i| json!(i)));
        json["skins"][0]["joints"] = json!(mapped);
        json["scenes"][0]["nodes"] = json!([0, 66]);
        let mut document = crate::data::tests::test_scene(&json);
        let mut clip = document.new_imported_clip("全身");
        clip.push_transform_channel(1, &document.nodes[1].name, "rotation", vec![Keyframe {
            time: 0., value: Quat::IDENTITY.to_array().into(), in_tangent: vec![], out_tangent: vec![],
        }]).unwrap();
        document.clips.push(clip);
        let mapping = mapping(&document, &document).unwrap();
        let document = Arc::new(document);
        let mut pose = prepare_pose(document.clone(), 0, 0.25);
        apply_retarget(&mut pose, mapping.retarget.as_ref().unwrap()).unwrap();
        assert_eq!(pose.model_local.as_ref().unwrap().len(), mapped.len());
        app.insert_resource(PreviewRuntime { pose: Some(Arc::new(pose)), applying: true, ..default() })
            .insert_resource(BindingState {
                mapping: Some(mapping),
                banks,
                ..default()
            })
            .insert_resource(AssetPreviewState {
                content: AssetPreviewContent::Model {
                    handle: Handle::default(),
                    root: scene,
                    phase: AssetPreviewPhase::Ready,
                },
                ..default()
            })
            .add_systems(Update, tick);

        app.update();
        if mapped.len() > NODES_PER_FRAME {
            let runtime = app.world().resource::<PreviewRuntime>();
            assert_eq!(runtime.cursor, NODES_PER_FRAME);
            assert!(runtime.published_pose.is_none());
            assert_eq!(app.world().get::<Visibility>(scene), Some(&Visibility::Inherited));
            assert_eq!(app.world().get::<Visibility>(target), Some(&Visibility::Hidden));
            assert_eq!(app.world().get::<Transform>(last_joint).unwrap().translation, Vec3::ZERO);
            app.update();
        }

        let runtime = app.world().resource::<PreviewRuntime>();
        assert_eq!(runtime.cursor, mapped.len());
        assert_eq!(runtime.front, 1);
        assert!(!runtime.applying);
        assert_eq!(runtime.published_pose.as_ref().unwrap().time, 0.25);
        assert_eq!(app.world().get::<Visibility>(scene), Some(&Visibility::Hidden));
        assert_eq!(app.world().get::<Visibility>(target), Some(&Visibility::Inherited));
        let binding = app.world().resource::<BindingState>();
        assert!(binding.active);
        for (&node, &entity) in &binding.banks[1].nodes {
            let rest = document.nodes[node].rest_transform();
            assert_eq!(app.world().get::<Transform>(entity).unwrap().translation, rest.translation);
        }
    }
}

#[test]
fn large_playback_waits_for_matching_dependent_skeleton_then_advances() {
    use crate::types::{ModelBank, SkeletonMapping};
    fn tick(mut runtime: ResMut<PreviewRuntime>, binding: Res<BindingState>,
        mut transforms: Query<(&mut Transform, Option<&mut MorphWeights>)>) {
        let ready = runtime.dependent_skeleton_ready(&binding);
        if runtime.applying { apply_model_candidate(&mut runtime, &binding, &mut transforms, ready); }
    }
    let mut app = App::new();
    let banks: [ModelBank; 2] = std::array::from_fn(|_| {
        let root = app.world_mut().spawn_empty().id();
        let nodes = (0..300).map(|index| (index, app.world_mut().spawn(Transform::IDENTITY).id())).collect();
        ModelBank { root: Some(root), nodes, scanned: true, ..default() }
    });
    let roots = [banks[0].root.unwrap(), banks[1].root.unwrap()];
    let mut document = super::super::data::tests::test_document();
    document.nodes.resize_with(300, || node(None));
    let document = Arc::new(document);
    let old = Arc::new(prepare_pose(document.clone(), 0, 0.0));
    let first = Arc::new(prepare_pose(document.clone(), 0, 0.25));
    app.insert_resource(BindingState { banks, mapping: Some(SkeletonMapping {
        names: default(), retarget: None, embedded_nodes: default() }), ..default() })
        .insert_resource(PreviewRuntime { published_pose: Some(old.clone()), pose: Some(first.clone()), applying: true,
            dependent_skeleton: Some(PoseDependency { pose: Arc::downgrade(&first), binding_revision: 0,
                root: roots[1], ready: false }), ..default() })
        .add_systems(Update, tick);
    for _ in 0..7 { app.update(); }
    let runtime = app.world().resource::<PreviewRuntime>();
    assert_eq!(runtime.cursor, 300);
    assert_eq!(runtime.front, 0);
    assert!(Arc::ptr_eq(runtime.published_pose.as_ref().unwrap(), &old));
    app.world_mut().resource_mut::<PreviewRuntime>().dependent_skeleton.as_mut().unwrap().ready = true;
    app.update();
    assert_eq!(app.world().resource::<PreviewRuntime>().front, 1);
    assert!(Arc::ptr_eq(app.world().resource::<PreviewRuntime>().published_pose.as_ref().unwrap(), &first));
    let second = Arc::new(prepare_pose(document, 0, 0.5));
    {
        let mut runtime = app.world_mut().resource_mut::<PreviewRuntime>();
        runtime.pose = Some(second.clone());
        runtime.cursor = 0;
        runtime.applying = true;
        runtime.dependent_skeleton = Some(PoseDependency { pose: Arc::downgrade(&second), binding_revision: 0,
            root: roots[0], ready: false });
    }
    for _ in 0..7 { app.update(); }
    assert!(Arc::ptr_eq(app.world().resource::<PreviewRuntime>().published_pose.as_ref().unwrap(), &first));
    app.world_mut().resource_mut::<PreviewRuntime>().dependent_skeleton.as_mut().unwrap().ready = true;
    app.update();
    let runtime = app.world().resource::<PreviewRuntime>();
    assert_eq!(runtime.front, 0);
    assert!(Arc::ptr_eq(runtime.published_pose.as_ref().unwrap(), &second));
}

#[test]
fn failed_source_can_only_restart_a_current_pose() {
    let document = Arc::new(crate::data::tests::test_document());
    let pose = Arc::new(prepare_pose(document, 0, 0.0));
    for request in [Some((1, 0, 0)), None] {
        let mut runtime = PreviewRuntime {
            pose: Some(pose.clone()),
            published_pose: Some(pose.clone()),
            complete: true,
            cursor: NODES_PER_FRAME,
            applied: request,
            ..default()
        };
        hide_failed_source(&mut runtime);
        assert!(!runtime.complete);
        assert_eq!(runtime.cursor, 0);
        assert_eq!(runtime.applying, request.is_some());
    }
}

/// 使用自建纯动画GLB和正式预览系统，验证显示的骨架确实随动作变化。
/// 此测试仅建立离屏GPU应用，读取中性夹具并向target写验证图片，不安装游戏或设置保存插件。
#[test]
#[ignore = "需要真实GPU；用--ignored --test-threads=1运行，中性动画夹具已随测试提供"]
fn gpu_animation_only_glb_renders_and_changes_pose() {
    gpu_preview(GpuPreview::Motion);
}

#[test]
#[ignore = "需要真实GPU；使用随测试提供的中性五骨骼蒙皮GLB"]
fn gpu_bound_character_skin_changes_with_optional_skeleton_overlay() {
    gpu_preview(GpuPreview::Bound);
}

#[test]
#[ignore = "需要真实GPU；检查同源内嵌动作的实际蒙皮和浅色骨架"]
fn gpu_embedded_animation_drives_skin_and_keeps_editable() {
    gpu_preview(GpuPreview::Embedded);
}

#[test]
#[ignore = "需要真实GPU；检查选骨、换帧后的青色菱形与出射骨段"]
fn gpu_selected_joint_and_bone_follow_pose() {
    gpu_preview(GpuPreview::SelectedJoint);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum GpuPreview {
    Motion,
    Bound,
    Embedded,
    SelectedJoint,
}

fn gpu_preview(mode: GpuPreview) {
    use feathrise_editor_animation_model::host::AnimationHost;
    use feathrise_editor_core::viewport::ViewportView;
    use super::super::resources::Session;
    use bevy::{
        asset::AssetPlugin,
        camera::RenderTarget,
        render::render_resource::{TextureFormat, TextureUsages},
        window::{ExitCondition, WindowPlugin},
        winit::WinitPlugin,
        world_serialization::{WorldAsset, WorldInstance, WorldInstanceSpawner},
    };

    let bound = mode == GpuPreview::Bound;
    let embedded = mode == GpuPreview::Embedded;
    let asset = if embedded { "skinned_animated_rig.glb" } else { "animated_rig.glb" };
    let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let asset_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/animation_preview")
        .canonicalize()
        .unwrap();
    let source = asset_root.join(asset);
    let document = AnimationDocument::load(&source).expect("中性动画GLB应可读取");
    assert!(!document.clips.is_empty() && document.nodes.len() > 1);
    let midpoint = document.clips[0].duration() * 0.5;
    assert!(midpoint > 0.0);
    // 相机同时覆盖两次采样范围，死亡动作倒地后仍须留在同一画面中，图像差异不能来自重取景。
    let document = Arc::new(document);
    let first_pose = prepare_pose(document.clone(), 0, 0.0);
    let middle_pose = prepare_pose(document.clone(), 0, midpoint);
    let minimum = first_pose.bounds.minimum.min(middle_pose.bounds.minimum);
    let maximum = first_pose.bounds.maximum.max(middle_pose.bounds.maximum);
    let mut camera_transform = Transform::default();
    let mut projection = Projection::Perspective(PerspectiveProjection::default());
    let mut view = ViewportView::default();
    let center = (minimum + maximum) * 0.5;
    let half = (maximum - minimum).abs() * 0.5;
    view.set_bounds(center, half);
    view.frame(center, half, UVec2::splat(512));
    view.apply(1.0, &mut camera_transform, &mut projection);

    let mut app = App::new();
    app.add_plugins(
        DefaultPlugins
            .set(WindowPlugin {
                primary_window: None,
                exit_condition: ExitCondition::DontExit,
                ..default()
            })
            .set(AssetPlugin {
                file_path: asset_root.to_string_lossy().into_owned(),
                ..default()
            })
            .disable::<WinitPlugin>()
            .disable::<bevy::log::LogPlugin>(),
    );
    app.init_resource::<PreviewRuntime>()
        .add_systems(Update, drive);
    super::super::pose::install_visuals(&mut app);
    app.world_mut().spawn((
        AssetPreviewCanvas,
        ComputedNode {
            size: Vec2::splat(512.),
            inverse_scale_factor: 1.,
            ..default()
        },
        bevy::ui::RelativeCursorPosition::default(),
        UiInteraction::None,
    ));
    if bound || embedded {
        app.insert_resource(AnimationHost { asset_root: asset_root.clone(), ..default() });
        super::super::binding::install(&mut app);
    }
    app.finish();
    app.cleanup();
    let target = app.world_mut().resource_mut::<Assets<Image>>().add({
        let mut image = Image::new_target_texture(512, 512, TextureFormat::Bgra8UnormSrgb, None);
        image.texture_descriptor.usage |= TextureUsages::COPY_SRC;
        image
    });
    let camera = app
        .world_mut()
        .spawn((
            Camera3d::default(),
            AssetPreviewCamera,
            Camera {
                clear_color: ClearColorConfig::Custom(Color::srgb(0.018, 0.022, 0.028)),
                ..default()
            },
            RenderTarget::from(target.clone()),
            camera_transform,
            projection,
            RenderLayers::layer(SCENE_EDITOR_ASSET_PREVIEW_LAYER),
        ))
        .id();
    let (gltf, scene): (Handle<Gltf>, Handle<WorldAsset>) = {
        let server = app.world().resource::<AssetServer>();
        (
            server.load(asset),
            server.load(GltfAssetLabel::Scene(0).from_asset(asset)),
        )
    };
    let scene_root = app
        .world_mut()
        .spawn((
            WorldAssetRoot(scene.clone()),
            Transform::default(),
            if embedded { Visibility::Inherited } else { Visibility::Hidden },
            RenderLayers::layer(SCENE_EDITOR_ASSET_PREVIEW_LAYER),
        ))
        .id();
    let mut editor = AnimationEditorState {
        active: Some(source.clone()),
        visible: true,
        ..default()
    };
    editor
        .sessions
        .insert(source, Session::new((*document).clone()));
    if mode == GpuPreview::SelectedJoint {
        assert!(editor.select_current_clip());
        assert!(editor.enter_animation_edit());
    }
    if bound || embedded {
        let session = editor.current_mut().unwrap();
        // 让像素差异独立于选骨手柄；内嵌动作仍需同时出现模型和浅色骨架。
        session.selected_node = None;
        if bound {
            session.model_path = Some("skinned_rig.glb".into());
        }
        app.world_mut().spawn((
            DirectionalLight {
                illuminance: 15000.0,
                ..default()
            },
            Transform::from_xyz(3., 4., 5.).looking_at(Vec3::ZERO, Vec3::Y),
            RenderLayers::layer(SCENE_EDITOR_ASSET_PREVIEW_LAYER),
        ));
    }
    let model = AssetPreviewModelSession::new(1, gltf.clone());
    app.insert_resource(editor)
        .insert_resource(AssetPreviewState {
            render_visible: true,
            selected_path: Some(asset.to_owned()),
            camera: Some(camera),
            _render_target: Some(target.clone()),
            content: AssetPreviewContent::Model {
                handle: scene.clone(),
                root: scene_root,
                phase: AssetPreviewPhase::Loading,
            },
            model: Some(model),
            ..default()
        });
    if embedded {
        // 同源画面票据只能在真实 Scene0 实例和网格资产就绪后建立，不能让加载中的夹具伪装成完整画面。
        assert_eq!(gltf.path().unwrap().without_label(), scene.path().unwrap().without_label());
        let start = std::time::Instant::now();
        let mesh_count = loop {
            app.update();
            let count = (|| {
                let world = app.world();
                let server = world.resource::<AssetServer>();
                if !server.is_loaded_with_dependencies(gltf.id()) || !server.is_loaded_with_dependencies(scene.id())
                    || world.get::<WorldAssetRoot>(scene_root).is_none_or(|root| root.0 != scene)
                    || !world.get::<WorldInstance>(scene_root).is_some_and(|instance|
                        world.resource::<WorldInstanceSpawner>().instance_is_ready(**instance)) { return None; }
                let mut descendants = vec![scene_root];
                let mut cursor = 0;
                while cursor < descendants.len() {
                    if let Some(children) = world.get::<Children>(descendants[cursor]) {
                        descendants.extend(children.iter());
                    }
                    cursor += 1;
                }
                let meshes = world.resource::<Assets<Mesh>>();
                let inverse_binds = world.resource::<Assets<bevy::mesh::skinning::SkinnedMeshInverseBindposes>>();
                let mut mesh_count = 0;
                let mut has_skin = false;
                for entity in descendants.iter().copied() {
                    let Some(mesh) = world.get::<Mesh3d>(entity) else { continue; };
                    if !meshes.contains(mesh.0.id()) { return None; }
                    mesh_count += 1;
                    if let Some(skin) = world.get::<bevy::mesh::skinning::SkinnedMesh>(entity) {
                        if !inverse_binds.contains(skin.inverse_bindposes.id())
                            || skin.joints.iter().any(|joint| !descendants.contains(joint)) { return None; }
                        has_skin = true;
                    }
                }
                (mesh_count > 0 && has_skin).then_some(mesh_count)
            })();
            if let Some(count) = count { break count; }
            assert!(start.elapsed().as_secs() < 40, "内嵌测试的真实 Scene0 或蒙皮网格未就绪");
            std::thread::sleep(std::time::Duration::from_millis(16));
        };
        let source_document = app.world().resource::<AnimationEditorState>().current().unwrap().document.clone();
        let mut preview = app.world_mut().resource_mut::<AssetPreviewState>();
        let model = preview.model.as_mut().unwrap();
        model.scene_ready = true;
        model.scene_mesh_count = mesh_count;
        if let AssetPreviewContent::Model { phase, .. } = &mut preview.content { *phase = AssetPreviewPhase::Ready; }
        preview.displayed_document = Some(feathrise_editor_animation_model::media::DisplayedModelDocument {
            document: source_document, root: scene_root, generation: 1,
            gltf: gltf.clone(), scene: scene.clone(), valid: true, complete_root: true,
        });
    }
    wait_gpu_pose(&mut app, 0.0, &gltf);
    if mode == GpuPreview::SelectedJoint {
        verify_selected_joint(&mut app, camera, target, &gltf, &document, &workspace);
        return;
    }
    assert_eq!(
        app.world()
            .resource::<Assets<Gltf>>()
            .get(&gltf)
            .unwrap()
            .meshes
            .is_empty(),
        !embedded,
        "纯动作和内嵌动作分别需要无网格及有网格的真实 GLB"
    );
    if bound || embedded {
        let start = std::time::Instant::now();
        while !app
            .world()
            .resource::<super::super::binding::BindingState>()
            .active
        {
            app.update();
            std::thread::sleep(std::time::Duration::from_millis(16));
            assert!(
                start.elapsed().as_secs() < 40,
                "绑定未完成：{}",
                app.world().resource::<AnimationEditorState>().model_status
            );
        }
        wait_gpu_pose(&mut app, 0.0, &gltf);
        if embedded {
            assert!(app.world().resource::<super::super::binding::BindingState>().embedded());
            let mut editor = app.world_mut().resource_mut::<AnimationEditorState>();
            assert!(!editor.editable(), "内嵌动画能播放，不会令预览自动进入编辑");
            assert!(editor.select_current_clip());
            assert!(editor.enter_animation_edit());
            assert!(editor.editable());
            assert_eq!(app.world().get::<Visibility>(scene_root), Some(&Visibility::Hidden));
        }
        let skin_count = app
            .world_mut()
            .query::<&bevy::mesh::skinning::SkinnedMesh>()
            .iter(app.world())
            .count();
        assert!(skin_count >= 2, "两容器必须各有真实蒙皮网格");
    }
    let start_joints = published_gpu_joints(&app, mode);
    let bound_overlay = bound.then(|| {
        // 同一完整角色帧先显示浅色骨架，再用正式的权重视口归属门取得纯网格对照。
        let started = std::time::Instant::now();
        while !super::super::pose::animation_overlay_submitted(app.world()) {
            app.update();
            std::thread::sleep(std::time::Duration::from_millis(16));
            assert!(started.elapsed().as_secs() < 20, "兼容绑定未提交浅色骨架");
        }
        let rendered = read_gpu_preview(&mut app, target.clone(), None, GpuPreview::Motion);
        app.world_mut().resource_mut::<AnimationHost>().weights_own_viewport = true;
        rendered
    });
    let first = read_gpu_preview(&mut app, target.clone(), bound_overlay.as_deref(), mode);
    {
        let mut editor = app.world_mut().resource_mut::<AnimationEditorState>();
        editor.seek(midpoint);
        editor.changed();
    }
    wait_gpu_pose(&mut app, midpoint, &gltf);
    let middle_joints = published_gpu_joints(&app, mode);
    assert!(
        start_joints
            .iter()
            .zip(&middle_joints)
            .any(|(before, after)| !before.abs_diff_eq(*after, 1e-4)),
        "真实动作中间时刻没有改变骨节位置"
    );
    let middle = read_gpu_preview(&mut app, target, Some(&first), mode);
    assert_eq!(super::super::pose::animation_overlay_submitted(app.world()), !bound);
    let output = workspace.join(match mode {
        GpuPreview::Bound => "target/animation-character-preview.png",
        GpuPreview::Embedded => "target/animation-embedded-preview.png",
        _ => "target/animation-skeleton-preview.png",
    });
    std::fs::create_dir_all(output.parent().unwrap()).unwrap();
    let mut rgba = middle;
    for pixel in rgba.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    image::RgbaImage::from_raw(512, 512, rgba)
        .unwrap()
        .save(&output)
        .unwrap();
    println!("纯动画真实GPU验证图片：{}", output.display());
}

/// 动画只绘制骨架。手柄的实际像素由公共视口的前景 GPU 测试检查。
fn verify_selected_joint(
    app: &mut App,
    camera: Entity,
    target: Handle<Image>,
    gltf: &Handle<Gltf>,
    document: &AnimationDocument,
    workspace: &Path,
) {
    use feathrise_editor_animation_model::{gizmo::GizmoCamera, skeleton::JointGlyph, types::{PoseGizmo, PoseTool}};
    let node = document
        .nodes
        .iter()
        .position(|n| n.name.contains("LeftUpperArm"))
        .unwrap();
    let other = document
        .nodes
        .iter()
        .position(|n| n.name.contains("RightUpperArm"))
        .unwrap();
    for (step, selected, tilt) in [(0, node, -0.03), (1, node, 0.0), (2, other, 0.03)] {
        {
            let mut editor = app.world_mut().resource_mut::<AnimationEditorState>();
            editor.pose_tool = PoseTool::Rotate;
            editor.current_mut().unwrap().select_node(selected);
            if step == 2 {
                editor.seek(0.5);
            }
            editor.changed();
        }
        wait_gpu_pose(app, if step == 2 { 0.5 } else { 0.0 }, gltf);
        let child = document.nodes.iter().position(|node| node.parent == Some(selected)).unwrap();
        let (origin, tip, extent) = {
            let runtime = app.world().resource::<PreviewRuntime>();
            let pose = runtime.published_pose.as_ref().unwrap();
            (
                pose.world[selected].transform_point3(Vec3::ZERO),
                pose.world[child].transform_point3(Vec3::ZERO),
                (pose.bounds.maximum - pose.bounds.minimum).max_element() * 1.1,
            )
        };
        let transform = Transform::from_translation(origin + Vec3::new(0., tilt, 3.) * extent)
            .looking_at(origin, Vec3::Y);
        let projection = Projection::Orthographic(OrthographicProjection {
            scaling_mode: bevy::camera::ScalingMode::FixedVertical {
                viewport_height: extent,
            },
            ..OrthographicProjection::default_3d()
        });
        let view = GizmoCamera::from_projection(
            &projection,
            &GlobalTransform::from(transform),
            Vec2::splat(512.),
            1.,
        )
        .unwrap();
        app.world_mut()
            .entity_mut(camera)
            .insert((transform, projection));
        let selected_glyph = JointGlyph::project(view, origin, true).unwrap();
        let child_glyph = JointGlyph::project(view, tip, false).unwrap();
        let [base, _, end] = selected_glyph.screen_bone_to(child_glyph).unwrap();
        let cyan_at = |bytes: &[u8], point: Vec2| {
            let p = (point + Vec2::splat(256.)).round().as_ivec2();
            (-4..=4).any(|dy| {
                (-4..=4).any(|dx| {
                    let x = p.x + dx;
                    let y = p.y + dy;
                    if !(0..512).contains(&x) || !(0..512).contains(&y) {
                        return false;
                    }
                    let b = &bytes[((y * 512 + x) * 4) as usize..][..4];
                    b[0] > 160 && b[1] > 160 && b[2] < 130
                })
            })
        };
        let started = std::time::Instant::now();
        let bytes = loop {
            let bytes = read_gpu_preview(app, target.clone(), None, GpuPreview::SelectedJoint);
            let diamond = selected_glyph.screen + Vec2::new(1., -1.) * (selected_glyph.radius * 0.5);
            if cyan_at(&bytes, diamond) && cyan_at(&bytes, base.lerp(end, 0.5)) {
                break bytes;
            }
            assert!(started.elapsed().as_secs() < 20, "选中骨节和出射骨段未呈现，步骤 {step}");
        };
        let frame = app.world().resource::<PoseGizmo>().frame.as_ref().expect("选骨后应向公共视口提供工具目标");
        assert_eq!(frame.mode, PoseTool::Rotate);
        assert_eq!(frame.origin, origin);
        if step == 1 {
            let mut rgba = bytes;
            for p in rgba.chunks_exact_mut(4) {
                p.swap(0, 2);
            }
            let path = workspace.join("target/animation-selection-edge-on.png");
            image::RgbaImage::from_raw(512, 512, rgba)
                .unwrap()
                .save(&path)
                .unwrap();
            println!("所选骨骼 GPU 图片 {}", path.display());
        }
    }
    // 真实动作切换只更改工具，沿用当前节点的已发布姿势。
    super::super::control::action(
        &mut app.world_mut().resource_mut::<AnimationEditorState>(),
        super::super::components::AnimationAction::MovePose,
    );
    wait_gpu_pose(app, 0.5, gltf);
    let runtime = app.world().resource::<PreviewRuntime>();
    let pose = runtime.published_pose.as_ref().unwrap();
    let frame = app.world().resource::<PoseGizmo>().frame.as_ref().unwrap();
    assert_eq!(frame.mode, PoseTool::Move);
    assert_eq!(frame.origin, pose.world[other].transform_point3(Vec3::ZERO));
}

fn wait_gpu_pose(app: &mut App, position: f32, gltf: &Handle<Gltf>) {
    let started = std::time::Instant::now();
    loop {
        app.update();
        std::thread::sleep(std::time::Duration::from_millis(16));
        let runtime = app.world().resource::<PreviewRuntime>();
        let editor = app.world().resource::<AnimationEditorState>();
        let ready = runtime.complete
            && !runtime.applying
            && runtime.applied == Some((editor.revision(), 0, position.to_bits()));
        if ready
            && app
                .world()
                .resource::<AssetServer>()
                .is_loaded_with_dependencies(gltf.id())
        {
            return;
        }
        assert!(
            started.elapsed().as_secs() < 30,
            "真实GLB骨架姿态发布超时：{}",
            app.world().resource::<AssetPreviewState>().status
        );
    }
}

fn published_gpu_joints(app: &App, mode: GpuPreview) -> Vec<Vec3> {
    let world = app.world();
    let runtime = world.resource::<PreviewRuntime>();
    if matches!(mode, GpuPreview::Bound | GpuPreview::Embedded) {
        let binding = world.resource::<super::super::binding::BindingState>();
        let bank = &binding.banks[runtime.front];
        assert_eq!(world.get::<Visibility>(bank.root.unwrap()), Some(&Visibility::Inherited));
        let mut nodes: Vec<_> = bank.nodes.iter().collect();
        nodes.sort_unstable_by_key(|(index, _)| **index);
        return nodes.into_iter().map(|(_, &entity)| world.get::<GlobalTransform>(entity).unwrap().translation()).collect();
    }
    runtime.published_pose.as_ref().unwrap().world.iter()
        .map(|matrix| matrix.transform_point3(Vec3::ZERO))
        .collect()
}

fn read_gpu_preview(
    app: &mut App,
    target: Handle<Image>,
    previous: Option<&[u8]>,
    mode: GpuPreview,
) -> Vec<u8> {
    use bevy::render::gpu_readback::{Readback, ReadbackComplete};
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    let reader = app
        .world_mut()
        .spawn(Readback::texture(target))
        .observe(move |event: On<ReadbackComplete>| {
            let _ = sender.try_send(event.data.clone());
        })
        .id();
    let started = std::time::Instant::now();
    let bytes = loop {
        app.update();
        std::thread::sleep(std::time::Duration::from_millis(16));
        if let Ok(bytes) = receiver.try_recv() {
            assert_eq!(bytes.len(), 512 * 512 * 4);
            // BGRA8 的独立相机没有 UI 或日光背景，直接核对浅色骨架像素和旧橙色像素。
            let pale = bytes.chunks_exact(4).filter(|pixel| {
                let color = &pixel[..3];
                let low = *color.iter().min().unwrap();
                let high = *color.iter().max().unwrap();
                low > 120 && high - low < 42
            }).count();
            let orange = bytes
                .chunks_exact(4)
                .filter(|pixel| {
                    pixel[2] > 140
                        && pixel[1] > 70
                        && pixel[2] as u16 > pixel[1] as u16 + 20
                        && pixel[1] as u16 > pixel[0] as u16 + 20
                })
                .count();
            // 内嵌动作夹具的蓝色网格与浅色线条分离，必须观测到网格覆盖范围真的随帧变化。
            let blue_mesh = |pixel: &[u8]| {
                pixel[0] > 80 && pixel[0].saturating_sub(pixel[1]) > 24 && pixel[0].saturating_sub(pixel[2]) > 48
            };
            let changed = previous.map_or(usize::MAX, |before| {
                before
                    .chunks_exact(4)
                    .zip(bytes.chunks_exact(4))
                    .filter(|(before, after)| {
                        if mode == GpuPreview::Embedded {
                            return blue_mesh(before) != blue_mesh(after);
                        }
                        before[..3]
                            .iter()
                            .zip(&after[..3])
                            .any(|(before, after)| before.abs_diff(*after) > 12)
                    })
                    .count()
            });
            let visible = bytes
                .chunks_exact(4)
                .filter(|p| p[0].max(p[1]).max(p[2]) > 80)
                .count();
            let ready = match mode {
                GpuPreview::Bound => visible > 300,
                GpuPreview::Embedded => pale > 100 && orange == 0
                    && bytes.chunks_exact(4).filter(|pixel| blue_mesh(pixel)).count() > 300,
                GpuPreview::Motion | GpuPreview::SelectedJoint => pale > 100 && orange == 0,
            };
            if ready && changed > 100 {
                break bytes;
            }
            assert!(
                started.elapsed().as_secs() < 15,
                "预览 GPU 画面未就绪：浅色像素{pale}，橙色像素{orange}，变化像素{changed}"
            );
        }
        assert!(started.elapsed().as_secs() < 20, "骨架GPU纹理回读超时");
    };
    app.world_mut().entity_mut(reader).despawn();
    bytes
}
