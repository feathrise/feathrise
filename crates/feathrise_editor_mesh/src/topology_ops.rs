//! 浮点拓扑操作只生成完整图元候选。输入、实时预览和撤销由编辑状态机统一管理。

mod bevel;
mod boolean;
mod cuts;
mod inset;
mod loop_cut;
pub(super) mod join_triangles; // 仅合并可见编辑面，保留原三角形、属性角和对角线。
mod mesh;
pub(super) mod modifier;
mod native;
mod primitive;
mod shape;
mod retopology; // 在原始面上插入重心点并局部重连，保留折痕与图元分界。
mod extrusion;
mod subdivide;
mod subdivision_surface;

pub(super) use native::{bevel_native, inset_native, knife_native, loop_cut_native, subdivide_native};
pub(super) use boolean::boolean_native;
pub(super) use extrusion::{extrude_native, extrusion_normal_native};
pub(super) use shape::shape_native_checked;
#[cfg(test)]
use feathrise_editor_mesh_model::{MAX_SUBDIVISION_CUTS, SubdivisionCorner, SubdivisionOptions};
#[cfg(test)]
mod fixtures;
#[cfg(test)]
use fixtures::*;

#[cfg(test)]
mod tests;
