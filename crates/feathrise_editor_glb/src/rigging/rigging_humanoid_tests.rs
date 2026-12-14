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
        assert_eq!(skin.joints().len(), 65);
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
    let doc = files::glb_json(&root.join(result.path)).unwrap();
    let joints = super::reference(&doc, &cancel).unwrap();
    let wrist = joints.iter().find(|j| j.name == "mixamorig:LeftHand").unwrap();
    assert!(wrist.position.abs_diff_eq(detected.landmarks["left_wrist"].into(), 1e-5));
    assert_eq!(joints[wrist.parent.unwrap()].name, "mixamorig:LeftForeArm");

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
    assert_eq!(gltf::Gltf::from_slice(&saved).unwrap().skins().next().unwrap().joints().len(), 65);
    assert_eq!(fs::read_dir(&root).unwrap().count(), 2);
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
