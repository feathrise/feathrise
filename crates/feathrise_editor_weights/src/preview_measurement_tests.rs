//! 权重预览规模测量夹具。准备阶段合成实体，计时只覆盖真实 update 与延迟命令。

use super::*;
use bevy::ecs::system::IntoSystem;
use std::time::Instant;

#[test]
#[ignore = "独占进程：测量合成多图元预览的真实系统与命令执行，不代表 GPU 帧时"]
fn measure_weight_preview_refresh_with_many_surfaces() {
    for count in [513, 8_192, 32_768] {
        let (mut world, mut session) = preview_test_world();
        feathrise_editor_mesh_projection::test_glb::install_hierarchy_watch(&mut world);
        let root = session.owner.root;
        let key = session.key.clone();
        let gltf = session.gltf.clone();
        let sources = session.doc.surface_count() + session.doc.rigid_count();
        session.original = true;
        session.heat = false;

        let meshes = Assets::<Mesh>::default();
        let original = meshes.reserve_handle();
        let edited = meshes.reserve_handle();
        let materials = Assets::<StandardMaterial>::default();
        let original_material = materials.reserve_handle();
        let heat = materials.reserve_handle();
        let mut draw = WeightPreview {
            key: Some(key.clone()), source_gltf: Some(gltf), baseline_key: Some(key),
            roots: [Some(root), None, None], source_cursor: sources,
            lease_revision: 5, applied: Some((1, false, false)), ..default()
        };
        draw.baseline.insert(0, original.clone());
        let mut entities = Vec::with_capacity(count);
        for _ in 0..count {
            let entity = world.spawn((Mesh3d(original.clone()),
                MeshMaterial3d(original_material.clone()), ChildOf(root))).id();
            let before = Part {
                entity, root, parent: Some(root), lease: 5, surface: 0,
                original_mesh: original.clone(), original_material: Some(original_material.clone()),
                source_mesh_tick: world.entity(entity).get_ref::<Mesh3d>().unwrap().last_changed(),
                source_material_tick: world.entity(entity).get_ref::<MeshMaterial3d<StandardMaterial>>()
                    .map(|material| material.last_changed()),
                current_mesh: original.clone(), current_material: Some(original_material.clone()),
            };
            let mut after = before.clone();
            after.current_mesh = edited.clone();
            after.current_material = Some(heat.clone());
            assert!(apply_part(&mut world, &before, &after));
            draw.record_part(after);
            entities.push(entity);
        }
        let ticket = begin_weight_hierarchy_watch(&mut world).unwrap();
        {
            let mut watch = world.resource_mut::<HierarchyWatch>();
            assert!(watch.watch_weight_ancestor(ticket, root));
            for &entity in &entities {
                assert!(watch.watch_weight_ancestor(ticket, entity));
                assert!(watch.watch_weight_primitive(ticket, entity));
            }
        }
        draw.hierarchy = Some(ticket);
        world.insert_resource(draw);
        {
            let mut state = world.resource_mut::<WeightEditor>();
            state.session = Some(session);
            state.revision = 2;
        }

        let mut system = IntoSystem::into_system(update);
        system.initialize(&mut world);
        let start = Instant::now();
        system.run_without_applying_deferred((), &mut world).unwrap();
        let preparing = start.elapsed();
        let start = Instant::now();
        system.apply_deferred(&mut world);
        let applying = start.elapsed();

        // 计时之外核对真实系统确实采用当前修订且完整提交，避免测量空路径。
        assert_eq!(world.resource::<WeightPreview>().applied, Some((2, false, false)));
        assert!(entities.iter().all(|&entity| world.get::<Mesh3d>(entity).unwrap().0 == original
            && world.get::<MeshMaterial3d<StandardMaterial>>(entity).unwrap().0 == original_material));
        println!("图元={count} 更新={preparing:?} 延迟命令={applying:?}");
    }
}
