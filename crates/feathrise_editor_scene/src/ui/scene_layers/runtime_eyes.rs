//! 在正式绘制实体上叠加编辑器眼睛，退役、参与和物理仍由 SDK 持有。

use bevy::{camera::visibility::VisibilitySystems, ecs::{entity_disabling::Disabled, query::Allow}, prelude::*};
use feathrise_scene::{DynamicSceneTerrainPrimitive, PaintedWaterSurface, SubsceneActive, SubsceneInstance, WaterSurfaceKind};
use feathrise_scene_content::{ActiveDynamicScene, SceneId, TerrainId};
use feathrise_scene_core::residency::{SceneInstanceDetached, SceneInstanceOwner};
use std::{collections::BTreeMap, ops::Bound::{Excluded, Unbounded}};

use super::LayerCategoryVisibility;
use crate::resources::SceneEditorState;

enum Source {
    SplineWater(SceneId),
    Subscene(SceneId),
    Terrain,
}

struct DrawRoot {
    source: Source,
    previous: Option<(Visibility, u32)>,
}

#[derive(Resource, Default)]
pub(in crate::ui) struct DrawRoots {
    index: BTreeMap<Entity, DrawRoot>,
    cursor: Option<Entity>,
    covered: usize,
}

impl DrawRoots {
    pub(in crate::ui) fn restored(&self) -> bool { self.covered == 0 }

    fn track(&mut self, entity: Entity, source: Source) {
        if let Some(root) = self.index.get_mut(&entity) {
            root.source = source;
        } else {
            self.index.insert(entity, DrawRoot { source, previous: None });
        }
    }

    fn remove(&mut self, entity: Entity) -> Option<DrawRoot> {
        let root = self.index.remove(&entity)?;
        self.covered -= usize::from(root.previous.is_some());
        Some(root)
    }
}

pub(super) fn install(app: &mut App) {
    app.init_resource::<DrawRoots>()
        .add_observer(register_spline)
        .add_observer(register_subscene)
        .add_observer(register_terrain)
        .add_observer(remove_spline)
        .add_observer(remove_subscene)
        .add_observer(remove_terrain)
        .add_systems(PostUpdate, sync.before(VisibilitySystems::VisibilityPropagate));
}

fn register_spline(event: On<Insert<PaintedWaterSurface>>, water: Query<&PaintedWaterSurface, Allow<Disabled>>,
    mut index: ResMut<DrawRoots>, mut visibility: Query<&mut Visibility, Allow<Disabled>>) {
    if let Ok(surface) = water.get(event.entity) && surface.kind != WaterSurfaceKind::Still {
        index.track(event.entity, Source::SplineWater(surface.scene_id.clone()));
    } else {
        release(&mut index, &mut visibility, event.entity);
    }
}

fn register_subscene(event: On<Insert<SubsceneInstance>>, instances: Query<&SubsceneInstance, Allow<Disabled>>,
    mut index: ResMut<DrawRoots>, mut visibility: Query<&mut Visibility, Allow<Disabled>>) {
    if let Ok(instance) = instances.get(event.entity)
        && instance.path.instances.len() == 1 && instance.path.terrain_id.is_none()
    {
        index.track(event.entity, Source::Subscene(instance.path.root_scene_id.clone()));
    } else {
        release(&mut index, &mut visibility, event.entity);
    }
}

fn register_terrain(event: On<Add<DynamicSceneTerrainPrimitive>>, mut index: ResMut<DrawRoots>) {
    index.track(event.entity, Source::Terrain);
}

fn remove_spline(event: On<Remove<PaintedWaterSurface>>, mut index: ResMut<DrawRoots>,
    mut visibility: Query<&mut Visibility, Allow<Disabled>>) {
    release(&mut index, &mut visibility, event.entity);
}

fn remove_subscene(event: On<Remove<SubsceneInstance>>, mut index: ResMut<DrawRoots>,
    mut visibility: Query<&mut Visibility, Allow<Disabled>>) {
    release(&mut index, &mut visibility, event.entity);
}

fn remove_terrain(event: On<Remove<DynamicSceneTerrainPrimitive>>, mut index: ResMut<DrawRoots>,
    mut visibility: Query<&mut Visibility, Allow<Disabled>>) {
    release(&mut index, &mut visibility, event.entity);
}

fn release(index: &mut DrawRoots, visibility: &mut Query<&mut Visibility, Allow<Disabled>>, entity: Entity) {
    if let Some(mut root) = index.remove(entity) && let Ok(mut visibility) = visibility.get_mut(entity) {
        apply(&mut root.previous, &mut visibility, false);
    }
}

fn apply(ticket: &mut Option<(Visibility, u32)>, visibility: &mut Mut<Visibility>, hidden: bool) {
    if ticket.is_some_and(|(_, tick)| visibility.last_changed().get() != tick) {
        *ticket = None; // 外部在遮罩期间更新了底值，原显隐只能按最新意图归还。
    }
    if hidden && **visibility != Visibility::Hidden {
        let old = **visibility;
        **visibility = Visibility::Hidden;
        *ticket = Some((old, visibility.last_changed().get()));
    } else if !hidden && let Some((old, _)) = ticket.take() {
        **visibility = old;
    }
}

fn sync(editor: Res<SceneEditorState>, eyes: Res<LayerCategoryVisibility>, mut roots: ResMut<DrawRoots>,
    mut visible: Query<&mut Visibility, Allow<Disabled>>,
    instances: Query<&SubsceneInstance>, active_batches: Query<(), With<SubsceneActive>>,
    terrain_owners: Query<Option<&SceneInstanceOwner>, (Without<SceneInstanceDetached>, Allow<Disabled>)>,
    active_scene: Option<Res<ActiveDynamicScene>>) {
    let scene = editor.selected_scene_id.as_ref().filter(|_| editor.open && !editor.close_requested
        && !editor.scene_transition_in_progress);
    let water = scene.is_some_and(|scene| eyes.still_only(scene));
    let subscenes = scene.is_some_and(|scene| eyes.subscenes_hidden(scene));
    let terrain = scene.filter(|_| !editor.terrain_hidden.is_empty());
    if !water && !subscenes && terrain.is_none() && roots.covered == 0 { return; }
    let legacy_scene = active_scene.as_ref().and_then(|active| active.scene_id.as_ref());
    let legacy_terrain = terrain.filter(|scene| Some(*scene) == legacy_scene)
        .is_some_and(|_| editor.terrain_hidden.contains(&TerrainId::legacy()));
    let roots = &mut *roots;
    // 只查增量登记的可视根，限制单帧数值更新并在热替换后重新捕获正式意图。
    for _ in 0..64 {
        let next = match roots.cursor {
            Some(entity) => roots.index.range_mut((Excluded(entity), Unbounded)).next(),
            None => roots.index.iter_mut().next(),
        };
        let Some((&entity, root)) = next else { roots.cursor = None; break; };
        roots.cursor = Some(entity);
        let Ok(mut visibility) = visible.get_mut(entity) else {
            // 正式组件可能在退役时先消失，已经没有可归还的显隐票据。
            roots.covered -= usize::from(root.previous.take().is_some());
            continue;
        };
        let hidden = match &root.source {
            Source::SplineWater(map) => water && Some(map) == scene,
            Source::Subscene(map) => subscenes && Some(map) == scene && instances.get(entity)
                .is_ok_and(|instance| active_batches.contains(instance.batch)),
            Source::Terrain if terrain.is_some() => {
                // 地形容器同时承载水域和植被。仅遮罩网格，并保留正式批次与父级变换。
                match terrain_owners.get(entity) {
                    Ok(Some(owner)) => instances.get(owner.0).is_ok_and(|instance| {
                        terrain == Some(&instance.path.root_scene_id) && instance.path.instances.is_empty()
                            && active_batches.contains(instance.batch) && instance.path.terrain_id.as_ref()
                                .is_some_and(|id| editor.terrain_hidden.contains(id))
                    }),
                    Ok(None) => legacy_terrain,
                    Err(_) => false, // 离屏预热实体需要进入 GPU 管线，不受眼睛控制。
                }
            }
            Source::Terrain => false,
        };
        let covered = root.previous.is_some();
        apply(&mut root.previous, &mut visibility, hidden);
        if root.previous.is_some() != covered {
            if covered { roots.covered -= 1; } else { roots.covered += 1; }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
