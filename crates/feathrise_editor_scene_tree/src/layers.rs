//! 在正式绘制实体上叠加编辑器眼睛，退役、参与和物理仍由 SDK 持有。

use bevy::{camera::visibility::VisibilitySystems, ecs::{entity_disabling::Disabled, query::Allow}, prelude::*};
use feathrise_scene::{DynamicSceneTerrainPrimitive, PaintedWaterSurface, SubsceneActive, SubsceneInstance, WaterSurfaceKind};
use feathrise_scene_content::{ActiveDynamicScene, TerrainId};
use feathrise_scene_core::residency::{SceneInstanceDetached, SceneInstanceOwner};
use feathrise_editor_scene_model::tree::layers::{ApplyLayerVisibility, DrawRoots, LayerMask, Source};
use std::ops::Bound::{Excluded, Unbounded};

pub fn install(app: &mut App) {
    app.init_resource::<DrawRoots>().init_resource::<LayerMask>()
        .add_observer(register_spline)
        .add_observer(register_subscene)
        .add_observer(register_terrain)
        .add_observer(remove_spline)
        .add_observer(remove_subscene)
        .add_observer(remove_terrain)
        .add_systems(PostUpdate, sync.in_set(ApplyLayerVisibility).before(VisibilitySystems::VisibilityPropagate));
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

fn sync(mask: Res<LayerMask>, mut roots: ResMut<DrawRoots>,
    mut visible: Query<&mut Visibility, Allow<Disabled>>,
    instances: Query<&SubsceneInstance>, active_batches: Query<(), With<SubsceneActive>>,
    terrain_owners: Query<Option<&SceneInstanceOwner>, (Without<SceneInstanceDetached>, Allow<Disabled>)>,
    active_scene: Option<Res<ActiveDynamicScene>>) {
    let scene = mask.scene.as_ref();
    let water = mask.water;
    let subscenes = mask.subscenes;
    let terrain_ids = mask.terrain_hidden.upgrade();
    let terrain = scene.filter(|_| terrain_ids.as_ref().is_some_and(|ids| !ids.is_empty()));
    let terrain_hidden = |id: &TerrainId| terrain_ids.as_ref().is_some_and(|ids| ids.contains(id));
    if !water && !subscenes && terrain.is_none() && roots.covered == 0 { return; }
    let legacy_scene = active_scene.as_ref().and_then(|active| active.scene_id.as_ref());
    let legacy_terrain = terrain.filter(|scene| Some(*scene) == legacy_scene)
        .is_some_and(|_| terrain_hidden(&TerrainId::legacy()));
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
                                .is_some_and(terrain_hidden)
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
