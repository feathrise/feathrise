//! 地面查询只借用 SDK 正式发布的同代快照。静态地形对象 BVH 只过滤空间候选，最终命中始终来自实际GLB/Clipmap/体素三角面。
use bevy::prelude::*;
use feathrise_scene_content::{SceneId, SceneTerrainObject, TerrainId};
use feathrise_scene::{ClipmapGroundHit, TerrainGroundEpoch, TerrainQueryGeometry, TerrainSurfaceVersion,
    terrain_ray::{Geometry, TerrainSolver}};
use std::sync::Arc;

pub type SurfaceInput = (Arc<SceneTerrainObject>, TerrainQueryGeometry, TerrainSurfaceVersion);
struct Surface { id: TerrainId, definition: Option<Arc<SceneTerrainObject>>, query: TerrainQueryGeometry, geometry_revision: [u8; 32], min: Vec3, max: Vec3 }
struct Node { min: Vec3, max: Vec3, children: Option<(usize, usize)>, range: std::ops::Range<usize> }

pub use feathrise_scene::terrain_ray::PaintSurface;

type Visible = (Option<(TerrainId, Vec3)>, Result<(), ClipmapGroundHit>);
type Support<'a> = Result<Option<(&'a TerrainId, Vec3)>, ClipmapGroundHit>;

/// 后台刷新时冻结一次操作表。分派在整次 BVH 遍历之外，不在候选、顶点或像素循环内。
pub struct GroundOperations {
    bounds: fn(Geometry<'_>) -> Option<(Vec3, Vec3)>,
    visibility: fn(&TerrainGroundSnapshot, Vec3, Vec3, &std::collections::BTreeSet<TerrainId>) -> Visible,
    support: for<'a> fn(&'a TerrainGroundSnapshot, f32, f32, Option<f32>, Option<&TerrainId>) -> Support<'a>,
    follow: fn(Geometry<'_>, Vec3, Vec2) -> ClipmapGroundHit,
    #[cfg(any(test, feature = "test-support", feature = "validation"))]
    report: fn(&TerrainQueryGeometry, Vec3, Vec3) -> serde_json::Value,
}

impl GroundOperations {
    pub const fn new<S: TerrainSolver>() -> Self {
        Self {
            bounds: S::mesh_bounds,
            visibility: TerrainGroundSnapshot::visibility_with::<S>,
            support: TerrainGroundSnapshot::support_with::<S>,
            follow: S::sample_support_along_surface,
            #[cfg(any(test, feature = "test-support", feature = "validation"))]
            report: query_report::<S>,
        }
    }
}

#[cfg(any(test, feature = "runtime_test_support"))]
const TEST_SOLVER: &GroundOperations = &GroundOperations::new::<feathrise_scene_queries::TerrainObjectRaySnapshot>();

pub struct TerrainGroundSnapshot {
    solver: &'static GroundOperations,
    pub scene_id: SceneId,
    pub revision: u64,
    pub generation: u64,
    pub epoch: TerrainGroundEpoch,
    content: Arc<()>,
    objects: Arc<[SceneTerrainObject]>,
    pub versions: Vec<TerrainSurfaceVersion>,
    surfaces: Vec<Surface>,
    nodes: Vec<Node>,
    pub bindings: feathrise_scene_content::TerrainBindingIndex,
    by_id: std::collections::BTreeMap<TerrainId, usize>,
}
impl TerrainGroundSnapshot {
    #[cfg(any(test, feature = "test-support", feature = "validation"))]
    pub fn validation_query_report(&self, query: &TerrainQueryGeometry, origin: Vec3, direction: Vec3) -> serde_json::Value {
        (self.solver.report)(query, origin, direction)
    }

    /// 只持有内容凭据，不固定整张旧索引。相机翻页后允许排队的点击在新页面上重试。
    pub fn content_ticket(&self) -> Arc<()> { self.content.clone() }

    /// 表与索引一同冻结，换表后旧索引和点击票据都须撤回。
    pub fn uses_solver(&self, solver: &GroundOperations) -> bool {
        std::ptr::eq(self.solver, solver)
    }

    /// 作者清单换代在主线程只核对来源。相机换页会替换查询快照，但不会替换作者清单。
    pub fn uses_manifest(&self, objects: &Arc<[SceneTerrainObject]>) -> bool {
        Arc::ptr_eq(&self.objects, objects)
    }

    /// 视口候选卡可以跨帧停留，只保留点击时的活动代次和轻量内容凭据。
    pub fn matches_ticket(&self, epoch: TerrainGroundEpoch, content: &Arc<()>) -> bool {
        self.epoch == epoch && Arc::ptr_eq(&self.content, content)
    }

    pub fn same_ground(&self, other: &Self) -> bool {
        self.scene_id == other.scene_id && self.revision == other.revision
            && self.matches_ticket(other.epoch, &other.content)
    }

    /// 输入回归接入真实查询快照与独立场景代次，不伪造命中或作者页完成状态。
    #[cfg(any(test, feature = "runtime_test_support"))]
    pub fn test_queries(
        map: SceneId,
        generation: u64,
        sources: impl IntoIterator<Item = (TerrainId, feathrise_scene_content::TerrainObjectTransform, TerrainQueryGeometry, [u8; 32])>,
    ) -> Arc<Self> {
        let mut result = Self { solver: TEST_SOLVER, scene_id: map, revision: 0, generation, epoch: Default::default(), content: Arc::new(()), objects: Default::default(), versions: Vec::new(),
            surfaces: Vec::new(), nodes: Vec::new(), bindings: Default::default(), by_id: Default::default() };
        for (id, pose, query, geometry_revision) in sources {
            let (min, max) = (TEST_SOLVER.bounds)((&query).into()).expect("自有查询夹具必须具有完整几何范围");
            result.bindings.insert(id.clone(), pose);
            result.surfaces.push(Surface { id, definition: None, query, geometry_revision,
                min: min - Vec3::splat(0.01), max: max + Vec3::splat(0.01) });
        }
        if !result.surfaces.is_empty() { result.branch(0..result.surfaces.len()); }
        result.by_id = result.surfaces.iter().enumerate().map(|(index, surface)| (surface.id.clone(), index)).collect();
        Arc::new(result)
    }
    #[cfg(any(test, feature = "runtime_test_support"))]
    pub fn test_meshes(map:SceneId, objects:&[SceneTerrainObject], collider:avian3d::prelude::Collider)->Arc<Self> {
        let mut result=Self {solver: TEST_SOLVER, scene_id: map,revision:0,generation:0,epoch: Default::default(), content: Arc::new(()), objects: Default::default(), versions:Vec::new(),surfaces:Vec::new(),nodes:Vec::new(),bindings:Default::default(),by_id:Default::default()};
        for object in objects {
            let query=TerrainQueryGeometry::Mesh(collider.clone(),feathrise_scene_core::residency::SceneSourceFrame::from_transform(object.transform.as_transform()));
            let (min,max)=(TEST_SOLVER.bounds)((&query).into()).unwrap();
            result.bindings.insert(object.id.clone(),object.transform);
            result.surfaces.push(Surface {id:object.id.clone(),definition:Some(Arc::new(object.clone())),query,geometry_revision:[0;32],min:min-Vec3::splat(0.01),max:max+Vec3::splat(0.01)});
        }
        if !result.surfaces.is_empty() {result.branch(0..result.surfaces.len());}
        result.by_id=result.surfaces.iter().enumerate().map(|(i,s)|(s.id.clone(),i)).collect();Arc::new(result)
    }
    #[cfg(any(test, feature = "runtime_test_support"))]
    pub fn empty(map:SceneId,revision:u64)->Arc<Self> {Self::refresh(TEST_SOLVER,None,map,revision,Default::default(),Vec::new(),Default::default()).unwrap()}
    /// 回归测试同样使用真实Collider查询，避免用假高度返回值掩盖跨层错误。
    #[cfg(any(test, feature = "runtime_test_support"))]
    pub fn test_mesh(map: SceneId, id: TerrainId, pose: feathrise_scene_content::TerrainObjectTransform,
        collider: avian3d::prelude::Collider) -> Arc<Self> {
        let query = TerrainQueryGeometry::Mesh(collider, feathrise_scene_core::residency::SceneSourceFrame::from_transform(pose.as_transform()));
        let (min, max) = (TEST_SOLVER.bounds)((&query).into()).unwrap();
        let mut result = Self {solver: TEST_SOLVER, scene_id: map, revision:0, generation:0, epoch: Default::default(), content: Arc::new(()), objects: Default::default(), versions:Vec::new(),
            surfaces:vec![Surface{id:id.clone(),definition:None,query,geometry_revision:[0;32],min:min-Vec3::splat(0.01),max:max+Vec3::splat(0.01)}],
            nodes:Vec::new(),bindings:Default::default(),by_id:std::collections::BTreeMap::from([(id.clone(),0)])};
        result.bindings.insert(id,pose);result.branch(0..1);Arc::new(result)
    }
    /// 只在原有后台任务中逐项比较。换页更新查询窗口，换批、碰撞换代和姿态变化都撤销内容凭据。
    pub fn refresh(
        solver: &'static GroundOperations,
        current: Option<Arc<Self>>, map: SceneId, revision: u64,
        objects: Arc<[SceneTerrainObject]>, inputs: Vec<SurfaceInput>, epoch: TerrainGroundEpoch,
    ) -> Result<Arc<Self>, String> {
        let previous = current.filter(|old| old.scene_id == map);
        let mut generation = previous.as_ref().map_or(1, |old| old.generation.wrapping_add(1));
        let mut content = None;
        if let Some(old) = previous
            && old.uses_solver(solver) && old.epoch == epoch && old.versions.len() == inputs.len()
            && old.uses_manifest(&objects)
            && old.versions.iter().zip(&inputs).all(|(v, (_, _, next))| v.same_content(next))
        {
            generation = old.generation;
            if old.revision == revision {
                if old.versions.iter().zip(&inputs).all(|(v, (_, _, next))| v == next) {
                    return Ok(old);
                }
                content = Some(old.content_ticket());
            }
        }
        if inputs.len() != objects.iter().filter(|object| object.enabled).count() {
            return Err("活动地形集合尚未与作者清单一致".into());
        }
        let versions = inputs.iter().map(|(_, _, version)| version.clone()).collect();
        let mut indexed = std::collections::BTreeMap::new();
        for (definition, query, version) in inputs { indexed.insert(definition.id.clone(), (definition, query, version)); }
        let mut result = Self { solver, scene_id: map, revision, generation, epoch, content: content.unwrap_or_default(), objects: objects.clone(), versions, surfaces: Vec::new(), nodes: Vec::new(), bindings: Default::default(), by_id: Default::default() };
        for object in objects.iter().filter(|object| object.enabled) {
            let (definition, query, version) = indexed.remove(&object.id).ok_or("地形对象尚未完整就绪")?;
            if *definition != *object { return Err("地形对象仍在采用上一作者版本".into()); }
            let matrix = object.transform.as_transform().to_matrix();
            let frame = match &query { TerrainQueryGeometry::Clipmap(_, f) | TerrainQueryGeometry::Mesh(_, f) => f };
            if matrix != frame.source_to_world { return Err("地形姿态尚未完整采用".into()); }
            result.bindings.insert(object.id.clone(), object.transform);
            let local_min = object.voxel.as_ref().map_or(Vec3::new(object.world_min[0], object.terrain.base_height, object.world_min[1]), |v| Vec3::from_array(v.min));
            let local_max = object.voxel.as_ref().map_or(Vec3::new(object.world_max[0], object.terrain.base_height + object.terrain.height_scale, object.world_max[1]), |v| Vec3::from_array(v.max));
            let mut min = Vec3::splat(f32::INFINITY); let mut max = Vec3::splat(f32::NEG_INFINITY);
            for bits in 0..8 {
                let point = matrix.transform_point3(Vec3::new(if bits & 1 == 0 { local_min.x } else { local_max.x },
                    if bits & 2 == 0 { local_min.y } else { local_max.y }, if bits & 4 == 0 { local_min.z } else { local_max.z }));
                min = min.min(point); max = max.max(point);
            }
            if let Some((actual_min,actual_max)) = (solver.bounds)((&query).into()) { min=min.min(actual_min);max=max.max(actual_max); }
            result.surfaces.push(Surface { id: object.id.clone(), definition:Some(definition), query, geometry_revision:version.geometry_revision(), min: min - Vec3::splat(0.01), max: max + Vec3::splat(0.01) });
        }
        if !result.surfaces.is_empty() { result.branch(0..result.surfaces.len()); }
        result.by_id = result.surfaces.iter().enumerate().map(|(index,surface)|(surface.id.clone(),index)).collect();
        Ok(Arc::new(result))
    }
    fn branch(&mut self, range: std::ops::Range<usize>) -> usize {
        let mut min = Vec3::splat(f32::INFINITY); let mut max = Vec3::splat(f32::NEG_INFINITY);
        for surface in &self.surfaces[range.clone()] { min = min.min(surface.min); max = max.max(surface.max); }
        let index = self.nodes.len();
        self.nodes.push(Node { min, max, children: None, range: range.clone() });
        if range.len() > 4 {
            let extent = max - min;
            let axis = if extent.x >= extent.z { 0 } else { 2 };
            let middle = range.start + range.len() / 2;
            self.surfaces[range.clone()].select_nth_unstable_by(range.len() / 2,
                |a, b| (a.min[axis] + a.max[axis]).total_cmp(&(b.min[axis] + b.max[axis])));
            let left = self.branch(range.start..middle); let right = self.branch(middle..range.end);
            self.nodes[index].children = Some((left, right));
        }
        index
    }
    /// 空场景与对象之间的空隙返回None。此方法供单飞后台光标使用。
    #[cfg(any(test, feature = "runtime_test_support"))]
    pub fn ray(&self, origin: Vec3, direction: Vec3) -> Option<(TerrainId, Vec3)> {
        self.ray_visible(origin,direction,&Default::default())
    }
    /// 悬停与落笔共用同一次 BVH 遍历。即使上层缺页，也能保留已命中的悬停反馈。
    pub fn ray_visibility(&self, origin: Vec3, direction: Vec3, hidden: &std::collections::BTreeSet<TerrainId>)
        -> Visible {
        (self.solver.visibility)(self, origin, direction, hidden)
    }

    /// 笔触遮挡检测在每个候选像素执行，执行库直接指定同一求解器，避免逐点间接调用。
    pub fn visibility_with<S: TerrainSolver>(&self, origin: Vec3, direction: Vec3,
        hidden: &std::collections::BTreeSet<TerrainId>) -> Visible {
        if !origin.is_finite() || direction.try_normalize().is_none() {
            return (None, Err(ClipmapGroundHit::Failed));
        }
        let mut nearest = None;
        let mut closest = f32::INFINITY;
        let mut complete = Ok(());
        self.visit(origin, direction, |surface| {
            if hidden.contains(&surface.id) { return; }
            match S::ray_status((&surface.query).into(), origin, direction) {
                ClipmapGroundHit::Hit(point) => {
                    let distance = origin.distance_squared(point);
                    if distance < closest {
                        closest = distance;
                        nearest = Some((&surface.id, point));
                    }
                }
                ClipmapGroundHit::Failed => complete = Err(ClipmapGroundHit::Failed),
                ClipmapGroundHit::WaitingForHeight if complete.is_ok() => {
                    complete = Err(ClipmapGroundHit::WaitingForHeight);
                }
                _ => {}
            }
        });
        (nearest.map(|(id, point)| (id.clone(), point)), complete)
    }

    /// 编辑器隐藏只裁剪拾取候选；玩法承托查询继续使用完整真实地形集合。
    pub fn ray_visible(&self, origin: Vec3, direction: Vec3, hidden: &std::collections::BTreeSet<TerrainId>) -> Option<(TerrainId, Vec3)> {
        self.ray_visibility(origin, direction, hidden).0
    }

    /// 批量刷草遇到遮挡候选缺页也必须等待，不能把“尚未读到上层”当作下层可见。
    pub fn ray_visible_checked(&self, origin: Vec3, direction: Vec3, hidden: &std::collections::BTreeSet<TerrainId>)
        -> Result<Option<(TerrainId, Vec3)>, ClipmapGroundHit> {
        let (visible, complete) = self.ray_visibility(origin, direction, hidden);
        complete.map(|()| visible)
    }
    /// 所选落点冻结承托层参考高度；洞底和下层地形不会再次跳到上方地形。
    pub fn support(&self, x: f32, z: f32, reference: Option<f32>) -> Option<f32> {
        match self.support_status(x,z,reference) { feathrise_scene::ClipmapGroundHit::Hit(point)=>Some(point.y), _=>None }
    }
    /// 关联记录只允许原承托对象提供地面；叠层移动、删岛不会重新绑定到同XZ的另一层。
    pub fn support_on(&self, id: &TerrainId, x: f32, z: f32, reference: f32) -> feathrise_scene::ClipmapGroundHit {
        self.support_point(x, z, Some(reference), Some(id))
    }

    /// 同一对象的吸附只借用命中快照，不在后台额外拷贝高度页。
    pub fn follow_surface(&self, id: &TerrainId, point: Vec3, target_xz: Vec2) -> ClipmapGroundHit {
        let Some(&index) = self.by_id.get(id) else { return ClipmapGroundHit::Miss; };
        (self.solver.follow)((&self.surfaces[index].query).into(), point, target_xz)
    }
    /// 后台散布与五点地基记录实际命中的稳定对象身份，不根据初始场景范围猜承托物。
    pub fn support_identity(&self, x:f32,z:f32,reference:Option<f32>) -> Result<Option<(TerrainId,f32)>,String> {
        match (self.solver.support)(self, x, z, reference, None) {
            Ok(hit) => Ok(hit.map(|(id, point)| (id.clone(), point.y))),
            Err(ClipmapGroundHit::WaitingForHeight) => Err("承托高度页尚未完整就绪".into()),
            Err(_) => Err("承托地形查询失败".into()),
        }
    }
    pub fn bind(&self,id:&TerrainId,pose:feathrise_scene_content::TerrainObjectTransform)->Result<feathrise_scene_content::SceneTerrainBinding,String> {
        feathrise_scene_content::SceneTerrainBinding::capture(id.clone(),self.bindings.pose(id).ok_or("所选承托地形已不存在")?,pose)
    }
    /// 冻结单对象真实查询供作者后台投射；只克隆Collider/高度页共享句柄。
    pub fn object_query(&self,id:&TerrainId)->Option<TerrainQueryGeometry> {
        self.by_id.get(id).map(|index|self.surfaces[*index].query.clone())
    }
    /// 按压意图只冻结所选对象的内容和姿态；全场查询页版本仍由光标完成门单独核对。
    pub fn object_paint_identity(&self, id: &TerrainId) -> Option<([u8; 32], Mat4)> {
        let surface = self.surfaces.get(*self.by_id.get(id)?)?;
        let frame = match &surface.query {
            TerrainQueryGeometry::Clipmap(_, frame) | TerrainQueryGeometry::Mesh(_, frame) => frame,
        };
        Some((surface.geometry_revision, frame.source_to_world))
    }
    /// 场景库单测通过 test-support 访问只读快照，依赖库不会继承调用方的 cfg(test)。
    #[cfg(any(test, feature = "test-support", feature = "validation"))]
    pub fn clipmap_snapshot_for_validation(&self, id: &TerrainId) -> Option<&feathrise_scene::ClipmapGroundSnapshot> {
        match &self.surfaces.get(*self.by_id.get(id)?)?.query {
            TerrainQueryGeometry::Clipmap(snapshot, _) => Some(snapshot),
            TerrainQueryGeometry::Mesh(..) => None,
        }
    }
    /// 单测与显式实窗诊断在后台比较BVH候选和真实面命中，不改变原拾取或隐藏状态。
    #[cfg(any(test, feature = "test-support", feature = "validation"))]
    pub fn validation_ray_trace(&self, id: &TerrainId, origin: Vec3, direction: Vec3,
        hidden: &std::collections::BTreeSet<TerrainId>) -> serde_json::Value {
        use serde_json::json;
        let mut visited = Vec::new();
        self.visit(origin, direction, |surface| {
            if visited.len() < 16 { visited.push(surface.id.as_str().to_owned()); }
        });
        let surface = self.by_id.get(id).map(|index| &self.surfaces[*index]);
        let hit = |value: Option<(TerrainId, Vec3)>| value.map(|(id, point)|json!({"terrain":id.as_str(),"point":point.to_array()}));
        json!({"scene":self.scene_id.as_str(),"revision":self.revision,"generation":self.generation,
            "surface_count":self.surfaces.len(),"node_count":self.nodes.len(),"visited":visited,
            "hidden":hidden.iter().take(16).map(|id|id.as_str()).collect::<Vec<_>>(),"target_hidden":hidden.contains(id),
            "root_bounds":self.nodes.first().map(|node|json!({"min":node.min.to_array(),"max":node.max.to_array(),
                "intersects":ray_bounds(origin,direction,node.min,node.max)})),
            "target_bounds":surface.map(|surface|json!({"min":surface.min.to_array(),"max":surface.max.to_array(),
                "intersects":ray_bounds(origin,direction,surface.min,surface.max)})),
            "visible_hit":hit(self.ray_visible(origin,direction,hidden)),
            "unfiltered_hit":hit(self.ray_visible(origin,direction,&Default::default()))})
    }
    /// 根编辑器只捕获本场景的已采用对象；公共查询仍携带完整运行地址供异步结果核对。
    pub fn object_surface(&self, id: &TerrainId) -> Option<PaintSurface> {
        let surface = &self.surfaces[*self.by_id.get(id)?];
        Some(PaintSurface {
            instance_path: feathrise_scene_content::SceneInstancePath::root(self.scene_id.clone()).terrain(id.clone()),
            geometry_revision: surface.geometry_revision,
            geometry: surface.query.clone(),
        })
    }
    /// 由完整查询快照缓存的世界包围换回源坐标；固定八角，不在显示帧扫描高度或网格。
    /// 范围可保守外扩，必须包含超过旧编码域的山顶和深坑，变换预览可再应用新姿态。
    pub fn local_bounds(&self, id: &TerrainId) -> Option<(Vec3, Vec3)> {
        let surface = &self.surfaces[*self.by_id.get(id)?];
        let frame = match &surface.query {
            TerrainQueryGeometry::Clipmap(_, frame) | TerrainQueryGeometry::Mesh(_, frame) => frame,
        };
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        for bits in 0..8 {
            let point = frame.to_local(Vec3::new(
                if bits & 1 == 0 { surface.min.x } else { surface.max.x },
                if bits & 2 == 0 { surface.min.y } else { surface.max.y },
                if bits & 4 == 0 { surface.min.z } else { surface.max.z },
            ));
            min = min.min(point); max = max.max(point);
        }
        (min.is_finite() && max.is_finite()).then_some((min, max))
    }
    /// 只在光标后台槽查询射线扇的局部BVH候选；潜在遮挡也断线，禁止穿过另一网格补刷。
    pub fn paint_segment_unobstructed(&self, owner: &TerrainId, from: Vec3, to: Vec3,
        camera: Mat4, orthographic: bool, hidden: &std::collections::BTreeSet<TerrainId>) -> bool {
        let eye = camera.w_axis.truncate();
        let direction = camera.transform_vector3(Vec3::NEG_Z).normalize_or_zero();
        let origin = |point: Vec3| if orthographic {
            point - direction * ((point - eye).dot(direction).max(0.0) + 0.1)
        } else { eye };
        let triangles = [[origin(from), from, to], [origin(from), origin(to), to]];
        let intersects = |min, max| triangles.iter().any(|triangle|
            triangle_intersects_bounds(*triangle, min, max));
        let mut stack = Vec::from([0]);
        while let Some(index) = stack.pop() {
            let Some(node) = self.nodes.get(index) else { continue; };
            if !intersects(node.min, node.max) { continue; }
            if let Some((left, right)) = node.children { stack.push(left); stack.push(right); }
            else if self.surfaces[node.range.clone()].iter().any(|surface|
                surface.id != *owner && !hidden.contains(&surface.id) && intersects(surface.min, surface.max)) {
                return false;
            }
        }
        true
    }
    /// 跨网格起笔按已勾选ID直达同代表面定义，不在输入帧扫描整个场景的网格清单。
    pub fn object_definition(&self,id:&TerrainId)->Option<&Arc<SceneTerrainObject>> {
        self.surfaces.get(*self.by_id.get(id)?)?.definition.as_ref()
    }
    pub fn support_status(&self, x: f32, z: f32, reference: Option<f32>) -> ClipmapGroundHit {
        self.support_point(x, z, reference, None)
    }
    fn support_point(&self, x: f32, z: f32, reference: Option<f32>, only: Option<&TerrainId>) -> ClipmapGroundHit {
        match (self.solver.support)(self, x, z, reference, only) {
            Ok(Some((_, point))) => ClipmapGroundHit::Hit(point),
            Ok(None) => ClipmapGroundHit::Miss,
            Err(status) => status,
        }
    }

    /// 高度与绑定身份取自同一次求交。上层查询未完成或失败时，不能让下层的有效命中冒领承托。
    pub(crate) fn support_with<'a, S: TerrainSolver>(&'a self, x: f32, z: f32, reference: Option<f32>,
        only: Option<&TerrainId>) -> Support<'a> {
        if !x.is_finite() || !z.is_finite() || reference.is_some_and(|height| !height.is_finite()) {
            return Err(ClipmapGroundHit::Failed);
        }
        let Some(root) = self.nodes.first() else { return Ok(None); };
        let origin = Vec3::new(x, reference.unwrap_or(root.max.y + 1.0), z);
        let mut highest: Option<(&TerrainId, Vec3)> = None;
        let mut incomplete = None;
        let mut consider = |surface: &'a Surface, depth: f32| {
            match S::support_below_status((&surface.query).into(), origin, depth) {
                ClipmapGroundHit::Hit(point) if highest.is_none_or(|(_, old)| point.y > old.y) => {
                    highest = Some((&surface.id, point));
                }
                ClipmapGroundHit::Failed => incomplete = Some(ClipmapGroundHit::Failed),
                ClipmapGroundHit::WaitingForHeight if incomplete.is_none() => {
                    incomplete = Some(ClipmapGroundHit::WaitingForHeight);
                }
                _ => {}
            }
        };
        if let Some(id) = only {
            // 已绑定对象仍按稳定 ID 直达；使用它自己的下界，绝不改选另一层。
            let Some(&index) = self.by_id.get(id) else { return Ok(None); };
            let surface = &self.surfaces[index];
            consider(surface, (origin.y - surface.min.y + 1.0).max(0.0));
        } else {
            let depth = (origin.y - root.min.y + 1.0).max(0.0);
            self.visit(origin, Vec3::NEG_Y, |surface| consider(surface, depth));
        }
        incomplete.map_or(Ok(highest), Err)
    }

    fn visit<'a>(&'a self, origin: Vec3, direction: Vec3, mut use_surface: impl FnMut(&'a Surface)) {
        if self.nodes.is_empty() || !origin.is_finite() || !direction.is_finite() { return; }
        let mut stack = vec![0];
        while let Some(index) = stack.pop() {
            let node = &self.nodes[index];
            if !ray_bounds(origin, direction, node.min, node.max) { continue; }
            if let Some((left, right)) = node.children { stack.push(right); stack.push(left); }
            else { for surface in &self.surfaces[node.range.clone()] {
                if ray_bounds(origin, direction, surface.min, surface.max) { use_surface(surface); }
            } }
        }
    }
}
pub(crate) fn ray_bounds(origin: Vec3, direction: Vec3, min: Vec3, max: Vec3) -> bool {
    let mut near: f32 = 0.0; let mut far = f32::INFINITY;
    for axis in 0..3 {
        if direction[axis].abs() < 1e-8 { if origin[axis] < min[axis] || origin[axis] > max[axis] { return false; } }
        else {
            let a = (min[axis] - origin[axis]) / direction[axis]; let b = (max[axis] - origin[axis]) / direction[axis];
            near = near.max(a.min(b)); far = far.min(a.max(b));
            if near > far { return false; }
        }
    }
    true
}

/// 相机到整段笔迹形成的射线扇与其他对象包围盒相交时保守断线；不只检查两端可见性。
fn triangle_intersects_bounds(
    triangle: [Vec3; 3],
    minimum: Vec3,
    maximum: Vec3,
) -> bool {
    let center = (minimum + maximum) * 0.5;
    let half = (maximum - minimum) * 0.5;
    let points = triangle.map(|point| point - center);
    let edges = [
        points[1] - points[0],
        points[2] - points[1],
        points[0] - points[2],
    ];
    let separated = |axis: Vec3| {
        let projections = points.map(|point| axis.dot(point));
        let radius = half.dot(axis.abs());
        projections.into_iter().fold(f32::INFINITY, f32::min) > radius + 1.0e-5
            || projections.into_iter().fold(f32::NEG_INFINITY, f32::max) < -radius - 1.0e-5
    };
    if [Vec3::X, Vec3::Y, Vec3::Z, edges[0].cross(edges[1])]
        .into_iter()
        .any(separated)
    {
        return false;
    }
    !edges.into_iter().any(|edge| {
        [Vec3::X, Vec3::Y, Vec3::Z]
            .into_iter()
            .any(|axis| separated(edge.cross(axis)))
    })
}

#[cfg(any(test, feature = "test-support", feature = "validation"))]
fn query_report<S: TerrainSolver>(query: &TerrainQueryGeometry, origin: Vec3, direction: Vec3) -> serde_json::Value {
    use serde_json::json;
    let (variant, frame) = match query {
        TerrainQueryGeometry::Clipmap(_,frame) => ("clipmap",frame),
        TerrainQueryGeometry::Mesh(_,frame) => ("mesh",frame),
    };
    let ray = match S::ray_status(query.into(), origin, direction) {
        feathrise_scene::ClipmapGroundHit::Hit(point) => Some(point),
        _ => None,
    };
    json!({"variant":variant,"source_to_world":frame.source_to_world.to_cols_array(),
        "world_to_source":frame.world_to_source.to_cols_array(),"local_origin":frame.to_local(origin).to_array(),
        "local_direction":frame.world_to_source.transform_vector3(direction).to_array(),
        "bounds":S::mesh_bounds(query.into()).map(|(min,max)|json!({"min":min.to_array(),"max":max.to_array()})),
        "ray":ray.map(|point|point.to_array()),
        "surface":S::ray_surface(query.into(),origin,direction,1_000_000.).map(|(point,normal)|json!({"point":point.to_array(),"normal":normal.to_array()}))})
}

#[cfg(test)] mod tests {
    use super::*;
    use feathrise_scene_core::residency::SceneSourceFrame;
    fn plane(id: &str, x: f32, y: f32) -> Surface {
        let collider=avian3d::prelude::Collider::trimesh(vec![Vec3::new(-1.,0.,-1.),Vec3::new(1.,0.,-1.),Vec3::new(1.,0.,1.),Vec3::new(-1.,0.,1.)],vec![[0,2,1],[0,3,2]]);
        let frame=SceneSourceFrame::from_transform(Transform::from_xyz(x,y,0.).with_scale(Vec3::new(2.,3.,2.)));
        Surface{id:TerrainId::parse(id).unwrap(),definition:None,query:TerrainQueryGeometry::Mesh(collider,frame),geometry_revision:[0;32],min:Vec3::new(x-2.,y-0.1,-2.),max:Vec3::new(x+2.,y+0.1,2.)}
    }
    #[test]
    fn actual_islands_leave_empty_gaps_and_selected_lower_layers_keep_their_floor() {
        let mut ground=TerrainGroundSnapshot{solver: TEST_SOLVER, scene_id:SceneId::parse("MAP-ground").unwrap(),revision:1,generation:1,epoch: Default::default(), content: Arc::new(()), objects: Default::default(), versions:Vec::new(),
            surfaces:vec![plane("lower",0.,4.),plane("upper",0.,10.),plane("island",8.,2.)],nodes:Vec::new(),bindings:Default::default(),by_id:Default::default()};
        ground.branch(0..3);
        ground.by_id=ground.surfaces.iter().enumerate().map(|(index,surface)|(surface.id.clone(),index)).collect();
        let lower = TerrainId::parse("lower").unwrap();
        assert_eq!(ground.support_identity(0., 0., Some(4.5)).unwrap(), Some((lower.clone(), 4.)));
        assert!(matches!(ground.support_status(4., 0., None), ClipmapGroundHit::Miss));
        assert_eq!(ground.support_status(f32::NAN, 0., None), ClipmapGroundHit::Failed);
        assert!(ground.support_identity(0., 0., Some(f32::INFINITY)).is_err());
        assert_eq!(ground.support_on(&lower, 0., 0., f32::NAN), ClipmapGroundHit::Failed);
        assert_eq!(ground.ray_visible_checked(Vec3::ZERO, Vec3::ZERO, &Default::default()), Err(ClipmapGroundHit::Failed));
        assert_eq!(ground.support(0.,0.,None),Some(10.));
        assert_eq!(ground.support(0.,0.,Some(4.5)),Some(4.));
        assert_eq!(ground.support(4.,0.,None),None);
        let (id,point)=ground.ray(Vec3::new(8.,20.,0.),Vec3::NEG_Y).unwrap();
        assert_eq!(id.as_str(),"island");assert!((point.y-2.).abs()<0.001);
        assert!(ground.ray(Vec3::new(4.,20.,0.),Vec3::NEG_Y).is_none());
        let hidden=std::collections::BTreeSet::from([TerrainId::parse("upper").unwrap()]);
        assert_eq!(ground.ray_visible(Vec3::new(0.,20.,0.),Vec3::NEG_Y,&hidden).unwrap().0.as_str(),"lower");
        assert_eq!(ground.support(0.,0.,None),Some(10.)); // 隐藏只影响作者拾取，真实承托不变。
        assert!(matches!(ground.support_on(&TerrainId::parse("lower").unwrap(),0.,0.,20.),feathrise_scene::ClipmapGroundHit::Hit(point) if point.y==4.));
        assert!(ground.object_query(&TerrainId::parse("removed").unwrap()).is_none());
    }
}
