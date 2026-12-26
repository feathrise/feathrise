//! 只推进选中根的有界扫描。加载中返回等待，实例或节点换代必须从头取证。
use bevy::{prelude::*, world_serialization::{WorldAssetRoot, WorldInstance, WorldInstanceSpawner}};
use feathrise_scene::ScenePlacementInstance;
use feathrise_scene_content::ScenePlacementAssetTarget;
use feathrise_editor_scene_model::source_glbs::instance::*;
use feathrise_editor_mesh_projection_model::instance_scan::InstanceNodeScan;
use std::collections::LinkedList;

pub(super) fn advance(world: &mut World, scan: &mut SourceInstanceScan, budget: usize)
    -> Result<Option<LinkedList<CapturedInstance>>, String> {
    if scan.current.is_none() { scan.current = capture_root(world, scan)?; }
    let Some(current) = &mut scan.current else { return Ok(None); };
    if !current.identity.matches(world, &scan.path) {
        return Err("场景实例来源或加载代次已改变".into());
    }
    let Some(captured) = current.scanner.advance(world, budget)? else { return Ok(None); };
    if captured.root != scan.selected_root || captured.entity != scan.selected_node {
        return Err("所选实例的源节点已变化".into());
    }
    let current = scan.current.take().expect("当前根仍被扫描器持有");
    Ok(Some(LinkedList::from([CapturedInstance { root: current.identity, node: captured }])))
}

fn capture_root(world: &World, scan: &SourceInstanceScan) -> Result<Option<CurrentRoot>, String> {
    let root = scan.selected_root;
    let placement = world.get::<ScenePlacementInstance>(root).ok_or("场景实例身份已失效")?;
    if placement.scene_id() != &scan.scene || placement.asset_path() != scan.path {
        return Err("场景实例来源已变化".into());
    }
    if !placement.is_active() {
        return Err("所选场景实例不再活动".into());
    }
    let target = placement.asset_target();
    let (kind, scanner) = match &target {
        ScenePlacementAssetTarget::Scene { .. } => {
            if scan.main.as_ref().is_some_and(|main| main.source.scene != 0) {
                return Err("所选 Scene0 与主场景默认场景不同".into());
            }
            let Some(asset) = world.get::<WorldAssetRoot>(root) else { return Ok(None); };
            let Some(instance) = world.get::<WorldInstance>(root) else { return Ok(None); };
            let Some(spawner) = world.get_resource::<WorldInstanceSpawner>() else { return Ok(None); };
            if !spawner.instance_is_ready(**instance) { return Ok(None); }
            (RootKind::World { asset: asset.0.id(), instance: **instance },
                InstanceNodeScan::new(scan.watch, root, scan.node, scan.primitive_count))
        }
        ScenePlacementAssetTarget::Primitive { mesh, .. } | ScenePlacementAssetTarget::Mesh { mesh, .. } => {
            let Some(main) = scan.main.as_ref() else {
                // 独立 Mesh/Primitive 只记网格编号，不记源节点；相同网格的归属仍须另行证明。
                return Err("外部文件的直接图元尚未完成来源认领".into());
            };
            let source = main.file.scene_node(placement.id()).ok_or("主场景摆放缺少唯一源节点")?;
            if source.scene != main.source.scene || source.index != scan.node {
                return Err("所选主场景源节点已变化".into());
            }
            if placement.scene_id() != &main.scene { return Err("同源直接图元属于其他场景".into()); }
            if source.path != main.source.path || source.mesh != main.source.mesh || source.mesh != Some(*mesh) {
                return Err("主场景摆放的源路径或网格已变化".into());
            }
            let scanner = match &target {
                ScenePlacementAssetTarget::Primitive { primitive, .. } =>
                    InstanceNodeScan::new_direct(scan.watch, root, scan.node, *primitive as usize, scan.primitive_count),
                ScenePlacementAssetTarget::Mesh { materials, .. } =>
                    InstanceNodeScan::new_direct_mesh(scan.watch, root, scan.node, scan.primitive_count, materials.clone()),
                _ => unreachable!(),
            };
            (RootKind::Direct { target: target.clone(), node: source.clone(), context: main.clone() },
                scanner)
        }
        _ => return Err("同源实例不是可认领的原生图元".into()),
    };
    // 只为成功认领的根捕获一次 SDK 作者票据。逐帧复核读取真实组件，不克隆整个根或按 tick 猜测换代。
    let author = placement.authoring_version();
    let identity = RootIdentity {
        entity: root, scene: placement.scene_id().clone(), placement: placement.id().to_owned(),
        kind, active: placement.is_active(), pending: placement.is_pending(),
        current_target: Box::new(move |world, identity, path| {
            let current = world.get::<ScenePlacementInstance>(identity.entity)?;
            (current.scene_id() == &identity.scene && current.id() == identity.placement
                && current.asset_path() == path && current.authoring_version() == author
                && current.is_active() == identity.active && current.is_pending() == identity.pending)
                .then(|| current.asset_target())
        }),
    };
    Ok(Some(CurrentRoot { identity, scanner }))
}

#[test]
fn captured_root_rejects_a_new_author_version_on_the_same_entity() {
    use feathrise_editor_mesh_projection_model::instance_scan::SceneWatch;
    use feathrise_editor_scene_model::{
        source_glbs::SourceNodeAddress,
        tree::{content, main_file::MainFile, mounted::MountedFile},
    };
    use feathrise_scene_content::{SceneId, ScenePlacementRecord};
    use serde_json::json;

    let mut world = World::new();
    let scene = SceneId("MAP-source".into());
    let mut record: ScenePlacementRecord = serde_json::from_value(json!({
        "id": "original", "asset_path": "scene.glb",
        "asset_target": ScenePlacementAssetTarget::Primitive { mesh: 0, primitive: 0, material: None, collision: false },
        "translation": [0, 0, 0], "yaw_degrees": 0, "scale": [1, 1, 1]
    })).unwrap();
    let root = world.spawn(ScenePlacementInstance::new(&scene, &record)).id();
    let index = content::from_json(&json!({
        "scenes": [{"nodes": [0]}], "nodes": [{"name": "Mesh", "mesh": 0}], "meshes": [{"primitives": [{}]}]
    }), None, &Default::default()).unwrap();
    let file = MainFile::new(MountedFile::scene(record.asset_path.clone().into(), index.into()), &[(0, record.id.clone())].into());
    let node = file.scene_node(&record.id).unwrap();
    let main = MainContext {
        scene: scene.clone(), hash: String::new(), baseline_content: String::new(),
        source: SourceNodeAddress { scene: node.scene, index: node.index, path: node.path.clone(), mesh: node.mesh },
        file, current: |_, _, id, node, main| main.file.scene_node(id) == Some(node),
    };
    let scan = SourceInstanceScan { watch: SceneWatch::Foreground, scene, path: record.asset_path.clone(),
        node: 0, primitive_count: 1, selected_root: root, selected_node: root, main: Some(main), current: None };
    let before = capture_root(&world, &scan).unwrap().unwrap().identity;
    assert!(before.matches(&world, &scan.path));
    assert!(!before.matches(&world, "other.glb"));

    // 同一帧热改变换，场景、摆放、活动门和源网格都不变，旧证明仍须失效。
    record.translation[0] = 1.0;
    let updated = world.get::<ScenePlacementInstance>(root).unwrap().with_updated_transform_record(&record).unwrap();
    world.entity_mut(root).insert(updated);
    assert!(!before.matches(&world, &scan.path));
    let after = capture_root(&world, &scan).unwrap().unwrap().identity;
    assert!(after.matches(&world, &scan.path));
    world.despawn(root);
    assert!(!after.matches(&world, &scan.path));
}
