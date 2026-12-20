//! 表面双缓冲共用的图元准备：骨架引用按预算复制，始终保留原骨骼实体。

use bevy::{
    camera::{primitives::Aabb, visibility::{DynamicSkinnedMeshBounds, NoFrustumCulling, RenderLayers}},
    ecs::change_detection::{DetectChanges, Tick},
    mesh::{morph::MeshMorphWeights, skinning::{SkinnedMesh, SkinnedMeshInverseBindposes}},
    prelude::*, tasks::{AsyncComputeTaskPool, Task, TaskPool, futures::check_ready},
};
use feathrise_editor_animation_model::surface::{CandidateSource, SurfaceChange};
use std::{collections::LinkedList, sync::atomic::{AtomicBool, Ordering}};

enum JointCopy {
    Gathering { copied: usize, chunks: LinkedList<Vec<Entity>> },
    Joining(Task<Result<Vec<Entity>, String>>),
    Ready(Vec<Entity>),
}

/// 大数组只在工作线程汇总；系统内存不足时返回错误，不人为限制关节总数。
fn join_joints(length: usize, chunks: LinkedList<Vec<Entity>>) -> Result<Vec<Entity>, String> {
    let mut joints = Vec::new();
    joints.try_reserve_exact(length).map_err(|error| format!("无法为蒙皮关节准备内存：{error}"))?;
    for chunk in chunks { joints.extend(chunk); }
    Ok(joints)
}

struct SkinCopy {
    tick: Tick,
    inverse_bindposes: Handle<SkinnedMeshInverseBindposes>,
    joints: JointCopy,
    length: usize,
}

/// 临时图元只允许由创建它的候选组回收，外部挂入的实体不能被递归删除。
#[derive(Component)]
pub(super) struct CandidatePrimitive {
    pub group: Entity,
}

/// 只持有一个待准备图元，连续多帧复制的关节或形态权重必须来自同一个组件版本。
pub(crate) struct PrimitiveCopy {
    source: Entity,
    mesh: Handle<Mesh>,
    bounds: Aabb,
    skin: Option<SkinCopy>,
    morph: Option<Entity>,
    morph_tick: Option<Tick>,
    keep_skin: bool,
}

impl PrimitiveCopy {
    pub(crate) fn new(world: &World, source: Entity, mesh: Handle<Mesh>, bounds: Aabb, keep_skin: bool) -> Result<Self, String> {
        let entity = world.get_entity(source).map_err(|_| "原图元实体已失效")?;
        let skin = if keep_skin {
            entity.get_ref::<SkinnedMesh>().map(|skin| SkinCopy {
                tick: skin.last_changed(), inverse_bindposes: skin.inverse_bindposes.clone(),
                joints: JointCopy::Gathering { copied: 0, chunks: LinkedList::new() },
                length: skin.joints.len(),
            })
        } else { None };
        let morph_ref = entity.get_ref::<MeshMorphWeights>();
        let morph_tick = morph_ref.as_ref().map(DetectChanges::last_changed);
        // 原生 glTF 的图元引用节点形态状态；独立 Value 会持续变化，复制一份会失去动画同步。
        let morph = match morph_ref.as_deref() {
            Some(MeshMorphWeights::Reference(entity)) => Some(*entity),
            Some(MeshMorphWeights::Value { .. }) => return Err("图元使用独立形态状态，无法安全同步临时表面".into()),
            None => None,
        };
        // 后续原位写入即使发生在同一调度轮次，也必须产生不同的变更 tick。
        if skin.is_some() { world.as_unsafe_world_cell_readonly().increment_change_tick(); }
        Ok(Self { source, mesh, bounds, skin, morph, morph_tick, keep_skin })
    }

    /// 一次只复制剩余预算范围内的数据；调用者在完成后原子切换父组的显隐。
    pub(crate) fn advance(&mut self, world: &World, budget: &mut usize) -> Result<bool, String> {
        let entity = world.get_entity(self.source).map_err(|_| "原图元实体已失效")?;
        if self.keep_skin {
            match (self.skin.as_mut(), entity.get_ref::<SkinnedMesh>()) {
                (Some(copy), Some(source)) if copy.tick == source.last_changed()
                    && copy.length == source.joints.len() && copy.inverse_bindposes == source.inverse_bindposes => {
                    if let JointCopy::Gathering { copied, chunks } = &mut copy.joints {
                        let end = copied.saturating_add(*budget).min(copy.length);
                        if end > *copied {
                            chunks.push_back(source.joints[*copied..end].to_vec());
                            *budget -= end - *copied;
                            *copied = end;
                        }
                        if *copied == copy.length {
                            let chunks = std::mem::take(chunks);
                            let length = copy.length;
                            // 总长度的分配与拼接交后台；交互帧只复制当帧预算内的关节。
                            copy.joints = JointCopy::Joining(AsyncComputeTaskPool::get_or_init(TaskPool::new)
                                .spawn(async move { join_joints(length, chunks) }));
                        }
                    }
                    if let JointCopy::Joining(task) = &mut copy.joints
                        && let Some(joints) = check_ready(task) {
                        copy.joints = JointCopy::Ready(joints?);
                    }
                }
                (None, None) => {}
                _ => return Err("原图元的蒙皮绑定在准备期间发生变化".into()),
            }
        }
        if entity.get_ref::<MeshMorphWeights>().as_ref().map(DetectChanges::last_changed) != self.morph_tick {
            return Err("原图元的形态绑定在准备期间发生变化".into());
        }
        Ok(self.skin.as_ref().is_none_or(|skin| matches!(&skin.joints, JointCopy::Ready(_))))
    }

    /// 只复制渲染所需的绑定；动画继续驱动原节点、骨骼和共享的形态权重。
    pub(crate) fn spawn(mut self, world: &mut World, group: Entity, parent: Entity) -> Result<Entity, String> {
        if !self.advance(world, &mut 0)? { return Err("图元尚未准备完成".into()); }
        let source = world.get_entity(self.source).map_err(|_| "原图元实体已失效")?;
        let material = source.get::<MeshMaterial3d<StandardMaterial>>().ok_or("原图元材质尚未就绪")?.0.clone();
        let transform = *source.get::<Transform>().ok_or("原图元缺少局部姿态")?;
        let visibility = if source.contains::<super::NodeSurfaceGroup>() { Visibility::Inherited }
            else { *source.get::<Visibility>().ok_or("原图元缺少显示状态")? };
        let layers = source.get::<RenderLayers>().cloned();
        let no_culling = source.contains::<NoFrustumCulling>();
        let dynamic_bounds = source.contains::<DynamicSkinnedMeshBounds>();
        let no_shadow = source.contains::<bevy::light::NotShadowCaster>();
        let no_receive = source.contains::<bevy::light::NotShadowReceiver>();
        let skin = self.skin.take().map(|skin| match skin.joints {
            JointCopy::Ready(joints) => Ok((skin.inverse_bindposes, joints)),
            _ => Err("蒙皮关节尚未完整准备".to_owned()),
        }).transpose()?;
        let (mesh_id, material_id) = (self.mesh.id(), material.id());
        let mut entity = world.spawn((Mesh3d(self.mesh), MeshMaterial3d(material), self.bounds, transform, visibility,
            CandidatePrimitive { group: parent }, CandidateSource { group: parent, original: self.source }, ChildOf(parent)));
        if let Some(layers) = layers { entity.insert(layers); }
        if let Some((inverse_bindposes, joints)) = skin {
            entity.insert(SkinnedMesh { inverse_bindposes, joints });
            // 骨骼可继续动画，静止几何范围无法约束任意姿态。
            entity.insert(NoFrustumCulling);
        }
        if let Some(morph) = self.morph {
            entity.insert(MeshMorphWeights::Reference(morph));
            // 权重可能继续动画变化；临时候选不能用静止形态的包围盒错误裁剪。
            entity.insert(NoFrustumCulling);
        }
        if no_culling { entity.insert(NoFrustumCulling); }
        if dynamic_bounds && self.keep_skin { entity.insert(DynamicSkinnedMeshBounds); }
        if no_shadow { entity.insert(bevy::light::NotShadowCaster); }
        if no_receive { entity.insert(bevy::light::NotShadowReceiver); }
        // 创建回调早于组监听，必须在交出实体前核对实际写入结果。
        if entity.contains::<bevy::ecs::entity_disabling::Disabled>()
            || entity.get::<ChildOf>().map(ChildOf::parent) != Some(parent)
            || entity.get::<CandidatePrimitive>().is_none_or(|marker| marker.group != parent)
            || entity.get::<CandidateSource>().is_none_or(|marker| marker.group != parent || marker.original != self.source)
            || entity.get::<Mesh3d>().is_none_or(|mesh| mesh.0.id() != mesh_id)
            || entity.get::<MeshMaterial3d<StandardMaterial>>().is_none_or(|material| material.0.id() != material_id)
            || entity.get::<Transform>() != Some(&transform) || entity.get::<Visibility>() != Some(&visibility)
            || entity.get::<Aabb>() != Some(&self.bounds)
        { return Err("候选图元在创建回调中已被修改".into()); }
        let entity = entity.id();
        super::group_watch::track(world, group, entity, None);
        if let Some(mut changes) = world.get_resource_mut::<Messages<SurfaceChange>>() {
            changes.write(SurfaceChange::Candidate(entity));
        }
        Ok(entity)
    }

}

/// 从实际显示顶点计算范围，避免重复解析访问器或在可见性系统首次使用时遍历整张网格。
pub(super) fn bounds_from_meshes(meshes: &[Mesh], cancel: &AtomicBool) -> Result<Vec<Aabb>, String> {
    meshes.iter().map(|mesh| {
        let Some(bevy::mesh::VertexAttributeValues::Float32x3(positions)) = mesh.attribute(Mesh::ATTRIBUTE_POSITION)
            else { return Err("候选图元缺少位置属性".into()); };
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        for (index, &position) in positions.iter().enumerate() {
            let position = Vec3::from_array(position);
            if index % 4096 == 0 && cancel.load(Ordering::Acquire) {
                return Err("网格候选已取消".into());
            }
            if !position.is_finite() { return Err("候选顶点位置无效".into()); }
            min = min.min(position);
            max = max.max(position);
        }
        if !min.is_finite() || !max.is_finite() { return Err("候选图元没有有效顶点".into()); }
        Ok(Aabb::from_min_max(min, max))
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn impossible_joint_allocation_returns_a_recoverable_error() {
        let error = join_joints(usize::MAX, LinkedList::new()).unwrap_err();
        assert!(error.contains("无法为蒙皮关节准备内存"));
    }

    #[test]
    fn copies_skin_and_morph_in_bounded_slices_and_keeps_joint_identity() {
        let mut world = World::new();
        let parent = world.spawn_empty().id();
        let joints = (0..257).map(|_| world.spawn_empty().id()).collect::<Vec<_>>();
        let original = world.spawn((MeshMaterial3d::<StandardMaterial>::default(), Transform::IDENTITY,
            Visibility::Inherited, SkinnedMesh { inverse_bindposes: Handle::default(), joints: joints.clone() },
            MeshMorphWeights::Reference(parent))).id();
        let bounds = Aabb::from_min_max(Vec3::ZERO, Vec3::ONE);
        let mut copy = PrimitiveCopy::new(&world, original, Handle::default(), bounds, true).unwrap();
        assert!(!copy.advance(&world, &mut 64).unwrap());
        assert!(matches!(&copy.skin.as_ref().unwrap().joints, JointCopy::Gathering { copied: 64, .. }));
        while !copy.advance(&world, &mut 64).unwrap() { std::thread::yield_now(); }
        let candidate = copy.spawn(&mut world, parent, parent).unwrap();
        assert_eq!(world.get::<SkinnedMesh>(candidate).unwrap().joints, joints);
        assert_eq!(world.get::<ChildOf>(candidate).unwrap().parent(), parent);
        let source = world.get::<CandidateSource>(candidate).unwrap();
        assert_eq!((source.group, source.original), (parent, original));
        assert!(world.get::<NoFrustumCulling>(candidate).is_some());
        assert!(matches!(world.get::<MeshMorphWeights>(candidate), Some(MeshMorphWeights::Reference(node)) if *node == parent));
    }

    #[test]
    fn prepares_large_joint_arrays_with_bounded_main_thread_slices() {
        let mut world = World::new();
        let joint = world.spawn_empty().id();
        let original = world.spawn((MeshMaterial3d::<StandardMaterial>::default(), Transform::IDENTITY,
            Visibility::Inherited, SkinnedMesh { inverse_bindposes: Handle::default(),
                joints: vec![joint; 16_385] })).id();
        let parent = world.spawn_empty().id();
        let bounds = Aabb::from_min_max(Vec3::ZERO, Vec3::ONE);
        let mut copy = PrimitiveCopy::new(&world, original, Handle::default(), bounds, true).unwrap();
        let mut passes = 0;
        while !copy.advance(&world, &mut 127).unwrap() {
            passes += 1;
            std::thread::yield_now();
        }
        assert!(passes >= 16_385 / 127, "每帧只能按预算捕获关节，不能整表分配或复制");
        let candidate = copy.spawn(&mut world, parent, parent).unwrap();
        let joints = &world.get::<SkinnedMesh>(candidate).unwrap().joints;
        assert_eq!(joints.len(), 16_385);
        assert!(joints.iter().all(|entity| *entity == joint));
    }

    #[test]
    fn rejects_changed_skin_before_publishing_partial_copy() {
        let mut world = World::new();
        let original = world.spawn(SkinnedMesh { inverse_bindposes: Handle::default(), joints: vec![Entity::PLACEHOLDER; 130] }).id();
        let mut copy = PrimitiveCopy::new(&world, original, Handle::default(), Aabb::from_min_max(Vec3::ZERO, Vec3::ONE), true).unwrap();
        assert!(!copy.advance(&world, &mut 32).unwrap());
        world.increment_change_tick();
        world.entity_mut(original).get_mut::<SkinnedMesh>().unwrap().joints[0] = original;
        assert!(copy.advance(&world, &mut 32).is_err());
    }

    #[test]
    fn rejects_unshared_morph_state_instead_of_showing_stale_weights() {
        let mut world = World::new();
        let original = world.spawn(MeshMorphWeights::Value { weights: vec![0.5] }).id();
        assert!(PrimitiveCopy::new(&world, original, Handle::default(),
            Aabb::from_min_max(Vec3::ZERO, Vec3::ONE), true).is_err());
    }
}
