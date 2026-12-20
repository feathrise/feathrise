//! 地形植被的局部写侧、密度编译与贡献查询。场景宿主持有输入、历史和采用身份。

mod budget; // 检查正式输出与单组临时图的可寻址工作集。
mod brush;
mod compiler; // 组解析、稳定覆盖和不同分辨率合并。
mod preset;
pub use preset::VEGETATION_PRESETS;

use feathrise_editor_surface_model::vegetation::VegetationCompiler;

/// 插件与只安装计算的测试夹具使用同一份后台实现。
pub const VEGETATION_COMPILER: VegetationCompiler = VegetationCompiler {
    paint: brush::paint,
    compile: compiler::compile_vegetation_authoring,
    contributors: compiler::author_layers_at_world,
};

#[cfg(test)]
mod tests;
