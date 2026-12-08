//! 共用的节点图元候选资源：冻结字节在后台准备，原材质和实例姿态由调用方保留。

use std::{path::PathBuf, sync::{Arc, atomic::{AtomicU64, Ordering}}};

use bevy::{
    asset::io::{embedded::EmbeddedAssetRegistry, memory::Data},
    camera::primitives::Aabb,
    gltf::{Gltf, GltfMesh, GltfNode},
    prelude::*,
};

use super::{draft_projection, primitive_copy};
use feathrise_editor_animation_model::data::GlbStructure;

static NEXT_CANDIDATE: AtomicU64 = AtomicU64::new(1);

/// 所有遍历顶点和编码都由后台调用；不会修改作者文档或原贴图。
pub(crate) struct PreparedMeshAsset {
    pub bytes: Vec<u8>,
    pub bounds: Vec<Aabb>,
}

pub(crate) fn prepare(bytes: Vec<u8>, node: usize, unskinned: bool) -> Result<PreparedMeshAsset, String> {
    // 仅接受调用方已经按同一快照冻结的资源，不能把遗漏的外链替换成占位图。
    let bytes = draft_projection::check_self_contained(bytes)?;
    let mut glb = GlbStructure::from_bytes(&bytes)?;
    if unskinned { glb.prepare_unskinned_preview(node)?; }
    let bytes = if unskinned { glb.encode()? } else { bytes };
    let bounds = primitive_copy::bounds_from_bytes(&bytes, node)?;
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
}

/// 同一资源可由多个实例持有；调用方须用草稿、节点和实例票据验证后再采用。
#[derive(Clone)]
pub(crate) struct MeshCandidateAsset {
    pub gltf: Handle<Gltf>,
    path: Arc<PathBuf>,
}

impl MeshCandidateAsset {
    #[cfg(test)]
    pub(super) fn test_asset() -> Self {
        Self { gltf: Handle::default(), path: Arc::new(PathBuf::new()) }
    }

    pub(crate) fn register(registry: &EmbeddedAssetRegistry, server: &AssetServer, bytes: Vec<u8>) -> Self {
        let serial = NEXT_CANDIDATE.fetch_add(1, Ordering::Relaxed);
        let path = PathBuf::from(format!("feathrise/glb-surface/{serial}/model.glb"));
        let uri = format!("embedded://feathrise/glb-surface/{serial}/model.glb");
        registry.insert_asset(path.clone(), &path, bytes);
        Self { gltf: server.load(uri), path: Arc::new(path) }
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
