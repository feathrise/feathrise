//! 每次只冻结一个图元的来源和跨帧进度。场景、独立文件和历史复用插件安装的同一组装器。

use bevy::{camera::primitives::Aabb, ecs::change_detection::Tick,
    mesh::skinning::SkinnedMeshInverseBindposes, prelude::*, tasks::Task};
use std::collections::LinkedList;

pub enum JointCopy {
    Gathering { copied: usize, chunks: LinkedList<Vec<Entity>> },
    Joining(Task<Result<Vec<Entity>, String>>),
    Ready(Vec<Entity>),
}

pub struct SkinCopy {
    pub tick: Tick,
    pub inverse_bindposes: Handle<SkinnedMeshInverseBindposes>,
    pub joints: JointCopy,
    pub length: usize,
}

/// 临时图元只允许由创建它的候选组回收，外部挂入的实体不能被递归删除。
#[derive(Component)]
pub struct CandidatePrimitive {
    pub group: Entity,
}

/// 只持有一个待准备图元，连续多帧复制的关节或形态权重必须来自同一个组件版本。
pub struct PrimitiveCopy {
    pub source: Entity,
    pub mesh: Handle<Mesh>,
    pub bounds: Aabb,
    pub skin: Option<SkinCopy>,
    pub morph: Option<Entity>,
    pub morph_tick: Option<Tick>,
    pub keep_skin: bool,
}

pub trait PrimitiveAssembler: Send + Sync {
    fn begin(&self, world: &World, source: Entity, mesh: Handle<Mesh>, bounds: Aabb, keep_skin: bool)
        -> Result<PrimitiveCopy, String>;

    /// 不足一帧时保留同一游标，完整材料与骨架就绪后才生成候选实体。
    fn step(&self, world: &mut World, pending: &mut Option<PrimitiveCopy>, base: &super::NodeSurfaces,
        group: Entity, forced: &mut Option<Entity>, budget: &mut usize) -> Result<Option<Entity>, String>;
}
