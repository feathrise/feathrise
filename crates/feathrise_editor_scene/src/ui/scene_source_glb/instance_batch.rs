//! 逐帧捕获选中场景实例中对应的真实 GLB 节点。

use std::{collections::LinkedList, sync::Arc};
use bevy::{asset::AssetId, prelude::*, world_serialization::{InstanceId, WorldAsset, WorldAssetRoot, WorldInstance, WorldInstanceSpawner}};
use feathrise_scene::{AuthoringVersion, ScenePlacementInstance};
use feathrise_scene_content::{SceneId, ScenePlacementAssetTarget};
use crate::{authoring::{EditorAuthoringSession, mesh_edit::SceneNativeEntry,
        source_glbs::{SourceGlbEdits, SourceGlbGeometryProjection, SourceNodeAddress}},
    ui::{gltf_browser::main_file::{MainFile, MainSceneNode}, placement_instances::PlacementInstanceIndex}};
use crate::ui::mesh_projection::instance_scan::{CapturedNode, InstanceNodeScan, SceneWatch};

struct CurrentRoot {
    identity: RootIdentity,
    scanner: InstanceNodeScan,
}

/// 来源路径相同不代表实例同代；活动门、作者快照及实际 World 都需要保持一致。
pub(super) struct RootIdentity {
    entity: Entity,
    scene: SceneId,
    placement: String,
    author: AuthoringVersion,
    kind: RootKind,
    active: bool,
    pending: bool,
}

enum RootKind {
    World { asset: AssetId<WorldAsset>, instance: InstanceId },
    Direct { target: ScenePlacementAssetTarget, node: MainSceneNode, context: MainContext },
}

#[derive(Clone)]
struct MainContext {
    scene: SceneId,
    hash: String,
    baseline_content: String,
    file: Arc<MainFile>,
    source: SourceNodeAddress,
}

/// 实例属于打开时的磁盘基线；几何草稿可以换代，其他结构变更必须走完整根重载。
fn compatible_draft(edits: &SourceGlbEdits, path: &str, file_hash: &str, baseline_content: &str) -> bool {
    edits.verify_scene(path, Some(file_hash)).is_ok()
        && edits.scene_content_hash(path).as_deref() == Some(baseline_content)
        && edits.version(path).is_none_or(|version| version.original_hash == file_hash
            && matches!(version.geometry_projection, SourceGlbGeometryProjection::Geometry { .. }))
}

/// 同一磁盘摘要的目录可重新构建；Indexed 路径的 Arc 不同时不能仅凭指针否定来源。
fn same_baseline_node(a: &MainSceneNode, b: &MainSceneNode) -> bool {
    a.scene == b.scene && a.index == b.index && a.mesh == b.mesh
}

pub(super) struct CapturedInstance {
    pub root: RootIdentity,
    pub node: CapturedNode,
}

impl RootIdentity {
    pub fn matches(&self, world: &World, path: &str) -> bool {
        let Some(placement) = world.get::<ScenePlacementInstance>(self.entity) else { return false; };
        let same = placement.scene_id() == &self.scene && placement.id() == self.placement
            && placement.asset_path() == path && placement.authoring_version() == self.author
            && placement.is_active() == self.active && placement.is_pending() == self.pending;
        if !same { return false; }
        match &self.kind {
            RootKind::World { asset, instance } =>
                matches!(placement.asset_target(), ScenePlacementAssetTarget::Scene { .. })
                    && world.get::<WorldAssetRoot>(self.entity).is_some_and(|value| value.0.id() == *asset)
                    && world.get::<WorldInstance>(self.entity).is_some_and(|value| **value == *instance)
                    && world.get_resource::<WorldInstanceSpawner>()
                        .is_some_and(|spawner| spawner.instance_is_ready(*instance)),
            RootKind::Direct { target, node, context } => {
                let Some(draft) = world.get_resource::<EditorAuthoringSession>().and_then(|session| session.draft.as_ref()) else { return false; };
                placement.asset_target() == *target && draft.scene_id == context.scene
                    && draft.placements_path() == path && draft.placement_glb_hash.as_deref() == Some(context.hash.as_str())
                    && compatible_draft(&draft.source_glb_edits, path, &context.hash, &context.baseline_content)
                    // 旧目录和完整来源地址在首次扫描时已同时冻结并校验。
                    && context.file.scene_node(placement.id()) == Some(node)
                    && draft.motion.main_file().and_then(|file| file.scene_node(placement.id()))
                        .is_some_and(|current| same_baseline_node(node, current))
            }
        }
    }
}

/// 每个任务只逐帧捕获一个实例，所选实例和其他同源摆放复用这个过程。
pub(super) struct InstanceBatch {
    watch: SceneWatch,
    scene: SceneId,
    path: String,
    node: usize,
    primitive_count: usize,
    selected_root: Entity,
    selected_node: Entity,
    main: Option<MainContext>,
    root_revision: u64,
    current: Option<CurrentRoot>,
}

impl InstanceBatch {
    /// 仅用于实窗超时诊断，不推进实例扫描或修改来源票据。
    #[cfg(feature = "validation")]
    pub fn validation_status(&self) -> String {
        format!("目标图元 {}，扫描器已启动 {}", self.primitive_count, self.current.is_some())
    }

    pub fn new(world: &World, index: &PlacementInstanceIndex, entry: &SceneNativeEntry,
        primitive_count: usize, watch: SceneWatch) -> Result<Self, String> {
        let path = entry.source.path.clone();
        let draft = world.get_resource::<EditorAuthoringSession>().and_then(|session| session.draft.as_ref())
            .filter(|draft| draft.scene_id == entry.object.scene_id).ok_or("场景来源已变化")?;
        let main = if draft.placements_path() == path && draft.placement_glb_hash.is_some() {
            let source = entry.source.node.clone().ok_or("主场景源节点地址已失效")?;
            if source.index != entry.node { return Err("主场景源节点索引已变化".into()); }
            let baseline_content = entry.edits.scene_content_hash(&path).ok_or("主场景磁盘基线尚未冻结")?;
            let hash = draft.placement_glb_hash.clone().unwrap();
            if !compatible_draft(&entry.edits, &path, &hash, &baseline_content) {
                return Err("主场景草稿需要完整根重载".into());
            }
            Some(MainContext { scene: draft.scene_id.clone(), hash, baseline_content,
                file: draft.motion.main_file().cloned().ok_or("主场景源目录尚未就绪")?,
                source })
        } else { None };
        let (node, selected_root, selected_node) = (entry.node, entry.root, entry.entity);
        let root_revision = index.root_revision(selected_root).ok_or("所选场景实例未登记")?;
        let scene = entry.object.scene_id.clone();
        Ok(Self { watch, scene, path, node, primitive_count, selected_root, selected_node, main,
            root_revision, current: None })
    }

    /// 一帧最多遍历给定数量的节点；等待 WorldInstance 就绪不伪造空实例证明。
    pub fn advance(&mut self, world: &mut World, budget: usize) -> Result<Option<LinkedList<CapturedInstance>>, String> {
        {
            let index = world.get_resource::<PlacementInstanceIndex>().ok_or("场景实例索引不可用")?;
            if index.root_revision(self.selected_root) != Some(self.root_revision) {
                return Err("所选场景实例已换代".into());
            }
        }
        if self.current.is_none() { self.current = self.capture_root(world)?; }
        let Some(current) = &mut self.current else { return Ok(None); };
        if !current.identity.matches(world, &self.path) {
            return Err("场景实例来源或加载代次已改变".into());
        }
        let Some(captured) = current.scanner.advance(world, budget)? else { return Ok(None); };
        if captured.root != self.selected_root || captured.entity != self.selected_node {
            return Err("所选实例的源节点已变化".into());
        }
        let current = self.current.take().expect("当前根仍被扫描器持有");
        Ok(Some(LinkedList::from([CapturedInstance { root: current.identity, node: captured }])))
    }

    fn capture_root(&self, world: &World) -> Result<Option<CurrentRoot>, String> {
        let root = self.selected_root;
        let placement = world.get::<ScenePlacementInstance>(root).ok_or("场景实例身份已失效")?;
        if placement.scene_id() != &self.scene || placement.asset_path() != self.path {
            return Err("场景实例来源已变化".into());
        }
        if !placement.is_active() {
            return Err("所选场景实例不再活动".into());
        }
        let target = placement.asset_target();
        let (kind, scanner) = match &target {
            ScenePlacementAssetTarget::Scene { .. } => {
                if self.main.as_ref().is_some_and(|main| main.source.scene != 0) {
                    return Err("所选 Scene0 与主场景默认场景不同".into());
                }
                let Some(asset) = world.get::<WorldAssetRoot>(root) else { return Ok(None); };
                let Some(instance) = world.get::<WorldInstance>(root) else { return Ok(None); };
                let Some(spawner) = world.get_resource::<WorldInstanceSpawner>() else { return Ok(None); };
                if !spawner.instance_is_ready(**instance) { return Ok(None); }
                (RootKind::World { asset: asset.0.id(), instance: **instance },
                    InstanceNodeScan::new(self.watch, root, self.node, self.primitive_count))
            }
            ScenePlacementAssetTarget::Primitive { mesh, .. } | ScenePlacementAssetTarget::Mesh { mesh, .. } => {
                let Some(main) = self.main.as_ref() else {
                    // 独立 Mesh/Primitive 只记网格编号，不记源节点；相同网格的归属仍须另行证明。
                    return Err("外部文件的直接图元尚未完成来源认领".into());
                };
                let source = main.file.scene_node(placement.id()).ok_or("主场景摆放缺少唯一源节点")?;
                if source.scene != main.source.scene || source.index != self.node {
                    return Err("所选主场景源节点已变化".into());
                }
                if placement.scene_id() != &main.scene { return Err("同源直接图元属于其他场景".into()); }
                if source.path != main.source.path || source.mesh != main.source.mesh || source.mesh != Some(*mesh) {
                    return Err("主场景摆放的源路径或网格已变化".into());
                }
                let scanner = match &target {
                    ScenePlacementAssetTarget::Primitive { primitive, .. } =>
                        InstanceNodeScan::new_direct(self.watch, root, self.node, *primitive as usize, self.primitive_count),
                    ScenePlacementAssetTarget::Mesh { materials, .. } =>
                        InstanceNodeScan::new_direct_mesh(self.watch, root, self.node, self.primitive_count, materials.clone()),
                    _ => unreachable!(),
                };
                (RootKind::Direct { target: target.clone(), node: source.clone(), context: main.clone() },
                    scanner)
            }
            _ => return Err("同源实例不是可认领的原生图元".into()),
        };
        let identity = RootIdentity { entity: root, scene: placement.scene_id().clone(),
            placement: placement.id().to_owned(), author: placement.authoring_version(),
            kind, active: placement.is_active(), pending: placement.is_pending() };
        Ok(Some(CurrentRoot { identity, scanner }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::authoring::source_glbs::{self, NativeChange, SourceGlbOperation, SourceGlbTarget,
        SourcePrimitivePositionEdit, surface::{MeshCommitKind, open_node_fixture}};
    use crate::ui::gltf_browser::mounted::MountedFile;

    #[test]
    fn selected_instance_scan_ignores_other_same_source_roots() {
        use crate::ui::placement_instances::{register_placement_instance_root, unregister_placement_instance_root};
        use feathrise_scene_content::{ScenePlacementHeightMode, ScenePlacementRecord};

        let scene = SceneId::parse("MAP-selected-source").unwrap();
        let record = |id: &str, asset_target| ScenePlacementRecord {
            collision_layer: Default::default(), mesh_lod: None, terrain_binding: None,
            editor: Default::default(), terrain_patch: None, id: id.to_owned(),
            asset_path: "gltf/shared.glb".to_owned(), asset_target, building_preset_id: None,
            courtyard: None, translation: [0.0; 3], height_mode: ScenePlacementHeightMode::FixedHeight,
            terrain_offset: 0.0, yaw_degrees: 0.0, scale: [1.0; 3],
        };
        let mut app = App::new();
        app.init_resource::<PlacementInstanceIndex>()
            .add_observer(register_placement_instance_root)
            .add_observer(unregister_placement_instance_root);
        // 其他同源根故意不能认领；选中根等待自己的 World 加载，不应触碰其他实例。
        let other = app.world_mut().spawn(ScenePlacementInstance::new(&scene, &record("other",
            ScenePlacementAssetTarget::Primitive { mesh: 0, primitive: 0, material: None, collision: false }))).id();
        let selected = app.world_mut().spawn(ScenePlacementInstance::new(&scene, &record("selected",
            ScenePlacementAssetTarget::default()))).id();
        let index = app.world().resource::<PlacementInstanceIndex>();
        let mut scan = InstanceBatch { watch: SceneWatch::Foreground, scene: scene.clone(), path: "gltf/shared.glb".into(), node: 0,
            primitive_count: 1, selected_root: selected, selected_node: selected, main: None,
            root_revision: index.root_revision(selected).unwrap(), current: None };
        assert!(scan.advance(app.world_mut(), 1).unwrap().is_none());
        app.world_mut().despawn(other);
        assert!(scan.advance(app.world_mut(), 1).unwrap().is_none());
        app.world_mut().despawn(selected);
        assert!(scan.advance(app.world_mut(), 1).is_err(), "选中根失效必须撤销证明");
    }

    fn triangle() -> Vec<u8> {
        let bin: Vec<_> = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]
            .into_iter().flat_map(f32::to_le_bytes).collect();
        let mut json = serde_json::to_vec(&serde_json::json!({
            "asset": {"version": "2.0"}, "scene": 0, "scenes": [{"nodes": [0]}],
            "nodes": [{"name": "Mesh", "mesh": 0}],
            "meshes": [{"primitives": [{"attributes": {"POSITION": 0}}]}],
            "buffers": [{"byteLength": bin.len()}], "bufferViews": [{"buffer": 0, "byteLength": bin.len()}],
            "accessors": [{"bufferView": 0, "componentType": 5126, "count": 3,
                "type": "VEC3", "min": [0, 0, 0], "max": [1, 1, 0]}]
        })).unwrap();
        json.resize(json.len().next_multiple_of(4), b' ');
        let mut glb = b"glTF".to_vec();
        glb.extend(2_u32.to_le_bytes());
        glb.extend(((28 + json.len() + bin.len()) as u32).to_le_bytes());
        glb.extend((json.len() as u32).to_le_bytes());
        glb.extend(b"JSON");
        glb.extend(json);
        glb.extend((bin.len() as u32).to_le_bytes());
        glb.extend(b"BIN\0");
        glb.extend(bin);
        glb
    }

    #[test]
    fn direct_baseline_survives_geometry_draft_and_undo_but_rejects_structural_changes() {
        struct Fixture(std::path::PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                if self.0.parent() == Some(std::env::temp_dir().as_path()) {
                    let _ = std::fs::remove_dir_all(&self.0);
                }
            }
        }
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let fixture = Fixture(std::env::temp_dir().join(format!("feathrise-direct-baseline-{}-{nonce}", std::process::id())));
        std::fs::create_dir(&fixture.0).unwrap();
        let bytes = triangle();
        std::fs::write(fixture.0.join("scene.glb"), &bytes).unwrap();
        let file_hash = feathrise_scene_content::authoring_io::bytes_hash(&bytes);
        let (_, _, external) = source_glbs::freeze_source(&fixture.0, &SourceGlbEdits::default(), "scene.glb").unwrap();
        let baseline = SourceGlbEdits::for_scene("scene.glb".into(), file_hash.clone(), external);
        let content_hash = baseline.scene_content_hash("scene.glb").unwrap();
        let target = SourceGlbTarget { path: "scene.glb".into(), world: Mat4::IDENTITY,
            node: Some(SourceNodeAddress { scene: 0, index: 0, path: vec!["Mesh".into()].into(), mesh: Some(0) }) };
        let (mesh, primitives, _) = source_glbs::read_mesh(&fixture.0, &target, &baseline).unwrap();
        let (positions, indices) = &primitives[0];
        let mut moved = positions.clone();
        moved[0] += Vec3::Z;
        let edits = vec![SourcePrimitivePositionEdit { primitive: 0, expected_positions: positions.clone().into(),
            expected_indices: indices.clone().into(), positions: moved.into(), local_linear: Mat3::IDENTITY,
            affected: vec![0].into(), mirrored: Default::default(), weighted: Default::default() }].into();
        let scene = open_node_fixture(&fixture.0, &baseline, &target).unwrap();
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let next = NativeChange::Positions(edits).edit_document(&scene.document, scene.node, mesh, &cancel).unwrap().unwrap();
        let geometry = bevy::tasks::block_on(scene.commit_document(&fixture.0, &cancel, next, MeshCommitKind::Geometry)).unwrap().after;

        assert!(compatible_draft(&baseline, "scene.glb", &file_hash, &content_hash));
        assert!(compatible_draft(&geometry, "scene.glb", &file_hash, &content_hash));
        assert!(!compatible_draft(&baseline, "scene.glb", "other-file", &content_hash));
        assert!(!compatible_draft(&geometry, "scene.glb", "other-file", &content_hash));
        assert!(!compatible_draft(&SourceGlbEdits::default(), "scene.glb", &file_hash, &content_hash));
        let draft_hash = geometry.version("scene.glb").unwrap().content_hash.clone();
        let (renamed, _) = source_glbs::edit(&fixture.0, &geometry, target, SourceGlbOperation::Rename {
            name: "Changed".into(), expected_hash: Some(draft_hash),
        }).unwrap().unwrap();
        assert!(!compatible_draft(&renamed, "scene.glb", &file_hash, &content_hash));
        assert!(compatible_draft(&baseline, "scene.glb", &file_hash, &content_hash), "撤销回到基线后可重新认领");
    }

    #[test]
    fn rebuilt_catalog_keeps_baseline_node_without_relying_on_index_arc_identity() {
        let bytes = triangle();
        let path = std::path::Path::new("scene.glb");
        let placements = [(0, "mesh".to_owned())].into();
        let first = MainFile::new(MountedFile::from_scene_bytes(path, &bytes).unwrap(), &placements);
        let next = MainFile::new(MountedFile::from_scene_bytes(path, &bytes).unwrap(), &placements);
        let before = first.scene_node("mesh").unwrap();
        let after = next.scene_node("mesh").unwrap();
        assert_ne!(before.path, after.path);
        assert!(same_baseline_node(before, after));
        let mut changed = after.clone();
        changed.index += 1;
        assert!(!same_baseline_node(before, &changed));
        changed = after.clone();
        changed.mesh = Some(9);
        assert!(!same_baseline_node(before, &changed));
    }
}
