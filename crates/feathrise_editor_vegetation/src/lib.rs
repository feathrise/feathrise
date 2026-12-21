//! 地形植被的局部写侧、密度编译与贡献查询。场景宿主持有输入、历史和采用身份。

mod budget; // 检查正式输出与单组临时图的可寻址工作集。
mod brush;
mod compiler; // 组解析、稳定覆盖和不同分辨率合并。
mod layers;
mod preset;
mod preview;
mod scope;
pub use scope::CROSS_BRUSH;
pub use layers::WRITES as VEGETATION_LAYERS;

/// 真实场景会话测试复用前后端的正式笔刷和最小植被夹具。
#[cfg(feature = "test-support")]
pub mod test_support {
    pub use crate::layers::fixtures::{authoring, output};
    pub use crate::scope::paint;
}
pub use preset::VEGETATION_PRESETS;

use bevy::prelude::*;
use feathrise_editor_scene_model::vegetation::preview::VegetationPublisher;
use feathrise_editor_surface_model::vegetation::VegetationCompiler;

pub struct VegetationEditorPlugin;

impl Plugin for VegetationEditorPlugin {
    fn build(&self, app: &mut App) {
        // 两种作者入口共享图层、草本和模型预设以及密度写侧，画布由场景会话持有。
        app.insert_resource(VEGETATION_COMPILER)
            .insert_resource(VEGETATION_PRESETS)
            .insert_resource(layers::WRITES)
            .insert_resource(CROSS_BRUSH)
            .insert_resource(VegetationPublisher { sync: preview::sync });
    }
}

/// 插件与只安装计算的测试夹具使用同一份后台实现。
pub const VEGETATION_COMPILER: VegetationCompiler = VegetationCompiler {
    paint: brush::paint,
    prepare: preview::prepare_density_images,
    compile: compiler::compile_vegetation_authoring,
    contributors: compiler::author_layers_at_world,
};

#[cfg(test)]
mod tests;
