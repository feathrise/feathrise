//! 共用的节点图元候选资源：冻结字节在后台准备，原材质和实例姿态由调用方保留。

use std::{path::PathBuf, sync::{Arc, atomic::{AtomicBool, AtomicU64, Ordering}}};

use bevy::{
    asset::io::{embedded::EmbeddedAssetRegistry, memory::Data},
    camera::primitives::Aabb,
    gltf::{Gltf, GltfAssetLabel, GltfMesh, GltfNode},
    prelude::*,
    world_serialization::WorldAsset,
};

use super::{draft_projection, primitive_copy};
use crate::authoring::AuthoringRetirement;
use feathrise_editor_animation_model::data::GlbStructure;

static NEXT_CANDIDATE: AtomicU64 = AtomicU64::new(1);

/// 所有遍历顶点和编码都由后台调用；不会修改作者文档或原贴图。
pub(crate) struct PreparedMeshAsset {
    pub bytes: Vec<u8>,
    pub bounds: Vec<Aabb>,
}

pub(crate) fn prepare(bytes: Vec<u8>, node: usize, unskinned: bool) -> Result<PreparedMeshAsset, String> {
    prepare_inner(bytes, node, unskinned, None)
}

pub(crate) fn prepare_cancellable(bytes: Vec<u8>, node: usize, unskinned: bool,
    cancel: &AtomicBool) -> Result<PreparedMeshAsset, String> {
    prepare_inner(bytes, node, unskinned, Some(cancel))
}

fn prepare_inner(bytes: Vec<u8>, node: usize, unskinned: bool,
    cancel: Option<&AtomicBool>) -> Result<PreparedMeshAsset, String> {
    let check = || if cancel.is_some_and(|cancel| cancel.load(Ordering::Acquire)) {
        Err("网格候选已取消".to_owned())
    } else { Ok(()) };
    check()?;
    // 仅接受调用方已经按同一快照冻结的资源，不能把遗漏的外链替换成占位图。
    let bytes = draft_projection::check_self_contained(bytes)?;
    check()?;
    let mut glb = GlbStructure::from_bytes(&bytes)?;
    check()?;
    if unskinned { glb.prepare_unskinned_preview(node)?; }
    let bytes = if unskinned { glb.encode()? } else { bytes };
    check()?;
    // 包围盒与候选使用同一份结构，包含静置预览对网格的调整，避免再次解析整个 GLB。
    let bounds = primitive_copy::bounds_from_structure(&glb, node, cancel)?;
    check()?;
    Ok(PreparedMeshAsset { bytes, bounds })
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
            let error = prepare(glb(value), 0, false).err().expect("未冻结的外链必须被拒绝");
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
        let path = asset.gltf.path().unwrap().path().to_path_buf();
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
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Gltf>().init_asset::<WorldAsset>();
        let world = app.world();
        let registry = world.resource::<EmbeddedAssetRegistry>();
        let asset = MeshCandidateAsset::register(registry, world.resource::<AssetServer>(), b"shared".to_vec());
        let scene = asset.scene(world.resource::<AssetServer>()).unwrap();
        let source = asset.gltf.path().unwrap();
        let target = scene.path().unwrap();
        assert_eq!(target.source(), source.source());
        assert_eq!(target.path(), source.path());
        assert_eq!(target.label(), Some("Scene0"));
        drop(asset.retire(registry));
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
        let gltf_id = asset.gltf.id();
        let gltf_path = asset.gltf.path().unwrap().clone();
        let registry_path = asset.path.as_ref().clone();
        let frozen = FrozenSceneCandidate::new(asset, app.world().resource::<AssetServer>()).unwrap();
        let scene_id = frozen.scene().id();
        let scene_path = frozen.scene().path().unwrap().clone();
        let plan = frozen.scene().clone(); // 正式分帧计划在请求根之前已持有完整 Scene0。
        let deadline = Instant::now() + Duration::from_secs(10);
        while !app.world().resource::<AssetServer>().is_loaded_with_dependencies(gltf_id)
            || !app.world().resource::<AssetServer>().is_loaded_with_dependencies(scene_id) {
            app.update();
            assert!(Instant::now() < deadline, "冻结 GLB 和 Scene0 真实加载超时");
            std::thread::yield_now();
        }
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
pub(crate) struct MeshCandidateAsset {
    pub gltf: Handle<Gltf>,
    path: Arc<PathBuf>,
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

// 目前仅生命周期测试在此构造并重复发布冻结来源，正式关闭流程仍须回收已持有的候选。
#[cfg(test)]
impl FrozenSceneCandidate {
    pub(crate) fn new(asset: MeshCandidateAsset, server: &AssetServer) -> Result<Self, &'static str> {
        let scene = asset.scene(server)?; // 来源表、正式计划和实例始终从同一候选加载 Scene0。
        Ok(Self { asset, scene })
    }

    pub(crate) fn scene(&self) -> &Handle<WorldAsset> { &self.scene }

    pub(crate) fn same_source(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.asset.path, &other.asset.path) && self.scene.id() == other.scene.id()
    }

    /// 同一候选重复提交时已有来源持有者保活路径，不需要新增一条等待退休记录。
    pub(crate) fn release_duplicate(self, registry: &EmbeddedAssetRegistry, retirement: &mut AuthoringRetirement) {
        debug_assert!(Arc::strong_count(&self.asset.path) > 1);
        retirement.push((self.scene, self.asset.retire(registry)));
    }
}

impl FrozenSceneCandidate {
    pub(crate) fn retire(self, retirement: &mut AuthoringRetirement) -> RetiredSceneCandidate {
        let Self { asset: MeshCandidateAsset { gltf, path }, scene } = self;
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
    #[cfg(test)]
    pub(super) fn test_asset() -> Self {
        // 夹具也须使用合法文件名，退休时 Bevy 的内存目录会检查路径末尾。
        Self { gltf: Handle::default(), path: Arc::new(PathBuf::from("feathrise/glb-surface/test/model.glb")) }
    }

    pub(crate) fn register(registry: &EmbeddedAssetRegistry, server: &AssetServer, bytes: Vec<u8>) -> Self {
        let serial = NEXT_CANDIDATE.fetch_add(1, Ordering::Relaxed);
        let path = PathBuf::from(format!("feathrise/glb-surface/{serial}/model.glb"));
        let uri = format!("embedded://feathrise/glb-surface/{serial}/model.glb");
        registry.insert_asset(path.clone(), &path, bytes);
        Self { gltf: server.load(uri), path: Arc::new(path) }
    }

    /// 场景根与网格候选必须读取同一份已冻结来源，不能重新按磁盘路径加载。
    pub(crate) fn scene(&self, server: &AssetServer) -> Result<Handle<WorldAsset>, &'static str> {
        let source = self.gltf.path().ok_or("网格候选缺少可加载来源")?.without_label().into_owned();
        Ok(server.load(GltfAssetLabel::Scene(0).from_asset(source)))
    }

    /// 根资源就绪前返回 None；不存在的节点或图元返回明确错误。
    pub(crate) fn primitive(&self, world: &World, node: usize, primitive: usize)
        -> Result<Option<(usize, Handle<Mesh>)>, String> {
        if !super::subassets::asset_ready(world.resource::<AssetServer>(), self.gltf.id().untyped(), "网格候选")? {
            return Ok(None);
        }
        let node_handle = world.resource::<Assets<Gltf>>().get(&self.gltf)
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
        let data = (Arc::strong_count(&self.path) == 1).then(|| registry.remove_asset(self.path.as_ref())).flatten();
        let Self { gltf, path } = self;
        // 小的共享票据立即释放；大资源句柄和已移除字节仍交给后台析构。
        drop(path);
        RetiredMeshCandidate { _gltf: gltf, _data: data }
    }
}

pub(crate) struct RetiredMeshCandidate {
    _gltf: Handle<Gltf>,
    _data: Option<Data>,
}
