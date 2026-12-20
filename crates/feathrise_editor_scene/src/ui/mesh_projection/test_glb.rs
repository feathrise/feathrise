//! 表面生命周期测试共用真实 GLB 加载夹具，保持资产监听最初为空闲状态。

use super::{candidate_asset::MeshCandidateAsset, mesh_asset_versions};
use crate::authoring::AuthoringRetirement;
use bevy::{
    asset::{AssetApp, AssetPlugin, io::embedded::EmbeddedAssetRegistry},
    gltf::GltfPlugin,
    mesh::{MeshPlugin, skinning::SkinnedMeshInverseBindposes},
    prelude::*,
    world_serialization::WorldAsset,
};
use feathrise_editor_animation_model::data::AnimationDocument;
use std::{sync::Arc, time::{Duration, Instant}};

pub(in crate::ui) fn document() -> Arc<AnimationDocument> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../feathrise_editor_animation/tests/fixtures/animation_preview/skinned_rig.glb");
    Arc::new(AnimationDocument::load(&path).unwrap())
}

pub(in crate::ui) fn glb(value: serde_json::Value) -> Vec<u8> {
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

pub(in crate::ui) fn loaded() -> (App, MeshCandidateAsset, Handle<Mesh>) {
    loaded_at(None)
}

pub(in crate::ui) fn loaded_at(root: Option<&std::path::Path>) -> (App, MeshCandidateAsset, Handle<Mesh>) {
    loaded_impl(root, false)
}

/// 在同一真实 GLB 加载夹具上启用 Bevy 的 Scene0 实例化；不手工伪造节点或根。
pub(in crate::ui) fn loaded_world_at(root: &std::path::Path) -> (App, MeshCandidateAsset, Handle<Mesh>) {
    loaded_impl(Some(root), true)
}

/// 只测文档解码的夹具也使用正式插件的函数表，无需加载渲染资源。
pub(crate) fn geometry_operations() -> feathrise_editor_glb_model::geometry::GeometryOperations {
    let mut app = App::new();
    app.add_plugins(feathrise_editor_glb::GlbEditorPlugin);
    *app.world().resource()
}

/// 文档交互和表面生命周期测试共用真实的 glTF 加载、依赖解析和资产事件。
pub(crate) fn install_model_assets(app: &mut App, world_instance: bool) {
    app.add_plugins((MeshPlugin, GltfPlugin::default(), feathrise_editor_glb::GlbEditorPlugin));
    if world_instance {
        // 与真实编辑器一致地注册 Mesh3d 的显示组件和可见性调度。
        app.add_plugins((bevy::world_serialization::WorldSerializationPlugin, bevy::transform::TransformPlugin,
            bevy::camera::visibility::VisibilityPlugin));
        feathrise_scene_content::gltf_source::install_gltf_source_identity(app);
        crate::ui::mesh_projection::instance_scan::install_instance_origins(app);
        mesh_asset_versions::install_world_assets(app);
        mesh_asset_versions::install_gltf_assets(app);
    } else { app.init_asset::<WorldAsset>(); }
    app.init_asset::<Image>().init_asset::<StandardMaterial>()
        .init_asset::<AnimationClip>().init_asset::<SkinnedMeshInverseBindposes>()
        .init_asset::<bevy::shader::Shader>().register_asset_loader(bevy::shader::ShaderLoader)
        .init_asset::<bevy::light::atmosphere::ScatteringMedium>()
        .init_resource::<AuthoringRetirement>()
        .add_plugins(bevy::pbr::PbrPlugin { add_default_deferred_lighting_plugin: false, ..default() });
    mesh_asset_versions::install(app);
    super::group_watch::install(app);
}

fn loaded_impl(root: Option<&std::path::Path>, world_instance: bool) -> (App, MeshCandidateAsset, Handle<Mesh>) {
    let mut app = App::new();
    let asset_plugin = root.map_or_else(AssetPlugin::default, |path| AssetPlugin {
        file_path: path.to_string_lossy().into_owned(), ..default()
    });
    app.add_plugins((MinimalPlugins, asset_plugin));
    install_model_assets(&mut app, world_instance);
    app.finish();
    app.cleanup();
    let asset = MeshCandidateAsset::register(app.world().resource::<EmbeddedAssetRegistry>(),
        app.world().resource::<AssetServer>(),
        feathrise_editor_animation_model::data::tests::skin_partition_fixture::original());
    let deadline = Instant::now() + Duration::from_secs(20);
    let mesh = loop {
        app.update();
        match asset.primitive(app.world(), 0, 0).unwrap() {
            Some((1, mesh)) if app.world().resource::<Assets<Mesh>>().contains(mesh.id()) => break mesh,
            Some(_) | None => {}
        }
        assert!(Instant::now() < deadline, "真实 GLB 图元未完成加载");
        std::thread::yield_now();
    };
    (app, asset, mesh)
}
