//! 只负责地形植被画布的密度编译和贡献查询。植被预设、笔刷输入与场景采用不在此模块。

mod budget; // 检查正式输出与单组临时图的可寻址工作集。
mod compiler; // 组解析、稳定覆盖和不同分辨率合并。

use feathrise_editor_surface_model::vegetation::VegetationCompiler;

/// 插件与只安装计算的测试夹具使用同一份后台实现。
pub const VEGETATION_COMPILER: VegetationCompiler = VegetationCompiler {
    compile: compiler::compile_vegetation_authoring,
    contributors: compiler::author_layers_at_world,
};

#[cfg(test)]
mod tests;
