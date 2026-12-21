//! 真实传播验证。候选组与历史交接共用同一个图元组装器。

use crate::primitive_copy::Assembler;
use bevy::{asset::{AssetApp, AssetPlugin}, camera::primitives::Aabb, prelude::*};
use feathrise_editor_mesh_projection_model::{CandidateSurface, NodeSurfaces, PrimitiveAssembler,
    candidate_asset::MeshCandidateAsset, candidate_lifecycle::{CandidateLifecycle, CandidateSlot}};

#[test]
fn single_visibility_follows_real_propagation_through_publish_and_restore() {
    use bevy::{camera::visibility::{InheritedVisibility, VisibilityPlugin},
        mesh::skinning::SkinnedMeshInverseBindposes, transform::TransformPlugin};

    for parent in [Visibility::Inherited, Visibility::Hidden] {
        for original in [Visibility::Inherited, Visibility::Hidden, Visibility::Visible] {
            let mut app = App::new();
            app.add_plugins((MinimalPlugins, AssetPlugin::default()))
                .init_asset::<Image>().init_asset::<Mesh>().init_asset::<SkinnedMeshInverseBindposes>()
                .add_plugins((TransformPlugin, VisibilityPlugin));
            let node = app.world_mut().spawn((Transform::IDENTITY, parent)).id();
            let source = app.world_mut().spawn((Mesh3d::default(), MeshMaterial3d::<StandardMaterial>::default(),
                Transform::IDENTITY, original, ChildOf(node))).id();
            app.update();
            let before = app.world().get::<InheritedVisibility>(source).unwrap().get();
            let mut base = NodeSurfaces::begin_direct(app.world_mut(), node, source, 0).unwrap();
            assert!(base.wrap_step(app.world_mut()).unwrap());
            app.update();
            assert_eq!(app.world().get::<InheritedVisibility>(source).unwrap().get(), before);

            let bounds = Aabb::from_min_max(Vec3::ZERO, Vec3::ONE);
            let group = CandidateSurface::new(app.world_mut(), node, vec![bounds]).group;
            let copy = Assembler.begin(app.world(), source, Handle::default(), bounds, false).unwrap();
            let child = Assembler.step(app.world_mut(), &mut Some(copy), &base, group, &mut None, &mut 0)
                .unwrap().unwrap();
            let candidate = CandidateLifecycle::from_visible_with((), MeshCandidateAsset::test_asset(),
                group, node, base.display_visibility(), ());
            let mut slot = CandidateSlot::default();
            assert!(slot.start_with(|| candidate));
            app.update();
            assert!(!app.world().get::<InheritedVisibility>(child).unwrap().get());
            slot.publish(app.world_mut(), base.group).unwrap();
            app.update();
            assert!(!app.world().get::<InheritedVisibility>(source).unwrap().get());
            assert_eq!(app.world().get::<InheritedVisibility>(child).unwrap().get(), before);

            slot.restore(app.world_mut(), base.group).unwrap();
            app.update();
            assert_eq!(app.world().get::<InheritedVisibility>(source).unwrap().get(), before);
            assert!(!app.world().get::<InheritedVisibility>(child).unwrap().get());
            assert!(base.unwrap_step(app.world_mut()));
            app.update();
            assert_eq!(app.world().get::<Visibility>(source), Some(&original));
            assert_eq!(app.world().get::<InheritedVisibility>(source).unwrap().get(), before);
        }
    }
}

#[test]
fn mixed_primitive_visibility_follows_parent_through_publish_and_restore() {
    use bevy::{camera::visibility::{InheritedVisibility, VisibilityPlugin},
        mesh::skinning::SkinnedMeshInverseBindposes, transform::TransformPlugin};
    use feathrise_editor_animation_model::types::EmbeddedPrimitive;

    for parent in [Visibility::Hidden, Visibility::Inherited] {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Image>().init_asset::<Mesh>().init_asset::<SkinnedMeshInverseBindposes>()
            .add_plugins((TransformPlugin, VisibilityPlugin));
        let node = app.world_mut().spawn((Transform::IDENTITY, parent)).id();
        let originals: Vec<_> = [Visibility::Visible, Visibility::Inherited, Visibility::Hidden]
            .into_iter().enumerate().map(|(index, visibility)| app.world_mut().spawn((Mesh3d::default(),
                MeshMaterial3d::<StandardMaterial>::default(), Transform::IDENTITY, visibility,
                EmbeddedPrimitive { index, material: None, inverted: false }, ChildOf(node))).id()).collect();
        app.update();
        let before: Vec<_> = originals.iter().map(|entity|
            app.world().get::<InheritedVisibility>(*entity).unwrap().get()).collect();
        assert_eq!(before, [true, parent == Visibility::Inherited, false]);
        let mut base = NodeSurfaces::begin(app.world_mut(), node).unwrap();
        while !base.wrap_step(app.world_mut()).unwrap() {}
        app.update();
        assert_eq!(originals.iter().map(|entity|
            app.world().get::<InheritedVisibility>(*entity).unwrap().get()).collect::<Vec<_>>(), before);

        let bounds = Aabb::from_min_max(Vec3::ZERO, Vec3::ONE);
        let mut surface = CandidateSurface::new(app.world_mut(), node, vec![bounds; 3]);
        let mut copies = Vec::new();
        for source in &originals {
            let copy = Assembler.begin(app.world(), *source, Handle::default(), bounds, false).unwrap();
            let child = Assembler.step(app.world_mut(), &mut Some(copy), &base, surface.group, &mut surface.forced_group, &mut 0)
                .unwrap().unwrap();
            copies.push(child);
        }
        let candidate = CandidateLifecycle::from_visible_pair((), MeshCandidateAsset::test_asset(),
            surface.group, surface.forced_group, node, base.display_visibility(), ());
        let mut slot = CandidateSlot::default();
        assert!(slot.start_with(|| candidate));
        app.update();
        assert!(copies.iter().all(|entity| !app.world().get::<InheritedVisibility>(*entity).unwrap().get()),
            "隐藏中的候选不得提前显示 Visible 图元");
        slot.publish(app.world_mut(), base.group).unwrap();
        app.update();
        assert!(originals.iter().all(|entity| !app.world().get::<InheritedVisibility>(*entity).unwrap().get()),
            "发布后原表面的所有图元必须隐藏");
        assert_eq!(copies.iter().map(|entity|
            app.world().get::<InheritedVisibility>(*entity).unwrap().get()).collect::<Vec<_>>(), before);
        slot.restore(app.world_mut(), base.group).unwrap();
        app.update();
        assert_eq!(originals.iter().map(|entity|
            app.world().get::<InheritedVisibility>(*entity).unwrap().get()).collect::<Vec<_>>(), before);
        assert!(copies.iter().all(|entity| !app.world().get::<InheritedVisibility>(*entity).unwrap().get()));
        while !base.unwrap_step(app.world_mut()) {}
        app.update();
        for (entity, visibility) in originals.iter().zip([Visibility::Visible, Visibility::Inherited, Visibility::Hidden]) {
            assert_eq!(app.world().get::<Visibility>(*entity), Some(&visibility));
        }
    }
}
