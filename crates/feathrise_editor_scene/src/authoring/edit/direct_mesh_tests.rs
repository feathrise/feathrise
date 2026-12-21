//! 通过真实 GLTF 资源、直接网格构建器和驻留快照检验待发布与已发布的来源寿命。

use super::*;
use bevy::{asset::AssetPlugin, ecs::system::RunSystemOnce, gltf::Gltf};
use feathrise_scene_core::residency::{restore_resident_resources, take_resident_resources};
use std::time::{Duration, Instant};

fn host() -> App {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default()));
    feathrise_editor_mesh_projection::test_glb::install_model_assets(&mut app, false);
    app.init_resource::<EditorAuthoringSession>().init_resource::<SceneEditorState>();
    install_direct_mesh_previews(&mut app);
    app.finish();
    app.cleanup();
    app
}

fn glb_bytes() -> Result<Vec<u8>, String> {
    crate::authoring::glb::build_white_terrain_glb(&[0; 9], [3, 3], [-1., -1.], [1., 1.], 0., 8.)
}

fn direct_app() -> (App, Entity) {
    let mut app = host();
    let draft = crate::authoring::test_heightfield_draft(Arc::new(vec![0; 121]));
    let scene = draft.scene_id.clone();
    let record: ScenePlacementRecord = serde_json::from_value(serde_json::json!({
        "id":"mesh", "asset_path":"direct.glb",
        "asset_target":{"kind":"primitive", "mesh":0, "primitive":0, "material":0},
        "translation":[0,0,0], "yaw_degrees":0, "scale":[1,1,1]
    })).unwrap();
    let root = app.world_mut().run_system_once(move |mut commands: Commands, assets: Res<AssetServer>| {
        spawn_placement_preview(&mut commands, &assets, &scene, &record)
    }).unwrap();
    let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
    session.draft = Some(draft);
    session.placement_previews.insert("mesh".to_owned(), root);
    // 只替换编码任务的输入，后续注册、子资产请求、加载、发布均走正式系统及 SDK。
    app.world_mut().get_mut::<DirectMeshPreview>(root).unwrap().source =
        Some(AsyncComputeTaskPool::get().spawn(async { glb_bytes() }));
    (app, root)
}

fn wait_for_publish(app: &mut App, root: Entity) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        app.update();
        let world = app.world();
        if world.get::<DirectMeshPreviewPending>(root).is_none() { break; }
        assert!(world.get::<DirectMeshPreview>(root).is_some(), "{}", world.resource::<SceneEditorState>().status);
        assert!(world.resource::<DirectMeshPreviewQueue>().0.contains(&root), "等待中的预览从轮询队列消失");
        assert!(Instant::now() < deadline, "直挂预览未发布");
        std::thread::yield_now();
    }
    let child = *app.world().get::<Children>(root).unwrap().last().unwrap();
    assert!(app.world().get::<Mesh3d>(child).is_some());
}

#[test]
fn failed_direct_mesh_cannot_hold_a_committed_gesture() {
    let (mut app, root) = direct_app();
    let preview = &mut *app.world_mut().get_mut::<DirectMeshPreview>(root).unwrap();
    preview.source = Some(AsyncComputeTaskPool::get().spawn(async { Err("测试来源加载失败".into()) }));
    assert_eq!(DirectMeshPreviewPending::current_group(app.world(), root), Some(root));
    let deadline = Instant::now() + Duration::from_secs(5);
    while app.world().get::<DirectMeshPreview>(root).is_some() {
        assert!(Instant::now() < deadline);
        app.update();
        std::thread::yield_now();
    }
    assert!(app.world().resource::<SceneEditorState>().status.contains("测试来源加载失败"));
    assert!(app.world().get::<DirectMeshPreviewPending>(root).is_some(), "失败不能遮蔽原件");
    assert_eq!(DirectMeshPreviewPending::current_group(app.world(), root), None);
}

#[test]
fn parked_direct_mesh_resumes_after_another_active_scene() {
    for snapshot in [false, true] {
        let (mut app, root) = direct_app();
        let session = app.world_mut().remove_resource::<EditorAuthoringSession>().unwrap();
        // 同时覆盖单独停用和完整驻留快照。另一场景活动期间不得丢弃原队列。
        let mut parked = snapshot.then(|| take_resident_resources(app.world_mut()));
        assert_eq!(app.world().resource::<DirectMeshPreviewQueue>().0.contains(&root), !snapshot);
        let mut another = EditorAuthoringSession::default();
        let mut draft = crate::authoring::test_heightfield_draft(Arc::new(vec![0; 121]));
        draft.scene_id = SceneId::parse("MAP-direct-other").unwrap();
        another.draft = Some(draft);
        app.insert_resource(another);
        app.world_mut().entity_mut(root).insert((Visibility::Hidden, Disabled));
        app.update();
        if let Some(snapshot) = &mut parked { restore_resident_resources(app.world_mut(), snapshot); }
        app.insert_resource(session);
        app.world_mut().entity_mut(root).remove::<Disabled>().insert(Visibility::Inherited);
        wait_for_publish(&mut app, root);
    }
}

#[test]
fn direct_surface_releases_registration_when_retired_loading_or_published() {
    for published in [false, true] {
        let (mut app, root) = direct_app();
        if published { wait_for_publish(&mut app, root); }
        let deadline = Instant::now() + Duration::from_secs(10);
        let path = loop {
            let world = app.world();
            let asset = if published { world.get::<DirectSurfaceAsset>(root).unwrap().0.as_ref() }
                else { world.get::<DirectMeshPreview>(root).unwrap().loading.as_ref() };
            if let Some(asset) = asset { break asset.gltf().unwrap().path().unwrap().path().to_path_buf(); }
            assert!(Instant::now() < deadline);
            app.update();
        };
        let world = app.world_mut();
        world.entity_mut(root).insert(Disabled);
        world.despawn(root);
        assert!(world.resource::<EmbeddedAssetRegistry>().remove_asset(&path).is_none(),
            "直挂根已销毁，内嵌来源仍在，published={published}");
    }
}

#[test]
fn direct_mesh_first_load_does_not_reload_the_root_for_each_label() {
    for direct in [false, true] {
        let (mut app, root) = if direct {
            let (app, root) = direct_app();
            (app, Some(root))
        } else { (host(), None) };
        let mut roots = app.world().resource::<Messages<AssetEvent<Gltf>>>().get_cursor_current();
        let control = root.is_none().then(|| MeshCandidateAsset::register(app.world().resource::<EmbeddedAssetRegistry>(),
            app.world().resource::<AssetServer>(), glb_bytes().unwrap()));
        let mut observed = (0, 0);
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut published = None;
        loop {
            app.update();
            let world = app.world();
            let id = control.as_ref().or_else(|| {
                let owner = root?;
                world.get::<DirectMeshPreview>(owner).and_then(|preview| preview.loading.as_ref())
                    .or_else(|| world.get::<DirectSurfaceAsset>(owner)?.0.as_ref())
            }).and_then(MeshCandidateAsset::gltf).map(Handle::id);
            for event in roots.read(world.resource::<Messages<AssetEvent<Gltf>>>()) {
                match event {
                    AssetEvent::Added { id: found } if Some(*found) == id => observed.0 += 1,
                    AssetEvent::Modified { id: found } if Some(*found) == id => observed.1 += 1,
                    _ => {}
                }
            }
            if observed.0 > 0 && id.is_some_and(|id| world.resource::<AssetServer>().is_loaded_with_dependencies(id))
                && root.is_none_or(|owner| world.get::<DirectMeshPreviewPending>(owner).is_none()) {
                let first = published.get_or_insert_with(Instant::now);
                if first.elapsed() > Duration::from_millis(100) { break; }
            }
            assert!(Instant::now() < deadline, "加载未完成，事件={observed:?}，{}", world.resource::<SceneEditorState>().status);
            std::thread::yield_now();
        }
        if let Some(root) = root { wait_for_publish(&mut app, root); }
        assert_eq!(observed, (1, 0), "新登记的根应只产生一次 Added，direct={direct}");
    }
}
