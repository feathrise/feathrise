//! 作者地形操作契约。插件接收冻结的数据，场景只在同一修订上采用完整画布。
mod brush;
mod canvas;
pub mod creation;
pub mod fields;
mod ground;
pub mod height;
mod objects;
mod resources;

pub use brush::ObjectBrushInput;
pub use canvas::{author_folder, TerrainCanvas, TerrainDocumentIdentity};
pub use ground::{GroundHit, GroundRay};
pub use objects::{Mutation, Prepared, TerrainRequest};
pub use resources::{TerrainTools, LoadVegetation};

/// 清单、脏画布和已保存对象须由同一批预检产生；提交失败时场景不清除任何画布的脏责任。
pub struct TerrainSavePlan {
    pub owner: feathrise_scene_content::SceneManifestAsset,
    pub canvases: Vec<std::sync::Arc<TerrainCanvas>>,
    pub saved: Vec<feathrise_scene_content::TerrainId>,
}
