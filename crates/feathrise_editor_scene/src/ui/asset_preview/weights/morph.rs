//! 只在点选或笔画请求时，核对目标相机与 Bevy 本帧真正提交的形态缓冲。
//! 主世界不等待 GPU。冻结的动作或静置根一旦换代，旧请求随该手势作废。
use super::{resources::WeightEditor, super::AssetPreviewState};
use bevy::{
    ecs::system::SystemParam,
    mesh::morph::{MeshMorphWeights, MorphWeights, MAX_MORPH_WEIGHTS},
    pbr::{MorphIndices, MorphUniforms, RenderMeshInstances},
    prelude::*,
    render::{
        Extract, ExtractSchedule, Render, RenderApp, RenderSystems, camera::ExtractedCamera,
        sync_world::{MainEntity, RenderEntity}, view::RenderVisibleEntities,
    },
};
use std::sync::{Arc, OnceLock};

#[derive(Resource)]
struct Enabled;

pub(super) fn install(app: &mut App) {
    if let Some(render) = app.get_sub_app_mut(RenderApp) {
        render.add_systems(ExtractSchedule, extract)
            .add_systems(Render, verify.in_set(RenderSystems::Cleanup));
        app.insert_resource(Enabled);
    }
}

struct Row {
    entity: Entity,
    render: Entity,
    mesh: AssetId<Mesh>,
    values: Arc<[f32]>,
}

struct Batch {
    camera: Entity,
    rows: Vec<Row>,
    result: OnceLock<bool>,
}

#[derive(Default)]
pub(super) struct Evidence {
    rows: Vec<Row>,
    pending: Option<Arc<Batch>>,
}

#[derive(SystemParam)]
pub(super) struct Sampler<'w, 's> {
    ready: Option<Res<'w, Enabled>>,
    preview: Option<Res<'w, AssetPreviewState>>,
    viewport: Option<Res<'w, crate::resources::SceneEditorViewportState>>,
    targets: Query<'w, 's, (&'static Mesh3d, &'static MeshMorphWeights)>,
    nodes: Query<'w, 's, &'static MorphWeights>,
    render: Query<'w, 's, &'static RenderEntity>,
}

impl Sampler<'_, '_> {
    fn values(&self, entity: Entity) -> Option<(AssetId<Mesh>, &[f32])> {
        let (mesh, weights) = self.targets.get(entity).ok()?;
        let values = match weights {
            MeshMorphWeights::Reference(parent) => self.nodes.get(*parent).ok()?.weights(),
            MeshMorphWeights::Value { weights } => weights.as_slice(),
        };
        Some((mesh.0.id(), values))
    }

    pub fn sample(&self, evidence: &mut Evidence, entity: Entity) -> Result<Arc<[f32]>, String> {
        let (mesh, values) = self.values(entity).filter(|(_, v)| self.ready.is_some()
            && !v.is_empty() && v.iter().all(|w| w.is_finite())).ok_or("缺少同帧形态权重，无法点选或涂画")?;
        let values: Arc<[f32]> = values.into();
        let render = self.render.get(entity).map_or(Entity::PLACEHOLDER, |id| id.id());
        evidence.rows.push(Row { entity, render, mesh, values: values.clone() });
        Ok(values)
    }

    fn camera(&self) -> Option<Entity> {
        let preview = self.preview.as_ref()?;
        let camera = if preview.scene_tool_active() { self.viewport.as_ref()?.camera } else { preview.camera? };
        Some(self.render.get(camera).ok()?.id())
    }

    // 每批沿用关节采集的逐帧预算。渲染端只回传本次请求，不保留上一帧的通过标记。
    pub fn confirmed(&self, evidence: &mut Evidence) -> Result<bool, String> {
        if let Some(batch) = &evidence.pending {
            let Some(&ok) = batch.result.get() else { return Ok(false) };
            if !ok || self.camera() != Some(batch.camera) || batch.rows.iter().any(|row|
                self.values(row.entity) != Some((row.mesh, row.values.as_ref()))) {
                return Err("视口或形态权重已变化，请待画面稳定后重试".into());
            }
            evidence.pending = None;
        }
        if evidence.rows.is_empty() { return Ok(true); }
        evidence.pending = Some(Arc::new(Batch {
            camera: self.camera().ok_or("当前调权视口尚未就绪")?,
            rows: std::mem::take(&mut evidence.rows),
            result: OnceLock::new(),
        }));
        Ok(false)
    }
}

#[derive(Resource)]
struct Request(Arc<Batch>);

fn extract(mut commands: Commands, state: Extract<Option<Res<WeightEditor>>>) {
    if let Some(batch) = state.as_ref().and_then(|s| s.capture.as_ref())
        .and_then(|s| s.evidence().pending.as_ref()).filter(|batch| batch.result.get().is_none()) {
        commands.insert_resource(Request(batch.clone()));
    }
}

/// storage 描述符使用 float 下标，uniform 的动态偏移量已经是字节数。
pub(super) fn offset(indices: &MorphIndices, uniforms: &MorphUniforms, entity: Entity, count: usize) -> Option<u64> {
    let entity = MainEntity::from(entity);
    match indices {
        MorphIndices::Uniform { current, .. } => (count <= MAX_MORPH_WEIGHTS)
            .then_some(u64::from(current.get(&entity)?.index)),
        MorphIndices::Storage { gpu_descriptor_indices, .. } => {
            let index = gpu_descriptor_indices.get(&entity)?.0 as usize;
            let descriptor = uniforms.descriptors_buffer.as_ref()?.values().get(index)?;
            (descriptor.weight_count as usize == count).then_some(u64::from(descriptor.current_weights_offset) * 4)
        }
    }
}

fn matches_row(row: &Row, view: &RenderVisibleEntities, instances: &RenderMeshInstances,
    indices: &MorphIndices, uniforms: &MorphUniforms) -> bool {
    let entity = MainEntity::from(row.entity);
    if instances.mesh_asset_id(entity) != Some(row.mesh)
        || !view.get::<Mesh3d>().is_some_and(|visible| visible.entity_pair_is_visible(row.render, entity))
    { return false; }
    let Some(bytes) = offset(indices, uniforms, row.entity, row.values.len()) else { return false };
    let start = (bytes / 4) as usize;
    uniforms.current_buffer.buffer().is_some()
        && uniforms.current_buffer.values().get(start..start + row.values.len()) == Some(row.values.as_ref())
}

fn verify(mut commands: Commands, request: Option<Res<Request>>,
    cameras: Query<&RenderVisibleEntities, With<ExtractedCamera>>,
    instances: Option<Res<RenderMeshInstances>>, indices: Option<Res<MorphIndices>>, uniforms: Option<Res<MorphUniforms>>) {
    let Some(request) = request else { return };
    let batch = &request.0;
    let ok = match (cameras.get(batch.camera), instances, indices, uniforms) {
        (Ok(view), Some(instances), Some(indices), Some(uniforms)) =>
            batch.rows.iter().all(|row| matches_row(row, view, &instances, &indices, &uniforms)),
        _ => false,
    };
    let _ = batch.result.set(ok);
    commands.remove_resource::<Request>();
}

#[cfg(test)]
pub(super) fn check_rendered(app: &mut App, entity: Entity, expected: f32) {
    let mut row = Row { entity, mesh: app.world().get::<Mesh3d>(entity).unwrap().0.id(),
        render: app.world().get::<RenderEntity>(entity).map_or(Entity::PLACEHOLDER, |id| id.id()),
        values: Arc::from([expected]) };
    let world = app.sub_app_mut(RenderApp).world_mut();
    let mut cameras = world.query_filtered::<&RenderVisibleEntities, With<ExtractedCamera>>();
    let count = |cameras: &mut QueryState<&RenderVisibleEntities, With<ExtractedCamera>>, row: &Row| {
        cameras.iter(world).filter(|view| matches_row(row, view, world.resource(), world.resource(), world.resource())).count()
    };
    assert_eq!(count(&mut cameras, &row), 1, "只有对应相机应承认这个实体和形态");
    row.values = Arc::from([expected + 1.0]);
    assert_eq!(count(&mut cameras, &row), 0, "错误权重不能通过绘制核对");
}
