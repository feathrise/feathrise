//! 验证检查任务、缓存换代、场景隔离、超时与退役预算。

use super::{components::*, constants::*, demand::*, fixtures::*, io::inspect_page, jobs::*, resources::*, types::*};
use bevy::{camera::visibility::RenderLayers, prelude::*};
use feathrise_editor_thumbnails_model::{ThumbnailCache, ThumbnailWindow};
use feathrise_scene_content::SceneAssetKind;
use std::sync::Arc;

#[test]
fn published_model_invalidates_same_stamp_and_late_inspection() {
    let mut world = World::new();
    let path = "gltf/test.glb".to_owned();
    let mut cache = ThumbnailCache::default();
    for key in [&path[..], "other.glb"] {
        cache.insert(key.into(), CacheEntry {
            source: Ok(source(1)), result: ThumbnailResult::Ready(Handle::default()), used: 1,
        });
    }
    world.insert_resource(current_state());
    world.insert_resource(cache);
    world.add_observer(source_changed);
    world.trigger(feathrise_editor_thumbnails_model::ThumbnailSourceChanged(path.clone()));
    let mut state = world.remove_resource::<ThumbnailState>().unwrap();
    let mut cache = world.remove_resource::<ThumbnailCache>().unwrap();
    let inspect = |epoch| InspectionResult { epoch, sources: vec![(path.clone(), Ok(source(1)))] };
    adopt_inspection(&mut state, &mut cache, inspect(2));
    assert!(!cache.contains_key(&path));
    assert!(matches!(cache["other.glb"].result, ThumbnailResult::Ready(_)));
    let epoch = state.epoch;
    adopt_inspection(&mut state, &mut cache, inspect(epoch));
    assert!(matches!(cache[&path].result, ThumbnailResult::Queued));
    assert!(state.reload_paths.contains(&path));
    assert!(!state.job_current(&cache, &job(None)));
}

#[test]
fn late_or_closed_page_does_not_adopt_inspection() {
    let mut state = current_state();
    let mut cache = ThumbnailCache::default();
    adopt_inspection(
        &mut state,
        &mut cache,
        InspectionResult {
            epoch: 1,
            sources: vec![("gltf/test.glb".into(), Ok(source(1)))],
        },
    );
    assert!(cache.is_empty());
    state.identity = None;
    adopt_inspection(
        &mut state,
        &mut cache,
        InspectionResult {
            epoch: 2,
            sources: vec![("gltf/test.glb".into(), Ok(source(1)))],
        },
    );
    assert!(cache.is_empty());
}

#[test]
fn cache_reuses_same_source_and_invalidates_changed_source_or_failure() {
    let mut state = current_state();
    let mut cache = ThumbnailCache::default();
    cache.insert(
        "gltf/test.glb".into(),
        CacheEntry {
            source: Ok(source(1)),
            result: ThumbnailResult::Ready(Handle::default()),
            used: 0,
        },
    );
    adopt_inspection(
        &mut state,
        &mut cache,
        InspectionResult {
            epoch: 2,
            sources: vec![("gltf/test.glb".into(), Ok(source(1)))],
        },
    );
    assert!(matches!(
        cache["gltf/test.glb"].result,
        ThumbnailResult::Ready(_)
    ));
    adopt_inspection(
        &mut state,
        &mut cache,
        InspectionResult {
            epoch: 2,
            sources: vec![("gltf/test.glb".into(), Ok(source(2)))],
        },
    );
    assert!(matches!(
        cache["gltf/test.glb"].result,
        ThumbnailResult::Queued
    ));
    assert!(!state.job_current(&cache, &job(None))); // 旧GPU回执不能确认新源文件。
    adopt_inspection(
        &mut state,
        &mut cache,
        InspectionResult {
            epoch: 2,
            sources: vec![("gltf/test.glb".into(), Err("文件缺失".into()))],
        },
    );
    assert!(matches!(
        cache["gltf/test.glb"].result,
        ThumbnailResult::Failed(_)
    ));
}

#[test]
fn cache_limit_protects_current_page_and_evicts_oldest_other_snapshot() {
    let mut state = current_state();
    let mut cache = ThumbnailCache::default();
    for index in 0..CACHE_CAPACITY {
        let path = if index == 0 {
            "gltf/test.glb".into()
        } else {
            format!("gltf/{index}.glb")
        };
        cache.insert(
            path,
            CacheEntry {
                source: Ok(source(1)),
                result: ThumbnailResult::Ready(Handle::default()),
                used: index as u64,
            },
        );
    }
    state.paths.push("gltf/new.glb".into());
    adopt_inspection(
        &mut state,
        &mut cache,
        InspectionResult {
            epoch: 2,
            sources: vec![("gltf/new.glb".into(), Ok(source(1)))],
        },
    );
    assert_eq!(cache.len(), CACHE_CAPACITY);
    assert!(cache.contains_key("gltf/test.glb"));
    assert!(!cache.contains_key("gltf/1.glb"));
}

#[test]
fn background_stamp_tracks_external_gltf_dependencies_without_reparsing_unchanged_scene() {
    let fixture = Fixture::new();
    fixture.scene();
    let input = InspectionInput {
        explicit_texture: false,
        path: "scene.gltf".into(),
        kind: SceneAssetKind::Scene,
        previous: None,
    };
    let first = inspect_page(fixture.root.clone(), 1, vec![input]);
    let info = first.sources[0].1.as_ref().unwrap();
    assert_eq!(info.dependencies.as_ref(), &["buffer.bin".to_owned()]);
    std::fs::write(fixture.root.join("buffer.bin"), [0u8; 40]).unwrap();
    let next = inspect_page(
        fixture.root.clone(),
        1,
        vec![InspectionInput {
            explicit_texture: false,
            path: "scene.gltf".into(),
            kind: SceneAssetKind::Scene,
            previous: Some(info.clone()),
        }],
    );
    let next = next.sources[0].1.as_ref().unwrap();
    assert_eq!(info.primary, next.primary);
    assert_ne!(info.stamp, next.stamp);
    assert!(Arc::ptr_eq(&info.dependencies, &next.dependencies));
}

#[test]
fn background_header_rejects_cube_before_decoding_pixels() {
    let fixture = Fixture::new();
    let mut header = [0u8; 48];
    header[..12].copy_from_slice(b"\xABKTX 20\xBB\r\n\x1A\n");
    header[20..24].copy_from_slice(&32u32.to_le_bytes());
    header[24..28].copy_from_slice(&32u32.to_le_bytes());
    header[36..40].copy_from_slice(&6u32.to_le_bytes());
    std::fs::write(fixture.root.join("cube.ktx2"), header).unwrap();
    let result = inspect_page(
        fixture.root.clone(),
        1,
        vec![InspectionInput {
            explicit_texture: false,
            path: "cube.ktx2".into(),
            kind: SceneAssetKind::Texture,
            previous: None,
        }],
    );
    assert!(result.sources[0].1.as_ref().unwrap_err().contains("Cube"));
}

#[test]
fn scene_is_hidden_until_all_nodes_are_isolated_and_bounds_are_complete() {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, bevy::asset::AssetPlugin::default()))
        .init_resource::<Assets<Image>>()
        .init_resource::<Assets<Mesh>>()
        .init_resource::<Assets<StandardMaterial>>()
        .init_resource::<ThumbnailWindow>();
    let root = app
        .world_mut()
        .spawn((ThumbnailRoot, Visibility::Hidden))
        .id();
    let children: Vec<_> = (0..200)
        .map(|_| app.world_mut().spawn(Transform::default()).id())
        .collect();
    app.world_mut().entity_mut(root).add_children(&children);
    let mesh = app
        .world_mut()
        .spawn((
            Mesh3d::default(),
            MeshMaterial3d::<StandardMaterial>::default(),
            GlobalTransform::from_translation(Vec3::new(10.0, 3.0, -2.0)),
            bevy::camera::primitives::Aabb::from_min_max(Vec3::splat(-1.0), Vec3::splat(1.0)),
        ))
        .id();
    app.world_mut().entity_mut(root).add_child(mesh);
    let mut state = current_state();
    let mut cache = ThumbnailCache::default();
    cache.insert(
        "gltf/test.glb".into(),
        CacheEntry {
            source: Ok(source(1)),
            result: ThumbnailResult::Queued,
            used: 0,
        },
    );
    state.active = Some(job(Some(root)));
    app.insert_resource(state).insert_resource(cache)
        .add_systems(Update, (drive_jobs, advance_scene).chain());
    app.update();
    assert_eq!(
        *app.world().get::<Visibility>(root).unwrap(),
        Visibility::Hidden
    );
    assert!(
        app.world()
            .resource::<ThumbnailState>()
            .active
            .as_ref()
            .unwrap()
            .nodes
            <= NODE_STEPS_PER_FRAME
    );
    for _ in 0..16 {
        app.update();
        if *app.world().get::<Visibility>(root).unwrap() != Visibility::Hidden {
            break;
        }
    }
    assert_eq!(
        *app.world().get::<Visibility>(root).unwrap(),
        Visibility::Inherited
    );
    for entity in children.into_iter().chain([mesh]) {
        assert_eq!(
            app.world().get::<RenderLayers>(entity).unwrap(),
            &RenderLayers::layer(feathrise_editor_core::constants::render_layers::SCENE_EDITOR_ASSET_THUMBNAIL_LAYER)
        );
    }
    let current = app
        .world()
        .resource::<ThumbnailState>()
        .active
        .as_ref()
        .unwrap();
    assert_eq!(current.minimum, Vec3::new(9.0, 2.0, -3.0));
    assert!(matches!(
        app.world().resource::<ThumbnailCache>()["gltf/test.glb"].result,
        ThumbnailResult::Queued
    )); // CPU范围就绪仍不能发布未绘制快照。
}

#[test]
fn wide_tree_retirement_is_bounded_and_does_not_skip_shifted_siblings() {
    let mut app = App::new();
    app.init_resource::<Assets<Mesh>>()
        .init_resource::<Assets<StandardMaterial>>();
    let root = app.world_mut().spawn_empty().id();
    let children: Vec<_> = (0..350)
        .map(|_| app.world_mut().spawn_empty().id())
        .collect();
    app.world_mut().entity_mut(root).add_children(&children);
    let mut state = ThumbnailState::default();
    state.retiring = Some(Retirement {
        stack: vec![NodeCursor::new(root)],
        job: job(Some(root)),
    });
    app.insert_resource(state).add_systems(Update, retire_nodes);
    let before = app.world().entities().len();
    app.update();
    assert!(before - app.world().entities().len() <= NODE_STEPS_PER_FRAME as u32);
    assert!(app.world().get_entity(root).is_ok());
    for _ in 0..16 {
        app.update();
    }
    assert!(app.world().resource::<ThumbnailState>().retiring.is_none());
    assert!(app.world().get_entity(root).is_err());
    assert!(
        children
            .into_iter()
            .all(|entity| app.world().get_entity(entity).is_err())
    );
}

#[test]
fn cube_and_zero_size_images_cannot_enter_flat_thumbnail_material() {
    let mut image = Image::default();
    image.texture_descriptor.size.depth_or_array_layers = 6;
    assert!(flat_image_size(&image).is_err());
    image.texture_descriptor.size.depth_or_array_layers = 1;
    image.texture_descriptor.size.width = 0;
    assert!(flat_image_size(&image).is_err());
}

#[test]
fn retiring_image_material_detaches_before_bounded_node_retirement() {
    let mut app = App::new();
    app.init_resource::<Assets<Mesh>>().init_resource::<Assets<StandardMaterial>>();
    let material = app.world_mut().resource_mut::<Assets<StandardMaterial>>().add(StandardMaterial {
        base_color_texture: Some(Handle::default()), ..default()
    });
    let root = app.world_mut().spawn_empty().id();
    let children: Vec<_> = (0..300).map(|_| app.world_mut().spawn_empty().id()).collect();
    app.world_mut().entity_mut(root).add_children(&children);
    let mut retired = job(Some(root));
    retired.owned_material = Some(material.clone());
    app.insert_resource(ThumbnailState { retiring: Some(Retirement { stack: vec![NodeCursor::new(root)], job: retired }), ..default() })
        .add_systems(Update, retire_nodes);
    app.update();
    assert!(app.world().resource::<ThumbnailState>().retiring.is_some());
    assert!(app.world().resource::<Assets<StandardMaterial>>().get(&material).unwrap().base_color_texture.is_none(), "隐藏实体不能代替断开RenderApp材质采样");
}

#[test]
fn cancelled_epoch_and_timeout_do_not_publish_ready_receipts() {
    use bevy::asset::AssetPlugin;
    use std::sync::atomic::Ordering;
    for timeout in [false, true] {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_resource::<Assets<Image>>()
            .init_resource::<Assets<Mesh>>()
            .init_resource::<Assets<StandardMaterial>>()
            .init_resource::<ThumbnailWindow>()
            .add_systems(Update, (drive_jobs, retire_nodes).chain());
        let camera = app.world_mut().spawn(Camera::default()).id();
        let mut state = current_state();
        let mut cache = ThumbnailCache::default();
        state.camera = Some(camera);
        cache.insert(
            "gltf/test.glb".into(),
            CacheEntry {
                source: Ok(source(1)),
                result: ThumbnailResult::Queued,
                used: 0,
            },
        );
        let mut candidate = job(None);
        candidate.phase = JobPhase::Rendering;
        let receipt = Arc::new(RenderReceipt::default());
        receipt.ready.store(true, Ordering::Release);
        candidate.probes.push(receipt);
        if timeout {
            candidate.started = -31.0;
        } else {
            state.epoch += 1;
        }
        state.active = Some(candidate);
        app.insert_resource(state).insert_resource(cache);
        app.update();
        let state = app.world().resource::<ThumbnailState>();
        let cache = app.world().resource::<ThumbnailCache>();
        assert!(state.active.is_none());
        assert!(!matches!(
            cache["gltf/test.glb"].result,
            ThumbnailResult::Ready(_)
        ));
        assert_eq!(
            matches!(
                cache["gltf/test.glb"].result,
                ThumbnailResult::Failed(_)
            ),
            timeout
        );
        assert!(!app.world().get::<Camera>(camera).unwrap().is_active);
        assert!(matches!(
            app.world().get::<bevy::camera::RenderTarget>(camera),
            Some(bevy::camera::RenderTarget::None { .. })
        ));
    }
}

#[test]
fn lod_assembly_waits_for_all_parts_and_rejects_receipts_after_owner_change() {
    use feathrise_editor_core::viewport::EmbeddedModelKey;
    use feathrise_editor_thumbnails_model::{LodPart, ThumbnailAssembly, ThumbnailLodOwner};

    let mut app = App::new();
    app.add_plugins((MinimalPlugins, bevy::asset::AssetPlugin::default()))
        .init_resource::<Assets<Image>>()
        .init_resource::<Assets<Mesh>>()
        .init_resource::<Assets<StandardMaterial>>()
        .init_resource::<ThumbnailWindow>()
        .init_resource::<ThumbnailCache>()
        .add_systems(Update, (sync_demand, drive_jobs).chain());
    let key = EmbeddedModelKey { tab: 4, revision: 1, lod: 2, part: None };
    let root = app.world_mut().spawn((
        Visibility::Hidden, ThumbnailAssembly { key, step: None },
    )).id();
    let mut state = ThumbnailState::default();
    app.insert_resource(ThumbnailLodOwner(Some((key.tab, key.revision))));
    state.lods.active = Some(key);
    let mut pending = job(Some(root));
    pending.phase = JobPhase::Loading;
    state.active = Some(pending);
    app.insert_resource(state);

    for (index, bounds) in [None, Some((Vec3::ZERO, Vec3::ONE))].into_iter().enumerate() {
        let entity = app.world_mut().spawn(ChildOf(root)).id();
        let part = LodPart { entity, mesh: default(), material: default(), bounds };
        app.world_mut().get_mut::<ThumbnailAssembly>(root).unwrap().step = Some(Ok(part));
        app.update();
        let job = app.world().resource::<ThumbnailState>().active.as_ref().unwrap();
        assert_eq!(job.probes.len(), index + 1);
        assert!(Arc::ptr_eq(&app.world().get::<ThumbnailProbe>(entity).unwrap().receipt, &job.probes[index]));
        assert_eq!(job.phase == JobPhase::Rendering, bounds.is_some());
        assert_eq!(*app.world().get::<Visibility>(root).unwrap() == Visibility::Inherited, bounds.is_some());
    }
    assert!(app.world().get::<ThumbnailAssembly>(root).is_none());

    // 旧票据即使在切换草稿同帧就绪，也只允许进入退役队列。
    {
        app.world_mut().resource_mut::<ThumbnailLodOwner>().0 = Some((key.tab, key.revision + 1));
        let state = app.world().resource::<ThumbnailState>();
        for probe in &state.active.as_ref().unwrap().probes {
            probe.ready.store(true, std::sync::atomic::Ordering::Release);
        }
    }
    app.update();
    let state = app.world().resource::<ThumbnailState>();
    assert!(state.active.is_none() && state.lods.active.is_none());
    assert!(state.retiring.is_some());
    assert_eq!(*app.world().get::<Visibility>(root).unwrap(), Visibility::Hidden);
}
