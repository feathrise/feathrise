//! 内置原件在首次候选创建前已经可交互，认领时就要冻结真实图元和资产。
use super::{
    BuiltinProjection, COMPARISON_BYTES_PER_FRAME,
    mesh_asset_versions::MeshAssetVersions,
    mesh_equivalence::{MeshEquivalence, MeshVersions},
};
use bevy::{mesh::VertexAttributeValues, prelude::*, tasks::{AsyncComputeTaskPool, Task, futures::check_ready}};
use feathrise_scene_content::ScenePlacementAssetTarget;
use feathrise_scene_core::placement::ScenePlacementPrimitiveVisual;

pub(super) struct BuiltinSource {
    handle: Handle<Mesh>,
    building: Option<Task<Result<Mesh, String>>>,
    original: Option<Mesh>,
    version: Option<MeshVersions>,
    comparing: Option<MeshEquivalence>,
}

impl BuiltinSource {
    pub(super) fn claim(world: &mut World, target: ScenePlacementAssetTarget, primitive: Entity) -> Result<Self, String> {
        let handle = world.get::<Mesh3d>(primitive).ok_or("内置原图元缺少网格")?.0.clone();
        // 参数立方体在挂载时另写固定十二三角的 UV0。只冻结这 36 对 UV，其他属性由原配方重建。
        let uv = if matches!(target, ScenePlacementAssetTarget::Cuboid { .. }) {
            // 顶点已移交渲染端时无法确认原件，沿用纹理坐标失效的拒绝路径。
            let Some(VertexAttributeValues::Float32x2(uv)) = world.resource::<Assets<Mesh>>().get(&handle)
                .and_then(|mesh| mesh.try_attribute(Mesh::ATTRIBUTE_UV_0).ok()).filter(|uv| uv.len() == 36)
                else { return Err("参数立方体的纹理坐标已失效".into()); };
            Some(uv.clone())
        } else { None };
        let generate = world.resource::<BuiltinProjection>().generate;
        world.resource_mut::<MeshAssetVersions>().watch(handle.id());
        let building = AsyncComputeTaskPool::get().spawn(async move {
            let mut mesh = generate(target.editable_geometry().ok_or("内置网格配方已失效")?);
            if let Some(uv) = uv { mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uv); }
            Ok(mesh)
        });
        Ok(Self { handle, building: Some(building), original: None, version: None, comparing: None })
    }

    pub(super) fn unwatch(&self, world: &mut World) {
        world.resource_mut::<MeshAssetVersions>().unwatch(self.handle.id());
    }

    fn observed(&self, world: &World, primitive: Entity) -> Result<Option<MeshVersions>, String> {
        if world.get::<Mesh3d>(primitive).is_none_or(|mesh| mesh.0 != self.handle)
            || world.get::<ScenePlacementPrimitiveVisual>(primitive).is_none()
            || world.get::<Transform>(primitive) != Some(&Transform::IDENTITY) {
            return Err("内置网格的原始图元已变化".into());
        }
        let meshes = world.get_resource_ref::<Assets<Mesh>>().ok_or("网格资产尚未就绪")?;
        if !meshes.contains(&self.handle) { return Err("内置原网格已移除".into()); }
        let tracker = world.resource::<MeshAssetVersions>();
        if !tracker.caught_up(meshes.last_changed()) { return Ok(None); }
        tracker.pair(self.handle.id(), self.handle.id()).map(Some).ok_or_else(|| "内置网格的来源监听已失效".into())
    }

    pub(super) fn ready(&self, world: &World, primitive: Entity) -> bool {
        self.version.is_some() && self.comparing.is_none() && self.observed(world, primitive) == Ok(self.version)
    }

    // 只有首次认领和版本改变时才分帧比较。原值写回可恢复，比较期间的再次写入从头核验。
    pub(super) fn verify(&mut self, world: &World, primitive: Entity) -> Result<bool, String> {
        let Some(version) = self.observed(world, primitive)? else { return Ok(false); };
        if let Some(task) = self.building.as_mut() {
            let Some(result) = check_ready(task) else { return Ok(false); };
            self.building = None;
            self.original = Some(result?);
        }
        let original = self.original.as_ref().ok_or("内置网格原件未就绪")?;
        let current = world.resource::<Assets<Mesh>>().get(&self.handle).ok_or("内置原网格已移除")?;
        if self.version != Some(version) {
            self.comparing = Some((world.resource::<super::MeshProjection>().compare)(current, original, version)?);
            self.version = Some(version);
        }
        if let Some(proof) = self.comparing.as_mut() {
            if !proof.advance(current, original, version, COMPARISON_BYTES_PER_FRAME)? { return Ok(false); }
            self.comparing = None;
        }
        Ok(true)
    }
}

#[test]
fn extracted_cuboid_uv_cannot_be_claimed_as_an_original() {
    // 顶点已移交渲染端，认领原件应先拒绝读取 UV，不能开始生成或注册监听。
    let mut mesh = Mesh::from(Cuboid::default());
    mesh.take_gpu_data().unwrap();
    let mut world = World::new();
    world.init_resource::<Assets<Mesh>>();
    let handle = world.resource_mut::<Assets<Mesh>>().add(mesh);
    let primitive = world.spawn(Mesh3d(handle)).id();
    let claim = BuiltinSource::claim(&mut world, ScenePlacementAssetTarget::DEFAULT_CUBOID, primitive);
    assert!(claim.is_err_and(|e| e.contains("纹理坐标")));
}

#[test]
fn builtin_without_placement_adapter_cannot_be_wrapped_as_a_glb() {
    let mut world = World::new();
    let root = world.spawn_empty().id();
    let primitive = world.spawn((ScenePlacementPrimitiveVisual, Mesh3d::default(),
        Transform::IDENTITY, Visibility::Inherited, ChildOf(root))).id();
    let mut base = super::NodeSurfaces::begin(&mut world, root).unwrap();
    assert_eq!(base.wrap_step(&mut world).unwrap_err(), "内置网格实例或投影接口不可用");
    assert!(base.unwrap_step(&mut world));
    assert_eq!(world.get::<ChildOf>(primitive).unwrap().parent(), root);
    assert!(world.get::<super::NodeSurfaceGroup>(primitive).is_none());
}
