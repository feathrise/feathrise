//! 源父仍可用但作者预览已退役时，按真实身份恢复预览，保护被其他操作接管的实体。

use super::*;
use bevy::ecs::system::RunSystemOnce;
use crate::authoring::{
    courtyards::{CourtyardAuthoringState, sync_visuals},
    placement_batch::{PlacementBatchState, handle_placement_batch, handle_scene_menu, sync_batch_selection},
};
use feathrise_scene_content::{ScenePlacementTerrainPatch, SceneTerrainKind, TerrainId, TerrainObjectTransform};
use std::sync::Arc;

#[path = "deletion_ownership_tests.rs"]
mod deletion_ownership_tests; // 真实删除/恢复后的迟到正式根不得凭旧保存候选复活。

#[test]
fn terrain_patch_preview_recovers_retired_address_without_overwriting_another_owner() {
    for foreign_owner in [false, true] {
        let (mut app, root, _) = crate::viewport::placement_move::interaction_tests::app();
        app.add_plugins(bevy::transform::TransformPlugin)
            .init_asset::<bevy::world_serialization::WorldAsset>();
        let (map, source, candidate) = {
            let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
            let draft = session.draft.as_mut().unwrap();
            let mut source = draft.manifest.terrain_objects_for_edit()[0].clone();
            source.id = TerrainId::parse("preview-recovery-source").unwrap();
            source.terrain.kind = SceneTerrainKind::SparseClipmap;
            source.transform = TerrainObjectTransform { translation: [18.0, 6.0, -9.0],
                yaw_degrees: 23.0, pitch_degrees: 15.0, roll_degrees: -8.0,
                scale: [2.0, 3.0, 5.0] };
            draft.manifest.terrains = Some(Arc::from([source.clone()]));
            draft.placement_water_surface_count = 0;
            let record = &mut draft.placements.placements[0];
            record.water_surfaces.clear();
            record.terrain_patch = Some(ScenePlacementTerrainPatch { terrain_id: Some(source.id.clone()), ..default() });
            let mut candidate = record.clone();
            candidate.translation[1] += 1.0;
            (draft.scene_id.clone(), source, candidate)
        };
        let parent = feathrise_scene::runtime_test_support::install_active_terrain_instances(
            app.world_mut(), &map, std::slice::from_ref(&source),
        )[0];
        app.world_mut().resource_mut::<EditorAuthoringSession>()
            .placement_previews.insert(candidate.id.clone(), root);
        let foreign = if foreign_owner {
            let mut foreign = candidate.clone();
            foreign.id = "another-preview-owner".into();
            app.world_mut().entity_mut(root).insert((ScenePlacementInstance::new(&map, &foreign),
                Transform::from_xyz(9.0, 8.0, 7.0), Visibility::Hidden));
            Some(foreign)
        } else {
            app.world_mut().despawn(root);
            None
        };
        let expected = candidate.validated_transform(&map, Rect::from_corners(
            source.world_min.into(), source.world_max.into())).unwrap();
        let id = candidate.id.clone();
        assert_eq!(app.world_mut().run_system_once(move |mut commands: Commands, assets: Res<AssetServer>,
            mut session: ResMut<EditorAuthoringSession>, index: Res<PlacementInstanceIndex>,
            roots: Query<(Entity, &ScenePlacementInstance)>, terrain: feathrise_scene::TerrainObjectQueries| {
            let bounds = crate::authoring::placement_record_bounds(session.draft.as_ref().unwrap(), &candidate)?;
            sync_placement_record_world_with_terrain(&mut commands, &assets, &mut session, &index,
                &roots, &candidate, bounds, true, true, &terrain)
        }).unwrap().unwrap(), 1);
        let recovered = app.world().resource::<EditorAuthoringSession>().placement_previews[&id];
        assert_ne!(recovered, root);
        assert_eq!(app.world().get::<ChildOf>(recovered).unwrap().parent(), parent);
        assert_eq!(app.world().get::<Transform>(recovered), Some(&expected));
        assert_eq!(app.world().get::<ScenePlacementInstance>(recovered).unwrap().id(), id);
        assert!(app.world().get::<feathrise_scene::TerrainPatchCollisionRequest>(recovered).is_none());
        app.update();
        let actual = app.world().get::<GlobalTransform>(recovered).unwrap().to_matrix();
        let expected = source.transform.as_transform().to_matrix() * expected.to_matrix();
        for point in [Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::Z] {
            assert!(actual.transform_point3(point).abs_diff_eq(expected.transform_point3(point), 0.001));
        }
        if let Some(foreign) = foreign {
            assert_eq!(app.world().get::<ScenePlacementInstance>(root).unwrap().id(), foreign.id);
            assert_eq!(app.world().get::<Transform>(root).unwrap().translation, Vec3::new(9.0, 8.0, 7.0));
            assert_eq!(app.world().get::<Visibility>(root), Some(&Visibility::Hidden));
        }
    }
}

/// 夹具同时提供真实作者选择和活动根索引；旧预览地址不应获得销毁实体的信用。
fn deletion_fixture(terrain_patch: bool) -> (App, Entity, ScenePlacementRecord, feathrise_scene_content::SceneId) {
    let (mut app, root, _) = crate::viewport::placement_move::interaction_tests::app();
    app.add_observer(crate::ui::placement_water::register_placement_instance_root)
        .add_observer(crate::ui::placement_water::unregister_placement_instance_root)
        .init_resource::<PlacementBatchState>()
        .init_resource::<crate::viewport::multi_select::PlacementSelectionSet>()
        .init_resource::<CourtyardAuthoringState>()
        .add_systems(Update, (handle_placement_batch, sync_batch_selection, sync_visuals).chain()
            .before(crate::viewport::placement_move::handle_placement_move));
    let (map, record, source) = {
        let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
        let draft = session.draft.as_mut().unwrap();
        let source = terrain_patch.then(|| {
            let mut source = draft.manifest.terrain_objects_for_edit()[0].clone();
            source.id = TerrainId::parse("preview-deletion-source").unwrap();
            source.terrain.kind = SceneTerrainKind::SparseClipmap;
            source.transform = TerrainObjectTransform::default();
            source
        });
        if let Some(source) = &source {
            draft.manifest.terrains = Some(Arc::from([source.clone()]));
        }
        draft.placement_water_surface_count = 0;
        let record = &mut draft.placements.placements[0];
        record.water_surfaces.clear();
        record.terrain_patch = source.as_ref().map(|source| ScenePlacementTerrainPatch {
            terrain_id: Some(source.id.clone()), ..default()
        });
        (draft.scene_id.clone(), record.clone(), source)
    };
    app.world_mut().entity_mut(root).insert(ScenePlacementInstance::new(&map, &record));
    if let Some(source) = source {
        let parent = feathrise_scene::runtime_test_support::install_active_terrain_instances(
            app.world_mut(), &map, std::slice::from_ref(&source),
        )[0];
        app.world_mut().entity_mut(root).insert(ChildOf(parent));
    }
    (app, root, record, map)
}

#[test]
fn author_preview_replaces_visual_source_and_keeps_formal_suppression() {
    use bevy::{gltf::GltfAssetLabel, world_serialization::{WorldAsset, WorldAssetRoot}};
    use feathrise_scene_content::ScenePlacementAssetTarget;
    use crate::authoring::placement_preview_ownership::components::PlacementPreviewSuppression;

    let (mut app, mut owner, mut builtin, map) = deletion_fixture(false);
    app.init_asset::<Mesh>().init_asset::<StandardMaterial>().init_asset::<WorldAsset>();
    builtin.asset_path.clear();
    builtin.asset_target = ScenePlacementAssetTarget::DEFAULT_CUBOID;
    app.world_mut().entity_mut(owner).insert((
        crate::components::EditorPlacedAsset,
        ScenePlacementInstance::new(&map, &builtin),
    ));
    let formal = app.world_mut().spawn((
        ScenePlacementInstance::new(&map, &builtin),
        Visibility::Visible,
    )).id();
    assert_eq!(app.world().get::<PlacementPreviewSuppression>(formal).unwrap().owner, owner);

    // 两次GLB换源和恢复原内置记录必须替换可视根，并保持正式根的原始显隐归属。
    for path in ["gltf/blender-a.glb", "gltf/blender-b.glb", ""] {
        let mut record = builtin.clone();
        if !path.is_empty() {
            record.asset_path = path.into();
            record.asset_target = ScenePlacementAssetTarget::Scene0;
        }
        assert_eq!(app.world_mut().run_system_once(move |mut commands: Commands, assets: Res<AssetServer>,
            mut session: ResMut<EditorAuthoringSession>, index: Res<PlacementInstanceIndex>,
            roots: Query<(Entity, &ScenePlacementInstance)>| {
            let bounds = session.draft.as_ref().unwrap().manifest.world_bounds().unwrap();
            sync_placement_record_world(&mut commands, &assets, &mut session, &index, &roots, &record, bounds, true, true)
        }).unwrap().unwrap(), 1);
        let world = app.world();
        assert!(world.get_entity(owner).is_err(), "旧作者预览必须退役");
        owner = world.resource::<EditorAuthoringSession>().placement_previews[&builtin.id];
        if path.is_empty() {
            assert!(world.get::<WorldAssetRoot>(owner).is_none());
            assert!(feathrise_scene::builtin_placement_visual_ready(world, owner));
        } else {
            let expected = world.resource::<AssetServer>().load::<WorldAsset>(GltfAssetLabel::Scene(0).from_asset(path));
            assert_eq!(world.get::<WorldAssetRoot>(owner).unwrap().0, expected);
        }
        assert_eq!(world.get::<Visibility>(formal), Some(&Visibility::Hidden));
        let suppression = world.get::<PlacementPreviewSuppression>(formal).unwrap();
        assert_eq!(suppression.owner, owner);
        assert_eq!(suppression.original_visibility, Visibility::Visible);
    }
}

fn delete_from_scene_tree(app: &mut App, record: &ScenePlacementRecord) {
    queue_scene_tree_delete(app, record);
    finish_scene_tree_delete(app);
}

fn queue_scene_tree_delete(app: &mut App, record: &ScenePlacementRecord) {
    use crate::ui::scene_context_menu::{
        SceneContextMenuState, SceneMenuAction, SceneObjectKey, SceneObjectRequest, SceneObjectTarget,
    };

    let session = app.world().resource::<EditorAuthoringSession>();
    let target = SceneObjectTarget {
        scene_id: session.draft.as_ref().unwrap().scene_id.clone(),
        revision: session.revision,
        key: SceneObjectKey::Placement { index: 0, id: record.id.clone(), mesh: None },
        name: record.id.clone(),
        hidden: false,
        locked: false,
        copyable: true,
    };
    let mut menu = SceneContextMenuState::default();
    menu.ready = Some(SceneObjectRequest { target, action: SceneMenuAction::Delete, name: String::new() });
    app.insert_resource(menu);

    // 模拟菜单已经派发的请求，正式批量提交和有界视觉队列仍负责落地。
    app.world_mut().resource_mut::<SceneEditorState>().suppress_world_pick_this_frame = false;
    app.world_mut().run_system_once(handle_scene_menu).unwrap();
    app.world_mut().resource_mut::<SceneContextMenuState>().ready = None;
    assert!(app.world().resource::<PlacementBatchState>().busy());
}

fn finish_scene_tree_delete(app: &mut App) {
    let start = std::time::Instant::now();
    while app.world().resource::<PlacementBatchState>().busy()
        || app.world().resource::<PlacementBatchState>().owns_mouse()
        || app.world().resource::<CourtyardAuthoringState>().visual_sync_pending()
    {
        app.update();
        assert!(start.elapsed().as_secs() < 5);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

#[test]
fn terrain_patch_delete_stale_preview_addresses_preserve_other_owners_and_hide_active_root() {
    for terrain_patch in [false, true] {
        for stale_address in ["dead", "same-map-other-id", "other-map-same-id"] {
            let (mut app, root, record, map) = deletion_fixture(terrain_patch);
            let foreign = if stale_address == "dead" {
                app.world_mut().despawn(root);
                None
            } else {
                let mut foreign = record.clone();
                let foreign_scene = if stale_address == "other-map-same-id" {
                    feathrise_scene_content::SceneId::parse("MAP-foreign-delete-owner").unwrap()
                } else {
                    foreign.id = "another-delete-owner".into();
                    map.clone()
                };
                let transform = Transform::from_xyz(9.0, 8.0, 7.0);
                app.world_mut().entity_mut(root).insert((ScenePlacementInstance::new(&foreign_scene, &foreign),
                    transform, Visibility::Inherited));
                let child = app.world_mut().spawn(ChildOf(root)).id();
                Some((foreign_scene, foreign.id, transform, child))
            };
            // 退役预览不能遮蔽同记录的新活动根；删除草稿时必须同时隐藏它。
            let active = app.world_mut().spawn((ScenePlacementInstance::new(&map, &record),
                Transform::default(), Visibility::Inherited)).id();
            delete_from_scene_tree(&mut app, &record);
            let session = app.world().resource::<EditorAuthoringSession>();
            assert!(session.draft.as_ref().unwrap().placements.placements.is_empty(), "{stale_address}");
            assert!(!session.placement_previews.contains_key(&record.id), "{stale_address}");
            assert!(matches!(session.undo.commands_for_test(), [EditorCommand::CourtyardBatch(change)]
                if change.removed.as_slice() == [(0, record.clone())]), "{stale_address}");
            assert_eq!(app.world().get::<Visibility>(active), Some(&Visibility::Hidden), "{stale_address}");
            if let Some((foreign_scene, foreign_id, transform, child)) = foreign {
                let instance = app.world().get::<ScenePlacementInstance>(root).expect("外部拥有者的根必须保留");
                assert_eq!(instance.scene_id(), &foreign_scene);
                assert_eq!(instance.id(), foreign_id);
                assert_eq!(app.world().get::<Transform>(root), Some(&transform));
                assert_eq!(app.world().get::<Visibility>(root), Some(&Visibility::Inherited));
                assert_eq!(app.world().get::<ChildOf>(child).unwrap().parent(), root);
            }
        }
    }
}

#[test]
fn terrain_patch_delete_owned_preview_still_despawns_root_and_preserves_rebuild_history() {
    for terrain_patch in [false, true] {
        let (mut app, root, record, map) = deletion_fixture(terrain_patch);
        let child = app.world_mut().spawn(ChildOf(root)).id();
        let formal_parent = app.world_mut().spawn((Transform::from_xyz(8.0, 9.0, 10.0), Visibility::Inherited)).id();
        let formal_transform = Transform::from_xyz(25.0, 26.0, 27.0).with_scale(Vec3::new(1.5, 2.5, 3.5));
        // 正式根可能在作者预览建立后才到达，不能假定它已经被先前预览入口隐藏。
        let formal = app.world_mut().spawn((ScenePlacementInstance::new(&map, &record),
            formal_transform, Visibility::Inherited, ChildOf(formal_parent))).id();
        let formal_child = app.world_mut().spawn(ChildOf(formal)).id();
        delete_from_scene_tree(&mut app, &record);
        let session = app.world().resource::<EditorAuthoringSession>();
        assert!(session.draft.as_ref().unwrap().placements.placements.is_empty());
        assert!(!session.placement_previews.contains_key(&record.id));
        assert!(matches!(session.undo.commands_for_test(), [EditorCommand::CourtyardBatch(change)]
            if change.removed.as_slice() == [(0, record.clone())]));
        assert!(app.world().get_entity(root).is_err());
        assert!(app.world().get_entity(child).is_err());
        assert!(app.world().get_entity(formal).is_ok());
        assert_eq!(app.world().get::<Visibility>(formal), Some(&Visibility::Hidden));
        assert_eq!(app.world().get::<Transform>(formal), Some(&formal_transform));
        assert_eq!(app.world().get::<ChildOf>(formal).map(ChildOf::parent), Some(formal_parent));
        assert_eq!(app.world().get::<ChildOf>(formal_child).map(ChildOf::parent), Some(formal));
    }
}

#[test]
fn terrain_patch_delete_builtin_formal_root_disables_collision_without_rebuilding_visual() {
    use avian3d::prelude::{Collider, ColliderDisabled};
    use feathrise_scene_content::ScenePlacementAssetTarget;

    for owned_preview in [false, true] {
        let (mut app, root, mut record, map) = deletion_fixture(false);
        app.init_asset::<Mesh>().init_asset::<StandardMaterial>();
        record.asset_path.clear();
        record.asset_target = ScenePlacementAssetTarget::DEFAULT_CUBOID;
        {
            let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
            session.draft.as_mut().unwrap().placements.placements[0] = record.clone();
            if !owned_preview { session.placement_previews.clear(); }
        }
        app.world_mut().entity_mut(root).insert(ScenePlacementInstance::new(&map, &record));
        let parent = app.world_mut().spawn((Transform::IDENTITY, Visibility::Inherited)).id();
        let transform = Transform::from_xyz(8.0, 9.0, 10.0);
        let formal = app.world_mut().spawn((ScenePlacementInstance::new(&map, &record),
            transform, Visibility::Inherited, ChildOf(parent))).id();
        let asset_target = record.asset_target.clone();
        assert!(app.world_mut().run_system_once(move |mut commands: Commands| {
            feathrise_scene::spawn_builtin_placement_visual(&mut commands, formal, asset_target.clone())
        }).unwrap());
        let visual = app.world().get::<Children>(formal).unwrap()[0];
        assert!(app.world().get::<Collider>(visual).is_some());
        assert!(app.world().get::<ColliderDisabled>(visual).is_none());
        let mesh = app.world().get::<Mesh3d>(visual).unwrap().0.clone();
        delete_from_scene_tree(&mut app, &record);
        assert_eq!(app.world().get::<Visibility>(formal), Some(&Visibility::Hidden));
        assert_eq!(app.world().get::<Transform>(formal), Some(&transform));
        assert_eq!(app.world().get::<ChildOf>(formal).map(ChildOf::parent), Some(parent));
        assert_eq!(app.world().get::<Children>(formal).unwrap().iter().collect::<Vec<_>>(), vec![visual]);
        assert_eq!(app.world().get::<Mesh3d>(visual).unwrap().0, mesh);
        assert!(app.world().get::<Collider>(visual).is_some());
        assert!(app.world().get::<ColliderDisabled>(visual).is_some());
        assert_eq!(app.world().get::<ScenePlacementInstance>(formal).unwrap().asset_target(),
            ScenePlacementAssetTarget::DEFAULT_CUBOID);
    }
}
