//! 闭壳网格的纯拓扑操作；只生成完整候选记录，输入、预览和历史由编辑状态机统一采用。

mod bevel;
mod cuts;
mod inset;
mod loop_cut;
pub(super) mod join_triangles; // 仅合并可见编辑面，保留原三角形、属性角和对角线。
mod mesh;
mod native;
mod shape;
mod retopology; // 在原始面上插入重心点并局部重连，保留折痕与图元分界。
mod extrusion;
mod subdivide;
mod subdivision_surface;

pub(super) use bevel::bevel_record_in;
pub(super) use cuts::{knife_record_in, loop_cut_record_in};
pub(super) use inset::inset_record_in;
#[cfg(test)]
pub(super) use {bevel::bevel_record, cuts::{knife_record, loop_cut_record}, inset::inset_record};
pub(super) use native::{NativePrimitiveTopology, bevel_native, inset_native, knife_native, loop_cut_native, subdivide_native};
pub(super) use extrusion::{extrude_native, extrude_record, extrusion_normal_native};
pub(super) use shape::{shape_record, shape_native_checked};
pub(crate) use subdivide::{MAX_SUBDIVISION_CUTS, SubdivisionCorner, SubdivisionOptions};
pub(super) use subdivide::subdivide_record_with_options;
#[cfg(test)]
pub(super) use subdivide::subdivide_record;

#[cfg(test)]
mod tests;
