//! GLB 节点图元的后台解码契约。调用方提供冻结文档和取消标记，完整结果由原投影任务接管。

use bevy::{camera::primitives::Aabb, prelude::{Mesh, Resource}};
use feathrise_editor_animation_model::data::GlbStructure;
use std::sync::atomic::AtomicBool;

/// 网格和局部包围盒按同一图元顺序返回，工作线程不接触主世界的资产句柄。
pub struct NodeGeometry {
    pub meshes: Vec<Mesh>,
    pub bounds: Vec<Aabb>,
}

#[derive(Resource, Clone, Copy)]
pub struct GeometryOperations {
    /// 第三个参数指定静置姿态是否省去蒙皮属性。手势、文件历史和场景重验共用此入口。
    pub decode: fn(&GlbStructure, usize, bool, &AtomicBool) -> Result<NodeGeometry, String>,
}
