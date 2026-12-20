//! 共用的节点图元候选资源：在后台读取当前结构的目标节点，原材质和实例姿态由调用方保留。

use std::{path::PathBuf, sync::{Arc, atomic::{AtomicBool, AtomicU64, Ordering}}};

use bevy::{
    asset::io::{embedded::EmbeddedAssetRegistry, memory::Data},
    camera::primitives::Aabb,
    gltf::{Gltf, GltfMesh, GltfNode},
    prelude::*,
    world_serialization::WorldAsset,
};

use super::primitive_copy;

mod geometry;
use crate::authoring::AuthoringRetirement;
use feathrise_editor_animation_model::data::GlbStructure;

static NEXT_CANDIDATE: AtomicU64 = AtomicU64::new(1);

/// 手势和历史直接从同一份结构生成目标图元，不再把整份模型注册成临时文件。
pub(crate) struct PreparedMeshAsset {
    pub asset: MeshCandidateAsset,
    pub bounds: Vec<Aabb>,
}

pub(crate) fn prepare(structure: &GlbStructure, node: usize, unskinned: bool, cancel: &AtomicBool)
    -> Result<PreparedMeshAsset, String> {
    let meshes = geometry::meshes(structure, node, unskinned, cancel)?;
    if cancel.load(Ordering::Acquire) { return Err("网格候选已取消".into()); }
    let bounds = primitive_copy::bounds_from_meshes(&meshes, cancel)?;
    let handles = Vec::with_capacity(meshes.len());
    let asset = MeshCandidateAsset::Node(Arc::new(NodeAsset { node, pending: meshes.into_iter(), handles }));
    Ok(PreparedMeshAsset { asset, bounds })
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::asset::{AssetApp, AssetPlugin};
    use serde_json::{Value, json};

    fn glb(value: Value) -> Vec<u8> {
        let mut json = serde_json::to_vec(&value).unwrap();
        json.resize(json.len().next_multiple_of(4), b' ');
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"glTF");
        bytes.extend_from_slice(&2_u32.to_le_bytes());
        bytes.extend_from_slice(&(20_u32 + json.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&(json.len() as u32).to_le_bytes());
        bytes.extend_from_slice(b"JSON");
        bytes.extend_from_slice(&json);
        bytes
    }

    #[test]
    fn candidate_rejects_unfrozen_external_buffer_or_image() {
        for extra in [json!({"buffers": [{"uri": "geometry.bin", "byteLength": 4}]}),
                      json!({"images": [{"uri": "texture.png"}]})] {
            let mut value = json!({"asset": {"version": "2.0"}});
            value.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            let error = super::super::draft_projection::check_self_contained(glb(value)).err().expect("未冻结的外链必须被拒绝");
            assert!(error.contains("外链资源"), "{error}");
        }
    }

    #[test]
    fn shared_candidate_source_lives_until_the_last_holder_retires() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default())).init_asset::<Gltf>();
        let world = app.world();
        let registry = world.resource::<EmbeddedAssetRegistry>();
        let asset = MeshCandidateAsset::register(registry, world.resource::<AssetServer>(), b"shared".to_vec());
        let path = asset.gltf().unwrap().path().unwrap().path().to_path_buf();
        let retained = asset.clone();

        // 即使第一份退休结果尚未析构，第二份也必须能识别自己是最后的来源持有者。
        let first_retired = asset.retire(registry);
        let bytes = registry.remove_asset(&path).expect("共享持有期间来源仍在");
        registry.insert_asset(path.clone(), &path, bytes.value().to_vec());
        let last_retired = retained.retire(registry);
        assert!(registry.remove_asset(&path).is_none());
        drop((first_retired, last_retired));
    }

    #[test]
    fn scene_handle_uses_the_same_frozen_source_as_the_mesh_candidate() {
        let (app, asset, _) = super::super::test_glb::loaded();
        let world = app.world();
        let registry = world.resource::<EmbeddedAssetRegistry>();
        let scene = asset.scene(world).unwrap().expect("真实 GLB 已加载");
        assert_eq!(world.resource::<Assets<Gltf>>().get(asset.gltf().unwrap()).unwrap().scenes.first(), Some(&scene));
        let source = asset.gltf().unwrap().path().unwrap();
        let target = scene.path().unwrap();
        assert_eq!(target.source(), source.source());
        assert_eq!(target.path(), source.path());
        assert_eq!(target.label(), Some("Scene0"));
        drop(asset.retire(registry));
    }

    #[test]
    fn missing_scene0_reports_failure_without_requesting_a_second_load() {
        use crate::ui::asset_preview::{loading, types::*};
        use std::time::{Duration, Instant};
        let (mut app, _, _) = super::super::test_glb::loaded();
        let asset = MeshCandidateAsset::register(app.world().resource::<EmbeddedAssetRegistry>(),
            app.world().resource::<AssetServer>(), glb(json!({"asset":{"version":"2.0"}})));
        let root = app.world_mut().spawn((AssetPreviewModelRoot, Visibility::Hidden)).id();
        app.insert_resource(AssetPreviewState {
            content: AssetPreviewContent::Model { handle: default(), root, phase: AssetPreviewPhase::Loading },
            model: Some(AssetPreviewModelSession::new(1, asset.gltf().unwrap().clone())), ..default()
        }).add_systems(Update, loading::poll_asset_preview_loading);
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            app.update();
            let preview = app.world().resource::<AssetPreviewState>();
            if matches!(preview.content, AssetPreviewContent::Model { phase: AssetPreviewPhase::Failed, .. }) {
                assert!(preview.status.contains("没有 Scene0"), "{}", preview.status);
                assert!(app.world().get::<bevy::world_serialization::WorldAssetRoot>(root).is_none());
                assert!(asset.scene(app.world()).unwrap_err().contains("没有 Scene0"));
                break;
            }
            assert!(Instant::now() < deadline, "无 Scene0 的真实 GLTF 未报告失败");
            std::thread::yield_now();
        }
        drop(asset.retire(app.world().resource::<EmbeddedAssetRegistry>()));
    }

    #[test]
    fn frozen_scene_waits_for_real_plans_instances_and_later_loads_before_removing_source() {
        use bevy::{gltf::GltfPlugin, world_serialization::{WorldAssetRoot, WorldInstance,
            WorldInstanceSpawner, WorldSerializationPlugin}};
        use std::time::{Duration, Instant};

        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default(), WorldSerializationPlugin, GltfPlugin::default()))
            .init_asset::<Mesh>().init_asset::<Image>().init_asset::<StandardMaterial>()
            .init_asset::<AnimationClip>().init_asset::<bevy::mesh::skinning::SkinnedMeshInverseBindposes>()
            .init_resource::<AuthoringRetirement>()
            .add_systems(Update, crate::authoring::poll_authoring_retirement);
        app.finish();
        app.cleanup();
        // 命名且为默认场景的 Scene0 同时被 Gltf 内部多个字段持有，不能猜强引用数量。
        let bytes = glb(json!({"asset":{"version":"2.0"}, "scene":0, "scenes":[{"name":"main", "nodes":[]}]}));
        let asset = MeshCandidateAsset::register(app.world().resource::<EmbeddedAssetRegistry>(),
            app.world().resource::<AssetServer>(), bytes);
        let retained = asset.clone();
        let gltf_id = asset.gltf().unwrap().id();
        let gltf_path = asset.gltf().unwrap().path().unwrap().clone();
        let registry_path = asset.path().as_ref().clone();
        let deadline = Instant::now() + Duration::from_secs(10);
        let frozen = loop {
            if let Some(frozen) = FrozenSceneCandidate::ready(&asset, app.world()).unwrap() { break frozen; }
            app.update();
            assert!(Instant::now() < deadline, "冻结 GLB 和 Scene0 真实加载超时");
            std::thread::yield_now();
        };
        drop(asset);
        let scene_id = frozen.scene().id();
        let scene_path = frozen.scene().path().unwrap().clone();
        let plan = frozen.scene().clone(); // 正式分帧计划在请求根之前已持有完整 Scene0。
        let root = app.world_mut().spawn(WorldAssetRoot(plan.clone())).id();
        while !app.world().get::<WorldInstance>(root).is_some_and(|instance|
            app.world().resource::<WorldInstanceSpawner>().instance_is_ready(**instance)) {
            app.update();
            assert!(Instant::now() < deadline, "真实 World 实例未就绪");
            std::thread::yield_now();
        }
        let mut retired = Some(app.world_mut().resource_scope(|_, mut retirement: Mut<AuthoringRetirement>|
            frozen.retire(&mut retirement)));
        let poll = |app: &mut App, value: RetiredSceneCandidate| {
            app.world_mut().resource_scope(|world, mut retirement: Mut<AuthoringRetirement>|
                value.poll(world.resource::<AssetServer>(), world.resource::<EmbeddedAssetRegistry>(), &mut retirement))
        };
        app.update();
        retired = poll(&mut app, retired.take().unwrap());
        assert!(retired.is_some(), "共享候选、计划和活动实例仍持有时不能删除来源");
        assert!(app.world_mut().despawn(root));
        retired = poll(&mut app, retired.take().unwrap());
        assert!(retired.is_some(), "即使实例已退出，尚待生成的正式计划仍应保活来源");
        drop(plan);
        let released = retained.retire(app.world().resource::<EmbeddedAssetRegistry>());
        app.world_mut().resource_mut::<AuthoringRetirement>().push(released);
        while app.world().resource::<AssetServer>().is_managed(gltf_id)
            || app.world().resource::<AssetServer>().is_managed(scene_id) {
            app.update();
            assert!(Instant::now() < deadline, "旧计划与实例退出后资产句柄仍未释放");
            std::thread::yield_now();
        }

        // 旧 AssetId 已释放后重新按同一私有路径请求，新的在途句柄同样必须挡住回收。
        let later: Handle<Gltf> = app.world().resource::<AssetServer>().load(gltf_path);
        assert_ne!(later.id(), gltf_id, "旧 AssetId 完整回收后必须覆盖新一代加载");
        retired = poll(&mut app, retired.take().unwrap());
        assert!(retired.is_some(), "同路径的新加载不能被旧代回收截断");
        while !app.world().resource::<AssetServer>().is_loaded_with_dependencies(later.id()) {
            app.update();
            assert!(Instant::now() < deadline, "保留来源后重新加载仍失败");
            std::thread::yield_now();
        }
        let later_scene: Handle<WorldAsset> = app.world().resource::<AssetServer>().load(scene_path);
        let later_root = app.world_mut().spawn(WorldAssetRoot(later_scene.clone())).id();
        while !app.world().get::<WorldInstance>(later_root).is_some_and(|instance|
            app.world().resource::<WorldInstanceSpawner>().instance_is_ready(**instance)) {
            app.update();
            assert!(Instant::now() < deadline, "重新加载的真实 World 实例未就绪");
            std::thread::yield_now();
        }
        drop((later, later_scene));
        retired = poll(&mut app, retired.take().unwrap());
        assert!(retired.is_some(), "新实例仍在使用同一来源");
        assert!(app.world_mut().despawn(later_root));
        while let Some(value) = retired.take() {
            app.update();
            retired = poll(&mut app, value);
            assert!(Instant::now() < deadline, "全部来源退出后 registry 未能回收");
            std::thread::yield_now();
        }
        assert!(app.world().resource::<EmbeddedAssetRegistry>().remove_asset(&registry_path).is_none());
    }
}

/// 同一资源可由多个实例持有；调用方须用草稿、节点和实例票据验证后再采用。
#[derive(Clone)]
pub(crate) enum MeshCandidateAsset {
    /// 只有整根恢复才需要真实 GLB、Scene0 与外链。
    File { gltf: Handle<Gltf>, path: Arc<PathBuf> },
    Node(Arc<NodeAsset>),
}

pub(crate) struct NodeAsset {
    node: usize,
    pending: std::vec::IntoIter<Mesh>,
    handles: Vec<Handle<Mesh>>,
}

/// 一份候选完整场景可能被正式计划和多个实例继续引用，必须同原候选路径一起管理。
pub(crate) struct FrozenSceneCandidate {
    asset: MeshCandidateAsset,
    scene: Handle<WorldAsset>,
}

/// 仅保留资产身份与路径；不再以自身强句柄阻止 Bevy 判断计划和实例是否真正退出。
pub(crate) struct RetiredSceneCandidate {
    gltf: bevy::asset::AssetId<Gltf>,
    scene: bevy::asset::AssetId<WorldAsset>,
    gltf_path: bevy::asset::AssetPath<'static>,
    scene_path: bevy::asset::AssetPath<'static>,
    path: Arc<PathBuf>,
}

impl FrozenSceneCandidate {
    pub(crate) fn ready(asset: &MeshCandidateAsset, world: &World) -> Result<Option<Self>, String> {
        Ok(asset.scene(world)?.map(|scene| Self { asset: asset.clone(), scene }))
    }

    pub(crate) fn scene(&self) -> &Handle<WorldAsset> { &self.scene }

    pub(crate) fn same_source(&self, other: &Self) -> bool {
        Arc::ptr_eq(self.asset.path(), other.asset.path()) && self.scene.id() == other.scene.id()
    }

    /// 同一候选重复提交时已有来源持有者保活路径，不需要新增一条等待退休记录。
    pub(crate) fn release_duplicate(self, registry: &EmbeddedAssetRegistry, retirement: &mut AuthoringRetirement) {
        debug_assert!(Arc::strong_count(self.asset.path()) > 1);
        retirement.push((self.scene, self.asset.retire(registry)));
    }
}

impl FrozenSceneCandidate {
    pub(crate) fn retire(self, retirement: &mut AuthoringRetirement) -> RetiredSceneCandidate {
        let Self { asset: MeshCandidateAsset::File { gltf, path }, scene } = self
            else { unreachable!("冻结场景只能从完整来源创建") };
        let result = RetiredSceneCandidate { gltf: gltf.id(), scene: scene.id(), path,
            gltf_path: gltf.path().expect("冻结 GLB 候选必须有来源路径").clone(),
            scene_path: scene.path().expect("冻结场景候选必须有来源路径").clone() };
        retirement.push((gltf, scene)); // 大资产的最后强引用交给已有后台析构槽。
        result
    }
}

impl RetiredSceneCandidate {
    /// 正式计划和根可能晚于作者文档退出；只能在资产服务器确认两种句柄都不再存活后移除来源。
    pub(crate) fn poll(self, server: &AssetServer, registry: &EmbeddedAssetRegistry,
        retirement: &mut AuthoringRetirement) -> Option<Self> {
        if Arc::strong_count(&self.path) != 1 || server.get_id_handle(self.gltf).is_some()
            || server.get_id_handle(self.scene).is_some()
            // 路径可能在旧句柄退出后重新加载并分配新 AssetId；在途计划也必须继续保活字节。
            || server.get_handle::<Gltf>(self.gltf_path.clone()).is_some()
            || server.get_handle::<WorldAsset>(self.scene_path.clone()).is_some() {
            return Some(self);
        }
        retirement.push(registry.remove_asset(self.path.as_ref()));
        None
    }
}

impl MeshCandidateAsset {
    fn path(&self) -> &Arc<PathBuf> {
        let Self::File { path, .. } = self else { panic!("节点没有临时文件") };
        path
    }

    pub(crate) fn gltf(&self) -> Option<&Handle<Gltf>> {
        match self { Self::File { gltf, .. } => Some(gltf), Self::Node(_) => None }
    }

    pub(crate) fn from_handles(node: usize, handles: Vec<Handle<Mesh>>) -> Self {
        Self::Node(Arc::new(NodeAsset { node, pending: Vec::new().into_iter(), handles }))
    }

    /// 后台已完成属性构建与容量分配。登记期间不共享半成品，整组就绪后才能交给实例。
    pub(crate) fn upload_step(&mut self, world: &mut World) -> Result<bool, String> {
        let Self::Node(node) = self else { return Ok(true); };
        if node.pending.len() == 0 { return Ok(true); }
        let node = Arc::get_mut(node).ok_or("未完成的网格候选已被共享")?;
        let mut assets = world.resource_mut::<Assets<Mesh>>();
        for mesh in node.pending.by_ref().take(super::BUDGET) {
            node.handles.push(assets.add(mesh));
        }
        Ok(node.pending.len() == 0)
    }

    #[cfg(test)]
    pub(super) fn test_asset() -> Self {
        // 夹具也须使用合法文件名，退休时 Bevy 的内存目录会检查路径末尾。
        Self::File { gltf: Handle::default(), path: Arc::new(PathBuf::from("feathrise/glb-surface/test/model.glb")) }
    }

    pub(crate) fn register(registry: &EmbeddedAssetRegistry, server: &AssetServer, bytes: Vec<u8>) -> Self {
        let serial = NEXT_CANDIDATE.fetch_add(1, Ordering::Relaxed);
        let path = PathBuf::from(format!("feathrise/glb-surface/{serial}/model.glb"));
        let uri = format!("embedded://feathrise/glb-surface/{serial}/model.glb");
        registry.insert_asset(path.clone(), &path, bytes);
        Self::File { gltf: server.load(uri), path: Arc::new(path) }
    }

    /// 场景根与网格候选必须读取同一份已冻结来源，不能重新按磁盘路径加载。
    pub(crate) fn scene(&self, world: &World) -> Result<Option<Handle<WorldAsset>>, String> {
        let source = self.gltf().ok_or("节点网格不含完整场景")?;
        super::subassets::scene0(world.resource::<AssetServer>(), world.resource::<Assets<Gltf>>(), source)
    }

    /// 根资源就绪前返回 None；不存在的节点或图元返回明确错误。
    pub(crate) fn primitive(&self, world: &World, node: usize, primitive: usize)
        -> Result<Option<(usize, Handle<Mesh>)>, String> {
        let gltf = match self {
            Self::Node(asset) => {
                if node != asset.node { return Err("候选不属于当前节点".into()); }
                if asset.pending.len() != 0 { return Ok(None); }
                let handle = asset.handles.get(primitive).ok_or("候选缺少原图元")?;
                if !world.resource::<Assets<Mesh>>().contains(handle) { return Err("候选网格已移除".into()); }
                return Ok(Some((asset.handles.len(), handle.clone())));
            }
            Self::File { gltf, .. } => gltf,
        };
        if !super::subassets::asset_ready(world.resource::<AssetServer>(), gltf.id().untyped(), "网格候选")? {
            return Ok(None);
        }
        let node_handle = world.resource::<Assets<Gltf>>().get(gltf)
            .and_then(|gltf| gltf.nodes.get(node)).cloned().ok_or("候选缺少原节点")?;
        let mesh_handle = world.resource::<Assets<GltfNode>>().get(&node_handle)
            .and_then(|node| node.mesh.clone()).ok_or("候选节点缺少网格")?;
        let meshes = world.resource::<Assets<GltfMesh>>();
        let mesh = meshes.get(&mesh_handle).ok_or("候选网格尚未就绪")?;
        let item = mesh.primitives.get(primitive).ok_or("候选缺少原图元")?;
        if item.index != primitive { return Err("候选图元身份不一致".into()); }
        Ok(Some((mesh.primitives.len(), item.mesh.clone())))
    }

    /// 注册的原字节和强句柄一起交给后台释放，避免大资源在输入帧同步析构。
    pub(crate) fn retire(self, registry: &EmbeddedAssetRegistry) -> RetiredMeshCandidate {
        // 同一候选可能同时被正式画面和外部接管的临时组持有；最后一位持有者退休时才撤销来源。
        match self {
            Self::Node(asset) => RetiredMeshCandidate { _node: Some(asset), _gltf: None, _data: None },
            Self::File { gltf, path } => {
                let data = (Arc::strong_count(&path) == 1).then(|| registry.remove_asset(path.as_ref())).flatten();
                RetiredMeshCandidate { _node: None, _gltf: Some(gltf), _data: data }
            }
        }
    }
}

pub(crate) struct RetiredMeshCandidate {
    _node: Option<Arc<NodeAsset>>,
    _gltf: Option<Handle<Gltf>>,
    _data: Option<Data>,
}
