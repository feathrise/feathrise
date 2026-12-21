//! 集合验证通过后需创建的私有几何源，未提交的对象不可提前进入场景。
use feathrise_scene_content::{SceneId, SparseHeightSpec, TerrainId};

pub(crate) enum NewSource {
    Voxel(String, Vec<u8>),
    Clipmap(SceneId, TerrainId, SparseHeightSpec),
}
