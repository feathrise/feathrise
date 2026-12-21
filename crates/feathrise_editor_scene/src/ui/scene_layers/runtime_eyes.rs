//! 场景视图只投影活动场景的眼睛状态，实际实体显隐由树插件在可见性传播前统一执行。

use bevy::prelude::*;
use super::LayerCategoryVisibility;
use crate::resources::SceneEditorState;
pub(in crate::ui) use feathrise_editor_scene_model::tree::layers::DrawRoots;
use feathrise_editor_scene_model::tree::layers::{ApplyLayerVisibility, LayerMask};

pub(super) fn install(app: &mut App) {
    app.add_systems(PostUpdate, project.before(ApplyLayerVisibility));
}

fn project(editor: Res<SceneEditorState>, eyes: Res<LayerCategoryVisibility>, mut mask: ResMut<LayerMask>) {
    let scene = editor.selected_scene_id.as_ref().filter(|_| editor.open && !editor.close_requested
        && !editor.scene_transition_in_progress);
    if mask.scene.as_ref() != scene { mask.scene = scene.cloned(); }
    mask.water = scene.is_some_and(|scene| eyes.still_only(scene));
    mask.subscenes = scene.is_some_and(|scene| eyes.subscenes_hidden(scene));
    mask.terrain_hidden = std::sync::Arc::downgrade(&editor.terrain_hidden);
}

#[cfg(test)]
mod tests {
    use super::*;
    use feathrise_scene::{DynamicSceneTerrainPrimitive, PaintedWaterSurface, SubsceneActive, SubsceneInstance, WaterSurfaceKind};
    use feathrise_scene_content::{SceneId, TerrainId};
    use feathrise_scene_core::residency::{SceneInstanceDetached, SceneInstanceOwner};
    use feathrise_scene::PaintedWaterPurpose;
    use feathrise_scene_content::{SceneInstanceId, SceneInstancePath};
    use std::sync::Arc;

    #[test]
    fn terrain_eye_masks_draws_without_hiding_private_layers_or_changing_their_pose() {
        let scene = SceneId::parse("SCENE-private-eyes").unwrap();
        let terrain = TerrainId::parse("private-terrain").unwrap();
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default(), bevy::mesh::MeshPlugin,
            bevy::transform::TransformPlugin, bevy::camera::visibility::VisibilityPlugin))
            .insert_resource(SceneEditorState { open: true, selected_scene_id: Some(scene.clone()),
                terrain_hidden: Arc::new([terrain.clone()].into_iter().collect()), ..default() })
            .init_resource::<LayerCategoryVisibility>();
        feathrise_editor_scene_tree::install_layer_visibility_for_test(&mut app);
        install(&mut app);

        let world = app.world_mut();
        let batch = world.spawn((SubsceneActive, Transform::IDENTITY, Visibility::Inherited)).id();
        let pose = Transform::from_xyz(20.0, 4.0, -6.0).with_rotation(Quat::from_rotation_y(0.75));
        let local = Transform::from_xyz(2.0, 1.0, 3.0);
        let terrain_root = world.spawn((SubsceneInstance {
            path: SceneInstancePath::root(scene.clone()).terrain(terrain),
            source_scene_id: scene.clone(), generation: 0, batch,
        }, pose, Visibility::Inherited, ChildOf(batch))).id();
        let ground = world.spawn((DynamicSceneTerrainPrimitive, SceneInstanceOwner(terrain_root),
            local, Visibility::Inherited, ChildOf(terrain_root))).id();
        let water = world.spawn((PaintedWaterSurface {
            scene_id: scene, layer_id: "lake".into(), kind: WaterSurfaceKind::Still,
            purpose: PaintedWaterPurpose::Runtime,
        }, local, Visibility::Inherited, ChildOf(terrain_root))).id();
        let vegetation = world.spawn((local, Visibility::Inherited, ChildOf(terrain_root))).id();
        let prewarm = world.spawn((DynamicSceneTerrainPrimitive, SceneInstanceOwner(terrain_root),
            SceneInstanceDetached, local, Visibility::Inherited)).id();
        app.update();

        let world = app.world();
        assert_eq!(Arc::strong_count(&world.resource::<SceneEditorState>().terrain_hidden), 1, "图层投影不能跨帧持有旧地形集合");
        assert!(!world.get::<InheritedVisibility>(ground).unwrap().get());
        for layer in [water, vegetation] {
            assert!(world.get::<InheritedVisibility>(layer).unwrap().get());
            let actual = world.get::<GlobalTransform>(layer).unwrap().translation();
            assert!(actual.abs_diff_eq(pose.transform_point(local.translation), 0.0001));
        }
        assert_eq!(world.get::<Visibility>(terrain_root), Some(&Visibility::Inherited));
        assert_eq!(world.get::<Visibility>(prewarm), Some(&Visibility::Inherited));

        // 新绘制实体后到也继承当前眼睛；关闭编辑器时归还原来的 SDK 显隐。
        let replacement = app.world_mut().spawn((DynamicSceneTerrainPrimitive,
            SceneInstanceOwner(terrain_root), local, Visibility::Inherited, ChildOf(terrain_root))).id();
        app.update();
        assert_eq!(app.world().get::<Visibility>(replacement), Some(&Visibility::Hidden));
        app.world_mut().resource_mut::<SceneEditorState>().open = false;
        app.update();
        assert!(app.world().get::<InheritedVisibility>(replacement).unwrap().get());

        // 隐藏中的候选批次仍受正式父链控制，眼睛不能让它提前出现。
        app.world_mut().entity_mut(batch).remove::<SubsceneActive>().insert(Visibility::Hidden);
        app.world_mut().resource_mut::<SceneEditorState>().open = true;
        app.update();
        assert!(!app.world().get::<InheritedVisibility>(replacement).unwrap().get());
        assert!(!app.world().get::<InheritedVisibility>(water).unwrap().get());
        assert_eq!(app.world().get::<Visibility>(replacement), Some(&Visibility::Inherited));
    }

    #[test]
    fn author_eyes_release_original_visibility_without_overriding_a_new_formal_hide() {
        let scene = SceneId::parse("SCENE-author-eyes").unwrap();
        let mut app = App::new();
        app.insert_resource(SceneEditorState { open: true, selected_scene_id: Some(scene.clone()), ..default() })
            .init_resource::<LayerCategoryVisibility>();
        feathrise_editor_scene_tree::install_layer_visibility_for_test(&mut app);
        install(&mut app);
        let world = app.world_mut();
        let river = world.spawn((PaintedWaterSurface {
            scene_id: scene.clone(), layer_id: "river".into(), kind: WaterSurfaceKind::River, purpose: PaintedWaterPurpose::Runtime,
        }, Visibility::Inherited)).id();
        let waterfall = world.spawn((PaintedWaterSurface {
            scene_id: scene.clone(), layer_id: "fall".into(), kind: WaterSurfaceKind::Waterfall, purpose: PaintedWaterPurpose::Runtime,
        }, Visibility::Inherited)).id();
        let batch = world.spawn(SubsceneActive).id();
        let reference = world.spawn((SubsceneInstance {
            path: SceneInstancePath::root(scene.clone()).child(SceneInstanceId::parse("ref").unwrap()),
            source_scene_id: SceneId::parse("SCENE-author-eye-reference").unwrap(), generation: 0, batch,
        }, Visibility::Inherited)).id();
        let mut eyes = world.resource_mut::<LayerCategoryVisibility>();
        eyes.set_still_only(&scene, true);
        eyes.set_subscenes_hidden(&scene, true);
        app.update();
        for entity in [river, waterfall, reference] {
            assert_eq!(app.world().get::<Visibility>(entity), Some(&Visibility::Hidden));
        }
        let world = app.world_mut();
        world.entity_mut(waterfall).insert(Visibility::Hidden); // 正式根可能在遮罩期间退役并再次写入 Hidden。
        world.resource_mut::<SceneEditorState>().open = false;
        app.update();
        for entity in [river, reference] {
            assert_eq!(app.world().get::<Visibility>(entity), Some(&Visibility::Inherited));
        }
        assert_eq!(app.world().get::<Visibility>(waterfall), Some(&Visibility::Hidden));
    }

    #[test]
    fn closing_waits_for_bounded_visibility_restore_and_drops_a_removed_component_ticket() {
        let scene = SceneId::parse("SCENE-eye-close").unwrap();
        let mut app = App::new();
        app.insert_resource(SceneEditorState { open: true, selected_scene_id: Some(scene.clone()), ..default() })
            .init_resource::<LayerCategoryVisibility>();
        feathrise_editor_scene_tree::install_layer_visibility_for_test(&mut app);
        install(&mut app);
        let world = app.world_mut();
        world.resource_mut::<LayerCategoryVisibility>().set_still_only(&scene, true);
        let surfaces = (0..65).map(|index| world.spawn((PaintedWaterSurface {
            scene_id: scene.clone(), layer_id: index.to_string(), kind: WaterSurfaceKind::River,
            purpose: PaintedWaterPurpose::Runtime,
        }, Visibility::Inherited)).id()).collect::<Vec<_>>();
        app.update();
        app.update();
        assert_eq!(app.world().resource::<DrawRoots>().covered, surfaces.len());

        let world = app.world_mut();
        world.entity_mut(surfaces[64]).remove::<Visibility>();
        world.resource_mut::<SceneEditorState>().request_close();
        app.update();
        assert!(!app.world().resource::<DrawRoots>().restored());
        app.update();
        assert!(app.world().resource::<DrawRoots>().restored());
        assert!(surfaces[..64].iter().all(|entity| app.world().get::<Visibility>(*entity) == Some(&Visibility::Inherited)));
    }
}
