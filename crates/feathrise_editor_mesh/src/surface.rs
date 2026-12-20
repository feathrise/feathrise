//! 纹理写入、节点烘焙和 UV 预览共享工作网格，不保留独立的文档状态。

mod bake;
mod raster;
mod uv;

use feathrise_editor_mesh_model::surface::SurfaceOperations;

pub(super) const SURFACE: SurfaceOperations = SurfaceOperations {
    blank: raster::blank,
    validate: raster::validate,
    sample: raster::sample,
    paint: raster::paint,
    bake: bake::bake,
    render: uv::render,
};

#[cfg(feature = "test-support")]
pub mod test_support {
    pub use super::uv::{draw::draw, layout::{build, load}, pick::select};
}
