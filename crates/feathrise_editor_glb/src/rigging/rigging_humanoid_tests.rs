//! 从没有动作文件的工程走检测、校正、自动蒙皮、发布和独立重读，覆盖文件和选区。

use super::{file, fixture};
use crate::{files, rigging::*};
use bevy::tasks::{AsyncComputeTaskPool, TaskPool, block_on};
use serde_json::json;
use std::fs;

fn no_blender() -> BlenderLocator {
    Box::new(|| panic!("内置人形不得依赖外部工具"))
}

fn person() -> Vec<u8> {
    let (mut document, binary) = fixture();
    // 在原夹具的带 UV、材质和图片的共享面片上摆出人形，每个实例保留各自的逆绑定。
    let nodes: Vec<_> = [
        [-0.18, 0.94, 0.36, 0.55],
        [-0.11, 1.49, 0.22, 0.31],
        [0.18, 1.37, 0.68, 0.12],
        [-0.86, 1.37, 0.68, 0.12],
        [0.03, 0., 0.13, 0.94],
        [-0.16, 0., 0.13, 0.94],
    ].map(|[x,y,w,h]| json!({"mesh":0,"translation":[x,y,0.],"scale":[w,h,1.]})).into();
    document["scenes"] = json!([{"nodes":(0..nodes.len()).collect::<Vec<_>>()}]);
    document["nodes"] = nodes.into();
    file(&document, &binary)
}

// 对每个落盘 skin 独立核对 65 个规范名称和 64 条父子边，避免模板本身也被误改时同源自证。
fn check_builtin(skin: &gltf::Skin<'_>) {
    let joints: std::collections::HashMap<_, _> = skin.joints()
        .map(|joint| (joint.name().unwrap(), joint)).collect();
    assert_eq!(skin.joints().len(), 65);
    assert_eq!(joints.len(), 65);
    let chain = |path: &str| {
        let mut nodes = path.split_whitespace().map(|name| &joints[name]);
        let mut parent = nodes.next().unwrap();
        for child in nodes {
            assert!(parent.children().any(|node| node.index() == child.index()), "{path}");
            parent = child;
        }
    };
    chain("Hips Spine Spine1 Spine2 Neck Head HeadTop_End");
    for side in ["Left", "Right"] {
        chain(&format!("Spine2 {side}Shoulder {side}Arm {side}ForeArm {side}Hand"));
        chain(&format!("Hips {side}UpLeg {side}Leg {side}Foot {side}ToeBase {side}Toe_End"));
        for finger in ["Thumb", "Index", "Middle", "Ring", "Pinky"] {
            let base = format!("{side}Hand{finger}");
            chain(&format!("{side}Hand {base}1 {base}2 {base}3 {base}4"));
        }
    }
}

#[test]
fn humanoid_binds_without_a_reference_asset_and_reopens() {
    AsyncComputeTaskPool::get_or_init(TaskPool::new);
    let slot = files::Stage::new(&std::env::temp_dir().join("assets")).unwrap();
    let root = slot.path("assets");
    fs::create_dir(&root).unwrap();
    let original = Arc::new(person());
    fs::write(root.join("人形.glb"), original.as_ref()).unwrap();
    let cancel = Arc::new(AtomicBool::new(false));
    let api = operations();
    let mut detected = block_on((api.inspect)(
        root.clone(), "人形.glb".into(), RigBackend::Native, no_blender(), cancel.clone(),
    )).unwrap();
    assert!(detected.animations.is_empty());
    detected.landmarks.get_mut("left_wrist").unwrap()[1] -= 0.04;
    let prepared = block_on(detected.input.clone().bind(
        RigReference::Humanoid, detected.landmarks.clone(), no_blender(), cancel.clone(),
    )).unwrap();
    assert_eq!((prepared.joints, prepared.vertices), (65, 48));
    let result = prepared.publish(&cancel).unwrap();
    assert_eq!(result.path, "人形_已绑骨.glb");
    assert_eq!(fs::read(root.join("人形.glb")).unwrap(), *original);
    let bytes = fs::read(root.join(&result.path)).unwrap();
    let scene = gltf::Gltf::from_slice(&bytes).unwrap();
    assert_eq!(scene.animations().count(), 0);
    let binary = scene.blob.as_deref().unwrap();
    assert_eq!(scene.skins().count(), 6);
    for skin in scene.skins() {
        check_builtin(&skin);
        assert_eq!(skin.reader(|_| Some(binary)).read_inverse_bind_matrices().unwrap().count(), 65);
    }
    for primitive in scene.meshes().flat_map(|mesh| mesh.primitives()) {
        assert_eq!(primitive.material().index(), Some(0));
        let reader = primitive.reader(|_| Some(binary));
        assert_eq!(reader.read_tex_coords(0).unwrap().into_f32().count(), 4);
        for row in reader.read_weights(0).unwrap().into_f32() {
            assert!((row.iter().sum::<f32>() - 1.).abs() < 1e-5);
        }
    }
    let doc = files::glb_json(&root.join(&result.path)).unwrap();
    let joints = super::reference(&doc, &cancel).unwrap();
    let wrist = joints.iter().find(|j| j.name == "LeftHand").unwrap();
    assert!(wrist.position.abs_diff_eq(detected.landmarks["left_wrist"].into(), 1e-5));
    assert_eq!(joints[wrist.parent.unwrap()].name, "LeftForeArm");

    // 原生选区直接消费内存快照，不得依赖磁盘上的另存结果。
    let selection = RigSelection { scene: 0, nodes: (0..6).collect() };
    let draft = block_on((api.inspect_draft)(
        root.clone(), original.clone(), selection.clone(), RigBackend::Native, no_blender(), cancel.clone(),
    )).unwrap();
    let prepared = block_on(draft.input.bind(
        RigReference::Humanoid, draft.landmarks, no_blender(), cancel.clone(),
    )).unwrap();
    let candidate = prepared.into_draft(&cancel).unwrap();
    let (saved, _) = candidate.into_matching(&original, &selection).unwrap();
    check_builtin(&gltf::Gltf::from_slice(&saved).unwrap().skins().next().unwrap());
    assert_eq!(fs::read_dir(&root).unwrap().count(), 2);
    check_legacy_reference(&root, &result.path, detected, cancel);
}

// 用同一次原生绑定生成的真实 GLB 制作旧版动作。双向映射后再作为外部参考绑骨，输出沿用外部原名。
fn check_legacy_reference(root: &Path, path: &str, detected: Inspection, cancel: Arc<AtomicBool>) {
    use feathrise_editor_animation_model::{data::AnimationDocument, resources::Edit, retarget::Plan};
    let current = AnimationDocument::load(&root.join(path)).unwrap();
    let mut legacy = current.edit_structure(|draft| {
        for bone in current.skin_preview_topology().iter() {
            draft.rename_node(bone.node, &format!("mixamorig:{}", current.nodes[bone.node].name))?;
        }
        Ok(())
    }).unwrap();
    let mut clip = legacy.create_clip().unwrap();
    let hand = clip.channels.iter_mut()
        .find(|c| c.node_name == "mixamorig:RightHand" && c.path == "rotation").unwrap();
    hand.keys[1].value = bevy::math::Quat::from_rotation_z(0.7).to_array().to_vec();
    Edit::AppendClip(Arc::new(clip)).apply(&mut legacy, true).unwrap();
    let file = "旧版动作.glb";
    let bytes = legacy.encode().unwrap();
    fs::write(root.join(file), &bytes).unwrap();
    let legacy = AnimationDocument::load(&root.join(file)).unwrap();
    assert!(legacy.clips[0].channels.iter().any(|c| c.node_name == "mixamorig:RightHand"
        && c.path == "rotation" && c.keys[0].value != c.keys[1].value));
    for (source, target, old, new) in [
        (&legacy, &current, "mixamorig:", ""), (&current, &legacy, "", "mixamorig:"),
    ] {
        let plan = Plan::read(source, target).unwrap();
        let [from, to] = plan.resolve().unwrap();
        assert_eq!(from.len(), 65);
        for (role, i) in from {
            assert_eq!(source.nodes[i].name, format!("{old}{role}"));
            assert_eq!(target.nodes[to[role]].name, format!("{new}{role}"));
        }
    }
    assert!(catalog(root, &cancel).unwrap().iter().any(|asset| asset.path == file && asset.can_reference));
    let output = block_on(detected.input.bind(
        RigReference::File(file.into()), detected.landmarks, no_blender(), cancel.clone(),
    )).unwrap().publish(&cancel).unwrap();
    let rebound = AnimationDocument::load(&root.join(output.path)).unwrap();
    assert!(rebound.clips.is_empty());
    assert_eq!(fs::read(root.join(file)).unwrap(), bytes);
    assert_eq!(rebound.skin_preview_topology().len(), 65);
    let layout = |doc: &AnimationDocument| {
        doc.skin_preview_topology().iter().map(|joint| {
            let node = &doc.nodes[joint.node];
            (node.name.clone(), node.parent.map(|i| doc.nodes[i].name.clone()))
        }).collect::<Vec<_>>()
    };
    assert_eq!(layout(&rebound), layout(&legacy));
}

#[test]
fn ambiguous_reference_does_not_pick_one_of_two_hips() {
    let mut source = crate::rigging::humanoid::reference();
    assert!(files::mixamo_skin(&source).is_some());
    source["nodes"].as_array_mut().unwrap().push(json!({"name":"mixamorig:Hips"}));
    source["skins"][0]["joints"].as_array_mut().unwrap().push(json!(65));
    assert!(files::mixamo_skin(&source).is_none());
}

#[test]
fn generated_humanoid_poses_bind_as_ordinary_glb() {
    use feathrise_editor_animation_model::data::{GlbStructure, HumanoidPose, HumanoidSpec};
    AsyncComputeTaskPool::get_or_init(TaskPool::new);
    let slot = files::Stage::new(&std::env::temp_dir().join("assets")).unwrap();
    let api = operations();
    let cancel = Arc::new(AtomicBool::new(false));
    for spec in [
        HumanoidSpec::default(),
        HumanoidSpec { pose: HumanoidPose::A, ..Default::default() },
        HumanoidSpec { height: 1.60, shoulders: 0.37, waist: 0.70, heads: 7., arm: 0.61,
            leg: 0.72, pose: HumanoidPose::A },
    ] {
        let blank = file(&json!({"asset":{"version":"2.0"},"scenes":[{"nodes":[]}]}), &[]);
        let mut document = GlbStructure::from_bytes(&blank).unwrap();
        let parent = document.ensure_scene_zero().unwrap();
        let node = document.append_humanoid(parent, spec).unwrap();
        let original = Arc::new(document.encode().unwrap());
        let selection = RigSelection { scene: 0, nodes: vec![node] };
        let draft = block_on((api.inspect_draft)(
            slot.root().to_owned(), original.clone(), selection.clone(),
            RigBackend::Native, no_blender(), cancel.clone(),
        )).unwrap();
        // 膝盖落在模型的膝弯环，A 姿势的手腕应随手臂下斜，不能回落到 T 姿势。
        for side in ["left", "right"] {
            let joint = |part: &str| draft.landmarks[&format!("{side}_{part}")];
            assert!((joint("knee")[1] - spec.leg * 0.52).abs() < 0.02);
            assert!((joint("hip")[1] - spec.leg - spec.height*0.034).abs() < 0.02);
            let drop = if spec.pose == HumanoidPose::A { 38_f32.to_radians().sin() } else { 0. };
            let wrist = spec.height*(0.945-1./spec.heads) - spec.arm*0.78*drop;
            assert!((joint("wrist")[1]-wrist).abs() < spec.height*0.03);
        }
        let prepared = block_on(draft.input.bind(
            RigReference::Humanoid, draft.landmarks, no_blender(), cancel.clone(),
        )).unwrap();
        let (saved, _) = prepared.into_draft(&cancel).unwrap().into_matching(&original, &selection).unwrap();
        let scene = gltf::Gltf::from_slice(&saved).unwrap();
        check_builtin(&scene.skins().next().unwrap());
        let skin_node = scene.nodes().find(|n| n.skin().is_some()).unwrap();
        let primitive = skin_node.mesh().unwrap().primitives().next().unwrap();
        let reader = primitive.reader(|_| scene.blob.as_deref());
        for row in reader.read_weights(0).unwrap().into_f32() {
            assert!((row.iter().sum::<f32>() - 1.).abs() < 1e-5);
        }
    }
}

#[test]
fn humanoid_does_not_override_explicit_files_or_blender() {
    let slot = files::Stage::new(&std::env::temp_dir().join("assets")).unwrap();
    let target = slot.path("reference.glb");
    for (source, backend, cancelled) in [
        (RigReference::File("missing.glb".into()), RigBackend::Native, false),
        (RigReference::Humanoid, RigBackend::Blender, false),
        (RigReference::Humanoid, RigBackend::Native, true),
    ] {
        assert!(prepare_reference(slot.root(), &target, source, backend, &AtomicBool::new(cancelled)).is_err());
    }
    assert!(!target.exists());
    let mut warnings = Vec::new();
    let active = AtomicBool::new(false);
    assert!(reference_catalog(&target, RigBackend::Native, &mut warnings, &active).unwrap().is_empty());
    assert_eq!(warnings.len(), 1);
    assert!(reference_catalog(&target, RigBackend::Blender, &mut warnings, &active).is_err());
    assert!(reference_catalog(&target, RigBackend::Native, &mut warnings, &AtomicBool::new(true)).is_err());
}

#[test]
fn manual_skeleton_reopens_and_preserves_existing_skin_identity() {
    use bevy::prelude::{Mat4, Quat, Vec3};
    use feathrise_editor_animation_model::{data::{AnimationDocument, JointEdit::*}, resources::{Edit, StructureOrigin}};
    use feathrise_editor_animation_model::data::{sampled_local, world_matrices_under};
    let slot = files::Stage::new(&std::env::temp_dir().join("assets")).unwrap();
    let path = slot.path("manual.glb");
    fs::write(&path, person()).unwrap();
    let before = Arc::new(AnimationDocument::load(&path).unwrap());
    let created = before.edit_structure(|doc| {
        let root = doc.edit_joint(Add {parent: None, offset: Vec3::Y * 0.9})?.unwrap();
        let chest = doc.edit_joint(Add {parent: Some(root), offset: Vec3::Y * 0.48})?.unwrap();
        let arm = doc.edit_joint(Add {parent: Some(chest), offset: Vec3::X * 0.31})?.unwrap();
        doc.edit_joint(Add {parent: Some(arm), offset: Vec3::X * 0.38})?;
        doc.edit_joint(Mirror {node: arm})?;
        // 原手臂和前臂之后追加右臂。移动左臂后再次镜像，不能跟着修改对称面。
        doc.edit_joint(Rest {node: arm, translation: Vec3::X * 0.35, rotation: Quat::IDENTITY})?;
        doc.edit_joint(Mirror {node: arm})?;
        assert!(doc.node_transform(arm + 2)?.translation.abs_diff_eq(-Vec3::X * 0.35, 1e-5));
        let transient = doc.edit_joint(Add {parent: Some(chest), offset: Vec3::Z})?.unwrap();
        doc.edit_joint(Reparent {node: transient, parent: Some(root)})?;
        doc.edit_joint(Delete {node: transient})?;
        assert!(doc.edit_joint(Reparent {node: root, parent: Some(arm)}).is_err());
        assert!(doc.edit_joint(Delete {node: arm}).is_err());
        Ok(())
    }).unwrap();
    let mut restored = created.save_rebased(&path).unwrap();
    let after = Arc::new(AnimationDocument::load(&path).unwrap());
    assert_eq!(after.skin_preview_topology().len(), 6);
    let undo = Edit::Structure {before, after: after.clone(), origin: StructureOrigin::General};
    undo.apply(&mut restored, false).unwrap();
    assert!(restored.skin_preview_topology().is_empty());
    undo.apply(&mut restored, true).unwrap();
    let rig = restored.edit_structure(operations().bind_manual).unwrap();
    let mut animated = rig.save_rebased(&path).unwrap();
    let clip = animated.create_clip().unwrap();
    Edit::AppendClip(Arc::new(clip)).apply(&mut animated, true).unwrap();
    animated.save_rebased(&path).unwrap();
    let read = || {
        let glb = gltf::Gltf::open(&path).unwrap();
        let source = AnimationDocument::load(&path).unwrap();
        let poses = [0., 0.5, 1.].map(|time| {
            let local = sampled_local(&source.nodes, &source.clips[0].channels, time);
            world_matrices_under(&source.nodes, &local, Mat4::IDENTITY)
        });
        let matrices: Vec<_> = glb.skins().flat_map(|skin| {
            let inv = skin.reader(|_| glb.blob.as_deref()).read_inverse_bind_matrices().unwrap();
            skin.joints().zip(inv).map(|(joint, matrix)| {
                let world = source.inspect_structure(|doc| doc.node_world_matrix(joint.index())).unwrap();
                let bind = Mat4::from_cols_array_2d(&matrix);
                (joint.index(), world * bind, poses.each_ref().map(|pose| pose[joint.index()] * bind))
            }).collect::<Vec<_>>()
        }).collect();
        (source, matrices)
    };
    let (rig, matrices) = read();
    assert_eq!(matrices.len(), 6 * 6);
    let chest = rig.skin_preview_topology()[1].node;
    let next = rig.edit_structure(|doc| {
        doc.edit_joint(Rest {node: chest, translation: Vec3::Y * 0.50, rotation: Quat::from_rotation_y(0.3)})?;
        let extra = doc.edit_joint(Add {parent: Some(chest), offset: Vec3::Y * 0.2})?.unwrap();
        doc.edit_joint(Delete {node: extra})?;
        Ok(())
    }).unwrap();
    next.save_rebased(&path).unwrap();
    let (loaded, current) = read();
    // 受影响的局部键要换算到新静置轴。其余通道、时刻和插值不变，播放时逐槽核对实际蒙皮。
    assert_eq!(loaded.clips[0].channels.len(), rig.clips[0].channels.len());
    for (old, new) in rig.clips[0].channels.iter().zip(&loaded.clips[0].channels) {
        if old.path == "scale" || (old.node != chest && rig.nodes[old.node].parent != Some(chest)) {
            assert_eq!(old, new);
        } else {
            assert_eq!((old.node, &old.path, &old.interpolation), (new.node, &new.path, &new.interpolation));
            assert!(old.keys.iter().map(|k| k.time).eq(new.keys.iter().map(|k| k.time)));
        }
    }
    assert_eq!(loaded.nodes[chest].translation, [0., 0.5, 0.]);
    assert_eq!(current.len(), matrices.len());
    for ((node, matrix, poses), (now, other, original)) in current.iter().zip(&matrices) {
        assert_eq!(node, now);
        assert!(matrix.abs_diff_eq(*other, 1e-5));
        for (pose, before) in poses.iter().zip(original) {
            assert!(pose.abs_diff_eq(*before, 1e-5), "关节 {node} 播放时的蒙皮发生改变");
        }
    }
}
