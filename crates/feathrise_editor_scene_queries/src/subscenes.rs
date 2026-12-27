//! 分帧冻结子场景的正式地表，后台真实求交后按原运行身份复核，父图只选择完整引用。
use bevy::{ecs::{change_detection::Tick, system::SystemParam}, prelude::*};
use feathrise_scene_content::{SceneContentRegistry, SceneId, SceneInstancePlacement, SceneManifestAsset, SceneTerrainKind};
use feathrise_scene::{SubsceneInstance, SubsceneActive, SubsceneRuntimeStatus, ClipmapGroundSnapshot, ClipmapGroundHit, DynamicClipmapGroundSurface, TerrainObjectInstance};
use feathrise_scene_core::residency::{InstanceResourceTable, ResidentSceneToken, SceneResidencyActivity};
use std::{ops::Bound::{Excluded, Unbounded}, sync::Arc};
use feathrise_editor_scene_model::selection::query::{LayerCandidate, LayerTarget};

// 复核沿用捕获预算。任务结果仍由原点击持有，后续点击或切场可以直接撤销它。
const PER_FRAME: usize = 2;

pub enum Progress { More, Current, Stale }

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Epoch {
    resident: Option<ResidentSceneToken>,
    batch: Option<(Entity, Tick)>,
    applied: Option<u64>,
}

#[derive(Default, Clone)]
pub struct Capture {
    cursor: Option<Entity>, complete: bool, entries: Vec<Snapshot>,
    pub(crate) epoch: Option<Epoch>,
    checked: usize,
    pub deferred: Option<Vec<LayerCandidate>>,
    references: Arc<[SceneInstancePlacement]>,
}
#[derive(Clone)]
struct Snapshot {
    entity: Entity,
    instance: SubsceneInstance,
    frame: Mat4,
    ground: Option<ClipmapGroundSnapshot>,
    missing_height: Option<([f32; 2], [f32; 2])>,
}

#[derive(SystemParam)]
pub struct PickActivity<'w, 's> {
    residency: Option<Res<'w, SceneResidencyActivity>>,
    status: Option<Res<'w, SubsceneRuntimeStatus>>,
    active: Query<'w, 's, (Entity, Ref<'static, SubsceneActive>)>,
}
impl PickActivity<'_, '_> {
    pub fn contains(&self, batch: Entity) -> bool {
        self.active.contains(batch)
    }

    /// 网格命中在点击帧就已产生。后台槽仍被占用时，也不能等到首次地面捕获才认领批次。
    pub fn stamp(&self, map: &SceneId, references: &Arc<[SceneInstancePlacement]>) -> Capture {
        if references.is_empty() { return Capture::default(); }
        Capture { epoch: self.epoch(map), references: references.clone(), ..default() }
    }

    // 正式地表内容发布会推进活动标记刻度，即使在复核游标经过后变更也能撤销旧点击。
    // 新候选准备不改变旧批次，整批姿态采用另读运行时公开的修订。
    pub(crate) fn epoch(&self, map: &SceneId) -> Option<Epoch> {
        if self.residency.as_ref().is_some_and(|r| r.switching) { return None; }
        let mut active = self.active.iter();
        let batch = active.next().map(|(entity, marker)| (entity, marker.last_changed()));
        if active.next().is_some() { return None; }
        let applied = if let Some(status) = self.status.as_deref() {
            if status.root_scene_id.as_ref() != Some(map) { return None; }
            Some(status.applied_revision)
        } else { None };
        Some(Epoch { resident: self.residency.as_ref().and_then(|r| r.active), batch, applied })
    }
}

#[derive(SystemParam)]
pub struct PickInputs<'w, 's> {
    activity: PickActivity<'w, 's>,
    surfaces: Option<Res<'w, InstanceResourceTable<DynamicClipmapGroundSurface>>>,
    roots: Query<'w, 's, (&'static SubsceneInstance, &'static GlobalTransform)>,
    terrains: Query<'w, 's, &'static TerrainObjectInstance>,
    sources: Option<Res<'w, InstanceResourceTable<SceneContentRegistry>>>,
    manifests: Option<Res<'w, Assets<SceneManifestAsset>>>,
}
impl PickInputs<'_, '_> {
    /// 仅在本行没有快照时辨认来源。独立网格读自己的定义，旧图读本实例清单，容器不借用子网格。
    fn height_extent(&self, entity: Entity, source: &SceneId) -> Option<([f32; 2], [f32; 2])> {
        if let Ok(terrain) = self.terrains.get(entity) {
            let object = &terrain.definition;
            return (object.enabled && object.terrain.kind == SceneTerrainKind::SparseClipmap)
                .then_some((object.world_min, object.world_max));
        }
        self.sources.as_ref().and_then(|sources| sources.values.get(&entity)?.handles(source))
            .and_then(|handles| self.manifests.as_ref()?.get(&handles.manifest))
            .filter(|manifest| &manifest.id == source && manifest.terrains.is_none()
                && manifest.terrain.kind == SceneTerrainKind::SparseClipmap)
            .map(|manifest| (manifest.world_min, manifest.world_max))
    }

    pub fn capture(&self, map: &SceneId, capture: &mut Capture) -> Progress {
        if capture.references.is_empty() { return Progress::Current; }
        let Some(epoch) = capture.epoch else { return Progress::Stale; };
        if self.activity.epoch(map) != Some(epoch) { return Progress::Stale; }
        if capture.complete { return Progress::Current; }
        let Some(surfaces) = self.surfaces.as_ref() else { capture.complete = true; return Progress::Current; };
        for _ in 0..PER_FRAME {
            let next = match capture.cursor { Some(cursor) => surfaces.values.range((Excluded(cursor), Unbounded)).next(), None => surfaces.values.first_key_value() };
            let Some((&entity, surface)) = next else { capture.complete = true; return Progress::Current; };
            capture.cursor = Some(entity);
            let Ok((instance, global)) = self.roots.get(entity) else { continue; };
            if instance.path.root_scene_id != *map || instance.path.instances.is_empty()
                || epoch.batch.map(|(entity, _)| entity) != Some(instance.batch) { continue; }
            if surface.snapshot.as_ref().is_some_and(|g| g.scene_id != instance.source_scene_id) { return Progress::Stale; }
            capture.entries.push(Snapshot {
                entity, instance: instance.clone(), frame: global.to_matrix(), ground: surface.snapshot.clone(),
                missing_height: if surface.snapshot.is_none() {
                    self.height_extent(entity, &instance.source_scene_id)
                } else { None },
            });
        }
        Progress::More
    }

    pub fn review(&self, map: &SceneId, capture: &mut Capture) -> Progress {
        if capture.references.is_empty() { return Progress::Current; }
        let Some(epoch) = capture.epoch else { return Progress::Stale; };
        if self.activity.epoch(map) != Some(epoch) { return Progress::Stale; }
        let end = (capture.checked + PER_FRAME).min(capture.entries.len());
        for source in &capture.entries[capture.checked..end] {
            let Ok((instance, global)) = self.roots.get(source.entity) else { return Progress::Stale; };
            let Some(surface) = self.surfaces.as_ref().and_then(|table| table.values.get(&source.entity))
                else { return Progress::Stale; };
            if instance.batch != source.instance.batch || instance.generation != source.instance.generation
                || instance.path != source.instance.path || instance.source_scene_id != source.instance.source_scene_id
                || global.to_matrix() != source.frame
                || (source.ground.is_none() && source.missing_height != self.height_extent(source.entity, &instance.source_scene_id))
                || !surface.matches_content(source.ground.as_ref()) {
                return Progress::Stale;
            }
        }
        capture.checked = end;
        if end != capture.entries.len() { return Progress::More; }
        capture.checked = 0; // 画布载入后同一次点击会重新求交，仍须复核整份结果。
        Progress::Current
    }
}
impl Capture {
    /// 正式点击必须取得完整候选。无地形的 GLB 引用可以没有快照，已有地形缺页则不能当作空白。
    pub fn candidates(&self, ray: Ray3d, occlusion: Option<Vec3>) -> Result<Vec<LayerCandidate>, ClipmapGroundHit> {
        let mut hits = std::collections::BTreeMap::<String, f32>::new();
        let mut waiting = false;
        for source in &self.entries {
            if source.ground.is_none() && source.missing_height.is_none() { continue; }
            if !source.frame.is_finite() || source.frame.determinant() == 0.0 {
                return Err(ClipmapGroundHit::Failed);
            }
            let inverse = source.frame.inverse();
            let origin = inverse.transform_point3(ray.origin);
            let Some(direction) = inverse.transform_vector3(*ray.direction).try_normalize() else {
                return Err(ClipmapGroundHit::Failed);
            };
            if !origin.is_finite() { return Err(ClipmapGroundHit::Failed); }
            let Some(ground) = source.ground.as_ref().filter(|ground| ground.ready) else {
                // 尚未发布高度时只用源平面范围排除远处子图。高度和三维覆盖尚不确定，不能用零平面裁剪。
                let extent = source.missing_height.or_else(|| source.ground.as_ref()?.surface_bounds()
                    .map(|(min, max)| (min.xz().to_array(), max.xz().to_array())));
                waiting |= extent.is_none_or(|([x0, z0], [x1, z1])| {
                    crate::terrain_ground::ray_bounds(origin, direction,
                        Vec3::new(x0, f32::NEG_INFINITY, z0), Vec3::new(x1, f32::INFINITY, z1))
                });
                continue;
            };
            let local = match ground.ray_intersection(origin, direction) {
                ClipmapGroundHit::Hit(point) => point,
                ClipmapGroundHit::Miss => continue,
                ClipmapGroundHit::WaitingForHeight => { waiting = true; continue; }
                ClipmapGroundHit::Failed => return Err(ClipmapGroundHit::Failed),
            };
            let distance = ray.origin.distance(source.frame.transform_point3(local));
            if occlusion.is_some_and(|root| distance > ray.origin.distance(root) + 0.02) { continue; }
            hits.entry(source.instance.path.instances[0].to_string()).and_modify(|old| *old = old.min(distance)).or_insert(distance);
        }
        // 与父图一样优先报告失败，其次才是等待。前面已命中的兄弟也不能单独发布。
        if waiting { return Err(ClipmapGroundHit::WaitingForHeight); }
        Ok(hits.into_iter().filter_map(|(id, distance)| {
            let reference = self.references.iter().find(|reference| reference.id.as_str() == id)?;
            Some(LayerCandidate { author_index: None, target: LayerTarget::Subscene(id),
                label: format!("子场景 · {}", reference.label), rank: 0, distance })
        }).collect())
    }
}

#[test]
fn child_ground_never_publishes_partial_hits_or_an_unconfirmed_miss() {
    use feathrise_scene::runtime_test_support;
    use feathrise_scene_content::{SceneInstanceId, SceneInstancePath};

    let root = SceneInstancePath::root(SceneId::parse("MAP-parent").unwrap());
    let source = SceneId::parse("MAP-child").unwrap();
    let references = ["back", "front"].map(|id| SceneInstancePlacement {
        id: SceneInstanceId::parse(id).unwrap(), source_scene_id: source.clone(),
        label: id.into(), transform: default(),
    });
    let ground = runtime_test_support::clipmap_height_query_fixture(source.clone(), 1);
    let entry = |index: usize, frame| Snapshot {
        entity: Entity::PLACEHOLDER, frame, ground: Some(ground.clone()), missing_height: None,
        instance: SubsceneInstance { path: root.child(references[index].id.clone()),
            source_scene_id: source.clone(), generation: 1, batch: Entity::PLACEHOLDER },
    };
    let back = entry(0, Mat4::IDENTITY);
    let mut front = entry(1, Mat4::from_translation(Vec3::Y * 3.));
    front.ground.as_mut().unwrap().ready = false;
    let mut capture = Capture { entries: vec![back], references: references.into(), ..default() };
    let ray = Ray3d::new(Vec3::new(47., 64., 31.), Dir3::NEG_Y);
    assert_eq!(capture.candidates(ray, None).unwrap()[0].target, LayerTarget::Subscene("back".into()));
    assert!(capture.candidates(Ray3d::new(ray.origin, Dir3::Y), None).unwrap().is_empty());
    capture.entries.push(front);
    assert!(matches!(capture.candidates(ray, None), Err(ClipmapGroundHit::WaitingForHeight)));
    capture.entries[1].frame = Mat4::from_translation(Vec3::X * 10_000.);
    assert_eq!(capture.candidates(ray, None).unwrap()[0].target, LayerTarget::Subscene("back".into()));
    capture.entries[1].ground = None;
    capture.entries[1].missing_height = Some(([0., 0.], [64., 64.]));
    assert_eq!(capture.candidates(ray, None).unwrap()[0].target, LayerTarget::Subscene("back".into()));
    capture.entries[1].frame = Mat4::IDENTITY;
    assert!(matches!(capture.candidates(ray, None), Err(ClipmapGroundHit::WaitingForHeight)));
    capture.entries.remove(0);
    assert!(matches!(capture.candidates(ray, None), Err(ClipmapGroundHit::WaitingForHeight)));
    capture.entries[0].frame = Mat4::ZERO;
    assert!(matches!(capture.candidates(ray, None), Err(ClipmapGroundHit::Failed)));
    capture.entries[0].missing_height = None; // 纯 GLB 引用不参与地面求交，网格命中由点击时的射线提供。
    assert!(capture.candidates(ray, None).unwrap().is_empty());
}
